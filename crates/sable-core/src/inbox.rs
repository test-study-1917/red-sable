use sable_model::text::visible_name;
use sable_model::truncate::truncate_graphemes_to_chars;

use crate::api::notifications::{InboxCounts, InboxFilter, InboxOk};
use hashlink::LinkedHashSet;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::Ordering;

use crate::tasks::JoinHandleExt;
use futures_util::{StreamExt, TryStreamExt, stream};
use matrix_sdk::Room;
use matrix_sdk::config::RequestConfig;
use matrix_sdk::deserialized_responses::TimelineEvent;
use matrix_sdk::executor::spawn;
use matrix_sdk::room::MessagesOptions;
use matrix_sdk::ruma::events::receipt::{ReceiptThread, ReceiptType};
use matrix_sdk::ruma::events::room::message::sanitize::remove_plain_reply_fallback;
use matrix_sdk::ruma::events::room::redaction::SyncRoomRedactionEvent;
use matrix_sdk::ruma::events::{AnySyncMessageLikeEvent, AnySyncTimelineEvent};
use matrix_sdk::ruma::push::Action;
use matrix_sdk::ruma::serde::Raw;
use matrix_sdk::ruma::{EventId, OwnedEventId, OwnedRoomId, OwnedUserId, RoomId, UInt};
use matrix_sdk_base::RoomInfoNotableUpdateReasons;
use matrix_sdk_base::store::StateStoreExt;
use matrix_sdk_common::serde_helpers::extract_thread_root;
use serde::{Deserialize, Serialize};
use tracing::warn;

use crate::Core;
use crate::SignedIn;
use crate::notifications;
use crate::preview;
use crate::protocol::{CoreEvent, InboxItemView, PreviewEmote, RpcCode, RpcError};
use crate::push_rules;
use crate::session::Session;

const SCHEMA: u32 = 2;
const KEY: &[u8] = b"sable.inbox.notifications";
const MAX_ENTRIES: usize = 20_000;
const PREVIEW_LIMIT: usize = 120;
const PAGE_SIZE: u16 = 50;
const SPARSE_UNREAD_PAGE_SIZE: u16 = 100;
const MAX_PAGES: usize = 5;
const INBOX_FLUSH_INTERVAL: std::time::Duration = std::time::Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[expect(
    clippy::struct_excessive_bools,
    reason = "persisted flags of one stored entry"
)]
pub(crate) struct Entry {
    room_id: OwnedRoomId,
    event_id: OwnedEventId,
    ts: u64,
    sender: OwnedUserId,
    sender_name: Option<String>,
    body: Option<String>,
    #[serde(default, deserialize_with = "sable_model::html::placed_emotes")]
    emotes: Vec<PreviewEmote>,
    highlight: bool,
    is_direct: bool,
    encrypted: bool,
    #[serde(default)]
    undecryptable: bool,
    #[serde(default)]
    thread_root: Option<OwnedEventId>,
    #[serde(default)]
    reply: bool,
    #[serde(default)]
    reply_to_own: Option<bool>,
    #[serde(default)]
    kind: String,
    #[serde(default)]
    target_event_id: Option<OwnedEventId>,
    #[serde(default)]
    reaction_key: Option<String>,
    #[serde(default)]
    keyword: Option<String>,
    #[serde(default)]
    activity: InboxActivity,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum InboxActivity {
    #[default]
    Legacy,
    Silent,
    Message,
    Event,
}

impl InboxActivity {
    fn of(event: &serde_json::Value, notified: bool) -> Self {
        let kind = event.get("type").and_then(serde_json::Value::as_str);
        if !notified || kind == Some("m.room.encrypted") {
            return Self::Silent;
        }
        if matches!(
            kind,
            Some(
                "m.room.message"
                    | "m.sticker"
                    | "m.poll.start"
                    | "org.matrix.msc3381.poll.start"
                    | "m.message"
                    | "m.image"
                    | "m.video"
                    | "m.audio"
                    | "m.file"
                    | "m.location"
            )
        ) && event
            .pointer("/content/m.relates_to/rel_type")
            .and_then(serde_json::Value::as_str)
            != Some("m.replace")
        {
            return Self::Message;
        }
        Self::Event
    }
}

impl Entry {
    fn is_silent_reaction(&self) -> bool {
        self.kind == "reaction" && self.activity == InboxActivity::Silent
    }

    fn is_mention(&self) -> bool {
        self.keyword.is_some()
            || self.kind == "keyword"
            || ((self.kind == "mention" || self.kind.is_empty() && self.highlight)
                && (self.activity != InboxActivity::Legacy || self.reply_to_own != Some(true)))
    }

    async fn resolve_legacy_mention(&mut self, content: &serde_json::Value, room: &Room) {
        if self.reply_to_own != Some(true)
            || !(self.kind == "mention" || self.kind.is_empty() && self.highlight)
        {
            return;
        }
        if mentions_recipient_in_body(content, room.own_user_id()) {
            return;
        }
        if content
            .pointer("/m.mentions/room")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
            && room
                .power_levels_or_default()
                .await
                .user_can_trigger_room_notification(&self.sender)
        {
            return;
        }
        if self.keyword.is_some() {
            "keyword"
        } else {
            "reply"
        }
        .clone_into(&mut self.kind);
    }

    fn into_view(self, shows_body: bool, read: bool, filter: InboxFilter) -> InboxItemView {
        let mention = self.is_mention();
        let jump_event_id = self
            .target_event_id
            .as_ref()
            .filter(|_| self.kind == "reaction")
            .unwrap_or(&self.event_id)
            .to_string();
        InboxItemView {
            room_id: self.room_id.to_string(),
            event_id: self.event_id.to_string(),
            ts: self.ts,
            sender: self.sender.to_string(),
            sender_name: self.sender_name.and_then(visible_name),
            body: self.body.filter(|_| shows_body),
            emotes: if shows_body { self.emotes } else { Vec::new() },
            highlight: self.highlight,
            is_direct: self.is_direct,
            encrypted: self.encrypted,
            read,
            thread_root: self.thread_root.as_ref().map(ToString::to_string),
            reply: self.reply,
            reply_to_event_id: self
                .target_event_id
                .filter(|_| self.reply_to_own == Some(true))
                .map(|id| id.to_string()),
            kind: if self.reply_to_own == Some(true) && (!mention || filter == InboxFilter::Replies)
            {
                "reply".to_owned()
            } else if mention && self.kind != "mention" && self.keyword.is_some() {
                "keyword".to_owned()
            } else if self.kind.is_empty() && self.highlight {
                "mention".to_owned()
            } else {
                self.kind
            },
            jump_event_id,
            reaction_key: self.reaction_key,
            keyword: self.keyword,
        }
    }
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct Stored {
    version: u32,
    entries: Vec<Entry>,
    cursors: BTreeMap<OwnedRoomId, Option<String>>,
    #[serde(default)]
    unread_scans: BTreeMap<OwnedRoomId, UnreadScan>,
    #[serde(default)]
    seen_notifications: HashSet<OwnedEventId>,
    #[serde(default)]
    seen_through: u64,
}

#[derive(Clone, Default, Serialize, Deserialize)]
struct UnreadScan {
    receipt_ts: u64,
    notified: u64,
    head: Option<OwnedEventId>,
    from: Option<String>,
    found: u64,
    complete: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    gap: Option<UnreadGap>,
}

/// A limited sync can leave a hole above an unfinished backwards scan.
#[derive(Clone, Serialize, Deserialize)]
struct UnreadGap {
    until: OwnedEventId,
    from: Option<String>,
}

impl UnreadScan {
    fn for_room(
        previous: Option<&Self>,
        receipt_ts: u64,
        notified: u64,
        head: Option<&EventId>,
        contiguous: bool,
    ) -> Self {
        if let Some(previous) = previous.filter(|scan| scan.receipt_ts == receipt_ts) {
            if previous.head.as_deref() == head && previous.notified == notified
                || !contiguous && previous.gap.as_ref().is_some_and(|gap| gap.from.is_some())
            {
                return previous.clone();
            }
            if let Some(until) = &previous.head
                && head.is_some()
            {
                let mut scan = previous.clone();
                scan.head = head.map(ToOwned::to_owned);
                if !contiguous && scan.gap.is_none() {
                    scan.gap = Some(UnreadGap {
                        until: until.clone(),
                        from: None,
                    });
                }
                return scan;
            }
        }
        Self {
            receipt_ts,
            notified,
            head: head.map(ToOwned::to_owned),
            ..Self::default()
        }
    }

