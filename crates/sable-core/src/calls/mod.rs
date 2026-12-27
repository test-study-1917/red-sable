mod content;
mod discover;
mod invite_service;
mod invites;
mod keys;
mod membership;
mod notify;
mod reactions;
pub(crate) use invite_service::{IncomingCalls, validate_invite};

pub(crate) struct ValidatedInvite {
    pub(crate) ring: bool,
    pub(crate) has_video: bool,
    pub(crate) expires_at_ms: u64,
}

#[cfg(test)]
mod invite_delivery_tests;
#[cfg(test)]
mod notify_sdk_tests;

pub(crate) use notify::{is_call_event_type, is_call_membership_event_type};
mod room_memberships;
pub(crate) use room_memberships::{RoomMembership, RoomMemberships};
mod runtime;
mod termination;

pub(crate) use runtime::State as CallRuntimeState;
pub(crate) use termination::MODERATE as MODERATION_EVENT_KEY;
mod sfu;
pub(crate) mod sticky;

use crate::api::calls::DeclineParams;
use crate::api::calls::SupportParams;
use crate::api::calls::{OwnKeyInUseParams, SetDeafenedParams, SetScreenSharingParams};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{oneshot, watch};

use crate::tasks::JoinHandleExt;
use matrix_sdk::deserialized_responses::RawAnySyncOrStrippedState;
use matrix_sdk::executor::{JoinHandle, spawn};
use matrix_sdk::ruma::api::FeatureFlag;
use matrix_sdk::ruma::api::client::delayed_events::update_delayed_event::UpdateAction;
use matrix_sdk::ruma::api::client::rtc::RtcTransport;
use matrix_sdk::ruma::api::client::state::get_state_event_for_key;
use matrix_sdk::ruma::api::error::ErrorKind;
use matrix_sdk::ruma::events::StateEventType;
use matrix_sdk::ruma::events::call::member::{CallMemberEventContent, CallMemberStateKey};
use matrix_sdk::ruma::room::RoomType;
use matrix_sdk::ruma::serde::Raw;
use matrix_sdk::ruma::{DeviceId, EventId, OwnedDeviceId, OwnedRoomId, OwnedUserId, UserId};
use matrix_sdk::timeout::timeout;
use matrix_sdk::{Client, Room};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use serde_with::{DefaultOnError, serde_as};

use crate::ResultExt;
use crate::api::calls::JoinOk;
use crate::delayed_events::{self, DelayedEvent, DelayedEventsSupport};
use crate::protocol::{
    CallCompatibilityView, CallMemberView, CallMode, CallSessionId, CallSupportView, RpcCode,
    RpcError, RtcTransportSource,
};
use crate::{CallSession, Core, SignedIn};

use membership::CallMember;
use sfu::ProvisionError;

mod transport_discovery {
    use ruma::api::{auth_scheme::AccessToken, request, response};
    use ruma::metadata;
    use ruma::serde::Raw;

    metadata! {
        method: GET,
        rate_limited: false,
        authentication: AccessToken,
        history: {
            unstable => "/_matrix/client/unstable/org.matrix.msc4143/rtc/transports",
            stable("org.matrix.msc4143.stable") => "/_matrix/client/v1/rtc/transports",
        }
    }

    #[request]
    pub(super) struct Request {}

    #[response]
    pub(super) struct Response {
        #[serde(default)]
        pub transports: Vec<Raw<ruma::api::client::rtc::RtcTransport>>,
        #[serde(default)]
        pub rtc_transports: Vec<Raw<ruma::api::client::rtc::RtcTransport>>,
    }
}

fn stable_transports_supported(features: &BTreeSet<FeatureFlag>) -> bool {
    features
        .iter()
        .any(|feature| feature.as_str() == "org.matrix.msc4143.stable")
}

pub(crate) async fn endpoint_transports(client: &Client) -> Vec<RtcTransport> {
    let Ok(response) = client.send(transport_discovery::Request {}).await else {
        return Vec::new();
    };
    response
        .transports
        .iter()
        .chain(&response.rtc_transports)
        .filter_map(|raw| crate::lenient::parse_or_skip(raw, "RTC transport"))
        .collect()
}

async fn stable_transports(client: &Client) -> Vec<String> {
    endpoint_transports(client)
        .await
        .into_iter()
        .filter_map(|transport| {
            (transport.transport_type() == "m.livekit")
                .then(|| {
                    transport
                        .data()
                        .get("url")
                        .and_then(Value::as_str)
                        .map(str::to_owned)
                })
                .flatten()
        })
        .filter(|url| url::Url::parse(url).is_ok_and(|url| url.scheme() == "wss"))
        .collect()
}

const HANGUP_DELAY: Duration = Duration::from_secs(20);
const HANGUP_POSTPONE_INTERVAL: Duration = Duration::from_secs(4);
const HANGUP_RESTART_TIMEOUT: Duration = Duration::from_secs(2);
const HANGUP_RETRY_BACKOFF: Duration = Duration::from_secs(1);
const HANGUP_RETRY_BUDGET: Duration = Duration::from_secs(12);

pub(crate) struct DelayState {
    id: Option<String>,
    active: bool,
    loss: Option<DelayLoss>,
}

impl DelayState {
    fn shared(id: Option<String>) -> Arc<tokio::sync::Mutex<Self>> {
        Arc::new(tokio::sync::Mutex::new(Self {
            id,
            active: true,
            loss: None,
        }))
    }
}

const USE_KEY_DELAY: Duration = Duration::from_millis(keys::USE_KEY_DELAY_MS);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DelayLoss {
    Expired,
    Unavailable,
}

#[derive(Debug, PartialEq, Eq)]
enum Postponed {
    Restarted,
    Gone(DelayLoss),
    Unreachable,
}

const APPLICATION_SUFFIX: &str = "m.call";

#[derive(Default)]
pub(crate) struct CallSessions {
    active: HashMap<CallSessionId, CallSession>,
    signaling: Vec<PendingSignal>,
}

// Reserve owned work before releasing the account's call registry lock, so
// retirement sees both a pending join and a removed call's pending retract.
type SignalTask = Arc<parking_lot::Mutex<Option<JoinHandle<()>>>>;

struct PendingSignal {
    done: watch::Receiver<bool>,
    _task: SignalTask,
}

struct SignalClaim {
    done: watch::Sender<bool>,
    task: SignalTask,
}

struct CallTeardown {
    call: CallSession,
    signal: SignalClaim,
}

impl CallSessions {
    pub(crate) fn is_empty(&self) -> bool {
        self.active.is_empty()
    }

    fn insert(&mut self, session: CallSessionId, call: CallSession) {
        self.active.insert(session, call);
    }

    fn get(&self, session: CallSessionId) -> Option<&CallSession> {
        self.active.get(&session)
    }

    #[cfg(test)]
    fn contains_key(&self, session: CallSessionId) -> bool {
        self.active.contains_key(&session)
    }

    fn take_for_teardown(&mut self, session: CallSessionId) -> Option<CallTeardown> {
        let call = self.active.remove(&session)?;
        Some(self.prepare_teardown(call))
    }

    fn prepare_teardown(&mut self, call: CallSession) -> CallTeardown {
        CallTeardown {
            call,
            signal: self.reserve_signal(),
        }
    }

    fn reserve_signal(&mut self) -> SignalClaim {
        self.signaling
            .retain(|pending| !*pending.done.borrow() && pending.done.has_changed().is_ok());
        let (finished, done) = watch::channel(false);
        let task = SignalTask::default();
        self.signaling.push(PendingSignal {
            done,
            _task: task.clone(),
        });
        SignalClaim {
            done: finished,
            task,
        }
    }
}

struct CallTerminationClaim {
    generation: u64,
    session: CallSessionId,
    teardown: CallTeardown,
    ended: termination::Ended,
}

fn pick_focus(
    advertised: &[String],
    discovered: &[String],
    configured: Option<String>,
) -> Option<String> {
    advertised
        .iter()
        .chain(discovered)
        .find(|url| !url.trim().is_empty())
        .cloned()
        .or_else(|| configured.filter(|url| !url.trim().is_empty()))
}

