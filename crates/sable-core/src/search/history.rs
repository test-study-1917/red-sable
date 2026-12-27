//! Date ranges read by the export panel, stored alongside the search documents.

use std::collections::{BTreeMap, BTreeSet};

use matrix_sdk::deserialized_responses::TimelineEvent;
use matrix_sdk::room::{MessagesOptions, PushContext};
use matrix_sdk::ruma::api::Direction;
use matrix_sdk::ruma::events::{AnySyncMessageLikeEvent, AnySyncTimelineEvent};
use matrix_sdk::ruma::room_version_rules::RedactionRules;
use matrix_sdk::ruma::serde::Raw;
use matrix_sdk::ruma::{OwnedEventId, OwnedRoomId, RoomId, UInt};
use sable_sql::statement;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::document::Document;
use super::store::{Result, SqlError, Store};
use super::{INGEST_WAIT, INGEST_WAIT_ATTEMPTS, ban, is_redacted, redacted_event_id};
use crate::api::timeline::history_anchor;
use crate::protocol::{
    GalleryItemView, MentionView, MessageKind, RoomAttachmentContentView, RpcCode, RpcError,
    SearchAttachment, TimelineItemContentView, TimelineItemView, TimelineRowKind,
    TimelineVisibility,
};
use crate::{ResultExt, SignedIn};

pub(crate) mod attachments;
pub(crate) mod local;

pub(crate) const HISTORY_BATCH: u8 = 100;

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
pub(super) struct Span {
    pub(super) after: u64,
    pub(super) before: u64,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "typegen", derive(specta::Type))]
pub(crate) struct HistoryPageCursor {
    pub(crate) from: String,
    #[cfg_attr(feature = "typegen", specta(type = Option<String>))]
    pub(crate) stop_at: Option<OwnedEventId>,
    #[serde(default)]
    #[cfg_attr(feature = "typegen", specta(type = Option<specta_typescript::Number>))]
    through: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub(super) struct Scan {
    pub(super) span: Span,
    pub(super) frontier: u64,
    pub(super) cursor: HistoryPageCursor,
}

#[derive(Deserialize, Serialize)]
struct CheckedHead {
    event_id: Option<OwnedEventId>,
    through: u64,
}

#[derive(Deserialize, Serialize)]
struct Unreadable {
    ts: u64,
    session: Option<String>,
    attempted_index: Option<u32>,
}

#[derive(Default, Deserialize, Serialize)]
pub(super) struct HistoryProgress {
    covered: Vec<Span>,
    pub(super) scans: Vec<Scan>,
    unreadable: BTreeMap<OwnedEventId, Unreadable>,
    #[serde(default)]
    head: Option<CheckedHead>,
}

impl HistoryProgress {
    pub(super) fn missing(&self, requested: Span, floor: u64) -> Vec<Span> {
        if requested.after > requested.before {
            return Vec::new();
        }
        let mut missing = Vec::new();
        let mut before = requested.before;
        for span in self.covered.iter().rev() {
            let from = span.after.max(floor);
            if from > before || span.before < requested.after || from > span.before {
                continue;
            }
            if before > span.before {
                missing.push(Span {
                    after: span.before + 1,
                    before,
                });
            }
            if from <= requested.after {
                return missing;
            }
            before = from - 1;
        }
        if requested.after <= before {
            missing.push(Span {
                before,
                ..requested
            });
        }
        missing
    }

    pub(super) fn cover(&mut self, span: Span) {
        if span.after > span.before {
            return;
        }
        self.covered.push(span);
        self.covered.sort_unstable_by_key(|span| span.after);
        let mut covered: Vec<Span> = Vec::new();
        for span in std::mem::take(&mut self.covered) {
            if let Some(last) = covered.last_mut()
                && last.before.saturating_add(1) >= span.after
            {
                last.before = last.before.max(span.before);
                continue;
            }
            covered.push(span);
        }
        self.covered = covered;
    }

    pub(super) fn trim(&mut self, floor: u64) {
        self.covered.retain_mut(|span| {
            span.after = span.after.max(floor);
            span.before >= span.after
        });
        self.scans.retain(|scan| scan.frontier >= floor);
        self.unreadable.retain(|_, item| item.ts >= floor);
    }

    pub(super) fn for_backup(mut self) -> impl Iterator<Item = Self> {
        const PAGE: usize = 512;
        for item in self.unreadable.values_mut() {
            item.attempted_index = None;
        }
        let mut spans = self.covered.into_iter();
        let mut unreadable = self.unreadable.into_iter();
        std::iter::from_fn(move || {
            let covered = spans.by_ref().take(PAGE).collect();
            let unreadable = unreadable.by_ref().take(PAGE).collect();
            let part = Self {
                covered,
                unreadable,
                ..Self::default()
            };
            (!part.is_empty()).then_some(part)
        })
    }

    pub(super) fn is_empty(&self) -> bool {
        self.covered.is_empty() && self.scans.is_empty() && self.unreadable.is_empty()
    }

    pub(super) fn unreadable_in(&self, span: Span) -> bool {
        self.unreadable.values().any(|item| in_span(item.ts, span))
    }

