use std::collections::HashMap;
use std::time::Duration;

use matrix_sdk::deserialized_responses::EncryptionInfo;
use matrix_sdk::encryption::VerificationState;
use matrix_sdk::executor::spawn;
use matrix_sdk::ruma::events::macros::EventContent;
use matrix_sdk::ruma::{DeviceId, OwnedDeviceId};
use sable_frostbite::SendError;
use serde::{Deserialize, Serialize};
use web_time::Instant;
use zeroize::Zeroizing;

use super::format::{
    DigestBytes, Header, RecoveryKey, digest, parse_key, print_key, random_id, valid_id,
};
use crate::protocol::{CoreEvent, RpcCode, RpcError};
use crate::sealed_account_data::verified_own_sender;
use crate::tasks::JoinHandleExt;
use crate::{SignedIn, now_ms};

const MAX_REQUESTS: usize = 32;
const LIFETIME: Duration = Duration::from_mins(10);
const STORE_KEY_PREFIX: &str = "sable.search_backup.key.";

#[derive(Deserialize, Serialize, EventContent)]
#[ruma_event(type = "moe.sable.search_backup.v1", kind = ToDevice)]
struct ToDeviceSearchBackupEventContent {
    backup_id: String,
    request_id: String,
    header_hash: DigestBytes,
    timestamp: u64,
    #[serde(flatten)]
    kind: Message,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Message {
    Request,
    Response { recovery_key: Option<String> },
}

#[derive(Default)]
pub(super) struct Requests {
    incoming: HashMap<String, Incoming>,
    outgoing: HashMap<DigestBytes, Outgoing>,
}

struct Incoming {
    backup_id: String,
    header_hash: DigestBytes,
    device_id: OwnedDeviceId,
    expiration: Instant,
    awaiting_approval: bool,
}

struct Outgoing {
    backup_id: String,
    request_id: String,
    device_id: OwnedDeviceId,
    expiration: Instant,
    key: Option<RecoveryKey>,
}

impl Requests {
    fn prune(&mut self) {
        let now = Instant::now();
        self.incoming.retain(|_, request| request.expiration > now);
        self.outgoing.retain(|_, request| request.expiration > now);
    }
}

#[derive(Serialize)]
#[cfg_attr(feature = "typegen", derive(specta::Type))]
#[expect(
    clippy::struct_field_names,
    reason = "each field identifies a different entity"
)]
pub struct BackupRequestView {
    pub request_id: String,
    pub device_id: String,
    pub backup_id: String,
}

impl SignedIn {
    pub(crate) fn watch_search_backup(&self, generation: u64) {
        let client = self.client();
        let weak = self.downgrade();
        let handle = client.add_event_handler(
            move |event: ToDeviceSearchBackupEvent, encryption: Option<EncryptionInfo>| {
                let weak = weak.clone();
                async move {
                    if let Some(session) = weak.upgrade() {
                        let receiving = session.clone();
                        session.defer_to_device(Box::pin(async move {
                            receiving
                                .receive_search_backup_message(generation, event, encryption)
                                .await;
                        }));
                    }
                }
            },
        );
        self.track_session_handler(client, handle);
    }

    pub(super) async fn remember_search_backup_key(
        &self,
        header: &Header,
        hash: DigestBytes,
        key: &RecoveryKey,
    ) -> Result<(), RpcError> {
        let name = format!("{STORE_KEY_PREFIX}{}", header.backup_id);
        let record = [hash.as_slice(), key.as_ref()].concat();
        self.core()
            .with_open_stores(async || {
                self.client()
                    .state_store()
                    .set_custom_value_no_read(name.as_bytes(), record)
                    .await
            })
            .await
            .map_err(|_| RpcCode::Unavailable.into())
    }

    async fn stored_search_backup_key(
        &self,
        backup_id: &str,
        header_hash: DigestBytes,
    ) -> Result<Option<RecoveryKey>, RpcError> {
        let name = format!("{STORE_KEY_PREFIX}{backup_id}");
        let bytes = self
            .core()
            .with_open_stores(async || {
                self.client()
                    .state_store()
                    .get_custom_value(name.as_bytes())
                    .await
            })
            .await
            .map_err(|_| RpcCode::Unavailable)?;
        let Some(bytes) = bytes.map(Zeroizing::new) else {
            return Ok(None);
        };
        let Some((stored_hash, key)) = bytes.split_at_checked(32) else {
            return Ok(None);
        };
        if header_hash != stored_hash {
            return Ok(None);
        }
        Ok(key.try_into().ok().map(Zeroizing::new))
    }

