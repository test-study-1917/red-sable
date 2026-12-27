//! Local text-file matches for the history exporter only.
use matrix_sdk::RoomState;
use matrix_sdk::ruma::{OwnedEventId, OwnedRoomId};
use sable_sql::statement;
use serde::Serialize;

use crate::protocol::{RoomAttachmentContentView, RpcCode, RpcError};
use crate::search::document::Document;
use crate::search::store::{self, Store};
use crate::{ResultExt, SignedIn};

const MAX_TEXT_BYTES: usize = 8 * 1024 * 1024;

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "typegen", derive(specta::Type))]
pub(crate) struct HistoryTextFile {
    filename: String,
    source: String,
    mime: Option<String>,
    #[cfg_attr(feature = "typegen", specta(type = Option<specta_typescript::Number>))]
    size: Option<u64>,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "typegen", derive(specta::Type))]
pub(crate) struct HistoryAttachmentHit {
    pub(super) snippet: String,
    pub(super) start: u32,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "typegen", derive(specta::Type))]
pub(crate) struct HistoryAttachment {
    #[cfg_attr(feature = "typegen", specta(type = String))]
    pub(super) event_id: OwnedEventId,
    file: HistoryTextFile,
    pub(super) hit: Option<HistoryAttachmentHit>,
    pub(super) cached: bool,
}

#[derive(Debug, Serialize)]
#[cfg_attr(feature = "typegen", derive(specta::Type), specta(inline))]
pub struct HistoryAttachmentsOk {
    pub(super) items: Vec<HistoryAttachment>,
}

impl HistoryTextFile {
    fn of(doc: &Document) -> Option<Self> {
        let [
            (
                None,
                RoomAttachmentContentView::File {
                    filename,
                    source,
                    mime,
                    size,
                },
            ),
        ] = doc.media.as_slice()
        else {
            return None;
        };
        let extension = filename
            .rsplit_once('.')
            .map(|(_, ext)| ext.to_ascii_lowercase());
        let kind = mime
            .as_deref()
            .and_then(|m| m.split(';').next())
            .map(|m| m.trim().to_ascii_lowercase());
        if size.is_some_and(|bytes| bytes > MAX_TEXT_BYTES as u64)
            || !(matches!(extension.as_deref(), Some("txt" | "md" | "markdown"))
                || matches!(
                    kind.as_deref(),
                    Some("text/plain" | "text/markdown" | "text/x-markdown")
                ))
        {
            return None;
        }
        Some(Self {
            filename: filename.clone(),
            source: source.clone(),
            mime: mime.clone(),
            size: *size,
        })
    }
}

impl HistoryAttachmentHit {
    fn find(text: &str, folded: &str, needle: &str) -> Option<Self> {
        if needle.is_empty() {
            return None;
        }
        let offset = folded.find(needle)?;
        // The reader addresses the original source in UTF-16. Lowercasing can expand a character.
        let mut bytes = 0;
        let mut start = 0;
        let mut from = 0;
        for c in text.chars() {
            let next = bytes + c.to_lowercase().map(char::len_utf8).sum::<usize>();
            if next > offset {
                break;
            }
            start += c.len_utf16();
            from += c.len_utf8();
            bytes = next;
        }
        let before = text
            .get(..from)?
            .char_indices()
            .rev()
            .nth(35)
            .map_or(0, |(i, _)| i);
        Some(Self {
            snippet: text.get(before..)?.chars().take(120).collect(),
            start: u32::try_from(start).ok()?,
        })
    }
}

impl Store {
    async fn read_text_hit(
        &self,
        id: u64,
        needle: &str,
    ) -> store::Result<(bool, Option<HistoryAttachmentHit>)> {
        // detail=none stores trigrams without positions. Verify the exact substring after
        // narrowing candidates with one quoted trigram. One- and two-character words still work.
        let trigram: String = needle.chars().take(3).collect();
        let token = if trigram.chars().count() < 3 {
            String::new()
        } else {
            format!("\"{}\"", trigram.replace('"', "\"\""))
        };
        let rows = self
            .rows(statement!(
                "SELECT CASE WHEN ?2 = x'' THEN NULL
                         WHEN ?3 <> '' AND NOT EXISTS (
                             SELECT 1 FROM history_text WHERE rowid = ?1 AND history_text MATCH ?3
                         ) THEN NULL
                         WHEN instr(CAST(folded AS BLOB), ?2) THEN coalesce(body, folded) END
             FROM history_text WHERE rowid = ?1",
                id,
                needle.as_bytes().to_vec(),
                token
            ))
            .await?;
        let hit = rows.first().and_then(|row| {
            let text = row.first()?.as_str()?;
            HistoryAttachmentHit::find(text, &text.to_lowercase(), needle)
        });
        Ok((!rows.is_empty(), hit))
    }