    pub(super) fn crawl_boundary(
        &self,
        before: Option<u64>,
        floor: u64,
    ) -> Option<(u64, u64, Option<HistoryPageCursor>, bool)> {
        let before = before.or_else(|| self.head.as_ref().map(|head| head.through))?;
        let covered = self.covered.iter().find(|span| in_span(before, **span))?;
        let readable = !self.unreadable_in(Span {
            after: covered.after.max(floor),
            before,
        });
        if covered.after <= floor {
            return Some((before, floor, None, readable));
        }
        let frontier = covered.after - 1;
        let scan = self.scans.iter().find(|scan| scan.frontier == frontier)?;
        Some((before, frontier, Some(scan.cursor.clone()), readable))
    }
}

pub(super) fn history_key(room_id: &RoomId) -> String {
    format!("history:{room_id}")
}

pub(super) fn cleared_history_key(room_id: &RoomId) -> String {
    format!("history_cleared:{room_id}")
}

impl Store {
    pub(super) async fn resume_room_history(&self, room_id: &RoomId) -> Result<()> {
        self.rows(statement!(
            "DELETE FROM meta WHERE key = ?1",
            cleared_history_key(room_id)
        ))
        .await
        .map(drop)
    }

    pub(super) async fn cleared_history_rooms(&self) -> Result<BTreeMap<OwnedRoomId, u64>> {
        let rows = self.rows(statement!(
            "SELECT key, value FROM meta WHERE key >= 'history_cleared:' AND key < 'history_cleared;'"
        )).await?;
        Ok(rows
            .iter()
            .filter_map(|row| {
                let key = row.first()?.as_str()?;
                let room = OwnedRoomId::try_from(key.strip_prefix("history_cleared:")?).ok()?;
                let cutoff = serde_json::from_slice(row.get(1)?.as_blob()?).ok()?;
                Some((room, cutoff))
            })
            .collect())
    }

    pub(super) async fn load_history_progress(&self, room_id: &RoomId) -> Result<HistoryProgress> {
        let Some(bytes) = self.meta(&history_key(room_id)).await? else {
            return Ok(HistoryProgress::default());
        };
        serde_json::from_slice(&bytes).map_err(|error| SqlError(error.to_string()))
    }

    pub(super) async fn save_history_progress(
        &self,
        room_id: &RoomId,
        progress: &HistoryProgress,
    ) -> Result<()> {
        let bytes = serde_json::to_vec(progress).map_err(|error| SqlError(error.to_string()))?;
        self.run(vec![
            statement!("INSERT OR IGNORE INTO room (room_id, floor) VALUES (?1, 0)", room_id.as_str()),
            statement!("INSERT INTO meta (key, value) VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET value = excluded.value", history_key(room_id), bytes),
        ]).await.map(drop)
    }

    pub(super) async fn update_history_scan(
        &self,
        room_id: &RoomId,
        frontier: u64,
        next: Option<&str>,
    ) -> Result<()> {
        let mut history = self.load_history_progress(room_id).await?;
        history.scans.retain_mut(|scan| {
            if scan.frontier != frontier {
                return true;
            }
            let Some(next) = next else { return false };
            next.clone_into(&mut scan.cursor.from);
            true
        });
        self.save_history_progress(room_id, &history).await
    }

    pub(super) async fn merge_history_progress(
        &self,
        room_id: &RoomId,
        imported: HistoryProgress,
    ) -> Result<()> {
        let mut progress = self.load_history_progress(room_id).await?;
        for span in imported.covered {
            progress.cover(span);
        }
        let ids: Vec<_> = imported
            .unreadable
            .keys()
            .map(ToString::to_string)
            .collect();
        let classified = self.classified_among(room_id, &ids).await?;
        for (event_id, item) in imported.unreadable {
            if !classified.contains(&event_id) {
                progress.unreadable.entry(event_id).or_insert(item);
            }
        }
        progress.trim(self.floor(room_id).await?);
        self.save_history_progress(room_id, &progress).await
    }

    async fn history_documents(
        &self,
        room_id: &RoomId,
        span: Span,
        after: Option<&HistoryCacheCursor>,
    ) -> Result<Vec<Document>> {
        let limit = usize::from(HISTORY_BATCH) + 1;
        let rows = match after {
            Some(cursor) => {
                // Seek doc_by_age to this page, not the top of the original range.
                // Keep the timestamp inclusive; the tuple breaks ties within a millisecond.
                self.rows(statement!(
                    "SELECT json FROM doc WHERE room_id = ?1 AND state = 0
                 AND ts BETWEEN ?2 AND min(?3, ?4)
                 AND (ts, event_id) < (?4, ?5) ORDER BY ts DESC, event_id DESC LIMIT ?6",
                    room_id.as_str(),
                    span.after,
                    span.before.min(i64::MAX as u64),
                    cursor.timestamp,
                    cursor.event_id.as_str(),
                    limit
                ))
                .await?
            }
            None => {
                self.rows(statement!(
                    "SELECT json FROM doc WHERE room_id = ?1 AND state = 0 AND ts BETWEEN ?2 AND ?3
                 ORDER BY ts DESC, event_id DESC LIMIT ?4",
                    room_id.as_str(),
                    span.after,
                    span.before.min(i64::MAX as u64),
                    limit
                ))
                .await?
            }
        };
        Ok(rows
            .iter()
            .filter_map(|row| super::store::decode(row.first()?.as_blob()?))
            .collect())
    }
}

#[derive(Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "typegen", derive(specta::Type))]
pub(crate) struct HistoryCacheCursor {
    #[cfg_attr(feature = "typegen", specta(type = specta_typescript::Number))]
    timestamp: u64,
    #[cfg_attr(feature = "typegen", specta(type = String))]
    event_id: OwnedEventId,
}

#[derive(Debug, Default, Serialize)]
#[cfg_attr(feature = "typegen", derive(specta::Type), specta(inline))]
pub struct HistoryCacheOk {
    items: Vec<TimelineItemView>,
    cursor: Option<HistoryCacheCursor>,
    /// The first page reports whether the requested range contains unreadable events.
    has_undecryptable_events: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "typegen", specta(optional, type = Option<specta_typescript::Number>))]
    clear_cutoff: Option<u64>,
    #[cfg_attr(feature = "typegen", specta(optional))]
    session_only: bool,
}

