//! The search database: `SQLite` with an `FTS5` index, sealed by `SQLCipher` when the account has a key.

mod lifecycle;
mod query;
mod tx;

use std::collections::HashSet;
use std::sync::Arc;

use matrix_sdk::ruma::{OwnedEventId, OwnedRoomId, RoomId};
use sable_sql::{Rows, Statement, Value, statement};

pub(super) use self::lifecycle::Removal;
pub(super) use self::query::PageStep;
pub(crate) use self::query::expands;
pub(super) use self::tx::{RoomTx, decode};
use super::document::Document;
use super::exec::Exec;
pub(super) use super::exec::{Result, SqlError};

#[cfg(not(target_family = "wasm"))]
pub(crate) const DIRECTORY: &str = "search";
#[cfg(not(target_family = "wasm"))]
const DATABASE: &str = "search.sqlite3";
#[cfg(not(target_family = "wasm"))]
const SEARCH_KEY_INFO: &[u8] = b"sable.search";
const EVICTION_ROUNDS: usize = 20;

/// The database key for an account, apart from the key its stores use.
#[cfg(not(target_family = "wasm"))]
pub(crate) fn search_key(store_key: &crate::secrets::Key) -> Option<crate::secrets::Key> {
    use hkdf::Hkdf;
    use sha2::Sha256;

    let mut key = crate::secrets::Key::default();
    Hkdf::<Sha256>::new(None, store_key.as_slice())
        .expand(SEARCH_KEY_INFO, key.as_mut_slice())
        .ok()?;
    Some(key)
}

#[cfg(not(target_family = "wasm"))]
fn cipher_key(key: &crate::secrets::Key) -> zeroize::Zeroizing<String> {
    use std::fmt::Write as _;

    let mut hex = zeroize::Zeroizing::new(String::from("x'"));
    for byte in key.iter() {
        let _ = write!(hex, "{byte:02x}");
    }
    hex.push('\'');
    hex
}

#[cfg(not(target_family = "wasm"))]
pub(super) enum Location {
    Memory,
    File(std::path::PathBuf),
}

/// # Errors
/// Fails when the file is not a search database sealed with `key`.
#[cfg(not(target_family = "wasm"))]
pub(super) fn open_connection(
    location: &Location,
    key: Option<&crate::secrets::Key>,
) -> std::result::Result<rusqlite::Connection, sable_sql::OpenError> {
    let connection = match location {
        Location::Memory => rusqlite::Connection::open_in_memory()?,
        Location::File(path) => rusqlite::Connection::open(path)?,
    };
    if let Some(key) = key {
        let mut pragma = zeroize::Zeroizing::new(String::from("PRAGMA key = \""));
        pragma.push_str(cipher_key(key).as_str());
        pragma.push_str("\";");
        connection.execute_batch(&pragma)?;
    }
    sable_sql::prepare(&connection, matches!(location, Location::File(_)))?;
    Ok(connection)
}

#[cfg(not(target_family = "wasm"))]
fn open_account_connection(
    location: &Location,
    key: Option<&crate::secrets::Key>,
) -> std::result::Result<rusqlite::Connection, crate::store::StoreError> {
    use std::io::Read as _;

    let error = match open_connection(location, key) {
        Ok(connection) => return Ok(connection),
        Err(error) => error,
    };
    if let (Location::File(path), Some(key), sable_sql::OpenError::Sqlite(sqlite)) =
        (location, key, &error)
        && sqlite.sqlite_error_code() == Some(rusqlite::ErrorCode::NotADatabase)
    {
        let mut header = [0; 16];
        std::fs::File::open(path)?.read_exact(&mut header)?;
        if &header == b"SQLite format 3\0" {
            encrypt_plaintext(path, key)?;
            return open_connection(location, Some(key)).map_err(crate::store::StoreError::backend);
        }
    }
    Err(crate::store::StoreError::backend(error))
}