    fn record_newer(&mut self, notified: u64, found: u64) {
        // New events can account for a count increase, never for notifications
        // still missing below the old head.
        let increase = found.min(notified.saturating_sub(self.notified));
        self.found = self.found.saturating_add(increase);
        self.notified += increase;
        if self.gap.is_none() {
            if notified > self.notified && self.found < notified && self.from.is_some() {
                self.complete = false;
            }
            self.notified = notified;
        }
    }
}

pub(crate) enum InboxUpdate {
    Notifies(Box<Entry>),
    /// Decrypted and not notifying, such as a redaction, reaction or edit, so its undecryptable
    /// placeholder goes.
    Silent(OwnedEventId),
    /// Deleted, so its entry goes whatever it showed.
    Redacted(OwnedEventId),
}

/// `dropped` keeps the removed entries and every deletion, so a stale copy fetched before the
/// change cannot bring them back.
fn merge(
    entries: &mut Vec<Entry>,
    updates: Vec<InboxUpdate>,
    dropped: &mut LinkedHashSet<OwnedEventId>,
) -> usize {
    let mut fresh = Vec::new();
    let mut silent = HashSet::new();
    let mut redacted = HashSet::new();
    for update in updates {
        match update {
            InboxUpdate::Notifies(entry) => fresh.push(*entry),
            InboxUpdate::Silent(event_id) => {
                silent.insert(event_id);
            }
            InboxUpdate::Redacted(event_id) => {
                dropped.insert(event_id.clone());
                redacted.insert(event_id);
            }
        }
    }
    let before = entries.len();
    entries.retain(|entry| {
        let gone = redacted.contains(&entry.event_id)
            || entry.undecryptable && silent.contains(&entry.event_id);
        if gone {
            dropped.insert(entry.event_id.clone());
        }
        !gone
    });
    while dropped.len() > MAX_ENTRIES {
        dropped.pop_front();
    }
    let mut changed = before - entries.len();
    let mut known: HashMap<OwnedEventId, usize> = entries
        .iter()
        .enumerate()
        .map(|(at, entry)| (entry.event_id.clone(), at))
        .collect();
    for mut entry in fresh {
        if dropped.contains(&entry.event_id) {
            continue;
        }
        let at = known.get(&entry.event_id).copied();
        if let Some(stored) = at.and_then(|at| entries.get_mut(at)) {
            if !stored.undecryptable && entry.undecryptable {
                continue;
            }
            if stored.undecryptable && !entry.undecryptable
                || stored.target_event_id.is_none() && entry.target_event_id.is_some()
                || stored.reply && stored.reply_to_own.is_none() && entry.reply_to_own.is_some()
                || stored.activity == InboxActivity::Legacy
                    && entry.activity != InboxActivity::Legacy
            {
                entry.reply_to_own = entry.reply_to_own.or(stored.reply_to_own);
                *stored = entry;
                changed += 1;
            } else if stored.activity == InboxActivity::Silent
                && matches!(
                    entry.activity,
                    InboxActivity::Message | InboxActivity::Event
                )
            {
                stored.activity = entry.activity;
                changed += 1;
            }
        } else {
            known.insert(entry.event_id.clone(), entries.len());
            entries.push(entry);
            changed += 1;
        }
    }
    entries.sort_by_key(|entry| std::cmp::Reverse(entry.ts));
    entries.truncate(MAX_ENTRIES);
    changed
}

pub(crate) fn preview(body: String) -> String {
    preview_with_emotes(body, Vec::new()).0
}

/// `body` cut to `PREVIEW_LIMIT`, and the emotes still whole in the kept text.
pub(crate) fn preview_with_emotes(
    body: String,
    emotes: Vec<PreviewEmote>,
) -> (String, Vec<PreviewEmote>) {
    let kept = truncate_graphemes_to_chars(&body, PREVIEW_LIMIT);
    let emotes = sable_model::html::emotes_within(emotes, kept);
    if kept.len() == body.len() {
        (body, emotes)
    } else {
        (format!("{kept}…"), emotes)
    }
}

struct RoomReadState {
    receipt_ts: Option<u64>,
    remaining: u64,
}

fn is_unread(entry: &Entry, state: &mut RoomReadState) -> bool {
    let receipt_ts = state.receipt_ts.unwrap_or_default();
    if entry.ts <= receipt_ts {
        return false;
    }
    if state.remaining > 0 {
        state.remaining -= 1;
        return true;
    }
    // Continuwuity can zero the count on a receipt even when a later mention is unread.
    entry.highlight && receipt_ts > 0
}

/// Narrows the inbox to one room and to entries whose sender or shown text contains `query`.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct InboxScope<'a> {
    pub(crate) room_id: Option<&'a RoomId>,
    pub(crate) query: Option<&'a str>,
}

fn contains_query(entry: &Entry, query: &str, body_shown: bool) -> bool {
    let contains = |text: &str| text.to_lowercase().contains(query);
    contains(entry.sender.as_str())
        || entry.sender_name.as_deref().is_some_and(contains)
        || (body_shown && entry.body.as_deref().is_some_and(contains))
}

/// A thread's fallback relation does not identify an explicit reply.
fn reply_event_id(content: &serde_json::Value) -> Option<OwnedEventId> {
    let relation = content.get("m.relates_to")?;
    if relation
        .get("is_falling_back")
        .and_then(serde_json::Value::as_bool)
        == Some(true)
    {
        return None;
    }
    EventId::parse(relation.pointer("/m.in_reply_to/event_id")?.as_str()?).ok()
}

/// A Matrix reply can add its recipient to m.mentions automatically.
fn mentions_recipient_in_body(content: &serde_json::Value, own_id: &ruma::UserId) -> bool {
    let body = remove_plain_reply_fallback(
        content
            .get("body")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default(),
    );
    let local = format!("@{}", own_id.localpart());
    if body
        .split(|c: char| c.is_whitespace() || ",;!?()[]<>，。！？".contains(c))
        .any(|word| {
            let word = word.trim_end_matches('.');
            word == own_id.as_str() || word == local
        })
    {
        return true;
    }
    content.get("formatted_body").and_then(serde_json::Value::as_str).is_some_and(|html| {
        crate::matrix_html::html_only_text(&ruma::html::remove_html_reply_fallback(html)).iter().any(|href| {
            matches!(sable_model::matrix_link::parse_matrix_link(href, None),
                Some(sable_model::matrix_link::MatrixLink::User { user_id }) if user_id == own_id.as_str())
        })
    })
}

async fn is_own_reply(room: &Room, target: &EventId) -> Option<bool> {
    let event = room
        .load_or_fetch_event(target, Some(RequestConfig::short_retry()))
        .await
        .ok()?;
    let sender = event.raw().get_field::<OwnedUserId>("sender").ok()??;
    Some(sender == room.own_user_id())
}

const fn matches(entry: &Entry, filter: InboxFilter) -> bool {
    match filter {
        InboxFilter::All => true,
        InboxFilter::Replies => matches!(entry.reply_to_own, Some(true)),
        InboxFilter::Mentions => entry.highlight,
        InboxFilter::Direct => entry.is_direct,
        InboxFilter::Threads => entry.thread_root.is_some(),
    }
}

#[derive(Default)]
pub(crate) struct Inbox {
    cache: tokio::sync::Mutex<InboxCache>,
    /// The revision last written. Held while writing, so saves land in revision order.
    saved: tokio::sync::Mutex<u64>,
    backfill: tokio::sync::Mutex<()>,
    receipt_lookups: parking_lot::Mutex<HashMap<String, ReceiptLookup>>,
    changed: tokio::sync::Notify,
}

#[derive(Default)]
struct InboxCache {
    stored: Option<Stored>,
    revision: u64,
    dropped: LinkedHashSet<OwnedEventId>,
}

impl InboxCache {
    fn stored(&mut self) -> &mut Stored {
        self.stored.get_or_insert_default()
    }
}

impl Inbox {
    async fn save(
        &self,
        write: impl AsyncFnOnce(Vec<u8>) -> Result<(), RpcError>,
    ) -> Result<(), RpcError> {
        let mut saved = self.saved.lock().await;
        let (revision, bytes) = {
            let mut cache = self.cache.lock().await;
            if cache.revision == *saved {
                return Ok(());
            }
            let revision = cache.revision;
            (revision, encode(cache.stored())?)
        };
        if let Err(error) = write(bytes).await {
            self.changed.notify_one();
            return Err(error);
        }
        *saved = revision;
        Ok(())
    }
}

async fn load(client: &matrix_sdk::Client) -> Result<Stored, RpcError> {
    let bytes = match client.state_store().get_custom_value(KEY).await {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Ok(Stored::default()),
        Err(error) => {
            warn!("reading the inbox store failed: {error}");
            return Err(RpcCode::Unavailable.into());
        }
    };
    match serde_json::from_slice::<Stored>(&bytes) {
        Ok(stored) if stored.version == SCHEMA => Ok(stored),
        Ok(mut stored) if stored.version == 1 => {
            // Revisit unread rooms to learn which older notifications were chat or state events.
            stored.unread_scans.clear();
            if let Some(cache) = client.event_cache() {
                // Room receipts may have advanced past unread inbox entries since the last run.
                stream::iter(stored.entries.iter_mut().filter(|entry| {
                    !stored.seen_notifications.contains(&entry.event_id)
                        && (entry.reply || !entry.is_mention())
                }))
                .for_each_concurrent(8, |entry| async move {
                    let Some(room) = client.get_room(&entry.room_id) else {
                        return;
                    };
                    let Ok((events, _handles)) = cache.room(&entry.room_id).await else {
                        return;
                    };
                    let Ok(Some(event)) = events.find_event(&entry.event_id).await else {
                        return;
                    };
                    let Ok(raw) =
                        serde_json::from_str::<serde_json::Value>(event.raw().json().get())
                    else {
                        return;
                    };
                    let actions = match event.push_actions() {
                        Some(actions) => actions.to_vec(),
                        None => room
                            .event_push_actions(event.raw())
                            .await
                            .ok()
                            .flatten()
                            .unwrap_or_default(),
                    };
                    entry.activity = InboxActivity::of(
                        &raw,
                        entry.sender != room.own_user_id() && notifications::notifies(&actions),
                    );
                    if let Some(content) = raw.get("content") {
                        entry.resolve_legacy_mention(content, &room).await;
                    }
                })
                .await;
            }
            Ok(stored)
        }
        Ok(_) => Ok(Stored::default()),
        Err(error) => {
            warn!("discarding an inbox store that did not parse: {error}");
            Ok(Stored::default())
        }
    }
}

fn encode(stored: &mut Stored) -> Result<Vec<u8>, RpcError> {
    stored.version = SCHEMA;
    serde_json::to_vec(stored).map_err(|error| {
        warn!("serialising the inbox store failed: {error}");
        crate::errors::coded("inbox_encode", RpcCode::Unavailable, &error)
    })
}

async fn write(client: &matrix_sdk::Client, bytes: Vec<u8>) -> Result<(), RpcError> {
    if let Err(error) = client
        .state_store()
        .set_custom_value_no_read(KEY, bytes)
        .await
    {
        warn!("persisting the inbox store failed: {error}");
        return Err(RpcCode::Unavailable.into());
    }
    Ok(())
}

struct StoredReceipts {
    key: String,
    events: BTreeMap<OwnedEventId, Option<u64>>,
    cached_ts: Option<u64>,
    known: HashMap<OwnedEventId, u64>,
}

struct ReceiptLookup {
    targets: Vec<OwnedEventId>,
    timestamp: u64,
    can_retry: bool,
}

struct ReceiptResolution {
    timestamp: u64,
    confirmed: bool,
}

async fn stored_receipts(
    room: &Room,
    thread_root: Option<&OwnedEventId>,
    cache_missing: bool,
) -> matrix_sdk::Result<StoredReceipts> {
    let (key, mut threads) = thread_root.map_or_else(
        || {
            (
                format!("sable.inbox.receipt.{}", room.room_id()),
                vec![ReceiptThread::Unthreaded, ReceiptThread::Main],
            )
        },
        |event_id| {
            (
                format!("sable.inbox.thread-receipt.{event_id}"),
                vec![ReceiptThread::Thread(event_id.clone())],
            )
        },
    );
    // Notifications can cache a 404 estimate, but Focused Inbox must be able to retry it.
    let notifications_key = cache_missing.then(|| format!("{key}.notifications"));
    if cache_missing && thread_root.is_some() {
        threads.push(ReceiptThread::Unthreaded);
    }
    let user_id = room.own_user_id();
    let mut receipts = BTreeMap::new();
    for receipt_type in [ReceiptType::Read, ReceiptType::ReadPrivate] {
        for thread in &threads {
            if let Some((event_id, receipt)) = room
                .load_user_receipt(receipt_type.clone(), thread, user_id)
                .await?
            {
                let ts = receipt.ts.map(|ts| u64::from(ts.get()));
                receipts
                    .entry(event_id)
                    .and_modify(|known: &mut Option<u64>| *known = (*known).max(ts))
                    .or_insert(ts);
            }
        }
    }
    if receipts.is_empty() {
        return Ok(StoredReceipts {
            key,
            events: receipts,
            cached_ts: Some(0),
            known: HashMap::new(),
        });
    }
    let targets: std::collections::BTreeSet<OwnedEventId> = receipts.keys().cloned().collect();
    let client = room.client();
    for cache_key in std::iter::once(key.as_str()).chain(notifications_key.as_deref()) {
        if let Some(bytes) = client
            .state_store()
            .get_custom_value(cache_key.as_bytes())
            .await?
            && let Ok((known, ts)) =
                serde_json::from_slice::<(std::collections::BTreeSet<OwnedEventId>, u64)>(&bytes)
            && known == targets
        {
            return Ok(StoredReceipts {
                key: notifications_key.unwrap_or(key),
                events: receipts,
                cached_ts: Some(ts),
                known: HashMap::new(),
            });
        }
    }
    Ok(StoredReceipts {
        key: notifications_key.unwrap_or(key),
        events: receipts,
        cached_ts: None,
        known: HashMap::new(),
    })
}

pub(crate) async fn receipt_ts(room: &Room) -> matrix_sdk::Result<u64> {
    let receipt = resolve_receipt_ts(room, &stored_receipts(room, None, true).await?, true).await?;
    Ok(receipt.timestamp)
}

async fn resolve_receipt_ts(
    room: &Room,
    stored: &StoredReceipts,
    cache_missing: bool,
) -> matrix_sdk::Result<ReceiptResolution> {
    if let Some(timestamp) = stored.cached_ts {
        return Ok(ReceiptResolution {
            timestamp,
            confirmed: true,
        });
    }
    let targets: std::collections::BTreeSet<OwnedEventId> = stored.events.keys().cloned().collect();
    let client = room.client();
    let store = client.state_store();
    let mut latest = 0;
    let mut resolved = true;
    let head = room.latest_event();
    for (event_id, receipt_ts) in &stored.events {
        if let Some(ts) = stored.known.get(event_id) {
            latest = latest.max(*ts);
            continue;
        }
        if head.event_id().as_ref() == Some(event_id)
            && let Some(ts) = head.timestamp()
        {
            latest = latest.max(u64::from(ts.get()));
            continue;
        }
        match room
            .load_or_fetch_event(event_id, Some(RequestConfig::short_retry()))
            .await
        {
            Ok(event) => latest = latest.max(event_ts(&event).unwrap_or(0)),
            Err(error) => {
                warn!(room_id = %room.room_id(), %event_id, "read receipt event unavailable: {error}");
                resolved &= cache_missing && crate::media::is_not_found(&error);
                latest = latest.max(receipt_ts.unwrap_or(0));
            }
        }
    }
    if resolved {
        let bytes = serde_json::to_vec(&(targets, latest))?;
        store
            .set_custom_value_no_read(stored.key.as_bytes(), bytes)
            .await?;
    }
    Ok(ReceiptResolution {
        timestamp: latest,
        confirmed: resolved,
    })
}

async fn is_dm(room: &Room) -> bool {
    !room.is_space() && room.is_direct().await.unwrap_or(false)
}

async fn dm_notifies(room: &Room) -> bool {
    is_dm(room).await
        && room
            .client()
            .account()
            .push_rules()
            .await
            .is_ok_and(|rules| push_rules::dm_notifies(&rules, room.room_id()))
}

async fn notified(room: &Room) -> u64 {
    let counted = room
        .unread_notification_counts()
        .notification_count
        .max(room.unread_notification_counts().highlight_count)
        .max(room.num_unread_notifications())
        .max(room.num_unread_mentions());
    let messages = room.num_unread_messages();
    if messages > counted && dm_notifies(room).await {
        messages
    } else {
        counted
    }
}

const fn is_dm_message(event: &AnySyncTimelineEvent) -> bool {
    matches!(
        event,
        AnySyncTimelineEvent::MessageLike(
            AnySyncMessageLikeEvent::RoomMessage(_) | AnySyncMessageLikeEvent::Sticker(_)
        )
    )
}

async fn inbox_receipt_ts(
    core: &Core,
    room: &Room,
    thread_root: Option<&OwnedEventId>,
) -> Result<u64, RpcError> {
    let receipt_ts = async {
        let stored = core
            .with_open_stores(async || stored_receipts(room, thread_root, true).await)
            .await?;
        resolve_receipt_ts(room, &stored, true).await
    }
    .await;
    let receipt = receipt_ts.map_err(|error| {
        warn!("resolving the inbox read receipt failed: {error}");
        RpcCode::Unavailable
    })?;
    Ok(receipt.timestamp)
}

struct BackfillCandidate {
    room: Room,
    scan: UnreadScan,
    notified: u64,
    newer: Vec<TimelineEvent>,
    pending_head: Option<OwnedEventId>,
}

async fn backfill_candidates(
    core: &Core,
    client: &matrix_sdk::Client,
    stored: &Stored,
    include_read: bool,
    room_id: Option<&RoomId>,
) -> Result<Vec<BackfillCandidate>, RpcError> {
    let mut candidates = Vec::new();
    for room in client.joined_rooms() {
        if room.is_space() || room_id.is_some_and(|room_id| room.room_id() != room_id) {
            continue;
        }
        if include_read {
            let cursor = stored.cursors.get(room.room_id()).cloned();
            if matches!(cursor, Some(None)) {
                continue;
            }
            candidates.push(BackfillCandidate {
                room,
                scan: UnreadScan {
                    notified: u64::MAX,
                    from: cursor.flatten(),
                    ..UnreadScan::default()
                },
                notified: u64::MAX,
                newer: Vec::new(),
                pending_head: None,
            });
            continue;
        }
        let remaining = core.with_open_stores(async || notified(&room).await).await;
        if remaining == 0 {
            continue;
        }
        let receipt_ts = inbox_receipt_ts(core, &room, None).await?;
        let previous = stored.unread_scans.get(room.room_id());
        let anchor = previous
            .filter(|scan| scan.receipt_ts == receipt_ts)
            .and_then(|scan| scan.head.as_deref());
        // A limited sync unloads events before the gap. Only trust the suffix
        // when we can walk back to the previous sync head in the same snapshot.
        let mut newer = Vec::new();
        let mut head = None;
        let connected = core
            .with_open_stores(async || {
                let (cache, _handles) = client.event_cache()?.room(room.room_id()).await.ok()?;
                cache
                    .rfind_map_event_in_memory_by(|event| {
                        if event.waiting_on_remote_echo {
                            return None;
                        }
                        let id = event.event_id()?;
                        head.get_or_insert_with(|| id.to_owned());
                        if anchor.is_none() || anchor == Some(id) {
                            return Some(());
                        }
                        newer.push(event.clone());
                        None
                    })
                    .await
                    .ok()
                    .flatten()
            })
            .await
            .is_some();
        if !connected {
            newer.clear();
        }
        let head = head.or_else(|| room.latest_event().event_id());
        let scan = UnreadScan::for_room(
            previous,
            receipt_ts,
            remaining,
            head.as_deref(),
            !newer.is_empty(),
        );
        if !scan.complete || scan.gap.is_some() || !newer.is_empty() {
            candidates.push(BackfillCandidate {
                room,
                pending_head: head.filter(|id| Some(id) != scan.head.as_ref()),
                scan,
                notified: remaining,
                newer,
            });
        }
    }
    candidates.sort_by_key(|candidate| {
        (
            std::cmp::Reverse(candidate.room.unread_notification_counts().highlight_count),
            std::cmp::Reverse(candidate.room.recency_stamp()),
        )
    });
    Ok(candidates)
}

impl Core {
    fn shows_inbox_body(&self, encrypted: bool) -> bool {
        self.settings.notification_content.load(Ordering::Relaxed)
            && (!encrypted
                || self
                    .settings
                    .notification_encrypted_content
                    .load(Ordering::Relaxed))
    }