#[expect(
    deprecated,
    reason = "calls still get their token from the JWT service of the earlier MSC4195"
)]
fn livekit_foci(transports: Vec<RtcTransport>) -> Vec<String> {
    transports
        .into_iter()
        .filter_map(|transport| {
            let (service_url, url) = match transport {
                RtcTransport::LiveKit(livekit) => (livekit.service_url, Some(livekit.url)),
                RtcTransport::LegacyLiveKit(livekit) => (livekit.service_url, livekit.url),
                _ => return None,
            };
            service_url
                .filter(|url| !url.trim().is_empty())
                .or_else(|| url.filter(|url| membership::is_sfu_url(url)))
        })
        .collect()
}

async fn discovered_foci(client: &Client) -> Vec<String> {
    let mut foci = livekit_foci(endpoint_transports(client).await);
    if foci.iter().any(|focus| !membership::is_sfu_url(focus)) {
        return foci;
    }
    // Local compatibility clients still need a JWT service when the endpoint only lists SFUs.
    foci.extend(livekit_foci(
        client.well_known_rtc_transports().await.unwrap_or_default(),
    ));
    foci
}

const SLOT_TYPES: [&str; 2] = [crate::view::RTC_SLOT_TYPE, "m.rtc.slot"];

#[serde_as]
#[derive(Default, Deserialize)]
struct SlotRead {
    #[serde_as(deserialize_as = "DefaultOnError")]
    #[serde(default)]
    status: Option<String>,
    #[serde_as(deserialize_as = "DefaultOnError")]
    #[serde(default)]
    application: Option<ApplicationRead>,
    #[serde_as(deserialize_as = "DefaultOnError")]
    #[serde(default)]
    encryption: Option<EncryptionRead>,
    #[serde(skip)]
    encryption_present: bool,
}

#[serde_as]
#[derive(Deserialize)]
struct EncryptionRead {
    #[serde_as(deserialize_as = "DefaultOnError")]
    #[serde(default, rename = "type")]
    kind: Option<String>,
}

#[serde_as]
#[derive(Deserialize)]
struct ApplicationRead {
    #[serde_as(deserialize_as = "DefaultOnError")]
    #[serde(default, rename = "type")]
    kind: Option<String>,
}

fn read_slot(content: &Value) -> SlotRead {
    let mut slot = SlotRead::deserialize(content).unwrap_or_default();
    slot.encryption_present = content.get("encryption").is_some();
    slot
}

fn slot_is_open(slot: &SlotRead, encrypted: bool) -> bool {
    slot.status.as_deref() == Some("open")
        && slot
            .application
            .as_ref()
            .and_then(|application| application.kind.as_deref())
            == Some(APPLICATION_SUFFIX)
        && (!encrypted
            || slot
                .encryption
                .as_ref()
                .and_then(|encryption| encryption.kind.as_deref())
                .is_some_and(supported_slot_encryption))
}

fn slot_is_compatible(slot: &SlotRead, encrypted: bool, wire: membership::RtcWire) -> bool {
    slot_is_open(slot, encrypted)
        && if encrypted {
            wire != membership::RtcWire::Stable
                || slot
                    .encryption
                    .as_ref()
                    .and_then(|value| value.kind.as_deref())
                    == Some("m.per_member")
        } else {
            !slot.encryption_present
        }
}

fn supported_slot_encryption(kind: &str) -> bool {
    matches!(kind, "org.matrix.msc4143.per_member" | "m.per_member")
}

fn slot_has_unknown_encryption(slot: &SlotRead, encrypted: bool) -> bool {
    encrypted
        && slot.status.as_deref() == Some("open")
        && slot
            .encryption
            .as_ref()
            .and_then(|encryption| encryption.kind.as_deref())
            .is_some_and(|kind| !supported_slot_encryption(kind))
}

async fn stored_slot(room: &Room, event_type: &str, slot_id: &str) -> Option<Value> {
    let raw = room
        .get_state_event(event_type.into(), slot_id)
        .await
        .ok()
        .flatten()?;
    let content = match raw {
        RawAnySyncOrStrippedState::Sync(event) => event.get_field("content"),
        RawAnySyncOrStrippedState::Stripped(event) => event.get_field("content"),
    };
    content.ok().flatten()
}

/// `Err` when the server could not say whether the slot exists.
async fn fetched_slot(room: &Room, event_type: &str, slot_id: &str) -> Result<Option<Value>, ()> {
    let response = match room
        .client()
        .send(get_state_event_for_key::v3::Request::new(
            room.room_id().to_owned(),
            event_type.into(),
            slot_id.to_owned(),
        ))
        .await
    {
        Ok(response) => response,
        Err(error) if error.client_api_error_kind() == Some(&ErrorKind::NotFound) => {
            return Ok(None);
        }
        Err(_) => return Err(()),
    };
    let value = serde_json::from_str::<Value>(response.event_or_content.get()).ok();
    Ok(value.map(|value| value.get("content").cloned().unwrap_or(value)))
}

#[derive(Default)]
struct SlotLookup {
    open: bool,
    unsupported: bool,
    unknown: bool,
}

async fn look_up_slot(room: &Room, encrypted: bool, wire: membership::RtcWire) -> SlotLookup {
    let mut lookup = SlotLookup::default();
    for event_type in SLOT_TYPES {
        if wire == membership::RtcWire::Stable && event_type != "m.rtc.slot" {
            continue;
        }
        let content = match stored_slot(room, event_type, wire.slot()).await {
            Some(content) => Some(content),
            None => fetched_slot(room, event_type, wire.slot())
                .await
                .unwrap_or_else(|()| {
                    lookup.unknown = true;
                    None
                }),
        };
        if let Some(content) = content {
            let slot = read_slot(&content);
            if slot_is_compatible(&slot, encrypted, wire) {
                lookup.open = true;
                return lookup;
            }
            lookup.unsupported |= slot_has_unknown_encryption(&slot, encrypted);
        }
    }
    lookup
}

pub(super) async fn slot_closed(room: &Room, encrypted: bool, wire: membership::RtcWire) -> bool {
    let lookup = look_up_slot(room, encrypted, wire).await;
    !lookup.open && !lookup.unknown
}

#[derive(Serialize)]
enum SlotStatus {
    #[serde(rename = "open")]
    Open,
}

#[derive(Serialize)]
#[serde(tag = "type")]
enum SlotApplication {
    #[serde(rename = "m.call")]
    Call,
}

#[derive(Serialize)]
#[serde(tag = "type")]
enum SlotEncryption {
    #[serde(rename = "org.matrix.msc4143.per_member")]
    PerMember,
    #[serde(rename = "m.per_member")]
    StablePerMember,
}

#[derive(Serialize)]
pub(crate) struct OpenSlot {
    status: SlotStatus,
    application: SlotApplication,
    #[serde(skip_serializing_if = "Option::is_none")]
    encryption: Option<SlotEncryption>,
}

impl OpenSlot {
    pub(crate) const fn new(encrypted: bool) -> Self {
        Self {
            status: SlotStatus::Open,
            application: SlotApplication::Call,
            encryption: if encrypted {
                Some(SlotEncryption::PerMember)
            } else {
                None
            },
        }
    }
}

pub(super) enum SlotBlocked {
    Unsupported,
    Unknown,
    NotAllowed,
    Send(matrix_sdk::Error),
}

pub(super) async fn ensure_open_slot(
    room: &Room,
    encrypted: bool,
    wire: membership::RtcWire,
) -> Result<(), SlotBlocked> {
    let lookup = look_up_slot(room, encrypted, wire).await;
    if lookup.open {
        return Ok(());
    }
    if lookup.unsupported {
        return Err(SlotBlocked::Unsupported);
    }
    if lookup.unknown {
        return Err(SlotBlocked::Unknown);
    }
    let client = room.client();
    let Some(user_id) = client.user_id() else {
        return Err(SlotBlocked::NotAllowed);
    };
    let event_type = if wire == membership::RtcWire::Stable {
        "m.rtc.slot"
    } else {
        crate::view::RTC_SLOT_TYPE
    };
    if !room
        .power_levels_or_default()
        .await
        .user_can_send_state(user_id, event_type.into())
    {
        return Err(SlotBlocked::NotAllowed);
    }
    let mut slot = OpenSlot::new(encrypted);
    if encrypted && wire == membership::RtcWire::Stable {
        slot.encryption = Some(SlotEncryption::StablePerMember);
    }
    let Ok(raw) = Raw::new(&slot) else {
        return Err(SlotBlocked::Unsupported);
    };
    room.send_state_event_raw(event_type, wire.slot(), raw.cast_unchecked())
        .await
        .map(|_| ())
        .map_err(SlotBlocked::Send)
}

