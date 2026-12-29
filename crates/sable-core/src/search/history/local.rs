//! A bounded walk over local history across joined rooms. Never fetch media from the network.
use std::collections::BTreeMap;

use matrix_sdk::RoomState;
use matrix_sdk::ruma::{OwnedEventId, OwnedRoomId, OwnedUserId};
use sable_sql::statement;
use serde::{Deserialize, Serialize};

use super::HISTORY_BATCH;
use crate::attachments::link_urls;
use crate::protocol::{RoomAttachmentKind, RpcError, SearchAttachment};
use crate::search::{
    document::Document,
    store::{self, Store},
};
use crate::{ResultExt, SignedIn};

#[derive(Debug, Deserialize, Serialize)]
#[cfg_attr(feature = "typegen", derive(specta::Type))]
pub(crate) struct LocalHistoryCursor {
    #[cfg_attr(feature = "typegen", specta(type = specta_typescript::Number))]
    timestamp: u64,
    #[cfg_attr(feature = "typegen", specta(type = specta_typescript::Number))]
    id: u64,
}

#[derive(Debug, Default, Deserialize)]
#[cfg_attr(feature = "typegen", derive(specta::Type))]
pub(crate) struct LocalHistoryFilter {
    pub(super) query: String,
    pub(super) sender: String,
    pub(super) kind: Option<RoomAttachmentKind>,
    #[serde(default)]
    pub(super) search_text_attachments: bool,
}

#[derive(Debug, Copy, Clone, PartialEq, Eq, Serialize)]
#[cfg_attr(feature = "typegen", derive(specta::Type))]
#[serde(rename_all = "snake_case")]
enum LocalHistoryKind {
    Message,
    Image,
    Video,
    File,
}

impl LocalHistoryKind {
    fn of(doc: &Document) -> Self {
        if doc.sticker.is_some() || doc.carries(SearchAttachment::Image) {
            Self::Image
        } else if doc.carries(SearchAttachment::Video) {
            Self::Video
        } else if doc.carries(SearchAttachment::File) || doc.carries(SearchAttachment::Audio) {
            Self::File
        } else {
            Self::Message
        }
    }
}

/// No attachment payloads or timeline decorations cross from the worker into the preview.
#[derive(Debug, Serialize)]
#[cfg_attr(feature = "typegen", derive(specta::Type))]
pub(super) struct LocalHistoryItem {
    #[cfg_attr(feature = "typegen", specta(type = String))]
    pub(super) room_id: OwnedRoomId,
    #[cfg_attr(feature = "typegen", specta(type = String))]
    pub(super) event_id: OwnedEventId,
    #[cfg_attr(feature = "typegen", specta(type = specta_typescript::Number))]
    timestamp: u64,
    #[cfg_attr(feature = "typegen", specta(type = String))]
    sender: OwnedUserId,
    sender_name: Option<String>,
    kind: LocalHistoryKind,
    body: String,
    links: Vec<String>,
    pub(super) attachment: Option<super::attachments::HistoryAttachment>,
}

#[derive(Debug, Default, Serialize)]
#[cfg_attr(feature = "typegen", derive(specta::Type), specta(inline))]
pub struct LocalHistoryOk {
    pub(super) items: Vec<LocalHistoryItem>,
    pub(super) cursor: Option<LocalHistoryCursor>,
    session_only: bool,
}

impl Store {
    async fn local_history_page(
        &self,
        after: u64,
        before: u64,
        cursor: Option<LocalHistoryCursor>,
        needle: &str,
        exact_sender: &str,
        search_text_attachments: bool,
    ) -> store::Result<(
        Vec<(u64, OwnedRoomId, Document)>,
        Option<LocalHistoryCursor>,
    )> {
        let limit = usize::from(HISTORY_BATCH);
        let (ts, id) = cursor.map_or((before, i64::MAX as u64), |c| {
            (c.timestamp.min(i64::MAX as u64), c.id.min(i64::MAX as u64))
        });
        if after > before.min(ts) {
            return Ok((Vec::new(), None));
        }
        // document_json writes uncased letters and digits verbatim.
        // A hit can be in metadata, so the decoded body still decides the match.
        let literal = needle
            .split(|c: char| !c.is_alphanumeric() || c.is_lowercase() || c.is_uppercase())
            .max_by_key(|part| part.len())
            .unwrap_or_default();
        // Keep every (ts, id) for the cursor, even on an entirely filtered page.
        let rows = self
            .rows(statement!(
                "SELECT ts, id, room_id,
                        CASE WHEN (?6 = '' OR sender = ?6)
                             AND (?7 = x'' OR instr(json, ?7)
                                  OR (?8 AND attachment = 1 AND instr(json, '\"kind\":\"file\"')))
                             THEN json END
                 FROM doc WHERE state = 0 AND ts BETWEEN ?1 AND ?2
                 AND (ts, id) < (?3, ?4) ORDER BY ts DESC, id DESC LIMIT ?5",
                after,
                before.min(ts),
                ts,
                id,
                limit + 1,
                exact_sender,
                literal.as_bytes().to_vec(),
                search_text_attachments
            ))
            .await?;
        let cursor = rows
            .get(limit - 1)
            .filter(|_| rows.len() > limit)
            .and_then(|row| {
                Some(LocalHistoryCursor {
                    timestamp: row.first()?.as_u64()?,
                    id: row.get(1)?.as_u64()?,
                })
            });
        let documents = rows
            .iter()
            .take(limit)
            .filter_map(|row| {
                let doc = store::decode(row.get(3)?.as_blob()?)?;
                if !(doc.folded.contains(needle)
                    || search_text_attachments && doc.carries(SearchAttachment::File))
                {
                    return None;
                }
                let room_id = OwnedRoomId::try_from(row.get(2)?.as_str()?).ok()?;
                Some((row.get(1)?.as_u64()?, room_id, doc))
            })
            .collect();
        Ok((documents, cursor))
    }
}