    fn inbox_body(&self, event: &AnySyncTimelineEvent, encrypted: bool) -> Option<String> {
        if !self.shows_inbox_body(encrypted) {
            return None;
        }
        if matches!(
            event,
            AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::RoomEncrypted(_))
        ) {
            return None;
        }
        Some(preview::describe(event))
    }
}

async fn own_reaction_target(
    room: &Room,
    content: &serde_json::Value,
) -> Option<(OwnedEventId, String, Option<String>)> {
    let relation = content.get("m.relates_to")?;
    let target = OwnedEventId::try_from(relation.get("event_id")?.as_str()?).ok()?;
    let key = relation.get("key")?.as_str()?.to_owned();
    let original = room.load_or_fetch_event(&target, None).await.ok()?;
    let original: serde_json::Value = serde_json::from_str(original.raw().json().get()).ok()?;
    if original.get("sender")?.as_str()? != room.own_user_id().as_str() {
        return None;
    }
    let body = original
        .pointer("/content/body")
        .and_then(serde_json::Value::as_str)
        .map(|text| preview(text.to_owned()));
    Some((target, key, body))
}

// RoomMember::display_name prefers the trusted profile, including an explicitly
// cleared name. No power levels, ambiguity or ignore list are needed here.
async fn member_display_name(room: &Room, user: &ruma::UserId) -> Option<String> {
    let client = room.client();
    let store = client.state_store();
    if let Some(profile) = store.get_profile(room.room_id(), user).await.ok()? {
        return profile
            .content
            .displayname
            .as_deref()
            .and_then(visible_name)
            .map(ToOwned::to_owned);
    }
    let event = store.get_member_event(room.room_id(), user).await.ok()??;
    event
        .deserialize()
        .ok()?
        .displayname_value()
        .and_then(visible_name)
        .map(ToOwned::to_owned)
}