const fn can_join_call(state_allowed: bool, sticky_available: bool, message_allowed: bool) -> bool {
    state_allowed || (sticky_available && message_allowed)
}

fn membership_state_key(
    user_id: &UserId,
    device_id: &DeviceId,
    room_version: &str,
) -> CallMemberStateKey {
    let namespaced_keys = room_version == "org.matrix.msc3757"
        || room_version.starts_with("org.matrix.msc3757.")
        || room_version == "org.matrix.msc3779"
        || room_version.starts_with("org.matrix.msc3779.");
    CallMemberStateKey::new(
        user_id.to_owned(),
        Some(format!("{device_id}_{APPLICATION_SUFFIX}")),
        !namespaced_keys,
    )
}

fn left_membership() -> CallMemberEventContent {
    CallMemberEventContent::new_empty(None)
}

#[derive(Default, PartialEq, Eq)]
pub(crate) struct VoiceRoomRoster {
    pub(crate) participants: Vec<OwnedUserId>,
    pub(crate) screen_sharers: Vec<OwnedUserId>,
}

pub(crate) fn affects_voice_roster(update: &matrix_sdk_base::sticky::StickyEventsUpdate) -> bool {
    update
        .added
        .iter()
        .chain(&update.updated)
        .map(|event| &event.key)
        .chain(update.removed.iter().map(|removal| &removal.key))
        .any(|key| membership::is_rtc_member_type(&key.event_type.to_string()))
}

async fn sticky_room_members(room: &Room) -> Vec<CallMember> {
    let events = sticky::live_events(room);
    if events.is_empty() {
        return Vec::new();
    }
    let now = crate::now_ms();
    let encrypted = !matches!(
        room.latest_encryption_state().await,
        Ok(matrix_sdk::EncryptionState::NotEncrypted)
    );
    let mut sticky = membership::StickyMemberships::default();
    for event in events {
        event.apply(&mut sticky, encrypted, now);
    }
    let mut sticky_members = sticky.members(now);
    for wire in [membership::RtcWire::Stable, membership::RtcWire::Deployed] {
        if sticky_members.iter().any(|member| member.wire == wire)
            && slot_closed(room, encrypted, wire).await
        {
            sticky_members.retain(|member| member.wire != wire);
        }
    }
    let mut verified_sticky = Vec::new();
    for member in sticky_members {
        if !room
            .get_member_no_sync(&member.user_id)
            .await
            .ok()
            .flatten()
            .is_some_and(|user| {
                user.membership() == &ruma::events::room::member::MembershipState::Join
            })
        {
            continue;
        }
        verified_sticky.push(member);
    }
    verified_sticky
}

pub(crate) async fn voice_room_roster(room: &Room) -> VoiceRoomRoster {
    let mut members = membership::active_members(room).await;
    let verified_sticky = sticky_room_members(room).await;
    runtime::merge_sticky(&mut members, verified_sticky);
    members.sort_by(|a, b| (a.joined_ts, &a.identity).cmp(&(b.joined_ts, &b.identity)));
    let mut sdk_only = room.active_room_call_participants();
    let mut roster = VoiceRoomRoster::default();
    for member in members {
        if member.screen_sharing && !roster.screen_sharers.contains(&member.user_id) {
            roster.screen_sharers.push(member.user_id.clone());
        }
        // Keep SDK memberships with unsupported foci, without listing devices that
        // also published a sticky membership twice.
        if let Some(index) = sdk_only.iter().position(|id| *id == member.user_id)
            && member
                .device_id
                .as_deref()
                .is_some_and(|device| room.is_device_in_active_room_call(&member.user_id, device))
        {
            sdk_only.remove(index);
        }
        roster.participants.push(member.user_id);
    }
    roster.participants.extend(sdk_only);
    roster
}

fn member_views(
    members: &[CallMember],
    unverified: &HashSet<(OwnedUserId, OwnedDeviceId)>,
) -> Vec<CallMemberView> {
    members
        .iter()
        .map(|member| CallMemberView {
            user_id: member.user_id.clone(),
            device_id: member
                .device_id
                .as_ref()
                .map_or_else(String::new, ToString::to_string),
            identity: member.identity.clone(),
            member_id: member.member_id.clone(),
            backend_id: None,
            joined_ts: member.joined_ts,
            screen_sharing: member.screen_sharing,
            deafened: member.deafened,
            unverified_device: member.device_id.as_ref().is_some_and(|device| {
                unverified.contains(&(member.user_id.clone(), device.clone()))
            }),
        })
        .collect()
}

impl Core {
    fn provision_error(&self, service_url: &str, error: &ProvisionError) -> RpcError {
        match error {
            ProvisionError::NotLoggedIn => RpcCode::NotLoggedIn.into(),
            ProvisionError::Unreachable | ProvisionError::OpenIdUnavailable => {
                tracing::warn!(service_url, "{error}");
                RpcCode::Unavailable.into()
            }
            ProvisionError::Refused(status) if *status == 429 || *status >= 500 => {
                tracing::warn!(service_url, "{error}");
                RpcCode::Unavailable.into()
            }
            ProvisionError::Refused(_) | ProvisionError::MalformedResponse => self.failed_report(
                "join_call_provision",
                crate::errors::CoreError::new(error).wrap(service_url),
            ),
        }
    }

    pub async fn end_all_calls(self: &Arc<Self>) {
        if let Ok(session) = self.signed_in() {
            session.end_calls(false).await;
        }
    }
}

impl SignedIn {
    pub(crate) async fn call_compatibility(&self) -> Result<CallCompatibilityView, RpcError> {
        let client = self.client();
        let features = client
            .unstable_features()
            .await
            .or_failed(self.core(), "call_compatibility")?;
        let rtc_transports = if !endpoint_transports(client).await.is_empty() {
            RtcTransportSource::Endpoint
        } else if client
            .well_known_rtc_transports()
            .await
            .is_ok_and(|transports| !livekit_foci(transports).is_empty())
        {
            RtcTransportSource::WellKnown
        } else {
            RtcTransportSource::None
        };
        Ok(CallCompatibilityView {
            sticky_events: sticky::supported(&features),
            delayed_events: DelayedEventsSupport::from_features(&features).any(),
            rtc_transports,
        })
    }

    pub(crate) async fn call_support(
        &self,
        SupportParams {
            room_id,
            livekit_service_url,
        }: SupportParams,
    ) -> Result<CallSupportView, RpcError> {
        let room = self.room(&room_id)?;
        let user_id = room
            .client()
            .user_id()
            .ok_or(RpcCode::NotLoggedIn)?
            .to_owned();

        let members = membership::active_members(&room).await;
        let mut has_focus = self
            .resolve_focus(&members, livekit_service_url, &room)
            .await
            .is_some();
        let features = room.client().unstable_features().await.unwrap_or_default();
        let stable = stable_transports_supported(&features);
        if !has_focus && stable {
            has_focus = !stable_transports(&room.client()).await.is_empty();
        }
        let levels = room.power_levels_or_default().await;
        let state_allowed = levels.user_can_send_state(&user_id, StateEventType::CallMember);
        let sticky_available = (!has_focus || !state_allowed) && sticky::supported(&features);
        if !has_focus && sticky_available {
            let encrypted = self.core().room_is_encrypted(&room).await?;
            let mut sync = sticky::StickySync::new(self.core().allocate_subscription().0);
            if let Ok(events) = sync.sync(&room, Duration::ZERO).await {
                let mut sticky_members = membership::StickyMemberships::default();
                for event in events {
                    event.apply(&mut sticky_members, encrypted, crate::now_ms());
                }
                has_focus =
                    !membership::advertised_service_urls(&sticky_members.members(crate::now_ms()))
                        .is_empty();
            }
        }
        let member_type = if room.encryption_state().is_encrypted() {
            "m.room.encrypted"
        } else if stable {
            "m.rtc.member"
        } else {
            membership::RTC_MEMBER_EVENT_TYPE
        };
        let can_join = can_join_call(
            state_allowed,
            sticky_available,
            levels.user_can_send_message(&user_id, member_type.into()),
        );

        Ok(CallSupportView {
            has_focus,
            can_join,
        })
    }