impl SignedIn {
    async fn history_store(&self) -> std::result::Result<(Store, bool), RpcError> {
        for _ in 0..INGEST_WAIT_ATTEMPTS {
            let store = self.search_store().await;
            if store
                .ensure_durable()
                .await
                .or_failed(self.core(), "history_cache")?
            {
                return Ok((store, false));
            }
            #[cfg(target_family = "wasm")]
            if store.session_only() {
                return Ok((store, true));
            }
            matrix_sdk::sleep::sleep(INGEST_WAIT).await;
        }
        Err(self.core().rpc_error(
            "history_cache",
            &SqlError("The account's search index is unavailable".to_owned()),
        ))
    }

    pub(crate) async fn cached_history(
        &self,
        room_id: &OwnedRoomId,
        after: Option<u64>,
        before: Option<u64>,
        cursor: Option<HistoryCacheCursor>,
    ) -> std::result::Result<HistoryCacheOk, RpcError> {
        let room = self.room(room_id)?;
        let (store, session_only) = self.history_store().await?;
        let span = Span {
            after: after.unwrap_or(0),
            before: before.unwrap_or(u64::MAX),
        };
        if span.after > span.before || span.after > (i64::MAX as u64) {
            return Ok(HistoryCacheOk {
                session_only,
                ..HistoryCacheOk::default()
            });
        }
        let has_undecryptable_events = match cursor {
            None => store
                .load_history_progress(room_id)
                .await
                .or_failed(self.core(), "history_cache")?
                .unreadable_in(span),
            Some(_) => false,
        };
        let mut documents = store
            .history_documents(room_id, span, cursor.as_ref())
            .await
            .or_failed(self.core(), "history_cache")?;
        let more = documents.len() > usize::from(HISTORY_BATCH);
        documents.truncate(usize::from(HISTORY_BATCH));
        let cursor = documents
            .last()
            .filter(|_| more)
            .map(|document| HistoryCacheCursor {
                timestamp: document.origin_server_ts,
                event_id: document.event_id.clone(),
            });
        Ok(HistoryCacheOk {
            items: record_views(&room, documents).await,
            cursor,
            has_undecryptable_events,
            clear_cutoff: self.state().search_crawl.lock().history_cleared_at(room_id),
            session_only,
        })
    }

    pub(crate) async fn clear_cached_history(
        &self,
        room_id: &OwnedRoomId,
    ) -> std::result::Result<(), RpcError> {
        self.room(room_id)?;
        let _scan = self.state().history_scan.lock().await;
        self.history_store().await?;
        let index = self.state().search_index.lock().await;
        let cleared_at = crate::now_ms();
        index
            .store()
            .clear_room_history(room_id, cleared_at)
            .await
            .or_failed(self.core(), "history_clear")?;
        self.state()
            .search_crawl
            .lock()
            .clear_history(room_id, cleared_at);
        drop(index);
        self.save_changed_checkpoints().await;
        self.forget_shared_room(room_id).await;
        Ok(())
    }