    pub(crate) async fn request_search_backup_key(&self, line: &str) -> Result<(), RpcError> {
        let header = self.search_backup_header(line)?;
        let client = self.client();
        if client.device_id() == Some(header.source_device_id.as_ref()) {
            return Err(RpcCode::Unavailable.into());
        }
        self.require_verified_backup_device()?;
        let header_hash = digest(line.as_bytes());
        let request_id = random_id()?;
        {
            let mut requests = self.state().search_backup.requests.lock();
            requests.prune();
            if requests.outgoing.len() >= MAX_REQUESTS
                && !requests.outgoing.contains_key(&header_hash)
            {
                return Err(RpcCode::Unavailable.into());
            }
            requests.outgoing.insert(
                header_hash,
                Outgoing {
                    backup_id: header.backup_id.clone(),
                    request_id: request_id.clone(),
                    device_id: header.source_device_id.clone(),
                    expiration: Instant::now() + LIFETIME,
                    key: None,
                },
            );
        }
        let content = ToDeviceSearchBackupEventContent {
            backup_id: header.backup_id,
            request_id,
            header_hash,
            timestamp: now_ms(),
            kind: Message::Request,
        };
        let result = self
            .send_search_backup_message(&header.source_device_id, &content)
            .await;
        if result.is_err() {
            let mut requests = self.state().search_backup.requests.lock();
            if requests
                .outgoing
                .get(&header_hash)
                .is_some_and(|request| request.request_id == content.request_id)
            {
                requests.outgoing.remove(&header_hash);
            }
        }
        result
    }

    pub(super) async fn take_approved_search_backup_key(
        &self,
        header: &Header,
        header_hash: DigestBytes,
    ) -> Result<RecoveryKey, RpcError> {
        self.require_verified_backup_device()?;
        let user = self.client().user_id().ok_or(RpcCode::NotLoggedIn)?;
        let source_verified = self
            .client()
            .encryption()
            .get_device(user, &header.source_device_id)
            .await
            .map_err(|_| RpcCode::Unavailable)?
            .is_some_and(|device| device.is_verified());
        if !source_verified {
            return Err(RpcCode::SearchBackupUnverified.into());
        }
        let mut requests = self.state().search_backup.requests.lock();
        requests.prune();
        requests
            .outgoing
            .get_mut(&header_hash)
            .filter(|request| request.device_id == header.source_device_id)
            .and_then(|request| request.key.take())
            .ok_or_else(|| RpcCode::Unavailable.into())
    }

    pub(crate) fn search_backup_requests(&self) -> Vec<BackupRequestView> {
        let mut requests = self.state().search_backup.requests.lock();
        requests.prune();
        let mut incoming: Vec<_> = requests
            .incoming
            .iter()
            .filter(|(_, request)| request.awaiting_approval)
            .collect();
        incoming.sort_unstable_by_key(|(_, request)| request.expiration);
        incoming
            .into_iter()
            .map(|(request_id, request)| BackupRequestView {
                request_id: request_id.clone(),
                device_id: request.device_id.to_string(),
                backup_id: request.backup_id.clone(),
            })
            .collect()
    }

    pub(crate) async fn respond_to_search_backup_request(
        &self,
        request_id: &str,
        approved: bool,
    ) -> Result<(), RpcError> {
        self.require_verified_backup_device()?;
        let (backup_id, header_hash, device) = {
            let mut requests = self.state().search_backup.requests.lock();
            requests.prune();
            let request = requests
                .incoming
                .get_mut(request_id)
                .filter(|request| request.awaiting_approval)
                .ok_or(RpcCode::Unavailable)?;
            request.awaiting_approval = false;
            (
                request.backup_id.clone(),
                request.header_hash,
                request.device_id.clone(),
            )
        };
        let result = self
            .send_search_backup_response(request_id, backup_id, header_hash, &device, approved)
            .await;
        if result.is_err()
            && let Some(request) = self
                .state()
                .search_backup
                .requests
                .lock()
                .incoming
                .get_mut(request_id)
        {
            request.awaiting_approval = true;
        }
        self.core()
            .emit_if_current(self.generation(), CoreEvent::SearchBackupRequests);
        result
    }

    async fn send_search_backup_response(
        &self,
        request_id: &str,
        backup_id: String,
        header_hash: DigestBytes,
        device: &DeviceId,
        approved: bool,
    ) -> Result<(), RpcError> {
        let recovery_key = if approved {
            let key = self
                .stored_search_backup_key(&backup_id, header_hash)
                .await?
                .ok_or(RpcCode::Unavailable)?;
            Some(print_key(&key))
        } else {
            None
        };
        let content = ToDeviceSearchBackupEventContent {
            backup_id,
            request_id: request_id.to_owned(),
            header_hash,
            timestamp: now_ms(),
            kind: Message::Response { recovery_key },
        };
        self.send_search_backup_message(device, &content).await
    }