    async fn resolve_focus(
        &self,
        members: &[CallMember],
        configured: Option<String>,
        room: &Room,
    ) -> Option<String> {
        let advertised = membership::advertised_service_urls(members);
        if let Some(url) = pick_focus(&advertised, &[], None) {
            return Some(url);
        }

        let (sfu_urls, services): (Vec<_>, Vec<_>) = discovered_foci(&room.client())
            .await
            .into_iter()
            .partition(|focus| membership::is_sfu_url(focus));
        // Older clients can only follow a JWT service, so an SFU URL is the last resort.
        pick_focus(&[], &services, configured).or_else(|| sfu_urls.into_iter().next())
    }

    pub(crate) fn prefetch_call_well_known(&self) {
        let client = self.client().clone();
        self.track_session_task(
            spawn(async move {
                let _ = client.well_known_rtc_transports().await;
            })
            .abort_on_drop(),
        );
    }

    async fn retract_membership(
        &self,
        room: &Room,
        state_key: &CallMemberStateKey,
        delay_id: Option<String>,
    ) {
        if let Some(delay_id) = delay_id
            && self.fire_hangup(&room.client(), delay_id).await.is_ok()
        {
            return;
        }

        if let Err(error) = room
            .send_state_event_for_key(state_key, left_membership())
            .await
        {
            tracing::warn!(?error, "could not retract a call membership");
        }
    }