    #[expect(
        clippy::too_many_lines,
        reason = "classifies, indexes and projects one Matrix page"
    )]
    async fn ingest_history(
        &self,
        room: &matrix_sdk::Room,
        span: Span,
        mut events: Vec<TimelineEvent>,
        progress: &mut HistoryProgress,
    ) -> std::result::Result<(Vec<TimelineItemView>, Vec<OwnedEventId>, bool), RpcError> {
        let room_id = room.room_id().to_owned();
        let client = room.client();
        let event_cache = client.event_cache().ok_or(RpcCode::Unavailable)?;
        let (cache, _drop_handles) = event_cache
            .room(&room_id)
            .await
            .or_failed(self.core(), "history_cache")?;
        let rules = room.clone_info().room_version_rules_or_default().redaction;
        let bans = ban::bans_in(&events);
        let mut affected = BTreeSet::new();
        let mut removed = BTreeSet::new();
        let mut unreadable = false;
        let push = room.push_context().await.ok().flatten();
        let mut replacements = Vec::new();
        for event in &events {
            let Some(event_id) = event.event_id() else {
                continue;
            };
            let relevant = event
                .timestamp()
                .is_some_and(|ts| in_span(u64::from(ts.0), span));
            if is_redacted(event) {
                removed.insert(event_id.to_owned());
                progress.unreadable.remove(event_id);
                continue;
            }
            if let Some(target) = redaction_target(event, &rules) {
                removed.insert(target);
                continue;
            }
            if event.kind.is_utd() {
                if let Some(ts) = event.timestamp() {
                    progress
                        .unreadable
                        .entry(event_id.to_owned())
                        .or_insert_with(|| Unreadable {
                            ts: u64::from(ts.0),
                            session: event
                                .raw()
                                .get_field::<Value>("content")
                                .ok()
                                .flatten()
                                .and_then(|content| {
                                    content
                                        .get("session_id")
                                        .and_then(Value::as_str)
                                        .map(str::to_owned)
                                }),
                            attempted_index: None,
                        });
                    unreadable |= relevant;
                }
                continue;
            }
            progress.unreadable.remove(event_id);
            if let Some(target) = crate::messages::replaced_event(event) {
                affected.insert(target);
                continue;
            }
            if relevant {
                affected.insert(event_id.to_owned());
            }
            // The index already reads plaintext bundled edits.
            if let Some(edit) = bundled_history_edit(room, event, push.as_ref(), true).await {
                replacements.push(edit);
            }
        }
        events.reverse();
        events.extend(replacements);
        let index = self.state().search_index.lock().await;
        for target in std::mem::take(&mut removed) {
            progress.unreadable.remove(&target);
            let mut tx = index
                .store()
                .room(&room_id)
                .await
                .or_failed(self.core(), "history_cache")?;
            if let Some(edited) = tx
                .edit_target(&target)
                .await
                .or_failed(self.core(), "history_cache")?
            {
                affected.insert(edited);
                continue;
            }
            removed.insert(target);
        }
        index
            .ingest_with(&room_id, events, &cache, &rules, true)
            .await
            .or_failed(self.core(), "history_index")?;
        drop(index);
        self.settle_bans(room, bans).await;
        self.refetch_unedited(room, &cache, &rules).await;
        let index = self.state().search_index.lock().await;
        let mut items = Vec::new();
        if !affected.is_empty() {
            let mut tx = index
                .store()
                .room(&room_id)
                .await
                .or_failed(self.core(), "history_cache")?;
            for id in affected {
                let Some(document) = tx
                    .document(&id)
                    .await
                    .or_failed(self.core(), "history_cache")?
                else {
                    continue;
                };
                if !document.state && in_span(document.origin_server_ts, span) {
                    items.push(document);
                }
            }
        }
        drop(index);
        Ok((
            record_views(room, items).await,
            removed.into_iter().collect(),
            unreadable,
        ))
    }
}

async fn bundled_history_edit(
    room: &matrix_sdk::Room,
    event: &TimelineEvent,
    push: Option<&PushContext>,
    encrypted_only: bool,
) -> Option<TimelineEvent> {
    let unsigned = event.raw().get_field::<Raw<Value>>("unsigned").ok()??;
    let relations = unsigned.get_field::<Raw<Value>>("m.relations").ok()??;
    let edit = relations
        .get_field::<Raw<AnySyncTimelineEvent>>("m.replace")
        .ok()??;
    let edit = match edit.get_field::<String>("type").ok()??.as_str() {
        "m.room.encrypted" => room
            .decrypt_event(&edit.cast_unchecked(), push)
            .await
            .ok()?,
        _ if encrypted_only => return None,
        _ => TimelineEvent::from_plaintext(edit),
    };
    crate::messages::latest_valid_replacement(event, std::slice::from_ref(&edit))?;
    Some(edit)
}

fn redaction_target(event: &TimelineEvent, rules: &RedactionRules) -> Option<OwnedEventId> {
    let AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::RoomRedaction(redaction)) =
        event.raw().deserialize().ok()?
    else {
        return None;
    };
    redacted_event_id(&redaction, rules)
}

pub(super) const fn in_span(ts: u64, span: Span) -> bool {
    ts >= span.after && ts <= span.before
}

async fn record_views(room: &matrix_sdk::Room, documents: Vec<Document>) -> Vec<TimelineItemView> {
    let users: BTreeSet<_> = documents.iter().map(|document| &document.sender).collect();
    let names: BTreeMap<_, _> =
        futures_util::future::join_all(users.into_iter().map(|sender| async move {
            let member = room.get_member_no_sync(sender).await.ok().flatten()?;
            Some((sender.clone(), member.display_name()?.to_owned()))
        }))
        .await
        .into_iter()
        .flatten()
        .collect();
    documents
        .into_iter()
        .map(|document| {
            let sender_name = names.get(&document.sender).cloned();
            record_view(document, sender_name)
        })
        .collect()
}

