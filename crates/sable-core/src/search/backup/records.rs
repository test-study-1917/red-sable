use std::collections::BTreeSet;

use matrix_sdk::deserialized_responses::TimelineEvent;
use matrix_sdk::ruma::{OwnedEventId, OwnedRoomId, RoomId};
use matrix_sdk::{Client, RoomState};
use sable_sql::{Value, statement};
use serde::{Deserialize, Serialize};

use super::{Apply, ExportStream, Frame};
use crate::search::apply::{self, Latest};
use crate::search::document::Document;
use crate::search::history::HistoryProgress;
use crate::search::persist::Cover;
use crate::search::store::{Removal, Result as StoreResult, SqlError, Store};
use crate::{
    ResultExt, SignedIn,
    protocol::{RpcCode, RpcError},
};

const PAGE: usize = 128;

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", content = "value", rename_all = "snake_case")]
pub(super) enum Record {
    Redaction(OwnedEventId),
    Removal(Removal),
    Edit(OwnedEventId, OwnedEventId),
    PendingEdit(OwnedEventId, OwnedEventId, TimelineEvent),
    Document(Document),
    Classified(OwnedEventId, u64),
}

#[derive(Serialize, Deserialize)]
pub(super) struct Coverage {
    history: HistoryProgress,
    crawler: Option<Cover>,
}

const TABLES: [(&str, &str, &str); 5] = [
    ("redacted", "event_id", ""),
    ("edit", "edit_id", ", target_id"),
    ("pending_edit", "edit_id", ", target_id, event"),
    ("doc", "event_id", ", json"),
    ("classified", "event_id", ", ts"),
];

impl SignedIn {
    pub(super) async fn export_search_backup_records(
        &self,
        stream: &mut ExportStream<'_>,
    ) -> Result<(), RpcError> {
        // Protect the row cursors and coverage from concurrent ingestion and eviction.
        let index = self.state().search_index.lock().await;
        let store = index.store();
        let available = store
            .ensure_durable()
            .await
            .or_failed(self.core(), "search_backup_store")?;
        #[cfg(target_family = "wasm")]
        let available = available
            || (store.session_only()
                && store
                    .documents()
                    .await
                    .or_failed(self.core(), "search_backup_store")?
                    > 0);
        if !available {
            return Err(RpcCode::Unavailable.into());
        }
        #[cfg(target_family = "wasm")]
        let worker_generation = crate::search::store_web::generation();
        let rooms = store
            .backup_rooms()
            .await
            .or_failed(self.core(), "search_backup_rooms")?;
        for room in &rooms {
            if !retained(self.client(), room) {
                continue;
            }
            let removals = store
                .removals(room)
                .await
                .or_failed(self.core(), "search_backup_removals")?;
            for page in removals.chunks(PAGE) {
                let records: Vec<Record> = page.iter().cloned().map(Record::Removal).collect();
                stream.send_records(room, &records).await?;
            }
            for (table, key, columns) in TABLES {
                let mut after = String::new();
                loop {
                    let rows = store
                        .rows(statement!(
                            format!(
                                "SELECT {key}{columns} FROM {table} WHERE room_id = ?1
                                 AND {key} > ?2 ORDER BY {key} LIMIT ?3"
                            ),
                            room.as_str(),
                            after.as_str(),
                            PAGE
                        ))
                        .await
                        .or_failed(self.core(), "search_backup_read")?;
                    let mut records = Vec::with_capacity(rows.len());
                    for row in &rows {
                        records.push(
                            decode_row(table, row)
                                .or_failed(self.core(), "search_backup_decode")?,
                        );
                    }
                    stream.send_records(room, &records).await?;
                    if rows.len() < PAGE {
                        break;
                    }
                    // decode_row checked the cursor column on every row.
                    after = rows
                        .last()
                        .and_then(|row| row.first()?.as_str())
                        .ok_or(RpcCode::Unavailable)?
                        .to_owned();
                }
            }
        }
        #[cfg(target_family = "wasm")]
        if store.session_only() && stream.sequence == 0 {
            return Err(RpcCode::Unavailable.into());
        }

        // Coverage follows all data, so a restore cannot advance the crawler before the rows
        // it describes have been successfully merged.
        for room in rooms {
            if !retained(self.client(), &room) {
                continue;
            }
            let (history, mut crawler) = self
                .backup_coverage(store, &room)
                .await
                .or_failed(self.core(), "search_backup_coverage")?;
            for history in history.for_backup() {
                let frame = Frame::<&[Record]>::Coverage {
                    room_id: room.clone(),
                    coverage: Box::new(Coverage {
                        history,
                        crawler: crawler.take(),
                    }),
                };
                let line = stream.cipher.seal(stream.sequence, &frame)?;
                stream.send(line, false).await?;
            }
        }
        #[cfg(target_family = "wasm")]
        if worker_generation != crate::search::store_web::generation() {
            return Err(RpcCode::Unavailable.into());
        }
        Ok(())
    }

