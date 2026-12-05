use std::collections::{BTreeSet, HashMap};

use matrix_sdk::deserialized_responses::TimelineEvent;
use matrix_sdk::ruma::{OwnedEventId, OwnedRoomId, OwnedUserId, RoomId};
use sable_sql::{Value, statement};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use sha2::{Digest, Sha256};

use super::{CRAWL_KEY, CRAWL_SCHEMA, IGNORED_KEY, StoredCrawl};
use crate::search::document::{Document, adopt_edit};
use crate::search::store::Store;
use crate::store::StoreError;

#[cfg(target_family = "wasm")]
mod web;

const MIGRATED: &str = "legacy-migrated";
const CLEANUP: &str = "legacy-cleanup";
const ROOMS: &str = "sable.search.rooms";
const MANIFEST: &str = "sable.search.room.";
const DOCUMENTS: &str = "sable.search.documents.";
const OLD_CRAWL: &str = "sable.search.crawl";
const OLD_IGNORED: &str = "sable.search.ignored";

#[cfg(not(target_family = "wasm"))]
pub(crate) const LEGACY_ROOM_CATALOG: &str = "sable.search.legacy-rooms";

#[cfg(not(target_family = "wasm"))]
pub(crate) fn legacy_document_room(key: &[u8]) -> Option<OwnedRoomId> {
    let key = std::str::from_utf8(key).ok()?;
    OwnedRoomId::try_from(key.strip_prefix(DOCUMENTS)?).ok()
}

#[derive(Deserialize)]
struct Manifest {
    version: u32,
    chunks: Vec<Chunk>,
    edits: Vec<(OwnedEventId, OwnedEventId)>,
    #[serde(default)]
    redacted: Vec<OwnedEventId>,
    #[serde(default)]
    pending_redactions: Vec<OwnedEventId>,
    #[serde(default)]
    pending_replacements: Vec<TimelineEvent>,
    #[serde(default)]
    pending_edits: Vec<Document>,
    #[serde(default)]
    floor: u64,
}

#[derive(Deserialize)]
struct Chunk {
    id: u32,
    count: usize,
}

#[derive(Deserialize)]
struct StoredChunk {
    version: u32,
    documents: Vec<Document>,
    classified: Vec<(OwnedEventId, u64)>,
}

#[derive(Deserialize)]
struct LegacyRoom {
    version: u32,
    documents: Vec<serde_json::Map<String, serde_json::Value>>,
    classified: Vec<OwnedEventId>,
    #[serde(default)]
    edits: Vec<(OwnedEventId, OwnedEventId)>,
}

struct Source<'a> {
    client: &'a matrix_sdk::Client,
    consumed: parking_lot::Mutex<Vec<Consumed>>,
    #[cfg(target_family = "wasm")]
    database: Option<web::LegacyDatabase>,
}

#[derive(Serialize, Deserialize)]
struct Consumed {
    key: String,
    hash: [u8; 32],
    indexed_db: bool,
}

