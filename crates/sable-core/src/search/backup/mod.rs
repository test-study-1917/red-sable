mod device;
mod format;
mod records;
#[cfg(all(test, not(target_family = "wasm")))]
mod tests;

use std::time::Duration;

use matrix_sdk::executor::spawn;
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, mpsc};
use web_time::Instant;
use zeroize::Zeroizing;

pub(crate) use self::device::BackupRequestView;
use self::device::Requests;
use self::format::{Cipher, DigestBytes, Header, digest, new_key, parse_key, print_key, random_id};
use self::records::{Coverage, Record};
use super::persist::Cover;
use super::store::Store;
use crate::api::search_backup::{ExportNextOk, ExportStartOk, ImportStartOk, InspectOk};
use crate::protocol::{CoreEvent, RpcCode, RpcError};
use crate::tasks::JoinHandleExt;
use crate::{ResultExt, SignedIn};
use matrix_sdk::ruma::OwnedRoomId;

const IDLE: Duration = Duration::from_secs(120);
const MAX_FRAMES: usize = 1_000_000;

#[derive(Default)]
pub(crate) struct SearchBackup {
    export: Mutex<Option<Export>>,
    import: Mutex<Option<Import>>,
    requests: parking_lot::Mutex<Requests>,
}

struct Export {
    id: String,
    chunks: mpsc::Receiver<Result<ExportNextOk, RpcError>>,
}

struct Import {
    id: String,
    cipher: Cipher,
    touched: Instant,
    hashes: Vec<DigestBytes>,
    ended: bool,
    coverage_started: bool,
    applying: Option<Apply>,
}

struct Apply {
    store: Store,
    #[cfg(target_family = "wasm")]
    worker_generation: u64,
    index: usize,
    covers: Vec<(OwnedRoomId, Cover)>,
}

#[derive(Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
enum Frame<R> {
    Records {
        room_id: OwnedRoomId,
        records: R,
    },
    Coverage {
        room_id: OwnedRoomId,
        coverage: Box<Coverage>,
    },
    End,
}

impl SignedIn {
    pub(crate) async fn start_search_backup_export(&self) -> Result<ExportStartOk, RpcError> {
        let client = self.client();
        let user = client.user_id().ok_or(RpcCode::NotLoggedIn)?;
        let device = client.device_id().ok_or(RpcCode::NotLoggedIn)?.to_owned();
        let header = Header::new(user, device)?;
        let header_line = serde_json::to_string(&header).map_err(|_| RpcCode::Unavailable)?;
        let header_hash = digest(header_line.as_bytes());
        let key = new_key()?;
        let recovery_key = print_key(&key);
        let operation_id = random_id()?;
        let mut current = self.state().search_backup.export.lock().await;
        let (sender, chunks) = mpsc::channel(1);
        *current = Some(Export {
            id: operation_id.clone(),
            chunks,
        });

        let session = self.clone();
        self.track_session_task(
            spawn(async move {
                let result = session
                    .core()
                    .until_stores_close(async {
                        let cipher = Cipher::new(header_hash, &key)?;
                        let mut stream = ExportStream {
                            sender: &sender,
                            cipher,
                            sequence: 0,
                        };
                        session.export_search_backup_records(&mut stream).await?;
                        session
                            .remember_search_backup_key(&header, header_hash, &key)
                            .await?;
                        let final_line = stream
                            .cipher
                            .seal(stream.sequence, &Frame::<&[Record]>::End)?;
                        stream.send(final_line, true).await
                    })
                    .await
                    .unwrap_or_else(|| Err(RpcCode::Unavailable.into()));
                if let Err(error) = result {
                    let _ = matrix_sdk::timeout::timeout(sender.send(Err(error)), IDLE).await;
                }
            })
            .abort_on_drop(),
        );
        Ok(ExportStartOk {
            operation_id,
            header: header_line,
            recovery_key,
        })
    }

    pub(crate) async fn next_search_backup_chunk(
        &self,
        id: &str,
    ) -> Result<ExportNextOk, RpcError> {
        let mut current = self.state().search_backup.export.lock().await;
        let export = current
            .as_mut()
            .filter(|export| export.id == id)
            .ok_or(RpcCode::Unavailable)?;
        let next = export
            .chunks
            .recv()
            .await
            .unwrap_or_else(|| Err(RpcCode::Unavailable.into()));
        if next.as_ref().map_or(true, |chunk| chunk.done) {
            *current = None;
        }
        next
    }

    fn search_backup_header(&self, header: &str) -> Result<Header, RpcError> {
        Header::parse(header, self.client().user_id().ok_or(RpcCode::NotLoggedIn)?)
    }

    pub(crate) fn inspect_search_backup(&self, line: &str) -> Result<InspectOk, RpcError> {
        let header = self.search_backup_header(line)?;
        Ok(InspectOk {
            source_device_id: header.source_device_id.to_string(),
            backup_id: header.backup_id,
        })
    }