#[expect(
    clippy::too_many_lines,
    reason = "enumerates gallery and timeline fields"
)]
fn record_view(document: Document, sender_name: Option<String>) -> TimelineItemView {
    let is_file =
        document.carries(SearchAttachment::File) || document.carries(SearchAttachment::Audio);
    let is_image = document.carries(SearchAttachment::Image);
    let is_video = document.carries(SearchAttachment::Video);
    let gallery_position = document.media.first().and_then(|(index, _)| *index);
    let content = match (document.sticker, gallery_position) {
        (Some(sticker), _) => TimelineItemContentView::Sticker {
            body: document.body,
            source: sticker.source,
            mime: sticker.mime,
            width: sticker.width,
            height: sticker.height,
        },
        (None, Some(_)) => TimelineItemContentView::Gallery {
            body: document.body,
            html: String::new(),
            items: document
                .media
                .into_iter()
                .filter_map(|(_, media)| match media {
                    RoomAttachmentContentView::Image {
                        filename,
                        source,
                        mime,
                        width,
                        height,
                        blurhash,
                        thumbnail,
                        spoiler,
                    } => Some(GalleryItemView::Image {
                        filename,
                        caption: None,
                        source,
                        mime,
                        width,
                        height,
                        size: None,
                        blurhash,
                        thumbnail,
                        spoiler,
                    }),
                    RoomAttachmentContentView::Video {
                        filename,
                        source,
                        mime,
                        width,
                        height,
                        blurhash,
                        thumbnail,
                        spoiler,
                    } => Some(GalleryItemView::Video {
                        filename,
                        caption: None,
                        source,
                        mime,
                        width,
                        height,
                        blurhash,
                        thumbnail,
                        spoiler,
                    }),
                    RoomAttachmentContentView::File {
                        filename,
                        source,
                        mime,
                        size,
                    } => Some(GalleryItemView::File {
                        filename,
                        caption: None,
                        source,
                        mime,
                        size,
                    }),
                    RoomAttachmentContentView::Link { .. } => None,
                })
                .collect(),
        },
        (None, None) => record_content(
            document.body,
            document.media.into_iter().next().map(|(_, media)| media),
            (is_image, is_video, is_file),
            document.edited_at.is_some(),
        ),
    };
    TimelineItemView {
        id: document.event_id.to_string(),
        row: TimelineRowKind::Message,
        forwardable: false,
        redactable: false,
        visibility: TimelineVisibility::Always,
        event_id: Some(document.event_id),
        transaction_id: None,
        send_state: None,
        sender: Some(document.sender),
        sender_name,
        sender_avatar: None,
        timestamp: document.origin_server_ts,
        content,
        in_reply_to: None,
        thread_root: None,
        thread_summary: None,
        reactions: Vec::new(),
        is_own: false,
        read_by: Vec::new(),
        read_timestamps: BTreeMap::new(),
        per_message_profile: None,
        bundled_link_previews: Vec::new(),
        link_previews_removed: None,
        mention: MentionView::None,
        forwarded: None,
        forum_title: None,
        shield: None,
        shared_by: None,
        redacted_on_ban: None,
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "enumerates stored media and legacy placeholders"
)]
fn record_content(
    body: String,
    media: Option<RoomAttachmentContentView>,
    (is_image, is_video, is_file): (bool, bool, bool),
    edited: bool,
) -> TimelineItemContentView {
    match media {
        Some(RoomAttachmentContentView::Image {
            filename,
            source,
            mime,
            width,
            height,
            blurhash,
            thumbnail,
            spoiler,
        }) => TimelineItemContentView::Image {
            filename,
            caption: Some(body),
            html: None,
            source,
            external_url: None,
            mime,
            width,
            height,
            size: None,
            blurhash,
            thumbnail,
            spoiler,
            animated: None,
        },
        Some(RoomAttachmentContentView::Video {
            filename,
            source,
            mime,
            width,
            height,
            blurhash,
            thumbnail,
            spoiler,
        }) => TimelineItemContentView::Video {
            filename,
            caption: Some(body),
            html: None,
            source,
            external_url: None,
            mime,
            width,
            height,
            blurhash,
            thumbnail,
            spoiler,
            playback: None,
        },
        Some(RoomAttachmentContentView::File {
            filename,
            source,
            mime,
            size,
        }) => TimelineItemContentView::File {
            filename,
            caption: Some(body),
            html: None,
            source,
            external_url: None,
            mime,
            size,
        },
        _ if is_image => TimelineItemContentView::Image {
            filename: body,
            caption: None,
            html: None,
            source: String::new(),
            external_url: None,
            mime: None,
            width: None,
            height: None,
            size: None,
            blurhash: None,
            thumbnail: None,
            spoiler: None,
            animated: None,
        },
        _ if is_video => TimelineItemContentView::Video {
            filename: body,
            caption: None,
            html: None,
            source: String::new(),
            external_url: None,
            mime: None,
            width: None,
            height: None,
            blurhash: None,
            thumbnail: None,
            spoiler: None,
            playback: None,
        },
        _ if is_file => TimelineItemContentView::File {
            filename: body,
            caption: None,
            html: None,
            source: String::new(),
            external_url: None,
            mime: None,
            size: None,
        },
        _ => TimelineItemContentView::Message {
            body,
            html: String::new(),
            msgtype: MessageKind::default(),
            edited,
            jumbo: None,
        },
    }
}