impl Source<'_> {
    async fn state(&self, key: &str) -> Result<Option<Vec<u8>>, StoreError> {
        let value = self
            .client
            .state_store()
            .get_custom_value(key.as_bytes())
            .await
            .map_err(StoreError::backend)?;
        if let Some(bytes) = &value {
            self.record(key, bytes, false);
        }
        Ok(value)
    }

    fn record(&self, key: &str, bytes: &[u8], indexed_db: bool) {
        self.consumed.lock().push(Consumed {
            key: key.to_owned(),
            hash: Sha256::digest(bytes).into(),
            indexed_db,
        });
    }

    async fn read<T: DeserializeOwned>(&self, key: &str) -> Result<Option<T>, StoreError> {
        #[cfg(target_family = "wasm")]
        if let Some(database) = &self.database
            && let Some(bytes) = database.get(key).await?
        {
            self.record(key, &bytes, true);
            return decode(key, bytes).map(Some);
        }
        self.state(key)
            .await?
            .map(|bytes| decode(key, bytes))
            .transpose()
    }

    async fn rooms(&self) -> Result<BTreeSet<OwnedRoomId>, StoreError> {
        let mut rooms: BTreeSet<_> = self
            .client
            .rooms()
            .iter()
            .map(|room| room.room_id().to_owned())
            .collect();
        if let Some(bytes) = self.state(ROOMS).await? {
            rooms.extend(decode::<Vec<OwnedRoomId>>(ROOMS, bytes)?);
        }
        #[cfg(not(target_family = "wasm"))]
        if let Some(bytes) = self.state(LEGACY_ROOM_CATALOG).await? {
            rooms.extend(decode::<Vec<OwnedRoomId>>(LEGACY_ROOM_CATALOG, bytes)?);
        }
        #[cfg(target_family = "wasm")]
        if let Some(database) = &self.database {
            // In the old client the state-store room list was copied to IndexedDB lazily.
            if let Some(bytes) = database.get(ROOMS).await? {
                self.record(ROOMS, &bytes, true);
                rooms.extend(decode::<Vec<OwnedRoomId>>(ROOMS, bytes)?);
            }
            for key in database.keys().await? {
                if let Some(room) = key
                    .strip_prefix(MANIFEST)
                    .or_else(|| key.strip_prefix(DOCUMENTS))
                {
                    rooms.insert(OwnedRoomId::try_from(room).map_err(StoreError::backend)?);
                }
            }
        }
        Ok(rooms)
    }

    async fn copy_crawl(
        &self,
        store: &Store,
        rooms: &mut BTreeSet<OwnedRoomId>,
    ) -> Result<Option<Vec<u8>>, StoreError> {
        let Some(mut crawl) = self.read::<StoredCrawl>(OLD_CRAWL).await? else {
            return Ok(None);
        };
        if !(1..=CRAWL_SCHEMA).contains(&crawl.version) {
            return Err(StoreError::Message(format!(
                "the legacy crawl checkpoint uses schema {}",
                crawl.version
            )));
        }
        rooms.extend(crawl.rooms.keys().cloned());
        if let Some(existing) = store.meta(CRAWL_KEY).await.map_err(StoreError::backend)? {
            let existing: StoredCrawl = serde_json::from_slice(&existing)?;
            if !(2..=CRAWL_SCHEMA).contains(&existing.version) {
                return Err(StoreError::Message(format!(
                    "the current crawl checkpoint uses schema {}",
                    existing.version
                )));
            }
            let overlap = existing
                .rooms
                .iter()
                .any(|(room, latest)| crawl.rooms.get(room).is_some_and(|old| old != latest));
            if overlap {
                self.consumed.lock().retain(|entry| entry.key != OLD_CRAWL);
            }
            crawl.rooms.extend(existing.rooms);
        }
        crawl.version = CRAWL_SCHEMA;
        Ok(Some(serde_json::to_vec(&crawl)?))
    }

    async fn cleanup(&self, store: &Store, consumed: Vec<Consumed>) -> Result<(), StoreError> {
        #[cfg(not(target_family = "wasm"))]
        {
            let checkpointed = store
                .rows(statement!("PRAGMA wal_checkpoint(FULL)"))
                .await
                .map_err(StoreError::backend)?;
            if !matches!(
                checkpointed.first().map(Vec::as_slice),
                Some([Value::Integer(0), ..])
            ) {
                return Err(StoreError::Invalid(
                    "the migrated index could not be checkpointed",
                ));
            }
        }
        let state = self.client.state_store();
        for entry in consumed {
            #[cfg(target_family = "wasm")]
            if entry.indexed_db {
                if let Some(database) = &self.database {
                    database.remove(&entry.key, &entry.hash).await?;
                }
                continue;
            }
            let key = entry.key.as_bytes();
            if let Some(bytes) = state
                .get_custom_value(key)
                .await
                .map_err(StoreError::backend)?
                && matches_hash(&bytes, &entry.hash)
            {
                state
                    .remove_custom_value(key)
                    .await
                    .map_err(StoreError::backend)?;
            }
        }
        store
            .remove_meta(CLEANUP)
            .await
            .map_err(StoreError::backend)?;
        Ok(())
    }
}

fn matches_hash(bytes: &[u8], expected: &[u8; 32]) -> bool {
    &<[u8; 32]>::from(Sha256::digest(bytes)) == expected
}

fn decode<T: DeserializeOwned>(key: &str, bytes: Vec<u8>) -> Result<T, StoreError> {
    let bytes = if bytes.first() == Some(&0x78) {
        miniz_oxide::inflate::decompress_to_vec_zlib(&bytes)
            .map_err(|error| StoreError::Message(format!("{key}: {error:?}")))?
    } else {
        bytes
    };
    serde_json::from_slice(&bytes).map_err(|error| StoreError::Message(format!("{key}: {error}")))
}