#[cfg(not(target_family = "wasm"))]
fn encrypt_plaintext(
    path: &std::path::Path,
    key: &crate::secrets::Key,
) -> std::result::Result<(), crate::store::StoreError> {
    use crate::store::StoreError;

    let directory = path
        .parent()
        .ok_or(StoreError::Invalid("no search database directory"))?;
    let temporary = tempfile::NamedTempFile::new_in(directory)?.into_temp_path();
    let temporary_name = temporary
        .to_str()
        .ok_or(StoreError::Invalid("the search database path is not text"))?;
    let source = rusqlite::Connection::open(path).map_err(StoreError::backend)?;
    let copy = || -> rusqlite::Result<()> {
        source.pragma_update(None, "locking_mode", "EXCLUSIVE")?;
        let transaction = rusqlite::Transaction::new_unchecked(
            &source,
            rusqlite::TransactionBehavior::Exclusive,
        )?;
        let version: i64 =
            transaction.pragma_query_value(None, "user_version", |row| row.get(0))?;
        transaction.execute(
            "ATTACH DATABASE ?1 AS encrypted KEY ?2",
            (temporary_name, cipher_key(key).as_str()),
        )?;
        transaction.execute_batch("PRAGMA encrypted.auto_vacuum = INCREMENTAL;")?;
        transaction.query_row("SELECT sqlcipher_export('encrypted')", [], |_| Ok(()))?;
        transaction.execute_batch(&format!("PRAGMA encrypted.user_version = {version};"))?;
        for table in [
            "room",
            "doc",
            "classified",
            "edit",
            "redacted",
            "pending_edit",
            "meta",
        ] {
            let differs: bool = transaction.query_row(
                &format!("SELECT EXISTS (SELECT * FROM main.{table} EXCEPT SELECT * FROM encrypted.{table})
                    OR EXISTS (SELECT * FROM encrypted.{table} EXCEPT SELECT * FROM main.{table})"),
                [],
                |row| row.get(0),
            )?;
            if differs {
                return Err(rusqlite::Error::InvalidQuery);
            }
        }
        transaction.commit()?;
        source.execute_batch("DETACH DATABASE encrypted;")
    };
    copy().map_err(StoreError::backend)?;
    let encrypted = Location::File(temporary.to_path_buf());
    let verified = open_connection(&encrypted, Some(key)).map_err(StoreError::backend)?;
    sable_sql::verify_index(&verified).map_err(StoreError::backend)?;
    verified
        .pragma_update(None, "journal_mode", "DELETE")
        .map_err(StoreError::backend)?;
    drop(verified);
    std::fs::OpenOptions::new()
        .write(true)
        .open(&temporary)?
        .sync_all()?;
    // Checkpoint the original before publishing so its WAL cannot follow the replacement.
    let journal: String = source
        .query_row("PRAGMA journal_mode = DELETE", [], |row| row.get(0))
        .map_err(StoreError::backend)?;
    if journal != "delete" {
        return Err(StoreError::Invalid(
            "the plaintext search database is still in use",
        ));
    }
    // Windows requires closed handles for replacement. The app's session lock covers the swap.
    #[cfg(windows)]
    drop(source);
    temporary.persist(path).map_err(|error| error.error)?;
    #[cfg(unix)]
    std::fs::File::open(directory)?.sync_all()?;
    Ok(())
}

#[derive(Default)]
pub(super) struct Stats {
    pub(super) documents: usize,
    pub(super) memory_used: u64,
    pub(super) memory_budget: u64,
    pub(super) disk: u64,
}

#[derive(Clone, Copy, Default)]
pub(super) struct DiskParts {
    pub(super) index: u64,
    pub(super) table: u64,
}

fn int(row: &[Value], column: usize) -> Option<u64> {
    row.get(column)?.as_u64()
}

fn text(row: &[Value], column: usize) -> Option<&str> {
    row.get(column)?.as_str()
}

#[derive(Clone)]
pub(crate) struct Store {
    exec: Arc<Exec>,
    #[cfg(not(target_family = "wasm"))]
    file: Option<Arc<(Location, Option<crate::secrets::Key>)>>,
}

impl Store {
    pub(super) fn same_backup_store(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.exec, &other.exec)
    }

    pub(super) fn from_exec(exec: Exec) -> Self {
        Self {
            exec: Arc::new(exec),
            #[cfg(not(target_family = "wasm"))]
            file: None,
        }
    }

    /// An index that lives only as long as this value, until an account's own
    /// database replaces it. On the web there is none until a worker is attached.
    #[cfg(not(target_family = "wasm"))]
    #[expect(
        clippy::expect_used,
        reason = "an empty in-memory database always opens"
    )]
    pub(super) fn memory() -> Self {
        let connection =
            open_connection(&Location::Memory, None).expect("an in-memory database opens");
        Self::from_exec(Exec::Native(Arc::new(parking_lot::Mutex::new(Some(
            connection,
        )))))
    }

    #[cfg(target_family = "wasm")]
    pub(super) fn memory() -> Self {
        Self::from_exec(Exec::Web(None))
    }

    #[cfg(not(target_family = "wasm"))]
    pub(crate) async fn open_account(store_id: &str) -> Self {
        let key = match crate::store_encryption::saved_key(store_id) {
            Ok(key) => key.as_ref().and_then(search_key),
            Err(error) => {
                tracing::warn!("the search database key could not be read: {error}");
                return Self::from_exec(Exec::Unavailable);
            }
        };
        let directory = std::path::Path::new(store_id).join(DIRECTORY);
        let file = Arc::new((Location::File(directory.join(DATABASE)), key.clone()));
        let location = file.clone();
        let opened = tokio::task::spawn_blocking(move || {
            std::fs::create_dir_all(&directory)?;
            open_account_connection(&location.0, key.as_ref())
        })
        .await;
        match opened {
            Ok(Ok(connection)) => Self {
                exec: Arc::new(Exec::Native(Arc::new(parking_lot::Mutex::new(Some(
                    connection,
                ))))),
                file: Some(file),
            },
            Ok(Err(error)) => {
                tracing::warn!("the search database could not be opened: {error}");
                Self::from_exec(Exec::Unavailable)
            }
            Err(error) => std::panic::resume_unwind(error.into_panic()),
        }
    }

    /// iOS kills a suspended app that still holds a lock on a file in the App Group container.
    #[cfg(not(target_family = "wasm"))]
    pub(crate) async fn close(&self) {
        let (Exec::Native(connection), Some(_)) = (&*self.exec, &self.file) else {
            return;
        };
        let connection = connection.clone();
        if let Err(error) =
            tokio::task::spawn_blocking(move || drop(connection.lock().take())).await
        {
            std::panic::resume_unwind(error.into_panic());
        }
    }

    #[cfg(not(target_family = "wasm"))]
    pub(crate) async fn reopen(&self) {
        let (Exec::Native(connection), Some(file)) = (&*self.exec, &self.file) else {
            return;
        };
        let connection = connection.clone();
        let file = file.clone();
        let reopened = tokio::task::spawn_blocking(move || {
            let mut connection = connection.lock();
            if connection.is_none() {
                *connection = Some(open_connection(&file.0, file.1.as_ref())?);
            }
            Ok::<_, sable_sql::OpenError>(())
        })
        .await;
        match reopened {
            Ok(Ok(())) => {}
            Ok(Err(error)) => tracing::warn!("the search database did not reopen: {error}"),
            Err(error) => std::panic::resume_unwind(error.into_panic()),
        }
    }

    #[cfg(target_family = "wasm")]
    pub(crate) async fn open_account(store_id: &str) -> Self {
        let store = super::store_web::open_account(store_id);
        if let Err(error) = store.run(Vec::new()).await {
            tracing::warn!("the search database could not be opened: {error}");
        }
        store
    }

    /// Whether statements can run now. On the web a worker has to be attached first.
    pub(crate) fn ready(&self) -> bool {
        self.exec.ready()
    }

    #[cfg(not(target_family = "wasm"))]
    pub(crate) fn durable(&self) -> bool {
        self.file.is_some()
            && matches!(&*self.exec, Exec::Native(connection) if connection.lock().is_some())
    }

    #[cfg(target_family = "wasm")]
    pub(crate) fn durable(&self) -> bool {
        matches!(&*self.exec, Exec::Web(Some(database))
            if super::store_web::database_durability(database) == Some(true))
    }

    #[cfg(target_family = "wasm")]
    pub(super) fn session_only(&self) -> bool {
        matches!(&*self.exec, Exec::Web(Some(database))
            if super::store_web::database_durability(database) == Some(false))
    }

    #[cfg(not(target_family = "wasm"))]
    pub(super) fn ensure_durable(&self) -> std::future::Ready<Result<bool>> {
        std::future::ready(Ok(self.durable()))
    }

    #[cfg(target_family = "wasm")]
    pub(super) async fn ensure_durable(&self) -> Result<bool> {
        if let Exec::Web(Some(database)) = &*self.exec
            && super::store_web::attached()
            && super::store_web::database_durability(database).is_none()
        {
            self.run(Vec::new()).await?;
        }
        Ok(self.durable())
    }

    pub(super) async fn run(&self, statements: Vec<Statement>) -> Result<Vec<Rows>> {
        self.exec.batch(statements).await
    }

    pub(super) async fn rows(&self, statement: Statement) -> Result<Rows> {
        Ok(self.run(vec![statement]).await?.pop().unwrap_or_default())
    }

    pub(super) async fn meta(&self, key: &str) -> Result<Option<Vec<u8>>> {
        let rows = self
            .rows(statement!("SELECT value FROM meta WHERE key = ?1", key))
            .await?;
        Ok(rows
            .first()
            .and_then(|row| row.first())
            .and_then(Value::as_blob)
            .map(<[u8]>::to_vec))
    }

    pub(super) async fn set_meta(&self, key: &str, value: Vec<u8>) -> Result<()> {
        self.rows(statement!(
            "INSERT INTO meta (key, value) VALUES (?1, ?2)
             ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            key,
            value
        ))
        .await
        .map(drop)
    }

    pub(super) async fn remove_meta(&self, key: &str) -> Result<()> {
        self.rows(statement!("DELETE FROM meta WHERE key = ?1", key))
            .await
            .map(drop)
    }

    pub(super) async fn rooms(&self) -> Result<Vec<OwnedRoomId>> {
        let rows = self.rows(statement!("SELECT room_id FROM room")).await?;
        Ok(rows
            .iter()
            .filter_map(|row| OwnedRoomId::try_from(text(row, 0)?).ok())
            .collect())
    }

    pub(super) async fn has_room(&self, room_id: &RoomId) -> Result<bool> {
        Ok(!self
            .rows(statement!(
                "SELECT 1 FROM room WHERE room_id = ?1",
                room_id.as_str()
            ))
            .await?
            .is_empty())
    }

    pub(super) async fn floor(&self, room_id: &RoomId) -> Result<u64> {
        let rows = self
            .rows(statement!(
                "SELECT floor FROM room WHERE room_id = ?1",
                room_id.as_str()
            ))
            .await?;
        Ok(rows.first().and_then(|row| int(row, 0)).unwrap_or(0))
    }

    pub(super) async fn newest(&self, room_id: &RoomId) -> Result<Option<u64>> {
        let rows = self
            .rows(statement!(
                "SELECT max(ts) FROM doc WHERE room_id = ?1",
                room_id.as_str()
            ))
            .await?;
        Ok(rows.first().and_then(|row| int(row, 0)))
    }

    pub(super) async fn documents(&self) -> Result<usize> {
        let rows = self.rows(statement!("SELECT count(*) FROM doc")).await?;
        Ok(rows
            .first()
            .and_then(|row| int(row, 0))
            .and_then(|count| usize::try_from(count).ok())
            .unwrap_or(0))
    }

    pub(super) async fn is_classified(&self, room_id: &RoomId, event_id: &str) -> Result<bool> {
        Ok(!self
            .rows(statement!(
                "SELECT 1 FROM classified WHERE room_id = ?1 AND event_id = ?2",
                room_id.as_str(),
                event_id
            ))
            .await?
            .is_empty())
    }

    pub(super) async fn classified_among(
        &self,
        room_id: &RoomId,
        event_ids: &[String],
    ) -> Result<HashSet<OwnedEventId>> {
        let statements = event_ids
            .iter()
            .map(|event_id| {
                statement!(
                    "SELECT event_id FROM classified WHERE room_id = ?1 AND event_id = ?2",
                    room_id.as_str(),
                    event_id.as_str()
                )
            })
            .collect();
        Ok(self
            .run(statements)
            .await?
            .iter()
            .flatten()
            .filter_map(|row| OwnedEventId::try_from(text(row, 0)?).ok())
            .collect())
    }

    /// Starts work on a room, which exists from now on.
    pub(super) async fn room(&self, room_id: &RoomId) -> Result<RoomTx<'_>> {
        RoomTx::open(self, room_id).await
    }

    pub(super) async fn forget_room(&self, room_id: &RoomId) -> Result<()> {
        self.delete_room_history(room_id, None).await
    }

    pub(super) async fn clear_room_history(&self, room_id: &RoomId, cleared_at: u64) -> Result<()> {
        self.delete_room_history(room_id, Some(cleared_at)).await
    }

    async fn delete_room_history(&self, room_id: &RoomId, cleared_at: Option<u64>) -> Result<()> {
        let room = room_id.as_str();
        let statements = [
            "doc",
            "classified",
            "edit",
            "redacted",
            "pending_edit",
            "room",
        ]
        .map(|table| statement!(format!("DELETE FROM {table} WHERE room_id = ?1"), room));
        let mut statements = Vec::from(statements);
        statements.push(statement!(
            "DELETE FROM meta WHERE key = ?1",
            super::history::history_key(room_id)
        ));
        let key = super::history::cleared_history_key(room_id);
        if let Some(cleared_at) = cleared_at {
            statements.push(statement!(
                "INSERT INTO meta (key, value) VALUES (?1, ?2) ON CONFLICT (key) DO UPDATE SET value = excluded.value",
                key, cleared_at.to_string().into_bytes()
            ));
            statements.push(statement!(
                "INSERT INTO room (room_id, floor) VALUES (?1, 0)",
                room
            ));
        } else {
            statements.push(statement!("DELETE FROM meta WHERE key = ?1", key));
        }
        self.run(statements).await.map(drop)
    }

    /// The bytes the database holds, not counting pages waiting for reuse.
    pub(super) async fn used_bytes(&self) -> Result<u64> {
        let rows = self
            .rows(statement!(
                "SELECT (page_count - freelist_count) * page_size
                 FROM pragma_page_count, pragma_freelist_count, pragma_page_size"
            ))
            .await?;
        Ok(rows.first().and_then(|row| int(row, 0)).unwrap_or(0))
    }

    /// Deletes the oldest documents until the database fits `budget`, and
    /// returns the rooms that lost some.
    pub(super) async fn evict_to(&self, budget: u64) -> Result<Vec<OwnedRoomId>> {
        self.discard_text_if_full(budget).await?;
        let mut evicted = HashSet::new();
        for _ in 0..EVICTION_ROUNDS {
            if self.used_bytes().await? <= budget {
                break;
            }
            let documents = self.documents().await?;
            if documents == 0 {
                break;
            }
            let oldest = self
                .rows(statement!(
                    "SELECT room_id, max(ts) FROM
                         (SELECT room_id, ts FROM doc ORDER BY ts, id LIMIT ?1)
                     GROUP BY room_id",
                    documents / 10 + 1
                ))
                .await?;
            let mut statements = Vec::new();
            for row in &oldest {
                let (Some(room_id), Some(newest)) = (text(row, 0), int(row, 1)) else {
                    continue;
                };
                let floor = newest.saturating_add(1);
                statements.extend([
                    statement!(
                        "DELETE FROM doc WHERE room_id = ?1 AND ts < ?2",
                        room_id,
                        floor
                    ),
                    statement!(
                        "DELETE FROM classified WHERE room_id = ?1 AND ts < ?2",
                        room_id,
                        floor
                    ),
                    statement!(
                        "INSERT INTO room (room_id, floor) VALUES (?1, ?2)
                         ON CONFLICT (room_id) DO UPDATE SET floor = max(floor, excluded.floor)",
                        room_id,
                        floor
                    ),
                ]);
                if let Ok(room_id) = OwnedRoomId::try_from(room_id) {
                    evicted.insert(room_id);
                }
            }
            statements.push(statement!("PRAGMA incremental_vacuum"));
            self.run(statements).await?;
        }
        Ok(evicted.into_iter().collect())
    }

    pub(super) async fn stats(&self) -> Result<Stats> {
        let answers = self
            .run(vec![
                statement!(sable_sql::CACHE_USED),
                statement!("PRAGMA cache_size"),
                statement!("PRAGMA page_size"),
                statement!(
                    "SELECT (page_count - freelist_count) * page_size
                     FROM pragma_page_count, pragma_freelist_count, pragma_page_size"
                ),
                statement!("SELECT count(*) FROM doc"),
            ])
            .await?;
        let one = |at: usize| answers.get(at)?.first()?.first();
        let memory_used = one(0).and_then(Value::as_u64).unwrap_or(0);
        let cache = match one(1) {
            Some(Value::Integer(size)) => *size,
            _ => 0,
        };
        let page_size = one(2).and_then(Value::as_u64).unwrap_or(0);
        let disk = one(3).and_then(Value::as_u64).unwrap_or(0);
        let documents = one(4).and_then(Value::as_u64).unwrap_or(0);
        Ok(Stats {
            documents: usize::try_from(documents).unwrap_or(usize::MAX),
            memory_used,
            memory_budget: if cache < 0 {
                cache.unsigned_abs() * 1024
            } else {
                cache.unsigned_abs() * page_size
            },
            disk,
        })
    }

    /// Reads every page of the database, so on the web it holds up the worker for seconds.
    pub(super) async fn disk_parts(&self) -> Result<DiskParts> {
        let rows = self
            .rows(statement!(
                "SELECT name, sum(pgsize) FROM dbstat GROUP BY name"
            ))
            .await?;
        let mut parts = DiskParts::default();
        for row in &rows {
            let (Some(name), Some(bytes)) = (text(row, 0), int(row, 1)) else {
                continue;
            };
            if name.starts_with("fts") {
                parts.index += bytes;
            } else if name == "doc" || name.starts_with("doc_by_") {
                parts.table += bytes;
            }
        }
        Ok(parts)
    }

    pub(super) async fn set_floor(&self, room_id: &RoomId, floor: u64) -> Result<()> {
        self.rows(statement!(
            "INSERT INTO room (room_id, floor) VALUES (?1, ?2)
             ON CONFLICT (room_id) DO UPDATE SET floor = excluded.floor",
            room_id.as_str(),
            floor
        ))
        .await
        .map(drop)
    }

    #[cfg(test)]
    pub(super) async fn pending_edits(&self) -> usize {
        let rows = self
            .rows(statement!("SELECT count(*) FROM pending_edit"))
            .await
            .unwrap_or_default();
        rows.first()
            .and_then(|row| int(row, 0))
            .and_then(|count| usize::try_from(count).ok())
            .unwrap_or(0)
    }
}

#[expect(clippy::expect_used, reason = "a document is plain data")]
pub(super) fn document_json(document: &Document) -> Vec<u8> {
    serde_json::to_vec(document).expect("a document serializes")
}

#[cfg(test)]
#[path = "store_tests.rs"]
mod tests;