    #[expect(
        clippy::indexing_slicing,
        reason = "serde_json::Value indexing returns Null for missing fields"
    )]
    async fn announce_call(&self, room: &Room, membership_event_id: &EventId, own: &CallMember) {
        if room.room_type() == Some(RoomType::Call) {
            return;
        }
        let direct = room.is_direct().await.unwrap_or(false);
        let mut users: Vec<String> = room
            .joined_user_ids()
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|user| user != room.own_user_id())
            .map(|user| user.to_string())
            .collect();
        users.sort();
        users.dedup();
        if direct && users.is_empty() {
            return;
        }
        let power_levels = room.power_levels_or_default().await;
        if !direct && !power_levels.user_can_trigger_room_notification(room.own_user_id()) {
            tracing::warn!("call invitation not sent: no permission to notify the room");
            return;
        }
        let slot = own.wire.slot();
        let supported = room
            .client()
            .supports_sticky_events()
            .await
            .unwrap_or(false);
        if supported
            && ensure_open_slot(
                room,
                self.core().room_is_encrypted(room).await.unwrap_or(true),
                own.wire,
            )
            .await
            .inspect_err(|blocked| {
                if let SlotBlocked::Send(error) = blocked {
                    tracing::warn!(?error, "could not open the call slot");
                }
            })
            .is_ok()
        {
            let content = invites::content(slot, direct, &users, membership_event_id.as_str());
            let mut current = invites::Invitations::default();
            current.slots.insert(slot.to_owned(), true);
            for event in invite_service::cached_state(room, "org.matrix.msc3401.call.member").await
            {
                current.apply(&event, crate::now_ms(), false);
            }
            for event in sticky::live_events(room) {
                let event = event.into_value();
                let allowed = event["sender"]
                    .as_str()
                    .and_then(|user| UserId::parse(user).ok())
                    .is_some_and(|sender| power_levels.user_can_trigger_room_notification(&sender));
                current.apply(&event, crate::now_ms(), allowed);
            }
            if current.duplicate(&content, &users, crate::now_ms()) {
                return;
            }
            if let Err(error) = room
                .send_raw(notify::NOTIFICATION_EVENT_TYPE, content)
                .with_sticky_duration(Duration::from_millis(invites::STICKY_MS))
                .await
            {
                tracing::warn!(?error, "could not invite the room to the call");
            }
        } else if own.mode == CallMode::Matrix2 {
            tracing::warn!("call invitation not sent: no open call slot or sticky event support");
        } else {
            let kind = if direct {
                notify::NotificationKind::Ring
            } else {
                notify::NotificationKind::Notification
            };
            let targets: Vec<_> = if direct {
                users
                    .iter()
                    .filter_map(|user| UserId::parse(user).ok())
                    .collect()
            } else {
                Vec::new()
            };
            if let Some(raw) = notify::announcement(membership_event_id, kind, &targets)
                && let Err(error) = room.send_raw(notify::NOTIFICATION_EVENT_TYPE, raw).await
            {
                tracing::warn!(?error, "could not announce the legacy call");
            }
        }
    }

    #[expect(
        clippy::indexing_slicing,
        reason = "serde_json::Value indexing returns Null for missing fields"
    )]
    async fn withdraw_call_invite(&self, room: &Room, own: &CallMember, slot_closed: bool) {
        if !room
            .client()
            .supports_sticky_events()
            .await
            .unwrap_or(false)
        {
            return;
        }
        let others = membership::active_members(room)
            .await
            .into_iter()
            .any(|member| !member.is_own(&own.user_id, own.own_device_id()))
            || sticky::live_events(room).into_iter().any(|event| {
                membership::sticky_member(&event.into_value().to_string()).is_some_and(|member| {
                    member.in_call_slot()
                        && (member.user_id != own.user_id
                            || member.member_id.as_str()
                                != own.member_id.as_deref().unwrap_or_default())
                })
            });
        if others && !slot_closed {
            return;
        }
        let Some(duration) = sticky::live_events(room)
            .into_iter()
            .map(sticky::Event::into_value)
            .filter(|event| {
                event["sender"].as_str() == Some(own.user_id.as_str())
                    && event["content"]["slot_id"] == own.wire.slot()
                    && matches!(
                        event["type"].as_str(),
                        Some("m.rtc.invite" | notify::NOTIFICATION_EVENT_TYPE)
                    )
            })
            .map(|event| {
                event
                    .get("sticky")
                    .or_else(|| event.get("msc4354_sticky"))
                    .and_then(|sticky| sticky["duration_ms"].as_u64())
                    .unwrap_or(invites::STICKY_MS)
            })
            .max()
        else {
            return;
        };
        let duration = duration.clamp(invites::STICKY_MS, 3_600_000);
        let content = serde_json::json!({
            "msc4354_sticky_key": own.wire.slot(),
            "sticky_key": own.wire.slot(),
        });
        if let Err(error) = room
            .send_raw(notify::NOTIFICATION_EVENT_TYPE, content)
            .with_sticky_duration(Duration::from_millis(duration))
            .await
        {
            tracing::warn!(?error, "could not withdraw the call invitation");
        }
    }

    #[expect(
        clippy::indexing_slicing,
        reason = "serde_json::Value indexing returns Null for missing fields"
    )]
    pub(crate) async fn decline_call(
        &self,
        DeclineParams {
            room_id,
            notification_event_id,
        }: DeclineParams,
    ) -> Result<(), RpcError> {
        let event_id =
            EventId::parse(&notification_event_id).or_failed(self.core(), "decline_call")?;
        let room = self.room(&room_id)?;
        let value = if let Some(value) = sticky::live_events(&room)
            .into_iter()
            .map(sticky::Event::into_value)
            .find(|value| value["event_id"].as_str() == Some(event_id.as_str()))
        {
            value
        } else {
            let event = room
                .load_or_fetch_event(&event_id, None)
                .await
                .or_failed(self.core(), "decline_call")?;
            serde_json::from_str::<Value>(event.raw().json().get())
                .or_failed(self.core(), "decline_call")?
        };
        let value = invite_service::invite_event(&room, &value)
            .await
            .ok_or_else(|| {
                self.core()
                    .failed("decline_call", "could not read the invitation")
            })?;
        if (value["content"].get("slot_id").is_some() || value["type"] == "m.rtc.invite")
            && invites::Invite::parse(&value, crate::now_ms()).is_none_or(|invite| invite.modern)
        {
            let (invite, _) = invite_service::active_invite(&room, &value)
                .await
                .ok_or_else(|| {
                    self.core()
                        .failed("decline_call", "the invitation is not active")
                })?;
            let content = serde_json::json!({
                "m.relates_to": {"rel_type": "m.reference", "event_id": event_id},
                "m.mentions": {},
                "msc4354_sticky_key": invite.id,
                "sticky_key": invite.id,
            });
            let sticky_duration = value
                .get("sticky")
                .or_else(|| value.get("msc4354_sticky"))
                .and_then(|sticky| sticky["duration_ms"].as_u64())
                .unwrap_or(invites::STICKY_MS)
                .clamp(invites::STICKY_MS, 3_600_000);
            room.send_raw(notify::DECLINE_EVENT_TYPE, content)
                .with_sticky_duration(Duration::from_millis(sticky_duration))
                .await
                .or_failed(self.core(), "decline_call")?;
        } else {
            let content = notify::make_decline_event(&room, &event_id)
                .await
                .or_failed(self.core(), "decline_call")?;
            let content = Raw::new(&notify::DeclineOut {
                content,
                mentions: serde_json::Map::new(),
            })
            .or_failed(self.core(), "decline_call")?
            .cast_unchecked();
            room.send_raw(notify::DECLINE_EVENT_TYPE, content)
                .await
                .or_failed(self.core(), "decline_call")?;
        }
        Ok(())
    }

    pub(crate) async fn end_calls(&self, retire_account: bool) {
        let (calls, signaling) = {
            let mut sessions = self.state().calls.lock().await;
            if retire_account {
                self.state().call_memberships.retire(self.generation());
            }
            let calls = std::mem::take(&mut sessions.active)
                .into_values()
                .map(|call| sessions.prepare_teardown(call))
                .collect::<Vec<_>>();
            let signaling = sessions
                .signaling
                .iter()
                .map(|pending| pending.done.clone())
                .collect::<Vec<_>>();
            (calls, signaling)
        };
        for teardown in calls {
            teardown.call.termination_cancel.send_replace(true);
            let _ = self.retract_call(teardown).await;
        }
        // Finish in-flight joins (including any abort) and claimed leaves
        // before releasing the outgoing SDK login or its stores.
        for mut completion in signaling {
            let _ = completion.wait_for(|retracted| *retracted).await;
        }
    }

    pub(crate) async fn leave_call(&self, session: CallSessionId) -> Result<(), RpcError> {
        self.leave_call_for_account(self.generation(), session)
            .await
    }

    async fn claim_call_teardown(
        &self,
        generation: u64,
        session: CallSessionId,
    ) -> Result<CallTeardown, RpcCode> {
        let mut calls = self.state().calls.lock().await;
        if !self.call_account_is_current(generation) {
            return Err(RpcCode::NotLoggedIn);
        }
        calls.take_for_teardown(session).ok_or(RpcCode::UnknownCall)
    }

    async fn leave_call_for_account(
        &self,
        generation: u64,
        session: CallSessionId,
    ) -> Result<(), RpcError> {
        let teardown = self.claim_call_teardown(generation, session).await?;
        let (reply, finished) = oneshot::channel();
        self.start_call_teardown(generation, teardown, Some(reply));
        finished
            .await
            .map_err(|error| self.core().failed("leave_call", error))?
    }

    pub(crate) async fn send_call_reaction(
        &self,
        crate::api::calls::SendReactionParams {
            session,
            emoji,
            name,
            sound,
        }: crate::api::calls::SendReactionParams,
    ) -> Result<(), RpcError> {
        let (room, event_id, mut cancel) = {
            let calls = self.state().calls.lock().await;
            let call = calls.get(session).ok_or(RpcCode::UnknownCall)?;
            let state = call.state.lock().await;
            if state.termination.ended.is_some() || !self.call_account_is_current(self.generation())
            {
                return Err(RpcCode::UnknownCall.into());
            }
            let event_id = state
                .own_member()
                .membership_event_id
                .and_then(|id| id.parse().ok())
                .ok_or(RpcCode::Unavailable)?;
            (
                call.room.clone(),
                event_id,
                call.termination_cancel.subscribe(),
            )
        };
        let content = reactions::CallReactionEventContent {
            relates_to: ruma::events::relation::Reference::new(event_id),
            emoji,
            name,
            sound,
        };
        let content = serde_json::to_value(content).or_failed(self.core(), "send_call_reaction")?;
        let request = room
            .send_raw(termination::EVENT_TYPE, content)
            .with_request_config(
                matrix_sdk::config::RequestConfig::new()
                    .timeout(Duration::from_secs(30))
                    .disable_retry(),
            );
        tokio::select! {
            biased;
            _ = cancel.wait_for(|cancelled| *cancelled) => Err(RpcCode::UnknownCall.into()),
            result = request => result.map(|_| ()).or_failed(self.core(), "send_call_reaction"),
        }
    }

    /// Send the control event directly through the SDK; the attempt is scoped
    /// to this call and retains its transaction and payload across failures.
    pub(crate) async fn end_call_for_everyone(
        &self,
        session: CallSessionId,
    ) -> Result<(), RpcError> {
        let generation = self.generation();
        let (room, shared, attempt, sender, mut cancel) = {
            let calls = self.state().calls.lock().await;
            if !self.call_account_is_current(generation) {
                return Err(RpcCode::NotLoggedIn.into());
            }
            let call = calls.get(session).ok_or(RpcCode::UnknownCall)?;
            let mut state = call.state.lock().await;
            if state.termination.ended.is_some() {
                return Ok(());
            }
            let sender = state.own_member().user_id.to_string();
            let attempt = state
                .termination
                .begin_attempt(&sender, crate::now_ms())
                .ok_or(RpcCode::CallTerminationInProgress)?;
            (
                call.room.clone(),
                call.state.clone(),
                attempt,
                sender,
                call.termination_cancel.subscribe(),
            )
        };
        // If leave or logout won before the HTTP request began, do not send.
        let still_active = {
            let calls = self.state().calls.lock().await;
            self.call_account_is_current(generation)
                && calls
                    .get(session)
                    .is_some_and(|call| Arc::ptr_eq(&call.state, &shared))
        };
        if !still_active {
            return if shared.lock().await.termination.ended.is_some() {
                Ok(())
            } else {
                Err(RpcCode::UnknownCall.into())
            };
        }
        let request = room
            .send_raw(termination::EVENT_TYPE, attempt.content)
            .with_transaction_id(&attempt.transaction_id)
            .with_request_config(
                matrix_sdk::config::RequestConfig::new()
                    .timeout(Duration::from_secs(30))
                    .disable_retry(),
            );
        let result = tokio::select! {
            // A completed request may already have reached the homeserver;
            // cancellation prevents only remaining local preparation/retries.
            biased;
            () = async { let _ = cancel.wait_for(|cancelled| *cancelled).await; } => None,
            result = request => Some(result),
        };
        let Some(result) = result else {
            return if shared.lock().await.termination.ended.is_some() {
                Ok(())
            } else {
                Err(RpcCode::UnknownCall.into())
            };
        };
        if !self.core().is_current(generation) {
            return Err(RpcCode::NotLoggedIn.into());
        }
        match result {
            Ok(response) => {
                let claim = self
                    .claim_call_termination(generation, session, &shared, |state| {
                        let termination = &mut state.termination;
                        if termination.ended.is_some() {
                            return None;
                        }
                        let ended = termination::Ended {
                            terminated_by: sender,
                            event_id: response.response.event_id.to_string(),
                            local: true,
                        };
                        termination.ended = Some(ended.clone());
                        Some(ended)
                    })
                    .await?;
                if let Some(claim) = claim {
                    self.complete_call_termination(claim);
                }
                Ok(())
            }
            Err(error) => {
                let mut state = shared.lock().await;
                if state.termination.ended.is_some() {
                    return Ok(());
                }
                if let Some(attempt) = state.termination.attempt.as_mut() {
                    attempt.sending = false;
                }
                tracing::warn!(?error, "could not confirm call termination event was sent");
                Err(RpcCode::Unavailable.into())
            }
        }
    }

    /// Shares the calls → state lock order with join activation. Transfer the
    /// room lease to the cleanup claim before removing the active session.
    async fn claim_call_termination(
        &self,
        generation: u64,
        session: CallSessionId,
        state: &tokio::sync::Mutex<runtime::State>,
        end: impl FnOnce(&mut runtime::State) -> Option<termination::Ended>,
    ) -> Result<Option<CallTerminationClaim>, RpcCode> {
        let mut calls = self.state().calls.lock().await;
        let mut state = state.lock().await;
        if !self.call_account_is_current(generation) {
            return Err(RpcCode::NotLoggedIn);
        }
        // A joining call is not in the map yet, but join must still see an
        // admitted end before it can activate the session.
        let Some(ended) = end(&mut state) else {
            return Ok(None);
        };
        let Some(teardown) = calls.take_for_teardown(session) else {
            return Ok(None);
        };
        state.termination.clear_pending();
        Ok(Some(CallTerminationClaim {
            generation,
            session,
            teardown,
            ended,
        }))
    }

    fn complete_call_termination(&self, claim: CallTerminationClaim) {
        let CallTerminationClaim {
            generation,
            session,
            teardown,
            ended,
        } = claim;
        if self.call_account_is_current(generation) {
            self.core().emit_if_current(
                generation,
                crate::protocol::CoreEvent::CallTerminated {
                    session,
                    room_id: teardown.call.room.room_id().to_owned(),
                    terminated_by: ended.terminated_by,
                    event_id: ended.event_id,
                    local: ended.local,
                },
            );
        }
        self.start_call_teardown(generation, teardown, None);
    }

    fn start_call_teardown(
        &self,
        generation: u64,
        teardown: CallTeardown,
        reply: Option<oneshot::Sender<Result<(), RpcError>>>,
    ) {
        teardown.call.termination_cancel.send_replace(true);
        let core = self.clone();
        let task_slot = teardown.signal.task.clone();
        *task_slot.lock() = Some(spawn(async move {
            // The key watcher can be the caller. Stop it from this task.
            let result = core.retract_call(teardown).await;
            core.refresh_after_call(generation).await;
            if let Some(reply) = reply {
                let _ = reply.send(result);
            }
        }));
    }

    async fn retract_call(
        &self,
        CallTeardown { mut call, signal }: CallTeardown,
    ) -> Result<(), RpcError> {
        drop(call.updates.take());
        drop(call.postpone.take());
        drop(call.termination_keys.take());
        call.handlers.clear();
        call.state.lock().await.termination.clear_pending();
        let result = self.hang_up(&call).await;
        if let Err(error) = &result {
            tracing::warn!(?error, room_id = %call.room.room_id(), "could not retract call signaling");
        }
        drop(call); // release the room lease only after the retract
        signal.done.send_replace(true);
        result
    }

    fn call_account_is_current(&self, generation: u64) -> bool {
        !self.has_ended()
            && self.core().is_current(generation)
            && !self.state().call_memberships.is_retired(generation)
    }

    async fn refresh_after_call(&self, generation: u64) {
        if !self.call_account_is_current(generation) {
            return;
        }
        self.refresh_presence().await;
        // The call may have kept sync running while the app was suspended.
        self.core().apply_app_activity_for_account(generation).await;
    }

    pub(crate) async fn set_call_screen_sharing(
        &self,
        SetScreenSharingParams { session, active }: SetScreenSharingParams,
    ) -> Result<(), RpcError> {
        self.set_call_flag(
            session,
            |own| &mut own.screen_sharing,
            active,
            "set_call_screen_sharing",
        )
        .await
    }

    pub(crate) async fn set_call_deafened(
        &self,
        SetDeafenedParams { session, deafened }: SetDeafenedParams,
    ) -> Result<(), RpcError> {
        self.set_call_flag(
            session,
            |own| &mut own.deafened,
            deafened,
            "set_call_deafened",
        )
        .await
    }

    pub(crate) async fn confirm_own_call_key(
        &self,
        OwnKeyInUseParams { session, key_index }: OwnKeyInUseParams,
    ) -> Result<(), RpcError> {
        let state = {
            let calls = self.state().calls.lock().await;
            calls
                .get(session)
                .ok_or(RpcCode::UnknownCall)?
                .state
                .clone()
        };
        runtime::confirm_own_key(&state, key_index).await;
        Ok(())
    }

    async fn set_call_flag(
        &self,
        session: CallSessionId,
        flag: membership::MemberFlag,
        active: bool,
        operation: &'static str,
    ) -> Result<(), RpcError> {
        let (room, state, delay) = {
            let calls = self.state().calls.lock().await;
            let call = calls.get(session).ok_or(RpcCode::UnknownCall)?;
            (call.room.clone(), call.state.clone(), call.delay_id.clone())
        };
        runtime::set_own_flag(&room, &state, &delay, flag, active)
            .await
            .or_failed(self.core(), operation)?;
        Ok(())
    }

    async fn fire_hangup(&self, client: &Client, delay_id: String) -> Result<(), RpcError> {
        delayed_events::update(client, delay_id, UpdateAction::Send)
            .await
            .or_failed(self.core(), "leave_call")
    }

    async fn hang_up(&self, call: &CallSession) -> Result<(), RpcError> {
        let (slot_closed, own) = {
            let state = call.state.lock().await;
            (state.left_because_slot_closed(), state.own_member())
        };
        self.withdraw_call_invite(&call.room, &own, slot_closed)
            .await;
        let client = call.room.client();
        let delay_id = {
            let mut delay = call.delay_id.lock().await;
            delay.active = false;
            delay.id.take()
        };
        let Some(delay_id) = delay_id else {
            return self.send_left_membership(call, slot_closed).await;
        };
        if call.sticky_member.is_some() {
            let result = self.send_left_membership(call, slot_closed).await;
            if result.is_ok()
                && let Err(error) =
                    delayed_events::update(&client, delay_id, UpdateAction::Cancel).await
            {
                tracing::debug!("could not cancel the delayed leave: {error}");
            }
            return result;
        }
        match self.fire_hangup(&client, delay_id).await {
            Ok(result) => Ok(result),
            Err(_) => self.send_left_membership(call, false).await,
        }
    }

    async fn send_left_membership(
        &self,
        call: &CallSession,
        slot_closed: bool,
    ) -> Result<(), RpcError> {
        if let Some(member_id) = &call.sticky_member {
            let wire = call.state.lock().await.wire();
            let code = if slot_closed {
                sticky::LeaveCode::SlotClosed
            } else {
                sticky::LeaveCode::Leave
            };
            sticky::send_wire(
                &call.room,
                sticky::LeaveOut::for_wire(Some(member_id.clone()), code, wire),
                wire,
            )
            .await
            .or_failed(self.core(), "leave_call")?;
            return Ok(());
        }
        call.room
            .send_state_event_for_key(&call.state_key, left_membership())
            .await
            .or_failed(self.core(), "leave_call")?;

        Ok(())
    }

    async fn schedule_hangup(room: &Room, state_key: &CallMemberStateKey) -> Option<String> {
        let client = room.client();
        let support = delayed_events::support(&client).await.ok()?;
        if !support.any() {
            return None;
        }
        let event = DelayedEvent {
            room_id: room.room_id().to_owned(),
            event_type: StateEventType::CallMember.to_string(),
            state_key: Some(state_key.as_ref().to_owned()),
            content: serde_json::value::to_raw_value(&left_membership()).ok()?,
            delay: HANGUP_DELAY,
            sticky_duration_ms: None,
        };

        match delayed_events::send(&client, support, event).await {
            Ok(delay_id) => Some(delay_id),
            Err(error) => {
                tracing::warn!(
                    ?error,
                    "delayed events unavailable, membership will expire instead of hanging up"
                );
                None
            }
        }
    }

    async fn postpone_hangup(client: &Client, delay_id: &str) -> Postponed {
        let retry = async {
            let mut backoff = HANGUP_RETRY_BACKOFF;
            loop {
                let restart =
                    delayed_events::update(client, delay_id.to_owned(), UpdateAction::Restart);
                let error = match timeout(restart, HANGUP_RESTART_TIMEOUT).await {
                    Ok(Ok(())) => return Postponed::Restarted,
                    Ok(Err(error)) => error,
                    Err(_) => {
                        // Like Element Call, retry a stalled restart immediately: the
                        // homeserver's delayed leave is still counting down.
                        tracing::debug!("call keepalive timed out, retrying immediately");
                        continue;
                    }
                };

                let loss = match error.client_api_error_kind() {
                    Some(ErrorKind::NotFound) => DelayLoss::Expired,
                    Some(ErrorKind::Forbidden) => DelayLoss::Unavailable,
                    _ => {
                        tracing::debug!(?error, ?backoff, "could not postpone the call hangup");
                        matrix_sdk::sleep::sleep(backoff).await;
                        backoff *= 2;
                        continue;
                    }
                };
                tracing::warn!(?error, "the delayed hangup is gone");
                return Postponed::Gone(loss);
            }
        };

        timeout(retry, HANGUP_RETRY_BUDGET)
            .await
            .unwrap_or_else(|_| {
                tracing::warn!("could not postpone the call hangup in time");
                Postponed::Unreachable
            })
    }

    fn spawn_postpone_loop(client: Client, delay_id: String) -> crate::Task {
        spawn(async move {
            loop {
                matrix_sdk::sleep::sleep(HANGUP_POSTPONE_INTERVAL).await;

                if Self::postpone_hangup(&client, &delay_id).await != Postponed::Restarted {
                    return;
                }
            }
        })
        .abort_on_drop()
    }

    fn spawn_managed_postpone_loop(
        client: Client,
        delay: Arc<tokio::sync::Mutex<DelayState>>,
        wake: Arc<tokio::sync::Notify>,
    ) -> crate::Task {
        spawn(async move {
            matrix_sdk::sleep::sleep(HANGUP_POSTPONE_INTERVAL).await;
            loop {
                let id = {
                    let delay = delay.lock().await;
                    if !delay.active {
                        return;
                    }
                    delay.id.clone()
                };
                if let Some(id) = id {
                    match Self::postpone_hangup(&client, &id).await {
                        Postponed::Restarted => {}
                        // After 4s + 12s, waiting another interval would reach the 20s leave.
                        Postponed::Unreachable => continue,
                        Postponed::Gone(loss) => {
                            let mut delay = delay.lock().await;
                            if delay.id.as_deref() == Some(id.as_str()) {
                                delay.id = None;
                                delay.loss = Some(loss);
                                wake.notify_one();
                            }
                        }
                    }
                }
                matrix_sdk::sleep::sleep(HANGUP_POSTPONE_INTERVAL).await;
            }
        })
        .abort_on_drop()
    }

    pub(crate) async fn join_call(
        &self,
        room_id: OwnedRoomId,
        livekit_service_url: Option<String>,
        mode: Option<CallMode>,
        intent: Option<crate::protocol::CallIntent>,
        reconnect: bool,
    ) -> Result<JoinOk, RpcError> {
        runtime::join(self, room_id, livekit_service_url, mode, intent, reconnect).await
    }

    pub(crate) fn watch_incoming_calls(&self, generation: u64) -> IncomingCalls {
        invite_service::watch(self, self.client(), generation)
    }
}