impl SignedIn {
    #[cfg(test)]
    async fn inbox_entry(
        &self,
        room: &Room,
        raw: &Raw<AnySyncTimelineEvent>,
        actions: &[Action],
    ) -> Option<Entry> {
        match self.inbox_update(room, raw, actions).await? {
            InboxUpdate::Notifies(entry) => Some(*entry),
            InboxUpdate::Silent(_) | InboxUpdate::Redacted(_) => None,
        }
    }

    /// `None` when the copy says nothing about the entry: it does not parse, or it is still
    /// encrypted and does not notify.
    #[expect(
        clippy::too_many_lines,
        reason = "evaluates notification rules and projects each Matrix event into one inbox update"
    )]
    async fn inbox_update(
        &self,
        room: &Room,
        raw: &Raw<AnySyncTimelineEvent>,
        actions: &[Action],
    ) -> Option<InboxUpdate> {
        let event = raw.deserialize().ok()?;
        let redacted = match &event {
            AnySyncTimelineEvent::MessageLike(event) => event.is_redacted(),
            AnySyncTimelineEvent::State(event) => event.is_redacted(),
        };
        if redacted {
            return Some(InboxUpdate::Redacted(event.event_id().to_owned()));
        }
        let silent = || {
            (!notifications::raw_is_encrypted(raw))
                .then(|| InboxUpdate::Silent(event.event_id().to_owned()))
        };
        if !notifications::is_inbox_kind(&event)
            || crate::calls::is_call_event_type(raw)
            || crate::calls::is_call_membership_event_type(raw)
        {
            return silent();
        }
        let from_self = event.sender() == room.own_user_id();
        let value: serde_json::Value = serde_json::from_str(raw.json().get()).ok()?;
        let content = value.get("content")?;
        let own_id = room.own_user_id();
        let body_text = remove_plain_reply_fallback(
            content
                .get("body")
                .and_then(serde_json::Value::as_str)
                .unwrap_or(""),
        );
        let reply_to = reply_event_id(content);
        let reply_to_own = match &reply_to {
            Some(target) if !from_self => is_own_reply(room, target).await,
            _ => Some(false),
        };
        let is_reaction =
            value.get("type").and_then(serde_json::Value::as_str) == Some("m.reaction");
        let mut target_event_id = None;
        let mut reaction_key = None;
        let mut keyword = None;
        let mut reaction_body = None;
        let kind: String;
        if is_reaction {
            let Some((target, key, body)) = own_reaction_target(room, content).await else {
                return silent();
            };
            target_event_id = Some(target);
            reaction_key = Some(key);
            reaction_body = body;
            kind = "reaction".to_owned();
        } else {
            let mentions = content.get("m.mentions");
            let mentioned = mentions.map_or_else(
                || body_text.contains(own_id.as_str()),
                |mentions| {
                    mentions
                        .get("user_ids")
                        .and_then(serde_json::Value::as_array)
                        .is_some_and(|ids| {
                            ids.iter().any(|id| id.as_str() == Some(own_id.as_str()))
                        })
                },
            );
            // A user's ordinary messages must not create notifications for
            // themselves; explicit self-mentions are allowed for testing.
            if from_self && !mentioned {
                return silent();
            }
            let folded_body = body_text.to_lowercase();
            if let Ok(rules) = self.push_rules().await {
                keyword = push_rules::keywords(&rules.snapshot())
                    .into_iter()
                    .find(|item| {
                        item.mode != crate::protocol::MentionNotificationModeView::Off
                            && !item.keyword.is_empty()
                            && folded_body.contains(&item.keyword.to_lowercase())
                    })
                    .map(|item| item.keyword);
            }
            let notified = notifications::notifies(actions)
                || is_dm_message(&event) && dm_notifies(room).await;
            let highlighted = actions.iter().any(Action::is_highlight);
            let room_mention = content
                .pointer("/m.mentions/room")
                .and_then(serde_json::Value::as_bool)
                == Some(true)
                || mentions.is_none() && highlighted && body_text.contains("@room");
            let room_mention = room_mention
                && room
                    .power_levels_or_default()
                    .await
                    .user_can_trigger_room_notification(event.sender());
            let name_mention = highlighted
                && mentions.is_none()
                && (folded_body.contains(&own_id.localpart().to_lowercase())
                    || member_display_name(room, own_id)
                        .await
                        .is_some_and(|name| folded_body.contains(&name.to_lowercase())));
            let mentioned = room_mention
                || name_mention
                || mentioned
                    && (reply_to.is_none()
                        || reply_to_own == Some(false)
                        || mentions_recipient_in_body(content, own_id));
            if !(notified || mentioned || keyword.is_some() || reply_to_own == Some(true)) {
                return silent();
            }
            kind = match (mentioned, keyword.is_some()) {
                (true, _) => "mention",
                (_, true) => "keyword",
                _ => "direct",
            }
            .to_owned();
        }
        let sender_name = member_display_name(room, event.sender()).await;
        let encrypted = crate::rooms::room_maybe_encrypted(room);
        let (body, emotes) = if is_reaction {
            (
                reaction_body.filter(|_| self.core().shows_inbox_body(encrypted)),
                Vec::new(),
            )
        } else {
            self.core().inbox_body(&event, encrypted).map_or_else(
                || (None, Vec::new()),
                |body| {
                    let (body, emotes) = preview_with_emotes(body, preview::emotes(&event));
                    (Some(body), emotes)
                },
            )
        };
        Some(InboxUpdate::Notifies(Box::new(Entry {
            room_id: room.room_id().to_owned(),
            event_id: event.event_id().to_owned(),
            ts: u64::from(event.origin_server_ts().get()),
            sender: event.sender().to_owned(),
            sender_name,
            body,
            emotes,
            highlight: actions.iter().any(Action::is_highlight),
            is_direct: is_dm(room).await,
            encrypted,
            undecryptable: notifications::raw_is_encrypted(raw),
            thread_root: extract_thread_root(raw),
            reply: reply_to.is_some(),
            reply_to_own,
            kind,
            target_event_id: target_event_id.or(reply_to),
            reaction_key,
            keyword,
            activity: InboxActivity::of(&value, !from_self && notifications::notifies(actions)),
        })))
    }
}