    pub(in crate::search) async fn discard_text_if_full(&self, budget: u64) -> store::Result<()> {
        if self.used_bytes().await? <= budget {
            return Ok(());
        }
        // Under storage pressure discard the rebuildable file index before evicting messages.
        self.rows(statement!("DELETE FROM history_text")).await?;
        Ok(())
    }
}

impl SignedIn {
    pub(super) async fn history_attachment(
        &self,
        store: &Store,
        id: u64,
        doc: &Document,
        needle: &str,
        download: bool,
    ) -> Result<Option<HistoryAttachment>, RpcError> {
        let Some(file) = HistoryTextFile::of(doc) else {
            return Ok(None);
        };
        let (cached, hit) = store
            .read_text_hit(id, needle)
            .await
            .or_failed(self.core(), "history_attachments")?;
        let mut attachment = HistoryAttachment {
            event_id: doc.event_id.clone(),
            file,
            hit,
            cached,
        };
        if cached {
            return Ok(Some(attachment));
        }
        let source = &attachment.file.source;
        let bytes = if download {
            self.fetch_media(source.clone(), 0, 0, false).await.ok()
        } else {
            self.cached_attachment(source).await
        };
        let Some(text) = bytes
            .as_deref()
            .filter(|data| data.len() <= MAX_TEXT_BYTES && !data.contains(&0))
            .and_then(|data| std::str::from_utf8(data).ok())
        else {
            return Ok(Some(attachment));
        };
        let text = text
            .strip_prefix('\u{feff}')
            .unwrap_or(text)
            .replace("\r\n", "\n");
        let folded = text.to_lowercase();
        attachment.hit = HistoryAttachmentHit::find(&text, &folded, needle);
        attachment.cached = true;
        let budget = self.state().search_index.lock().await.disk_budget();
        // Media reads can outlive a clear, replacement or redaction. Insert only for the same source.
        let original = if folded == text {
            sable_sql::Value::Null
        } else {
            text.into()
        };
        store
            .rows(statement!(
                "INSERT INTO history_text(rowid, folded, body)
             SELECT id, ?1, ?2 FROM doc WHERE id = ?3 AND json = ?4
             AND NOT EXISTS (SELECT 1 FROM history_text WHERE rowid = ?3)",
                folded,
                original,
                id,
                store::document_json(doc)
            ))
            .await
            .or_failed(self.core(), "history_attachments")?;
        store
            .discard_text_if_full(budget)
            .await
            .or_failed(self.core(), "history_attachments")?;
        Ok(Some(attachment))
    }

    pub(crate) async fn history_attachments(
        &self,
        room_id: &OwnedRoomId,
        event_ids: &[OwnedEventId],
        query: &str,
        download: bool,
    ) -> Result<HistoryAttachmentsOk, RpcError> {
        if self.room(room_id)?.state() != RoomState::Joined {
            return Err(RpcCode::Denied.into());
        }
        if event_ids.len() > usize::from(super::HISTORY_BATCH) || download && event_ids.len() != 1 {
            return Err(RpcCode::InvalidSearchFilter.into());
        }
        let (store, _) = self.history_store().await?;
        let rows = store
            .rows(statement!(
                "SELECT id, json FROM doc WHERE room_id = ?1 AND state = 0 AND attachment = 1
             AND event_id IN (SELECT value FROM json_each(?2))",
                room_id.as_str(),
                serde_json::json!(event_ids).to_string()
            ))
            .await
            .or_failed(self.core(), "history_attachments")?;
        let needle = query.trim().to_lowercase();
        let ignored = self.ignored_senders().await;
        let mut items = Vec::new();
        for (id, doc) in rows.iter().filter_map(|row| {
            Some((
                row.first()?.as_u64()?,
                store::decode(row.get(1)?.as_blob()?)?,
            ))
        }) {
            if ignored.contains(&doc.sender) {
                continue;
            }
            if let Some(attachment) = self
                .history_attachment(&store, id, &doc, &needle, download)
                .await?
            {
                items.push(attachment);
            }
        }
        Ok(HistoryAttachmentsOk { items })
    }
}