impl SignedIn {
    pub(crate) async fn local_history(
        &self,
        after: Option<u64>,
        before: Option<u64>,
        cursor: Option<LocalHistoryCursor>,
        filter: &LocalHistoryFilter,
    ) -> Result<LocalHistoryOk, RpcError> {
        let (store, session_only) = self.history_store().await?;
        let needle = filter.query.trim().to_lowercase();
        let search_text_attachments = filter.search_text_attachments && !needle.is_empty();
        let exact_sender = filter.sender.trim().parse::<OwnedUserId>().ok();
        let (documents, cursor) = store
            .local_history_page(
                after.unwrap_or(0),
                before.unwrap_or(i64::MAX as u64).min(i64::MAX as u64),
                cursor,
                &needle,
                exact_sender.as_ref().map_or("", |user| user.as_str()),
                search_text_attachments,
            )
            .await
            .or_failed(self.core(), "history_cache")?;
        if documents.is_empty() {
            return Ok(LocalHistoryOk {
                items: Vec::new(),
                cursor,
                session_only,
            });
        }
        let sender = filter.sender.trim().to_lowercase();
        let ignored = self.ignored_senders().await;
        let mut names = BTreeMap::new();
        let mut items = Vec::new();
        for (id, room_id, doc) in documents {
            if ignored.contains(&doc.sender) {
                continue;
            }
            let kind = LocalHistoryKind::of(&doc);
            if matches!(filter.kind, Some(RoomAttachmentKind::Media))
                && !matches!(kind, LocalHistoryKind::Image | LocalHistoryKind::Video)
                || matches!(filter.kind, Some(RoomAttachmentKind::File))
                    && kind != LocalHistoryKind::File
            {
                continue;
            }
            let links = if doc.folded.contains("http") {
                link_urls(&doc.body)
            } else {
                Vec::new()
            };
            if matches!(filter.kind, Some(RoomAttachmentKind::Link)) && links.is_empty() {
                continue;
            }
            let Some(room) = self
                .client()
                .get_room(&room_id)
                .filter(|room| room.state() == RoomState::Joined)
            else {
                continue;
            };
            let sender_name = match names.entry((room_id.clone(), doc.sender.clone())) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => entry.insert(
                    room.get_member_no_sync(&doc.sender)
                        .await
                        .ok()
                        .flatten()
                        .and_then(|m| m.display_name().map(str::to_owned)),
                ),
            };
            if !sender.is_empty()
                && !doc.sender.as_str().to_lowercase().contains(&sender)
                && !sender_name
                    .as_ref()
                    .is_some_and(|name| name.to_lowercase().contains(&sender))
            {
                continue;
            }
            let attachment = if search_text_attachments && kind == LocalHistoryKind::File {
                self.history_attachment(&store, id, &doc, &needle, false)
                    .await?
            } else {
                None
            };
            if !doc.folded.contains(&needle) && attachment.as_ref().is_none_or(|a| a.hit.is_none())
            {
                continue;
            }
            items.push(LocalHistoryItem {
                room_id,
                event_id: doc.event_id,
                timestamp: doc.origin_server_ts,
                sender: doc.sender,
                sender_name: sender_name.clone(),
                kind,
                body: doc.body,
                links,
                attachment,
            });
        }
        Ok(LocalHistoryOk {
            items,
            cursor,
            session_only,
        })
    }
}