#[cfg(test)]
mod tests {
    use matrix_sdk::ruma::{device_id, owned_user_id, user_id};

    use super::membership::CallMember;
    use super::{can_join_call, livekit_foci, member_views, membership_state_key, pick_focus};

    #[tokio::test]
    async fn an_unstable_member_without_an_open_slot_is_not_on_the_roster() {
        use matrix_sdk::ruma::{events::AnySyncStateEvent, serde::Raw};
        use matrix_sdk_test::JoinedRoomBuilder;
        use serde_json::json;

        let server = matrix_sdk::test_utils::mocks::MatrixMockServer::new().await;
        server.mock_room_state_encryption().plain().mount().await;
        wiremock::Mock::given(wiremock::matchers::method("GET"))
            .and(wiremock::matchers::path_regex(
                r"/rooms/.*/state/.*rtc\.slot/",
            ))
            .respond_with(wiremock::ResponseTemplate::new(404).set_body_json(
                serde_json::json!({"errcode": "M_NOT_FOUND", "error": "Event not found."}),
            ))
            .mount(server.server())
            .await;
        let client = server.client_builder().build().await;
        let room_id = matrix_sdk::ruma::room_id!("!voice:example.org");
        let joined = json!({
            "type": "m.room.member", "state_key": "@other:example.org", "sender": "@other:example.org",
            "event_id": "$join", "origin_server_ts": 1, "content": {"membership": "join"},
        });
        let room = server
            .sync_room(
                &client,
                JoinedRoomBuilder::new(room_id).add_state_event(
                    Raw::new(&joined)
                        .unwrap()
                        .cast_unchecked::<AnySyncStateEvent>(),
                ),
            )
            .await;
        let now = crate::now_ms();
        let mut response =
            ruma::api::client::sync::sync_events::msc4186::Response::new("1".to_owned());
        let mut sticky_room =
            ruma::api::client::sync::sync_events::msc4186::response::StickyEventsRoom::default();
        sticky_room.events.push(
            Raw::new(&json!({
                "type": super::membership::RTC_MEMBER_EVENT_TYPE, "sender": "@other:example.org",
                "event_id": "$member", "origin_server_ts": now,
                "msc4354_sticky": {"duration_ms": 900_000},
                "content": {
                    "msc4354_sticky_key": "member", "slot_id": "m.call#ROOM",
                    "application": {"type": "m.call"},
                    "member": {"user_id": "@other:example.org", "device_id": "PHONE", "id": "member", "membership": "join"},
                    "transports": {"published": [{"type": "livekit", "livekit_service_url": "https://sfu.example"}]}
                }
            }))
            .unwrap()
            .cast_unchecked(),
        );
        response
            .extensions
            .sticky_events
            .rooms
            .insert(room.room_id().to_owned(), sticky_room);
        client
            .process_sliding_sync_test_helper(
                &response,
                &matrix_sdk_base::RequestedRequiredStates::default(),
            )
            .await
            .unwrap();

        assert_eq!(
            super::sticky_room_members(&room).await,
            Vec::<CallMember>::new()
        );
    }