pub(in crate::search) async fn migrate_legacy(
    store: &Store,
    client: &matrix_sdk::Client,
    #[cfg(target_family = "wasm")] store_id: &str,
    #[cfg(not(target_family = "wasm"))] _store_id: &str,
) -> Result<(), StoreError> {
    #[cfg(target_family = "wasm")]
    let generation = crate::search::store_web::generation();
    let migrated = store
        .meta(MIGRATED)
        .await
        .map_err(StoreError::backend)?
        .is_some();
    let unremoved = store.meta(CLEANUP).await.map_err(StoreError::backend)?;
    if migrated && unremoved.is_none() {
        return Ok(());
    }
    let source = Source {
        client,
        consumed: parking_lot::Mutex::new(Vec::new()),
        #[cfg(target_family = "wasm")]
        database: web::LegacyDatabase::open(store_id).await?,
    };
    if let Some(unremoved) = unremoved {
        if store.durable() {
            source
                .cleanup(store, serde_json::from_slice(&unremoved)?)
                .await?;
        }
        return Ok(());
    }
    let mut rooms = source.rooms().await?;
    let mut metadata = Vec::new();
    if let Some(crawl) = source.copy_crawl(store, &mut rooms).await? {
        metadata.push((CRAWL_KEY, crawl));
    }
    let ignored: Option<Vec<OwnedUserId>> = source.read(OLD_IGNORED).await?;
    if let Some(ignored) = ignored {
        let ignored = serde_json::to_vec(&ignored)?;
        match store.meta(IGNORED_KEY).await.map_err(StoreError::backend)? {
            Some(existing) if existing != ignored => {
                source
                    .consumed
                    .lock()
                    .retain(|entry| entry.key != OLD_IGNORED);
            }
            _ => metadata.push((IGNORED_KEY, ignored)),
        }
    }

    for room in rooms {
        copy_room(store, &source, &room).await?;
    }
    let consumed = std::mem::take(&mut *source.consumed.lock());
    if !consumed.is_empty() {
        store
            .rows(statement!(
                "INSERT INTO fts (fts) VALUES ('integrity-check')"
            ))
            .await
            .map_err(StoreError::backend)?;
    }
    #[cfg(target_family = "wasm")]
    if generation != crate::search::store_web::generation() {
        return Err(StoreError::Invalid(
            "the search worker changed during migration",
        ));
    }
    if store.durable() && !consumed.is_empty() {
        metadata.push((CLEANUP, serde_json::to_vec(&consumed)?));
    }
    metadata.push((MIGRATED, vec![1]));
    store
        .run(
            metadata
                .into_iter()
                .map(|(key, value)| {
                    statement!(
                        "INSERT INTO meta (key, value) VALUES (?1, ?2)
                         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
                        key,
                        value
                    )
                })
                .collect(),
        )
        .await
        .map_err(StoreError::backend)?;
    if store.durable() && !consumed.is_empty() {
        source.cleanup(store, consumed).await?;
    }
    Ok(())
}

async fn copy_room(store: &Store, source: &Source<'_>, room: &RoomId) -> Result<(), StoreError> {
    let manifest_key = format!("{MANIFEST}{room}");
    if let Some(manifest) = source.read::<Manifest>(&manifest_key).await? {
        return copy_manifest(store, source, room, &manifest_key, manifest).await;
    }

    let key = format!("{DOCUMENTS}{room}");
    if let Some(stored) = source.read::<LegacyRoom>(&key).await? {
        if !(1..=4).contains(&stored.version) {
            return Err(StoreError::Message(format!(
                "{key} uses schema {}",
                stored.version
            )));
        }
        let documents: Vec<Document> = stored
            .documents
            .into_iter()
            .map(|mut fields| {
                if stored.version <= 2 {
                    let attachments = fields
                        .remove("attachment")
                        .into_iter()
                        .filter(|value| !value.is_null())
                        .collect();
                    fields.insert(
                        "attachments".to_owned(),
                        serde_json::Value::Array(attachments),
                    );
                    fields
                        .entry("in_thread")
                        .or_insert(serde_json::Value::Bool(false));
                }
                serde_json::from_value(serde_json::Value::Object(fields))
            })
            .collect::<Result<_, _>>()?;
        let stamps: HashMap<_, _> = documents
            .iter()
            .map(|document| (&document.event_id, document.origin_server_ts))
            .collect();
        let classified = stored
            .classified
            .into_iter()
            .map(|event| {
                let ts = stamps.get(&event).copied().unwrap_or_default();
                (event, ts)
            })
            .collect();
        let mut transaction = store.room(room).await.map_err(StoreError::backend)?;
        transaction
            .import(Vec::new(), Vec::new(), stored.edits)
            .await
            .map_err(StoreError::backend)?;
        copy_chunk(store, room, &mut transaction, documents, classified).await?;
    }
    Ok(())
}