    pub(crate) async fn start_search_backup_import(
        &self,
        line: &str,
        recovery_key: Option<String>,
    ) -> Result<ImportStartOk, RpcError> {
        let header = self.search_backup_header(line)?;
        let header_hash = digest(line.as_bytes());
        let id = random_id()?;
        let key = match recovery_key.map(Zeroizing::new) {
            Some(printed) => parse_key(&printed).ok_or(RpcCode::InvalidBackup)?,
            None => {
                self.take_approved_search_backup_key(&header, header_hash)
                    .await?
            }
        };
        let cipher = Cipher::new(header_hash, &key)?;
        *self.state().search_backup.import.lock().await = Some(Import {
            id: id.clone(),
            cipher,
            touched: Instant::now(),
            hashes: Vec::new(),
            ended: false,
            coverage_started: false,
            applying: None,
        });
        Ok(ImportStartOk { operation_id: id })
    }

    pub(crate) async fn import_search_backup_chunk(
        &self,
        id: &str,
        line: &str,
    ) -> Result<(), RpcError> {
        let mut current = self.state().search_backup.import.lock().await;
        let import = active_import(&mut current, id)?;
        if line.len() > format::MAX_LINE {
            return Err(RpcCode::InvalidBackup.into());
        }
        let fingerprint = digest(line.as_bytes());
        if let Some(applying) = import.applying.as_mut() {
            if import.hashes.get(applying.index) != Some(&fingerprint) {
                return Err(RpcCode::InvalidBackup.into());
            }
            let frame = import
                .cipher
                .open::<Frame<Vec<Record>>>(applying.index as u64, line)?;
            if let Some(cover) = self
                .apply_search_backup_frame(&applying.store, frame)
                .await?
            {
                applying.covers.push(cover);
            }
            applying.index += 1;
            return Ok(());
        }
        if import.ended || import.hashes.len() >= MAX_FRAMES {
            return Err(RpcCode::InvalidBackup.into());
        }
        let frame = import
            .cipher
            .open::<Frame<Vec<Record>>>(import.hashes.len() as u64, line)?;
        match frame {
            Frame::Records { .. } if import.coverage_started => {
                return Err(RpcCode::InvalidBackup.into());
            }
            Frame::Records { .. } => {}
            Frame::Coverage { .. } => import.coverage_started = true,
            Frame::End => import.ended = true,
        }
        import.hashes.push(fingerprint);
        Ok(())
    }

    pub(crate) async fn check_search_backup_import(&self, id: &str) -> Result<(), RpcError> {
        let mut current = self.state().search_backup.import.lock().await;
        let import = active_import(&mut current, id)?;
        if !import.ended || import.applying.is_some() {
            return Err(RpcCode::InvalidBackup.into());
        }
        let index = self.state().search_index.lock().await;
        if !index
            .store()
            .ensure_durable()
            .await
            .or_failed(self.core(), "search_backup_store")?
        {
            return Err(RpcCode::Unavailable.into());
        }
        import.applying = Some(Apply {
            store: index.store().clone(),
            #[cfg(target_family = "wasm")]
            worker_generation: super::store_web::generation(),
            index: 0,
            covers: Vec::new(),
        });
        Ok(())
    }

    pub(crate) async fn finish_search_backup_import(&self, id: &str) -> Result<(), RpcError> {
        let mut current = self.state().search_backup.import.lock().await;
        let import = active_import(&mut current, id)?;
        let apply = import
            .applying
            .as_ref()
            .filter(|apply| apply.index == import.hashes.len())
            .ok_or(RpcCode::InvalidBackup)?;
        self.finish_search_backup_coverage(apply).await?;
        *current = None;
        drop(current);
        let coverage = self.search_coverage().await;
        self.core()
            .emit_if_current(self.generation(), CoreEvent::SearchCoverage { coverage });
        Ok(())
    }

    pub(crate) async fn cancel_search_backup(&self, id: &str) {
        let mut export = self.state().search_backup.export.lock().await;
        if export.as_ref().is_some_and(|export| export.id == id) {
            *export = None;
        }
        drop(export);
        let mut import = self.state().search_backup.import.lock().await;
        if import.as_ref().is_some_and(|import| import.id == id) {
            *import = None;
        }
    }
}

fn active_import<'a>(
    current: &'a mut Option<Import>,
    id: &str,
) -> Result<&'a mut Import, RpcError> {
    if current
        .as_ref()
        .is_some_and(|import| import.touched.elapsed() >= IDLE)
    {
        *current = None;
    }
    let import = current
        .as_mut()
        .filter(|import| import.id == id)
        .ok_or(RpcCode::Unavailable)?;
    #[cfg(target_family = "wasm")]
    if import
        .applying
        .as_ref()
        .is_some_and(|apply| apply.worker_generation != super::store_web::generation())
    {
        return Err(RpcCode::Unavailable.into());
    }
    import.touched = Instant::now();
    Ok(import)
}

struct ExportStream<'a> {
    sender: &'a mpsc::Sender<Result<ExportNextOk, RpcError>>,
    cipher: Cipher,
    sequence: u64,
}

impl ExportStream<'_> {
    async fn send(&mut self, chunk: String, done: bool) -> Result<(), RpcError> {
        if self.sequence >= MAX_FRAMES as u64 {
            return Err(RpcCode::Unavailable.into());
        }
        matrix_sdk::timeout::timeout(self.sender.send(Ok(ExportNextOk { chunk, done })), IDLE)
            .await
            .map_err(|_| RpcCode::Unavailable)?
            .map_err(|_| RpcCode::Unavailable)?;
        self.sequence += 1;
        Ok(())
    }
}