    async fn slot_room(
        status: u16,
        body: serde_json::Value,
    ) -> (
        matrix_sdk::test_utils::mocks::MatrixMockServer,
        matrix_sdk::Room,
    ) {
        use wiremock::matchers::{method, path_regex};

        let server = matrix_sdk::test_utils::mocks::MatrixMockServer::new().await;
        wiremock::Mock::given(method("GET"))
            .and(path_regex(r"/rooms/.*/state/.*rtc\.slot/"))
            .respond_with(wiremock::ResponseTemplate::new(status).set_body_json(body))
            .mount(server.server())
            .await;
        let client = server.client_builder().build().await;
        let room = server
            .sync_joined_room(&client, matrix_sdk::ruma::room_id!("!call:example.org"))
            .await;
        (server, room)
    }

    #[tokio::test]
    async fn a_slot_without_a_slot_event_is_closed_on_both_wires() {
        let (_server, room) = slot_room(
            404,
            serde_json::json!({"errcode": "M_NOT_FOUND", "error": "Event not found."}),
        )
        .await;

        for wire in [
            super::membership::RtcWire::Deployed,
            super::membership::RtcWire::Stable,
        ] {
            assert!(super::slot_closed(&room, false, wire).await);
        }
    }

    #[tokio::test]
    async fn a_slot_that_could_not_be_fetched_is_not_closed() {
        let (_server, room) = slot_room(
            500,
            serde_json::json!({"errcode": "M_UNKNOWN", "error": "Internal error"}),
        )
        .await;

        for wire in [
            super::membership::RtcWire::Deployed,
            super::membership::RtcWire::Stable,
        ] {
            assert!(!super::slot_closed(&room, false, wire).await);
        }
    }