    async fn backup_coverage(
        &self,
        store: &Store,
        room: &RoomId,
    ) -> StoreResult<(HistoryProgress, Option<Cover>)> {
        let mut history = store.load_history_progress(room).await?;
        let floor = store.floor(room).await?;
        let spans = self.state().search_crawl.lock().history_coverage(room);
        for span in &spans {
            history.cover(*span);
        }
        history.trim(floor);
        let mut crawler = None;
        if let Some(span) = spans
            .iter()
            .filter(|span| span.after <= span.before && span.before >= floor)
            .min_by_key(|span| span.after)
        {
            let before = span.before;
            let rows =
                store
                    .rows(statement!(
                "SELECT event_id FROM classified WHERE room_id = ?1 AND ts BETWEEN ?2 AND ?3
                 ORDER BY ts DESC, event_id DESC LIMIT 1",
                room.as_str(), span.after.max(floor), before
            ))
                    .await?;
            let anchor = rows.first().and_then(|row| event_id(row, 0));
            crawler = Some(Cover {
                anchor,
                from: span.after.max(floor),
                until: before.saturating_add(1),
                resume: None,
                stops: span.after == 0 && floor == 0,
            });
        }
        Ok((history, crawler))
    }

    pub(super) async fn apply_search_backup_frame(
        &self,
        target: &Store,
        frame: Frame<Vec<Record>>,
    ) -> Result<Option<(OwnedRoomId, Cover)>, RpcError> {
        let _scan = match frame {
            Frame::End => return Ok(None),
            Frame::Coverage { .. } => Some(self.state().history_scan.lock().await),
            Frame::Records { .. } => None,
        };
        self.core()
            .with_open_stores(async || {
                let index = self.state().search_index.lock().await;
                if !index.store().same_backup_store(target) || self.has_ended() {
                    return Err(RpcCode::Unavailable.into());
                }
                match frame {
                    Frame::Records { room_id, records } if retained(self.client(), &room_id) => {
                        target
                            .import_backup_records(&room_id, records)
                            .await
                            .or_failed(self.core(), "search_backup_merge")?;
                    }
                    Frame::Coverage { room_id, coverage } if retained(self.client(), &room_id) => {
                        let candidate =
                            Self::apply_backup_history_coverage(target, &room_id, *coverage)
                                .await
                                .or_failed(self.core(), "search_backup_merge_coverage")?;
                        return Ok(candidate.map(|cover| (room_id, cover)));
                    }
                    _ => {}
                }
                Ok(None)
            })
            .await
    }

    async fn apply_backup_history_coverage(
        store: &Store,
        room: &RoomId,
        mut coverage: Coverage,
    ) -> StoreResult<Option<Cover>> {
        let floor = store.floor(room).await?;
        coverage.history.trim(floor);
        if !coverage.history.is_empty() {
            store.merge_history_progress(room, coverage.history).await?;
        }
        Ok(coverage.crawler)
    }

    pub(super) async fn finish_search_backup_coverage(
        &self,
        apply: &Apply,
    ) -> Result<(), RpcError> {
        let store = &apply.store;
        self.core()
            .with_open_stores(async || {
                let _write = self.state().search_checkpoints.lock().await;
                let index = self.state().search_index.lock().await;
                if !index.store().same_backup_store(store) || self.has_ended() {
                    return Err(RpcCode::Unavailable.into());
                }
                for (room, candidate) in &apply.covers {
                    // Only assume Matrix crawl coverage once sync can resolve the anchor.
                    if !self
                        .client()
                        .get_room(room)
                        .is_some_and(|room| room.state() == RoomState::Joined)
                    {
                        continue;
                    }
                    let mut candidate = candidate.clone();
                    let floor = store
                        .floor(room)
                        .await
                        .or_failed(self.core(), "search_backup_floor")?;
                    #[cfg(target_family = "wasm")]
                    if apply.worker_generation != crate::search::store_web::generation() {
                        return Err(RpcCode::Unavailable.into());
                    }
                    if floor > candidate.from {
                        candidate.from = floor;
                        candidate.stops = false;
                    }
                    if candidate.until <= candidate.from || candidate.anchor.is_none() {
                        continue;
                    }
                    let mut crawl = self.state().search_crawl.lock();
                    if let Some(local) = crawl.cover_of(room) {
                        if candidate.from > local.until || local.from > candidate.until {
                            continue;
                        }
                        if local.until > candidate.until {
                            candidate.anchor.clone_from(&local.anchor);
                        }
                        candidate.from = candidate.from.min(local.from);
                        candidate.until = candidate.until.max(local.until);
                        candidate.resume.clone_from(&local.resume);
                        candidate.stops |= local.stops;
                    }
                    crawl.cover(room, candidate);
                }
                if !self.save_changed_checkpoints_to(store).await {
                    return Err(RpcCode::Unavailable.into());
                }
                #[cfg(target_family = "wasm")]
                if apply.worker_generation != crate::search::store_web::generation() {
                    return Err(RpcCode::Unavailable.into());
                }
                Ok(())
            })
            .await
    }
}