async fn copy_manifest(
    store: &Store,
    source: &Source<'_>,
    room: &RoomId,
    manifest_key: &str,
    manifest: Manifest,
) -> Result<(), StoreError> {
    if !matches!(manifest.version, 5 | 6) {
        return Err(StoreError::Message(format!(
            "{manifest_key} uses schema {}",
            manifest.version
        )));
    }
    let mut transaction = store.room(room).await.map_err(StoreError::backend)?;
    for event in manifest
        .redacted
        .into_iter()
        .chain(manifest.pending_redactions)
    {
        transaction.record_redacted(&event);
        transaction.forget_message(&event);
        transaction.redacted.insert(event);
    }
    let mut pending: HashMap<_, _> = manifest
        .pending_edits
        .into_iter()
        .map(|edit| (edit.event_id.clone(), edit))
        .collect();
    let edit_targets: HashMap<_, _> = manifest
        .edits
        .iter()
        .map(|(edit, target)| (edit.as_str(), target))
        .collect();
    for event in manifest.pending_replacements {
        let (edit, target) = event
            .event_id()
            .and_then(|edit| {
                edit_targets
                    .get(edit.as_str())
                    .map(|target| (edit, *target))
            })
            .ok_or_else(|| {
                StoreError::Message(format!("{manifest_key} has a replacement without a target"))
            })?;
        transaction
            .queue_edit(target, edit, &event)
            .map_err(StoreError::backend)?;
    }
    transaction
        .import(Vec::new(), Vec::new(), manifest.edits)
        .await
        .map_err(StoreError::backend)?;

    for chunk in manifest.chunks {
        let key = format!("sable.search.chunk.{room}.{}", chunk.id);
        let mut stored: StoredChunk = source.read(&key).await?.ok_or_else(|| {
            StoreError::Message(format!("the legacy search index is missing {key}"))
        })?;
        if !matches!(stored.version, 5 | 6) || stored.documents.len() != chunk.count {
            return Err(StoreError::Message(format!(
                "{key} does not match its manifest"
            )));
        }
        for document in &mut stored.documents {
            if let Some(edit) = pending.remove(&document.event_id) {
                *document = adopt_edit(document.clone(), Some(&edit), &transaction.redacted);
            }
        }
        copy_chunk(
            store,
            room,
            &mut transaction,
            stored.documents,
            stored.classified,
        )
        .await?;
    }
    if !pending.is_empty() {
        return Err(StoreError::Message(format!(
            "{manifest_key} has edits without their original events"
        )));
    }
    store
        .rows(statement!(
            "UPDATE room SET floor = max(floor, ?2) WHERE room_id = ?1",
            room.as_str(),
            manifest.floor
        ))
        .await
        .map_err(StoreError::backend)?;
    Ok(())
}

async fn copy_chunk(
    store: &Store,
    room: &RoomId,
    transaction: &mut crate::search::store::RoomTx<'_>,
    documents: Vec<Document>,
    classified: Vec<(OwnedEventId, u64)>,
) -> Result<(), StoreError> {
    let floor = transaction.floor().await.map_err(StoreError::backend)?;
    let mut checks = Vec::new();
    for document in &documents {
        if document.origin_server_ts >= floor && !document.is_redacted(&transaction.redacted) {
            checks.push(statement!(
                "SELECT EXISTS (
                     SELECT 1 FROM doc JOIN fts ON fts.rowid = doc.id
                     WHERE room_id = ?1 AND event_id = ?2
                 )",
                room.as_str(),
                document.event_id.as_str()
            ));
        }
    }
    for (event_id, ts) in &classified {
        if *ts >= floor {
            checks.push(statement!(
                "SELECT EXISTS (
                     SELECT 1 FROM classified WHERE room_id = ?1 AND event_id = ?2
                 )",
                room.as_str(),
                event_id.as_str()
            ));
        }
    }
    transaction
        .import(documents, classified, Vec::new())
        .await
        .map_err(StoreError::backend)?;
    let verified = store.run(checks).await.map_err(StoreError::backend)?;
    if verified
        .iter()
        .any(|rows| rows.as_slice() != [vec![Value::Integer(1)]])
    {
        return Err(StoreError::Message(format!(
            "verifying the migrated index for {room} failed"
        )));
    }
    Ok(())
}