    #[test]
    fn test_a_transport_offers_its_jwt_service_before_its_sfu_url() {
        let transports = serde_json::from_value(serde_json::json!([
            {"type": "livekit", "livekit_service_url": "https://legacy.example"},
            {"type": "m.livekit", "url": "wss://sfu.example", "livekit_service_url": "https://current.example"},
            {"type": "m.livekit", "url": "wss://sfu-only.example"},
            {"type": "livekit", "url": "wss://deployed-sfu-only.example"},
            {"type": "livekit", "url": "https://not-a-websocket.example"},
        ]))
        .unwrap();

        assert_eq!(
            livekit_foci(transports),
            [
                "https://legacy.example",
                "https://current.example",
                "wss://sfu-only.example",
                "wss://deployed-sfu-only.example",
            ]
        );
    }

    #[test]
    fn test_sticky_membership_can_join_without_legacy_state_permission() {
        assert!(can_join_call(false, true, true));
        assert!(!can_join_call(false, true, false));
    }

    #[test]
    fn test_a_membership_is_keyed_per_device() {
        let user = user_id!("@kris:localhost");

        let first = membership_state_key(user, device_id!("AAAAAAAA"), "12");
        let second = membership_state_key(user, device_id!("BBBBBBBB"), "12");

        assert_eq!(first.as_ref(), "_@kris:localhost_AAAAAAAA_m.call");
        assert_ne!(
            first.as_ref(),
            second.as_ref(),
            "two devices sharing a state key means the second evicts the first"
        );
    }

    #[test]
    fn test_open_slot_serializes_with_optional_encryption() {
        let slot = |encrypted: bool| serde_json::to_value(super::OpenSlot::new(encrypted)).unwrap();
        assert_eq!(
            slot(false),
            serde_json::json!({"status": "open", "application": {"type": "m.call"}})
        );
        assert_eq!(
            slot(true),
            serde_json::json!({
                "status": "open",
                "application": {"type": "m.call"},
                "encryption": {"type": "org.matrix.msc4143.per_member"},
            })
        );
    }

    #[test]
    fn test_an_encrypted_room_needs_a_slot_with_encryption() {
        let open = |content: serde_json::Value, encrypted| {
            super::slot_is_open(&super::read_slot(&content), encrypted)
        };
        let plain = serde_json::json!({"status": "open", "application": {"type": "m.call"}});
        let encrypted = serde_json::json!({
            "status": "open",
            "application": {"type": "m.call"},
            "encryption": {"type": "org.matrix.msc4143.per_member"},
        });
        assert!(open(plain.clone(), false));
        assert!(!open(plain, true));
        assert!(open(encrypted.clone(), true));
        assert!(open(encrypted, false));
        let stable = serde_json::json!({
            "status": "open", "application": {"type": "m.call"},
            "encryption": {"type": "m.per_member"},
        });
        assert!(open(stable, true));
        let unknown = serde_json::json!({
            "status": "open", "application": {"type": "m.call"},
            "encryption": {"type": "example.other"},
        });
        assert!(!open(unknown.clone(), true));
        assert!(super::slot_has_unknown_encryption(
            &super::read_slot(&unknown),
            true
        ));
    }

    #[test]
    fn an_unstable_slot_in_an_unencrypted_room_must_not_carry_encryption() {
        let slot = super::read_slot(&serde_json::json!({
            "status": "open", "application": {"type": "m.call"},
            "encryption": {"type": "org.matrix.msc4143.per_member"},
        }));
        assert!(!super::slot_is_compatible(
            &slot,
            false,
            super::membership::RtcWire::Deployed
        ));
        assert!(super::slot_is_compatible(
            &slot,
            true,
            super::membership::RtcWire::Deployed
        ));
    }

    #[test]
    fn stable_unencrypted_room_rejects_an_encrypted_slot() {
        let slot = super::read_slot(&serde_json::json!({
            "status": "open", "application": {"type": "m.call"},
            "encryption": {"type": "m.per_member"},
        }));
        assert!(!super::slot_is_compatible(
            &slot,
            false,
            super::membership::RtcWire::Stable
        ));
        assert!(super::slot_is_compatible(
            &slot,
            true,
            super::membership::RtcWire::Stable
        ));
        let malformed = super::read_slot(&serde_json::json!({
            "status": "open", "application": {"type": "m.call"}, "encryption": null,
        }));
        assert!(!super::slot_is_compatible(
            &malformed,
            false,
            super::membership::RtcWire::Stable
        ));
    }

    #[test]
    fn stable_transport_discovery_reads_the_stable_response() {
        let transport: ruma::api::client::rtc::RtcTransport = serde_json::from_value(
            serde_json::json!({"type":"m.livekit", "url":"wss://focus.example"}),
        )
        .unwrap();
        assert_eq!(transport.transport_type(), "m.livekit");
        assert_eq!(transport.data()["url"], "wss://focus.example");
    }

    #[test]
    fn test_slot_reads_ignore_wrong_typed_fields() {
        let open =
            |content: serde_json::Value| super::slot_is_open(&super::read_slot(&content), false);
        assert!(open(
            serde_json::json!({"status": "open", "application": {"type": "m.call"}})
        ));
        assert!(!open(
            serde_json::json!({"status": "open", "application": "m.call"})
        ));
        assert!(!open(
            serde_json::json!({"status": 1, "application": {"type": "m.call"}})
        ));
        assert!(!open(
            serde_json::json!({"status": "open", "application": {"type": 3}})
        ));
        assert!(!open(serde_json::json!("open")));
        let closed = super::read_slot(&serde_json::json!({"status": "closed"}));
        assert_eq!(closed.status.as_deref(), Some("closed"));
    }

    #[test]
    fn test_experimental_room_versions_use_namespaced_state_keys() {
        for version in ["org.matrix.msc3757", "org.matrix.msc3779.10"] {
            let key =
                membership_state_key(user_id!("@user:example.org"), device_id!("DEVICE"), version);
            assert_eq!(key.as_ref(), "@user:example.org_DEVICE_m.call");
        }
    }

    #[test]
    fn test_the_state_key_carries_the_users_own_id() {
        let key = membership_state_key(user_id!("@kris:localhost"), device_id!("DEVICEID"), "12");

        assert_eq!(key.user_id(), user_id!("@kris:localhost"));
    }

    #[test]
    fn test_a_member_view_carries_the_identity_the_sfu_granted() {
        let views = member_views(
            &[CallMember {
                user_id: owned_user_id!("@kris:localhost"),
                device_id: Some("LAPTOP".into()),
                member_id: None,
                identity: "@kris:localhost:LAPTOP".to_owned(),
                mode: crate::protocol::CallMode::Legacy,
                created_ts: 0,
                joined_ts: 0,
                expires_at_ms: None,
                membership_event_id: None,
                foci: Vec::new(),
                screen_sharing: false,
                deafened: false,
                wire: super::membership::RtcWire::Deployed,
                focus_servers: std::collections::HashMap::default(),
            }],
            &std::collections::HashSet::new(),
        );

        assert_eq!(views[0].identity, "@kris:localhost:LAPTOP");
        assert_eq!(views[0].device_id, "LAPTOP");
    }

    #[test]
    fn test_a_running_call_outranks_the_server_which_outranks_the_deployment() {
        let advertised = vec!["https://running.example".to_owned()];
        let discovered = vec!["https://server.example".to_owned()];
        let configured = Some("https://deployment.example".to_owned());

        assert_eq!(
            pick_focus(&advertised, &discovered, configured.clone()),
            Some("https://running.example".to_owned())
        );
        assert_eq!(
            pick_focus(&[], &discovered, configured.clone()),
            Some("https://server.example".to_owned())
        );
        assert_eq!(
            pick_focus(&[], &[], configured),
            Some("https://deployment.example".to_owned())
        );
        assert_eq!(pick_focus(&[], &[], None), None);
    }

    #[test]
    fn test_a_blank_focus_is_not_a_focus() {
        assert_eq!(
            pick_focus(
                &["  ".to_owned()],
                &[String::new()],
                Some("https://deployment.example".to_owned())
            ),
            Some("https://deployment.example".to_owned())
        );
        assert_eq!(pick_focus(&[], &[], Some("   ".to_owned())), None);
    }
}