impl ExportStream<'_> {
    async fn send_records(
        &mut self,
        room: &RoomId,
        mut records: &[Record],
    ) -> Result<(), RpcError> {
        while !records.is_empty() {
            let mut count = records.len();
            let (line, remaining) = loop {
                let (batch, remaining) = records.split_at(count);
                match self.cipher.seal(
                    self.sequence,
                    &Frame::Records {
                        room_id: room.to_owned(),
                        records: batch,
                    },
                ) {
                    Ok(line) => break (line, remaining),
                    Err(error) if count == 1 => return Err(error),
                    Err(_) => count /= 2,
                }
            };
            self.send(line, false).await?;
            records = remaining;
        }
        Ok(())
    }
}

impl Store {
    async fn backup_rooms(&self) -> StoreResult<BTreeSet<OwnedRoomId>> {
        let mut rooms: BTreeSet<OwnedRoomId> = self.rooms().await?.into_iter().collect();
        let rows = self
            .rows(statement!(
            "SELECT substr(key, 14) FROM meta WHERE key >= 'ban-removals:' AND key < 'ban-removals;'
             UNION
             SELECT substr(key, 9) FROM meta WHERE key >= 'history:' AND key < 'history;'"
            ))
            .await?;
        rooms.extend(
            rows.iter()
                .filter_map(|row| OwnedRoomId::try_from(row.first()?.as_str()?).ok()),
        );
        Ok(rooms)
    }

    async fn import_backup_records(&self, room: &RoomId, records: Vec<Record>) -> StoreResult<()> {
        let mut tx = self.room(room).await?;
        let mut classified = Vec::new();
        let mut documents = Vec::new();
        let mut edits = Vec::new();
        let mut removals = self.removals(room).await?;
        for record in records {
            match record {
                Record::Redaction(event) => {
                    apply::apply_redacted(&mut tx, &event, Latest::Gone).await?;
                }
                Record::Removal(removal) => {
                    self.apply_removal(room, removal.clone()).await?;
                    removals.push(removal);
                }
                Record::Edit(edit, target) => {
                    if !tx.redacted.contains(&edit) && !tx.redacted.contains(&target) {
                        edits.push((edit, target));
                    }
                }
                Record::PendingEdit(edit, target, event) => {
                    if !tx.redacted.contains(&edit) && !tx.redacted.contains(&target) {
                        tx.import_backup_pending_edit(&target, &edit, &event)
                            .await?;
                    }
                }
                Record::Document(document) => documents.push(document),
                Record::Classified(event, ts) => classified.push((event, ts)),
            }
        }
        documents.retain(|doc| {
            doc.state
                || !removals
                    .iter()
                    .any(|r| r.covers(&doc.sender, doc.origin_server_ts))
        });
        if documents.is_empty() && classified.is_empty() && edits.is_empty() {
            return tx.commit().await;
        }
        tx.import(documents, classified, edits).await
    }
}

fn retained(client: &Client, room: &RoomId) -> bool {
    client
        .get_room(room)
        .is_none_or(|room| room.state() == RoomState::Joined)
}

fn event_id(row: &[Value], at: usize) -> Option<OwnedEventId> {
    OwnedEventId::try_from(row.get(at)?.as_str()?).ok()
}

fn decode_row(table: &str, row: &[Value]) -> StoreResult<Record> {
    let invalid = || {
        SqlError(format!(
            "could not read a row from the search index table {table}"
        ))
    };
    let id = event_id(row, 0).ok_or_else(invalid)?;
    match table {
        "redacted" => Ok(Record::Redaction(id)),
        "edit" => Ok(Record::Edit(id, event_id(row, 1).ok_or_else(invalid)?)),
        "pending_edit" => Ok(Record::PendingEdit(
            id,
            event_id(row, 1).ok_or_else(invalid)?,
            serde_json::from_slice(row.get(2).and_then(Value::as_blob).ok_or_else(invalid)?)
                .map_err(|_| invalid())?,
        )),
        "doc" => Ok(Record::Document(
            serde_json::from_slice(row.get(1).and_then(Value::as_blob).ok_or_else(invalid)?)
                .map_err(|_| invalid())?,
        )),
        "classified" => Ok(Record::Classified(
            id,
            row.get(1).and_then(Value::as_u64).ok_or_else(invalid)?,
        )),
        _ => Err(invalid()),
    }
}