#[derive(Debug, Default, Serialize)]
#[cfg_attr(feature = "typegen", derive(specta::Type), specta(inline))]
pub struct HistoryPageOk {
    items: Vec<TimelineItemView>,
    cursor: Option<HistoryPageCursor>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    #[cfg_attr(feature = "typegen", specta(optional, type = Vec<String>))]
    removed: Vec<OwnedEventId>,
    has_undecryptable_events: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    #[cfg_attr(feature = "typegen", specta(optional, type = bool))]
    remaining_undecryptable_events: Option<bool>,
}

impl SignedIn {
    pub(crate) async fn read_server_history(
        &self,
        room_id: &OwnedRoomId,
        after: Option<u64>,
        before: Option<u64>,
        cursor: Option<HistoryPageCursor>,
    ) -> std::result::Result<HistoryPageOk, RpcError> {
        let room = self.room(room_id)?;
        let now = crate::now_ms();
        let span = Span {
            after: after.unwrap_or(0),
            before: cursor
                .as_ref()
                .and_then(|cursor| cursor.through)
                .or(before)
                .unwrap_or(now)
                .min(now),
        };
        if span.after > span.before {
            return Ok(HistoryPageOk::default());
        }
        let start = match cursor {
            Some(cursor) => Some((Some(cursor.from), cursor.stop_at)),
            None => {
                self.history_page_start(&room, span, span.before == now)
                    .await?
            }
        };
        let Some((from, stop_at)) = start else {
            return Ok(HistoryPageOk::default());
        };
        let mut options = MessagesOptions::backward().from(from.as_deref());
        options.limit = UInt::from(HISTORY_BATCH);
        let messages = room
            .messages(options)
            .await
            .or_failed(self.core(), "history_page")?;
        let reached_start = stop_at.as_deref().is_some_and(|stop_at| {
            messages
                .chunk
                .iter()
                .any(|event| event.event_id() == Some(stop_at))
        });
        let cursor = messages
            .end
            .filter(|_| !reached_start)
            .map(|from| HistoryPageCursor {
                from,
                stop_at,
                through: Some(span.before),
            });

        let rules = room.clone_info().room_version_rules_or_default().redaction;
        let removed: BTreeSet<_> = messages
            .chunk
            .iter()
            .filter_map(|event| {
                if is_redacted(event) {
                    return event.event_id().map(ToOwned::to_owned);
                }
                redaction_target(event, &rules)
            })
            .collect();
        let push = room.push_context().await.ok().flatten();
        let mut has_undecryptable_events = false;
        let candidates = messages.chunk.into_iter().filter(|event| {
            if !event
                .timestamp()
                .is_some_and(|ts| in_span(u64::from(ts.0), span))
                || event.event_id().is_some_and(|id| removed.contains(id))
            {
                return false;
            }
            if event.kind.is_utd() {
                has_undecryptable_events = true;
                return false;
            }
            matches!(
                event
                    .raw()
                    .get_field::<String>("type")
                    .ok()
                    .flatten()
                    .as_deref(),
                Some("m.room.message" | "m.sticker")
            ) && crate::messages::replaced_event(event).is_none()
        });
        let (room, push) = (&room, push.as_ref());
        let items = futures_util::future::join_all(candidates.map(|event| async move {
            let latest = bundled_history_edit(room, &event, push, false).await;
            crate::view::standalone_item(self, room, event, latest, push).await
        }))
        .await
        .into_iter()
        .flatten()
        .collect();
        Ok(HistoryPageOk {
            items,
            cursor,
            removed: removed.into_iter().collect(),
            has_undecryptable_events,
            ..HistoryPageOk::default()
        })
    }