fn event_ts(event: &TimelineEvent) -> Option<u64> {
    event.timestamp().map(|ts| u64::from(ts.get()))
}

impl Core {
    /// For lifecycle jobs: closed stores reopen only in a later job, so waiting for them here would
    /// wait forever. The changes stay unsaved until the next flush.
    pub(crate) async fn flush_inbox_if_open(&self, session: &Session) {
        if *self.activity.subscribe_stores().borrow() {
            let _ = session
                .state
                .inbox
                .save(async |bytes| write(&session.client, bytes).await)
                .await;
        }
    }
}

impl SignedIn {
    pub(crate) fn watch_inbox_persist(&self) {
        let session = self.clone();
        self.track_session_task(
            spawn(async move {
                loop {
                    session.state().inbox.changed.notified().await;
                    matrix_sdk::sleep::sleep(INBOX_FLUSH_INTERVAL).await;
                    let _ = session.flush_inbox().await;
                }
            })
            .abort_on_drop(),
        );
    }

    pub(crate) fn watch_inbox_memberships(&self, generation: u64) {
        use tokio::sync::broadcast::error::RecvError;

        let core = self.core().clone();
        let client = self.client().clone();
        let mut updates = client.room_info_notable_update_receiver();
        let joined_rooms = move || {
            client
                .joined_rooms()
                .into_iter()
                .map(|room| room.room_id().to_owned())
                .collect::<HashSet<_>>()
        };
        let mut joined = joined_rooms();
        self.track_session_task(
            spawn(async move {
                loop {
                    match updates.recv().await {
                        Ok(update)
                            if update
                                .reasons
                                .contains(RoomInfoNotableUpdateReasons::READ_RECEIPT) =>
                        {
                            core.emit_if_current(generation, CoreEvent::InboxChanged);
                            continue;
                        }
                        Ok(update)
                            if !update
                                .reasons
                                .contains(RoomInfoNotableUpdateReasons::MEMBERSHIP) =>
                        {
                            continue;
                        }
                        Err(RecvError::Closed) => break,
                        _ => {}
                    }
                    let current = joined_rooms();
                    if current != joined {
                        joined = current;
                        core.emit_if_current(generation, CoreEvent::InboxChanged);
                    }
                }
            })
            .abort_on_drop(),
        );
    }

    async fn record_inbox(
        &self,
        updates: Vec<InboxUpdate>,
        cursors: BTreeMap<OwnedRoomId, Option<String>>,
        unread_scans: BTreeMap<OwnedRoomId, UnreadScan>,
    ) -> Result<usize, RpcError> {
        if updates.is_empty() && cursors.is_empty() && unread_scans.is_empty() {
            return Ok(0);
        }
        let mut inbox = self.loaded_inbox().await?;
        if self.has_ended() {
            return Err(RpcCode::Unavailable.into());
        }
        let InboxCache {
            stored,
            revision,
            dropped,
        } = &mut *inbox;
        let stored = stored.get_or_insert_default();
        let changed = merge(&mut stored.entries, updates, dropped);
        if changed == 0 && cursors.is_empty() && unread_scans.is_empty() {
            return Ok(0);
        }
        stored.cursors.extend(cursors);
        stored.unread_scans.extend(unread_scans);
        *revision += 1;
        self.state().inbox.changed.notify_one();
        Ok(changed)
    }