    async fn receive_search_backup_message(
        &self,
        generation: u64,
        event: ToDeviceSearchBackupEvent,
        encryption: Option<EncryptionInfo>,
    ) {
        let content = event.content;
        if !valid_id(&content.backup_id)
            || !valid_id(&content.request_id)
            || Duration::from_millis(now_ms().abs_diff(content.timestamp)) > LIFETIME
            || self.require_verified_backup_device().is_err()
            || !self.core().is_current(generation)
        {
            return;
        }
        let Some(device) = verified_own_sender(self.client(), &event.sender, encryption).await
        else {
            return;
        };
        if !self.core().is_current(generation) {
            return;
        }
        match content.kind {
            Message::Request => {
                self.receive_search_backup_request(generation, content, device.device_id())
                    .await;
            }
            Message::Response { recovery_key } => {
                let approved = recovery_key.is_some();
                let key = recovery_key
                    .map(Zeroizing::new)
                    .as_ref()
                    .and_then(|key| parse_key(key));
                if approved != key.is_some() {
                    return;
                }
                {
                    let mut requests = self.state().search_backup.requests.lock();
                    requests.prune();
                    let Some(request) =
                        requests
                            .outgoing
                            .get_mut(&content.header_hash)
                            .filter(|request| {
                                request.request_id == content.request_id
                                    && request.device_id == device.device_id()
                                    && request.backup_id == content.backup_id
                            })
                    else {
                        return;
                    };
                    // A request ID is single-use even after an approved key has been consumed.
                    request.request_id.clear();
                    request.key = key;
                }
                self.core().emit_if_current(
                    generation,
                    CoreEvent::SearchBackupResponse {
                        backup_id: content.backup_id,
                        approved,
                    },
                );
            }
        }
    }

    async fn receive_search_backup_request(
        &self,
        generation: u64,
        content: ToDeviceSearchBackupEventContent,
        device_id: &DeviceId,
    ) {
        let found = self
            .stored_search_backup_key(&content.backup_id, content.header_hash)
            .await;
        let event_remaining =
            LIFETIME.saturating_sub(Duration::from_millis(now_ms().abs_diff(content.timestamp)));
        if !matches!(found, Ok(Some(_)))
            || !self.core().is_current(generation)
            || event_remaining.is_zero()
        {
            return;
        }
        {
            let mut requests = self.state().search_backup.requests.lock();
            requests.prune();
            if requests.incoming.len() >= MAX_REQUESTS
                || requests.incoming.contains_key(&content.request_id)
            {
                return;
            }
            let expiration = Instant::now() + event_remaining;
            if requests.incoming.values().any(|request| {
                request.device_id == device_id
                    && request.header_hash == content.header_hash
                    && request.expiration > expiration
            }) {
                return;
            }
            for request in requests.incoming.values_mut().filter(|request| {
                request.device_id == device_id && request.header_hash == content.header_hash
            }) {
                request.awaiting_approval = false;
            }
            requests.incoming.insert(
                content.request_id,
                Incoming {
                    backup_id: content.backup_id,
                    header_hash: content.header_hash,
                    device_id: device_id.to_owned(),
                    expiration,
                    awaiting_approval: true,
                },
            );
        }
        self.core()
            .emit_if_current(generation, CoreEvent::SearchBackupRequests);
        let session = self.downgrade();
        self.track_session_task(
            spawn(async move {
                matrix_sdk::sleep::sleep(event_remaining).await;
                if let Some(session) = session.upgrade() {
                    session
                        .core()
                        .emit_if_current(generation, CoreEvent::SearchBackupRequests);
                }
            })
            .abort_on_drop(),
        );
    }

    fn require_verified_backup_device(&self) -> Result<(), RpcError> {
        if self.client().encryption().verification_state().get() != VerificationState::Verified {
            return Err(RpcCode::SearchBackupUnverified.into());
        }
        Ok(())
    }

    async fn send_search_backup_message(
        &self,
        device: &DeviceId,
        content: &ToDeviceSearchBackupEventContent,
    ) -> Result<(), RpcError> {
        sable_frostbite::send(self.client(), device, content)
            .await
            .map_err(|error| match error {
                SendError::NotLoggedIn => RpcCode::NotLoggedIn.into(),
                SendError::UnverifiedDevice => RpcCode::SearchBackupUnverified.into(),
                SendError::Failed => RpcCode::Unavailable.into(),
            })
    }
}