    #[expect(
        clippy::too_many_lines,
        reason = "keeps a single locked read, fetch and checkpoint sequence together"
    )]
    pub(crate) async fn extend_cached_history(
        &self,
        room_id: &OwnedRoomId,
        after: Option<u64>,
        before: Option<u64>,
        cursor: Option<HistoryPageCursor>,
    ) -> std::result::Result<HistoryPageOk, RpcError> {
        let room = self.room(room_id)?;
        let _scan = self.state().history_scan.lock().await;
        let (store, _) = self.history_store().await?;
        let floor = store
            .floor(room_id)
            .await
            .or_failed(self.core(), "history_cache")?;
        let mut progress = store
            .load_history_progress(room_id)
            .await
            .or_failed(self.core(), "history_cache")?;
        progress.trim(floor);
        let now = crate::now_ms();
        let from_latest = before.is_none_or(|before| before >= now);
        let through = match cursor.as_ref().and_then(|cursor| cursor.through) {
            Some(through) => through.min(now),
            None if from_latest => {
                let latest = room.latest_event().event_id();
                let previous = progress
                    .head
                    .as_ref()
                    .filter(|head| latest.is_none() || latest == head.event_id)
                    .map(|head| head.through);
                previous.unwrap_or_else(|| {
                    progress.head = Some(CheckedHead {
                        event_id: latest,
                        through: now,
                    });
                    now
                })
            }
            None => before.unwrap_or(now),
        };
        let requested = Span {
            after: after.unwrap_or(0),
            before: through,
        };
        if requested.after > requested.before {
            return Ok(HistoryPageOk::default());
        }
        let cleared_at = self.state().search_crawl.lock().history_cleared_at(room_id);
        if cleared_at.is_some_and(|cleared_at| requested.after <= cleared_at) {
            let index = self.state().search_index.lock().await;
            index
                .store()
                .resume_room_history(room_id)
                .await
                .or_failed(self.core(), "history_cache")?;
            self.state().search_crawl.lock().resume_history(room_id);
        }
        let mut recovered = Vec::new();
        let mut removed = Vec::new();
        if cursor.is_none() && progress.unreadable_in(requested) {
            let events = self
                .retry_unreadable(&room, &store, requested, &mut progress)
                .await;
            if !events.is_empty() {
                (recovered, removed, _) = self
                    .ingest_history(&room, requested, events, &mut progress)
                    .await?;
            }
            store
                .save_history_progress(room_id, &progress)
                .await
                .or_failed(self.core(), "history_cache")?;
        }
        let mut coverage = HistoryProgress {
            covered: progress.covered.clone(),
            ..HistoryProgress::default()
        };
        let (indexed, indexed_resume) = {
            let crawl = self.state().search_crawl.lock();
            (
                crawl.history_coverage(room_id),
                crawl.history_resume(room_id),
            )
        };
        for span in indexed {
            coverage.cover(span);
        }
        let missing = coverage.missing(requested, floor);
        let Some(&span) = missing.first() else {
            return Ok(HistoryPageOk {
                items: recovered,
                removed,
                has_undecryptable_events: progress.unreadable_in(requested),
                remaining_undecryptable_events: Some(progress.unreadable_in(requested)),
                cursor: None,
            });
        };
        let saved_scan = progress
            .scans
            .iter()
            .enumerate()
            .find(|(_, checkpoint)| checkpoint.frontier == span.before);
        let resume = saved_scan.map(|(index, _)| index);
        // A direct user request may refill history that the background disk budget evicted.
        if span.after < floor {
            store
                .set_floor(room_id, span.after)
                .await
                .or_failed(self.core(), "history_cache")?;
        }
        let indexed_resume = indexed_resume.filter(|(frontier, _)| *frontier == span.before);
        let uses_indexed_resume = resume.is_none() && indexed_resume.is_some();
        let start = match (saved_scan, indexed_resume) {
            (Some((_, checkpoint)), _) => {
                let stop_at = if checkpoint.span.after == span.after {
                    checkpoint.cursor.stop_at.clone()
                } else {
                    self.history_stop(&room, span.after).await?
                };
                Some((Some(checkpoint.cursor.from.clone()), stop_at))
            }
            (None, Some((_, token))) => {
                Some((Some(token), self.history_stop(&room, span.after).await?))
            }
            (None, None) => {
                self.history_page_start(&room, span, from_latest && span.before == requested.before)
                    .await?
            }
        };
        let Some((from, stop_at)) = start else {
            progress.cover(span);
            store
                .save_history_progress(room_id, &progress)
                .await
                .or_failed(self.core(), "history_cache")?;
            return Ok(HistoryPageOk {
                cursor: next_gap(&missing, through),
                items: recovered,
                removed,
                remaining_undecryptable_events: Some(progress.unreadable_in(requested)),
                ..HistoryPageOk::default()
            });
        };
        let mut options = MessagesOptions::backward().from(from.as_deref());
        options.limit = UInt::from(HISTORY_BATCH);
        if stop_at.is_none() {
            options.filter.not_types = vec!["m.reaction".to_owned()];
        }
        let messages = room.messages(options).await;
        if (resume.is_some() || uses_indexed_resume)
            && let Err(error) = &messages
            && error
                .as_client_api_error()
                .is_some_and(|error| error.status_code.as_u16() == 400)
        {
            if let Some(scan_index) = resume {
                progress.scans.remove(scan_index);
                store
                    .save_history_progress(room_id, &progress)
                    .await
                    .or_failed(self.core(), "history_cache")?;
            }
            if uses_indexed_resume {
                self.state()
                    .search_crawl
                    .lock()
                    .reject_history_resume(room_id);
                self.save_changed_checkpoints().await;
            }
            return Ok(HistoryPageOk {
                cursor: Some(gap_cursor(span, through)),
                items: recovered,
                removed,
                remaining_undecryptable_events: Some(progress.unreadable_in(requested)),
                ..HistoryPageOk::default()
            });
        }
        let messages = messages.or_failed(self.core(), "history_page")?;
        let reached_start = stop_at.as_deref().is_some_and(|stop_at| {
            messages
                .chunk
                .iter()
                .any(|event| event.event_id() == Some(stop_at))
        });
        let exhausted = messages.end.is_none();
        let next = messages
            .end
            .filter(|end| !reached_start || Some(end) != from.as_ref());
        if next.is_some() && next == from {
            return Err(self.core().rpc_error(
                "history_page",
                &SqlError("Matrix history pagination did not advance".to_owned()),
            ));
        }
        let minimum = messages
            .chunk
            .iter()
            .filter_map(TimelineEvent::timestamp)
            .map(|ts| u64::from(ts.0))
            .min()
            .unwrap_or(span.before);
        let lower = if reached_start { 0 } else { span.after };
        let frontier = minimum.clamp(lower, span.before);
        let (items, deleted, unreadable) = self
            .ingest_history(&room, requested, messages.chunk, &mut progress)
            .await?;
        recovered.extend(items);
        removed.extend(deleted);
        if let Some(scan_index) = resume {
            progress.scans.remove(scan_index);
        }
        let cursor = if let Some(from) = next {
            if frontier < span.before {
                progress.cover(Span {
                    after: frontier + 1,
                    before: span.before,
                });
            }
            let cursor = HistoryPageCursor {
                from,
                stop_at,
                through: Some(through),
            };
            progress.scans.retain(|scan| scan.frontier != frontier);
            progress.scans.push(Scan {
                span,
                frontier,
                cursor: cursor.clone(),
            });
            if reached_start {
                progress.cover(span);
            }
            (!reached_start)
                .then_some(cursor)
                .or_else(|| next_gap(&missing, through))
        } else {
            let after = if exhausted { 0 } else { span.after };
            progress.cover(Span { after, ..span });
            next_gap(&missing, through)
        };
        store
            .save_history_progress(room_id, &progress)
            .await
            .or_failed(self.core(), "history_cache")?;
        Ok(HistoryPageOk {
            items: recovered,
            cursor,
            removed,
            has_undecryptable_events: unreadable,
            remaining_undecryptable_events: Some(progress.unreadable_in(requested)),
        })
    }

    async fn retry_unreadable(
        &self,
        room: &matrix_sdk::Room,
        store: &Store,
        requested: Span,
        progress: &mut HistoryProgress,
    ) -> Vec<TimelineEvent> {
        let Ok(base) = self.base_client().await else {
            return Vec::new();
        };
        let machine = base.olm_machine().await;
        let Some(machine) = machine.as_ref() else {
            return Vec::new();
        };
        let mut keys = BTreeMap::new();
        let mut recovered = Vec::new();
        let mut classified = BTreeSet::new();
        for (event_id, item) in &mut progress.unreadable {
            if !in_span(item.ts, requested) {
                continue;
            }
            if store
                .is_classified(room.room_id(), event_id.as_str())
                .await
                .unwrap_or(false)
            {
                classified.insert(event_id.clone());
                continue;
            }
            let Some(session) = &item.session else {
                continue;
            };
            let index = match keys.entry(session.as_str()) {
                std::collections::btree_map::Entry::Occupied(entry) => *entry.get(),
                std::collections::btree_map::Entry::Vacant(entry) => *entry.insert(
                    machine
                        .store()
                        .get_inbound_group_session(room.room_id(), session)
                        .await
                        .ok()
                        .flatten()
                        .map(|key| key.first_known_index()),
                ),
            };
            let Some(index) = index else {
                continue;
            };
            if item
                .attempted_index
                .is_some_and(|attempted| attempted <= index)
            {
                continue;
            }
            let Ok(event) = room.load_or_fetch_event(event_id, None).await else {
                continue;
            };
            if event.kind.is_utd() {
                match room
                    .decrypt_event(event.raw().cast_ref_unchecked(), None)
                    .await
                {
                    Ok(decrypted) if !decrypted.kind.is_utd() => recovered.push(decrypted),
                    _ => item.attempted_index = Some(index),
                }
                continue;
            }
            recovered.push(event);
        }
        for event_id in classified {
            progress.unreadable.remove(&event_id);
        }
        recovered
    }

    async fn history_page_start(
        &self,
        room: &matrix_sdk::Room,
        span: Span,
        from_latest: bool,
    ) -> std::result::Result<Option<(Option<String>, Option<OwnedEventId>)>, RpcError> {
        // The first event above the upper bound lets the page include all events exactly on it.
        let anchor = if from_latest {
            None
        } else {
            history_anchor(
                self,
                room.room_id(),
                span.before.saturating_add(1),
                Direction::Forward,
            )
            .await?
        };
        let from = if let Some(anchor) = anchor {
            let context = room
                .event_with_context(&anchor, false, UInt::MIN, None)
                .await
                .or_failed(self.core(), "history_context")?;
            let Some(from) = context.prev_batch_token else {
                return Ok(None);
            };
            Some(from)
        } else {
            None
        };
        let stop_at = self.history_stop(room, span.after).await?;
        Ok(Some((from, stop_at)))
    }

    async fn history_stop(
        &self,
        room: &matrix_sdk::Room,
        after: u64,
    ) -> std::result::Result<Option<OwnedEventId>, RpcError> {
        if after == 0 {
            return Ok(None);
        }
        history_anchor(self, room.room_id(), after - 1, Direction::Backward).await
    }
}

fn gap_cursor(span: Span, through: u64) -> HistoryPageCursor {
    HistoryPageCursor {
        from: format!("gap:{}:{}", span.after, span.before),
        stop_at: None,
        through: Some(through),
    }
}

fn next_gap(missing: &[Span], through: u64) -> Option<HistoryPageCursor> {
    missing.get(1).map(|span| gap_cursor(*span, through))
}

#[cfg(test)]
#[path = "history_tests.rs"]
mod tests;