    /// A redaction arrives as its own event naming the one it deletes, which leaves the inbox.
    pub(crate) fn watch_inbox_redactions(&self, generation: u64) {
        let client = self.client();
        let handle = client.add_event_handler({
            let session = self.clone();
            move |event: SyncRoomRedactionEvent, room: Room| {
                let session = session.clone();
                async move {
                    let SyncRoomRedactionEvent::Original(event) = event else {
                        return;
                    };
                    let rules = room.clone_info().room_version_rules_or_default();
                    let redacts = event.redacts(&rules.redaction).to_owned();
                    session
                        .record_live_update(InboxUpdate::Redacted(redacts), generation)
                        .await;
                }
            }
        });
        self.track_session_handler(client, handle);
    }

    async fn stored_inbox(&self) -> Result<Stored, RpcError> {
        Ok(self.loaded_inbox().await?.stored().clone())
    }

    /// Suspension flushes the inbox before it closes the stores, so the store read must not hold
    /// the inbox while it waits for them.
    async fn loaded_inbox(&self) -> Result<tokio::sync::MutexGuard<'_, InboxCache>, RpcError> {
        let cache = &self.state().inbox.cache;
        {
            let inbox = cache.lock().await;
            if inbox.stored.is_some() {
                return Ok(inbox);
            }
        }
        let loaded = self
            .core()
            .with_open_stores(async || load(self.client()).await)
            .await?;
        let mut inbox = cache.lock().await;
        if inbox.stored.is_none() && loaded.version == 1 {
            inbox.revision += 1;
            self.state().inbox.changed.notify_one();
        }
        inbox.stored.get_or_insert(loaded);
        Ok(inbox)
    }

    pub(crate) async fn flush_inbox(&self) -> Result<(), RpcError> {
        self.core()
            .with_open_stores(async || {
                self.state()
                    .inbox
                    .save(async |bytes| write(self.client(), bytes).await)
                    .await
            })
            .await
    }

    pub(crate) async fn record_live_inbox(
        &self,
        room: &Room,
        raw: &Raw<AnySyncTimelineEvent>,
        actions: &[Action],
        generation: u64,
    ) {
        if let Some(update @ InboxUpdate::Notifies(_)) = self.inbox_update(room, raw, actions).await
        {
            self.record_live_update(update, generation).await;
        }
    }

    async fn record_live_update(&self, update: InboxUpdate, generation: u64) {
        match self
            .record_inbox(vec![update], BTreeMap::new(), BTreeMap::new())
            .await
        {
            Ok(changed) if changed > 0 => {
                self.core()
                    .emit_if_current(generation, CoreEvent::InboxChanged);
            }
            Err(error) => warn!(?error, "recording an inbox notification failed"),
            _ => {}
        }
    }

    pub(crate) async fn refresh_undecryptable_inbox_entry(
        &self,
        room: &Room,
        event: &TimelineEvent,
        actions: &[Action],
        generation: u64,
    ) {
        let Some(event_id) = event.event_id() else {
            return;
        };
        let undecryptable = match self.loaded_inbox().await {
            Ok(mut inbox) => inbox
                .stored()
                .entries
                .iter()
                .any(|entry| entry.event_id == event_id && entry.undecryptable),
            Err(error) => {
                warn!(
                    ?error,
                    "loading the inbox to refresh a decrypted entry failed"
                );
                return;
            }
        };
        if !undecryptable {
            return;
        }
        if let Some(update) = self.inbox_update(room, event.raw(), actions).await {
            self.record_live_update(update, generation).await;
        }
    }

    pub(crate) async fn inbox_notifications(
        &self,
        filter: InboxFilter,
        include_read: bool,
        limit: u32,
        before_ts: Option<u64>,
        scope: InboxScope<'_>,
    ) -> Result<(Vec<InboxItemView>, bool), RpcError> {
        let client = self.client();
        let stored = self.stored_inbox().await?;
        let mut rooms: HashMap<OwnedRoomId, Option<(Room, bool, Option<RoomReadState>)>> =
            HashMap::new();
        let mut threads: HashMap<OwnedEventId, u64> = HashMap::new();
        let limit = usize::try_from(limit).unwrap_or(usize::MAX);
        let mut items = Vec::new();
        let mut has_more = false;

        let query = scope
            .query
            .map(str::to_lowercase)
            .filter(|query| !query.is_empty());

        for mut entry in stored.entries {
            if scope
                .room_id
                .is_some_and(|room_id| entry.room_id != room_id)
            {
                continue;
            }
            if let Some(query) = &query
                && !contains_query(&entry, query, self.core().shows_inbox_body(entry.encrypted))
            {
                continue;
            }
            if !rooms.contains_key(&entry.room_id) {
                let joined = client
                    .get_room(&entry.room_id)
                    .filter(|room| room.state() == matrix_sdk::RoomState::Joined);
                let state = match joined {
                    Some(room) => {
                        let direct = self
                            .core()
                            .with_open_stores(async || is_dm(&room).await)
                            .await;
                        Some((room, direct, None))
                    }
                    None => None,
                };
                rooms.insert(entry.room_id.clone(), state);
            }
            let Some(Some((room, direct, read))) = rooms.get_mut(&entry.room_id) else {
                continue;
            };
            entry.is_direct = *direct;
            let unread = if let Some(thread_root) = &entry.thread_root {
                let thread_read_ts = if let Some(ts) = threads.get(thread_root) {
                    *ts
                } else {
                    let ts = inbox_receipt_ts(self.core(), room, Some(thread_root)).await?;
                    threads.insert(thread_root.clone(), ts);
                    ts
                };
                entry.ts > thread_read_ts
            } else {
                let read = match read {
                    Some(read) => read,
                    None => read.insert(RoomReadState {
                        receipt_ts: None,
                        remaining: self
                            .core()
                            .with_open_stores(async || notified(room).await)
                            .await,
                    }),
                };
                if read.receipt_ts.is_none() && (read.remaining > 0 || entry.highlight) {
                    read.receipt_ts = Some(inbox_receipt_ts(self.core(), room, None).await?);
                }
                is_unread(&entry, read)
            };
            if !matches(&entry, filter)
                || (!unread && !include_read)
                || before_ts.is_some_and(|before| entry.ts >= before)
            {
                continue;
            }
            if items.len() == limit {
                has_more = true;
                break;
            }
            let shows_body = self.core().shows_inbox_body(entry.encrypted);
            items.push(entry.into_view(shows_body, !unread, filter));
        }

        Ok((items, has_more))
    }

    /// A missing receipt target can require a network fetch. Hold unread rows from that scope
    /// until its position is known, while the rest of the inbox is immediately usable.
    async fn focused_receipt(
        &self,
        room: Room,
        thread: Option<&OwnedEventId>,
        timestamps: &HashMap<&OwnedEventId, u64>,
    ) -> Result<(u64, Option<(Room, StoredReceipts)>), RpcError> {
        let mut receipt = self
            .core()
            .with_open_stores(async || stored_receipts(&room, thread, false).await)
            .await
            .map_err(|error| self.core().failed_with("inbox_read_state", &error))?;
        if let Some(ts) = receipt.cached_ts {
            return Ok((ts, None));
        }
        let head = room.latest_event();
        for id in receipt.events.keys() {
            if let Some(ts) = timestamps.get(id) {
                receipt.known.insert(id.clone(), *ts);
            }
            if head.event_id().as_ref() == Some(id)
                && let Some(ts) = head.timestamp()
            {
                receipt.known.insert(id.clone(), u64::from(ts.get()));
            }
        }
        if receipt.known.len() == receipt.events.len() {
            return Ok((receipt.known.values().copied().max().unwrap_or(0), None));
        }
        let lookups = self.state().inbox.receipt_lookups.lock();
        if let Some(known) = lookups.get(&receipt.key)
            && known.targets.iter().eq(receipt.events.keys())
        {
            let retry = known.can_retry.then_some((room, receipt));
            return Ok((known.timestamp, retry));
        }
        Ok((u64::MAX, Some((room, receipt))))
    }

    fn resolve_missing_receipts(&self, mut pending: Vec<(Room, StoredReceipts)>) {
        {
            let mut lookups = self.state().inbox.receipt_lookups.lock();
            pending.retain(|(_, receipt)| {
                if let Some(lookup) = lookups.get_mut(&receipt.key)
                    && lookup.targets.iter().eq(receipt.events.keys())
                {
                    return std::mem::take(&mut lookup.can_retry);
                }
                lookups.insert(
                    receipt.key.clone(),
                    ReceiptLookup {
                        targets: receipt.events.keys().cloned().collect(),
                        timestamp: u64::MAX,
                        can_retry: false,
                    },
                );
                true
            });
        }
        if pending.is_empty() {
            return;
        }
        let session = self.clone();
        spawn(async move {
            let work = stream::iter(pending)
                .map(|(room, receipt)| {
                    let session = &session;
                    async move {
                        let resolved = resolve_receipt_ts(&room, &receipt, false).await;
                        let mut lookups = session.state().inbox.receipt_lookups.lock();
                        let Some(lookup) = lookups.get_mut(&receipt.key) else {
                            return false;
                        };
                        if !lookup.targets.iter().eq(receipt.events.keys()) {
                            return false;
                        }
                        match resolved {
                            Ok(resolution) => {
                                // The change event reloads the inbox. Do not trigger another
                                // lookup if the retry returned the same estimated boundary.
                                let changed = lookup.timestamp != resolution.timestamp;
                                lookup.timestamp = resolution.timestamp;
                                lookup.can_retry = !resolution.confirmed;
                                changed
                            }
                            Err(error) => {
                                lookups.remove(&receipt.key);
                                warn!(?error, "resolving inbox receipt failed");
                                false
                            }
                        }
                    }
                })
                .buffer_unordered(8)
                .fold(false, |changed, found| std::future::ready(changed || found));
            if session.until_ended(work).await == Some(true) {
                session
                    .core()
                    .emit_if_current(session.generation(), CoreEvent::InboxChanged);
            }
        });
    }

    #[expect(
        clippy::too_many_lines,
        reason = "resolves receipt boundaries once per room or thread and counts before paginating"
    )]
    pub(crate) async fn focused_inbox(
        &self,
        filter: InboxFilter,
        include_read: bool,
        limit: u32,
        before_ts: Option<u64>,
        scope: InboxScope<'_>,
    ) -> Result<InboxOk, RpcError> {
        let client = self.client();
        let stored = self.stored_inbox().await?;
        let timestamps: HashMap<_, _> = stored
            .entries
            .iter()
            .map(|entry| (&entry.event_id, entry.ts))
            .collect();
        let query = scope
            .query
            .map(str::to_lowercase)
            .filter(|query| !query.is_empty());
        let limit = usize::try_from(limit).unwrap_or(usize::MAX);
        let mut scopes = HashMap::new();
        for entry in &stored.entries {
            if entry.is_silent_reaction() {
                continue;
            }
            if scope.room_id.is_some_and(|id| id != entry.room_id) {
                continue;
            }
            let seen = entry.ts <= stored.seen_through
                || stored.seen_notifications.contains(&entry.event_id);
            if seen && !include_read {
                continue;
            }
            let threads = scopes.entry(&entry.room_id).or_insert_with(HashSet::new);
            if !seen {
                threads.insert(None);
                if let Some(thread) = &entry.thread_root {
                    threads.insert(Some(thread));
                }
            }
        }
        let mut room_states = Vec::new();
        let mut receipts = Vec::new();
        for (id, threads) in scopes {
            if let Some(room) = client
                .get_room(id)
                .filter(|room| room.state() == matrix_sdk::RoomState::Joined)
            {
                for thread in threads {
                    let room = room.clone();
                    let timestamps = &timestamps;
                    receipts.push(async move {
                        let receipt =
                            Box::pin(self.focused_receipt(room, thread, timestamps)).await?;
                        Ok::<_, RpcError>(((id, thread), receipt))
                    });
                }
                room_states.push(async move {
                    let state =
                        Box::pin(self.core().with_open_stores(async || {
                            (is_dm(&room).await, notified(&room).await)
                        }))
                        .await;
                    (id, state)
                });
            }
        }
        let mut states = stream::iter(room_states)
            .buffer_unordered(8)
            .collect::<HashMap<_, _>>()
            .await;
        let resolved = stream::iter(receipts)
            .buffer_unordered(8)
            .try_collect::<Vec<_>>()
            .await?;
        let mut boundaries = HashMap::new();
        let mut pending = Vec::new();
        for (key, (ts, lookup)) in resolved {
            boundaries.insert(key, ts);
            pending.extend(lookup);
        }
        self.resolve_missing_receipts(pending);
        let mut counts = InboxCounts::default();
        let mut items = Vec::new();
        let mut has_more = false;
        for entry in &stored.entries {
            if entry.is_silent_reaction() {
                continue;
            }
            let Some((direct, remaining)) = states.get_mut(&entry.room_id) else {
                continue;
            };
            let direct = *direct;
            let boundary = boundaries
                .get(&(&entry.room_id, None))
                .copied()
                .unwrap_or(0)
                .max(
                    entry
                        .thread_root
                        .as_ref()
                        .and_then(|root| boundaries.get(&(&entry.room_id, Some(root))))
                        .copied()
                        .unwrap_or(0),
                );
            let reply = entry.reply_to_own == Some(true);
            let mention = entry.is_mention();
            let thread = entry.thread_root.is_some();
            let after_receipt = entry.ts > boundary;
            let counted = after_receipt && *remaining > 0;
            if counted {
                *remaining -= 1;
            }
            let unread = if boundary > 0 && (mention || reply || thread) {
                after_receipt
            } else {
                counted
            };
            let read = !unread
                || entry.ts <= stored.seen_through
                || stored.seen_notifications.contains(&entry.event_id);
            if read && !include_read {
                continue;
            }
            if !read && !direct && !reply && !mention && !thread {
                counts.room_messages |= entry.activity == InboxActivity::Message;
                counts.room_events |= entry.activity == InboxActivity::Event;
            }
            if entry.kind == "reaction" {
                continue;
            }
            if !read {
                counts.all += u32::from(reply || mention);
                counts.total += u32::from(reply || mention || thread);
                counts.replies += u32::from(reply);
                counts.mentions += u32::from(mention);
                counts.threads += u32::from(thread);
                counts.direct |= direct;
            }
            let matches_filter = match filter {
                InboxFilter::All => reply || mention,
                InboxFilter::Replies => reply,
                InboxFilter::Mentions => mention,
                InboxFilter::Threads => thread,
                InboxFilter::Direct => direct,
            };
            if !matches_filter || before_ts.is_some_and(|ts| entry.ts >= ts) {
                continue;
            }
            let shows_body = self.core().shows_inbox_body(entry.encrypted);
            if query
                .as_ref()
                .is_some_and(|query| !contains_query(entry, query, shows_body))
            {
                continue;
            }
            if items.len() == limit {
                has_more = true;
                continue;
            }
            let mut item = entry.clone().into_view(shows_body, read, filter);
            item.is_direct = direct;
            items.push(item);
        }
        Ok(InboxOk {
            items,
            has_more,
            counts: Some(counts),
        })
    }

    pub(crate) async fn mark_notifications_seen(
        &self,
        event_ids: Option<Vec<OwnedEventId>>,
    ) -> Result<(), RpcError> {
        let event_ids = event_ids.map(|events| events.into_iter().collect::<HashSet<_>>());
        let mut inbox = self.loaded_inbox().await?;
        if self.has_ended() {
            return Err(RpcCode::Unavailable.into());
        }
        let stored = inbox.stored();
        let before = stored.seen_notifications.len();
        let previous_boundary = stored.seen_through;
        if event_ids.is_none() {
            stored.seen_through = stored.seen_through.max(crate::now_ms());
            stored.seen_notifications.clear();
        }
        stored.seen_notifications.extend(
            stored
                .entries
                .iter()
                .filter(|entry| entry.ts > stored.seen_through)
                .filter(|entry| {
                    event_ids
                        .as_ref()
                        .is_none_or(|ids| ids.contains(&entry.event_id))
                })
                .map(|entry| entry.event_id.clone()),
        );
        let changed =
            stored.seen_notifications.len() != before || stored.seen_through != previous_boundary;
        if changed {
            inbox.revision += 1;
            self.state().inbox.changed.notify_one();
        }
        drop(inbox);
        self.flush_inbox().await?;
        if changed {
            self.core()
                .emit_if_current(self.generation(), CoreEvent::InboxChanged);
        }
        Ok(())
    }

    async fn resolve_saved_replies(
        &self,
        stored: Stored,
        include_read: bool,
        room_id: Option<&RoomId>,
    ) -> Vec<InboxUpdate> {
        let client = self.client();
        let seen = &stored.seen_notifications;
        let legacy_replies: Vec<_> = stored
            .entries
            .into_iter()
            .filter(|entry| {
                entry.reply
                    && (entry.reply_to_own.is_none()
                        || entry.reply_to_own == Some(true) && entry.target_event_id.is_none()
                        || entry.activity == InboxActivity::Legacy
                            && entry.reply_to_own == Some(true)
                            && (entry.kind == "mention"
                                || entry.kind.is_empty() && entry.highlight))
                    && entry.sender != client.user_id().unwrap_or(&entry.sender)
                    && (include_read
                        || entry.ts > stored.seen_through && !seen.contains(&entry.event_id))
                    && room_id.is_none_or(|room| room == entry.room_id)
            })
            .collect();
        stream::iter(legacy_replies)
            .map(|mut entry| async move {
                let room = client.get_room(&entry.room_id)?;
                if room.state() != matrix_sdk::RoomState::Joined {
                    return None;
                }
                let event = room
                    .load_or_fetch_event(&entry.event_id, Some(RequestConfig::short_retry()))
                    .await
                    .ok()?;
                let content = event
                    .raw()
                    .get_field::<serde_json::Value>("content")
                    .ok()??;
                entry.target_event_id = reply_event_id(&content);
                if entry.reply_to_own.is_none() {
                    entry.reply_to_own = match &entry.target_event_id {
                        Some(target) => is_own_reply(&room, target).await,
                        None => Some(false),
                    };
                }
                if entry.reply_to_own == Some(true) {
                    entry.resolve_legacy_mention(&content, &room).await;
                    if entry.activity == InboxActivity::Legacy {
                        entry.activity = InboxActivity::Silent;
                    }
                }
                entry
                    .reply_to_own
                    .map(|_| InboxUpdate::Notifies(Box::new(entry)))
            })
            .buffer_unordered(8)
            .filter_map(std::future::ready)
            .collect::<Vec<_>>()
            .await
    }

    async fn backfill_update(
        &self,
        room: &Room,
        event: &TimelineEvent,
        every_encrypted: bool,
        updates: &mut Vec<InboxUpdate>,
    ) -> u64 {
        if every_encrypted && notifications::raw_is_encrypted(event.raw()) {
            return 0;
        }
        let actions = push_rules::related_actions(
            room,
            event.raw(),
            event.push_actions().unwrap_or_default().to_vec(),
        )
        .await;
        if let Some(update) = self.inbox_update(room, event.raw(), &actions).await {
            let counts =
                matches!(&update, InboxUpdate::Notifies(entry) if !entry.is_silent_reaction());
            updates.push(update);
            return u64::from(counts);
        }
        0
    }

    #[expect(
        clippy::too_many_lines,
        reason = "commits notification updates and the corresponding pagination cursors together"
    )]
    pub(crate) async fn backfill_inbox(
        &self,
        include_read: bool,
        room_id: Option<&RoomId>,
    ) -> Result<(u32, bool), RpcError> {
        let client = self.client();
        let _scan = self.state().inbox.backfill.lock().await;
        if self.has_ended() {
            return Err(RpcCode::Unavailable.into());
        }
        let stored = self.stored_inbox().await?;
        let every_encrypted = self.every_encrypted_event_pushed().await;
        let candidates =
            backfill_candidates(self.core(), client, &stored, include_read, room_id).await?;
        let mut updates = self
            .resolve_saved_replies(stored, include_read, room_id)
            .await;
        let mut cursors = BTreeMap::new();
        let mut unread_scans = BTreeMap::new();
        let mut pages = 0;
        let mut has_more = false;
        let mut failure = None;

        'rooms: for BackfillCandidate {
            room,
            mut scan,
            notified,
            newer,
            mut pending_head,
        } in candidates
        {
            if let Err(error) = crate::rooms::fill_own_member(&room).await {
                warn!(room_id = %room.room_id(), "inbox memberships failed: {error}");
                failure = Some(self.core().failed_with("inbox_memberships", &error));
                continue;
            }
            if !newer.is_empty() {
                let mut found = 0;
                for event in &newer {
                    if event_ts(event).is_some_and(|ts| ts <= scan.receipt_ts) {
                        continue;
                    }
                    found += self
                        .backfill_update(&room, event, every_encrypted, &mut updates)
                        .await;
                }
                scan.record_newer(notified, found);
                unread_scans.insert(room.room_id().to_owned(), scan.clone());
            }
            while !scan.complete || scan.gap.is_some() {
                if pages == MAX_PAGES {
                    has_more = true;
                    break 'rooms;
                }
                pages += 1;
                let from = scan.gap.as_ref().map_or(&scan.from, |gap| &gap.from);
                let mut options = MessagesOptions::backward().from(from.as_deref());
                options.limit = UInt::from(PAGE_SIZE);
                if !include_read && from.is_some() && scan.found == 0 {
                    options.limit = UInt::from(SPARSE_UNREAD_PAGE_SIZE);
                }
                let messages = match room.messages(options).await {
                    Ok(messages) => messages,
                    Err(error) => {
                        warn!(room_id = %room.room_id(), "inbox backfill failed: {error}");
                        failure = Some(self.core().failed_with("inbox_backfill", &error));
                        continue 'rooms;
                    }
                };
                // A /messages request can overtake sync. Keep those newer
                // notifications, but don't spend the snapshot's quota on them.
                let start = scan
                    .head
                    .as_deref()
                    .filter(|_| from.is_none() && scan.gap.is_none())
                    .and_then(|head| {
                        messages
                            .chunk
                            .iter()
                            .position(|event| event.event_id() == Some(head))
                    })
                    .unwrap_or_default();
                let mut found = 0;
                let mut reached_read = false;
                let mut reached_anchor = false;
                for (index, event) in messages.chunk.iter().enumerate() {
                    if scan
                        .gap
                        .as_ref()
                        .is_some_and(|gap| event.event_id() == Some(&gap.until))
                    {
                        reached_anchor = true;
                        break;
                    }
                    if event_ts(event).is_some_and(|ts| ts <= scan.receipt_ts) && !include_read {
                        reached_read = true;
                        break;
                    }
                    let count = self
                        .backfill_update(&room, event, every_encrypted, &mut updates)
                        .await;
                    if index >= start {
                        found += count;
                    }
                }
                let exhausted = messages.end.is_none() || messages.chunk.is_empty();
                if !exhausted && messages.end == *from {
                    failure = Some(RpcCode::Unavailable.into());
                    continue 'rooms;
                }
                if let Some(gap) = &mut scan.gap {
                    gap.from = messages.end;
                    if reached_anchor || reached_read || exhausted {
                        // Finish the in-flight gap before starting another limited sync.
                        scan.gap = pending_head
                            .take()
                            .and_then(|head| scan.head.replace(head))
                            .map(|until| UnreadGap { until, from: None });
                    }
                    scan.record_newer(notified, found);
                    if !reached_anchor && (reached_read || exhausted) {
                        scan.complete = true;
                    }
                    unread_scans.insert(room.room_id().to_owned(), scan.clone());
                    continue;
                }
                scan.from = messages.end;
                scan.found = scan.found.saturating_add(found);
                scan.complete = exhausted || reached_read || scan.found >= scan.notified;
                if include_read {
                    cursors.insert(
                        room.room_id().to_owned(),
                        scan.from.clone().filter(|_| !exhausted),
                    );
                    continue;
                }
                unread_scans.insert(room.room_id().to_owned(), scan.clone());
            }
        }

        let added = self.record_inbox(updates, cursors, unread_scans).await?;
        if added > 0 {
            self.core()
                .emit_if_current(self.generation(), CoreEvent::InboxChanged);
        }
        if added > 0 || failure.is_some() {
            tracing::info!(
                added,
                pages,
                has_more,
                failed = failure.is_some(),
                "inbox backfill finished"
            );
        } else {
            tracing::debug!(pages, has_more, "inbox backfill found nothing new");
        }
        if let Some(error) = failure {
            return Err(error);
        }
        Ok((u32::try_from(added).unwrap_or(u32::MAX), has_more))
    }
}

#[cfg(test)]
#[path = "inbox_tests.rs"]
mod tests;
