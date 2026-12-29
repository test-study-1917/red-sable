//! The database the search index lives in, spoken to in batches of statements.
//! The same code runs beside the core and, on the web, in the dedicated worker
//! that owns the OPFS file.

use serde::{Deserialize, Serialize};

#[cfg(feature = "engine")]
pub use rusqlite;
#[cfg(feature = "engine")]
use rusqlite::types::{Value as SqliteValue, ValueRef};
#[cfg(feature = "engine")]
use rusqlite::{Connection, params_from_iter};

#[cfg(feature = "engine")]
const SCHEMA: i64 = 3;
#[cfg(feature = "engine")]
/// The page cache the index may use, as the memory budget it reports.
const CACHE_KIB: i64 = 64 * 1024;
#[cfg(feature = "engine")]
/// What the write-ahead log shrinks back to once a large batch is checkpointed.
const LOG_BYTES: i64 = 16 * 1024 * 1024;

/// A statement that answers with the bytes the page cache holds, which no SQL says.
pub const CACHE_USED: &str = "sable:cache-used";

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Value {
    Null,
    Integer(i64),
    Real(f64),
    Text(String),
    Blob(Vec<u8>),
}

impl Value {
    #[must_use]
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::Text(text) => Some(text),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Integer(number) => u64::try_from(*number).ok(),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_f64(&self) -> Option<f64> {
        match self {
            Self::Real(number) => Some(*number),
            #[expect(clippy::cast_precision_loss, reason = "scores are approximate")]
            Self::Integer(number) => Some(*number as f64),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_blob(&self) -> Option<&[u8]> {
        match self {
            Self::Blob(bytes) => Some(bytes),
            Self::Text(text) => Some(text.as_bytes()),
            _ => None,
        }
    }
}

impl From<&str> for Value {
    fn from(text: &str) -> Self {
        Self::Text(text.to_owned())
    }
}

impl From<String> for Value {
    fn from(text: String) -> Self {
        Self::Text(text)
    }
}

impl From<i64> for Value {
    fn from(number: i64) -> Self {
        Self::Integer(number)
    }
}

impl From<u64> for Value {
    fn from(number: u64) -> Self {
        Self::Integer(i64::try_from(number).unwrap_or(i64::MAX))
    }
}

impl From<usize> for Value {
    fn from(number: usize) -> Self {
        Self::from(number as u64)
    }
}

impl From<bool> for Value {
    fn from(flag: bool) -> Self {
        Self::Integer(i64::from(flag))
    }
}

impl From<Vec<u8>> for Value {
    fn from(bytes: Vec<u8>) -> Self {
        Self::Blob(bytes)
    }
}

/// A statement with its parameters, each anything a [`Value`] can be made from.
#[macro_export]
macro_rules! statement {
    ($sql:expr $(, $param:expr)* $(,)?) => {
        $crate::Statement {
            sql: ($sql).to_owned(),
            params: vec![$($crate::Value::from($param)),*],
        }
    };
}

#[cfg(feature = "engine")]
impl From<Value> for SqliteValue {
    fn from(value: Value) -> Self {
        match value {
            Value::Null => Self::Null,
            Value::Integer(number) => Self::Integer(number),
            Value::Real(number) => Self::Real(number),
            Value::Text(text) => Self::Text(text),
            Value::Blob(bytes) => Self::Blob(bytes),
        }
    }
}

#[cfg(feature = "engine")]
impl From<ValueRef<'_>> for Value {
    fn from(value: ValueRef<'_>) -> Self {
        match value {
            ValueRef::Null => Self::Null,
            ValueRef::Integer(number) => Self::Integer(number),
            ValueRef::Real(number) => Self::Real(number),
            ValueRef::Text(text) => Self::Text(String::from_utf8_lossy(text).into_owned()),
            ValueRef::Blob(bytes) => Self::Blob(bytes.to_vec()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Statement {
    pub sql: String,
    pub params: Vec<Value>,
}

pub type Rows = Vec<Vec<Value>>;

/// A batch runs in one transaction and answers with the rows of each statement.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Request {
    pub id: u32,
    pub database: String,
    pub statements: Vec<Statement>,
    /// Drops the database instead of running anything.
    pub remove: bool,
}

#[derive(Debug, Serialize, Deserialize)]
pub struct Response {
    pub id: u32,
    pub result: Result<Vec<Rows>, String>,
}

/// # Errors
/// Fails when `bytes` is not a message of the expected kind.
pub fn decode<'a, T: Deserialize<'a>>(bytes: &'a [u8]) -> Result<T, String> {
    rmp_serde::from_slice(bytes).map_err(|error| error.to_string())
}

#[must_use]
pub fn encode<T: Serialize>(message: &T) -> Vec<u8> {
    rmp_serde::to_vec(message).unwrap_or_default()
}

#[cfg(feature = "engine")]
/// # Errors
/// Fails with the first statement that fails, and leaves nothing of the batch behind.
pub fn run_batch(
    connection: &mut Connection,
    statements: &[Statement],
) -> rusqlite::Result<Vec<Rows>> {
    let transaction = connection.transaction()?;
    let mut answers = Vec::with_capacity(statements.len());
    for statement in statements {
        if statement.sql == CACHE_USED {
            answers.push(vec![vec![Value::Integer(cache_used(&transaction))]]);
            continue;
        }
        let mut prepared = transaction.prepare_cached(&statement.sql)?;
        let params = statement.params.iter().cloned().map(SqliteValue::from);
        let columns = prepared.column_count();
        let mut found = prepared.query(params_from_iter(params))?;
        let mut rows = Rows::new();
        while let Some(row) = found.next()? {
            rows.push(
                (0..columns)
                    .map(|column| row.get_ref(column).map(Value::from))
                    .collect::<rusqlite::Result<_>>()?,
            );
        }
        answers.push(rows);
    }
    transaction.commit()?;
    Ok(answers)
}

#[cfg(feature = "engine")]
#[expect(unsafe_code, reason = "SQLite has no safe way to read its cache use")]
fn cache_used(connection: &Connection) -> i64 {
    let (mut current, mut highest) = (0, 0);
    // SAFETY: the handle is open while `connection` is borrowed.
    let handle = unsafe { connection.handle() };
    // SAFETY: the call only writes its counters into the two integers.
    unsafe {
        rusqlite::ffi::sqlite3_db_status(
            handle,
            rusqlite::ffi::SQLITE_DBSTATUS_CACHE_USED,
            &raw mut current,
            &raw mut highest,
            0,
        );
    }
    i64::from(current)
}

#[cfg(feature = "engine")]
#[derive(Debug, thiserror::Error)]
pub enum OpenError {
    #[error("the database was written by schema {0}")]
    Schema(i64),
    #[error(transparent)]
    Sqlite(#[from] rusqlite::Error),
    #[error("search document {id} did not parse: {source}")]
    Document { id: i64, source: serde_json::Error },
    #[error("the rebuilt search index has {indexed} entries for {documents} documents")]
    Incomplete { indexed: i64, documents: i64 },
}

#[cfg(feature = "engine")]
/// Gets a database ready for use, creating or upgrading its tables as needed.
///
/// # Errors
/// Fails when the file is not a search database, or one of another version.
pub fn prepare(connection: &Connection, write_ahead_log: bool) -> Result<(), OpenError> {
    prepare_schema(connection)?;
    if write_ahead_log {
        connection.pragma_update(None, "journal_mode", "WAL")?;
        connection.pragma_update(None, "journal_size_limit", LOG_BYTES)?;
    }
    connection.pragma_update(None, "synchronous", "NORMAL")?;
    connection.pragma_update(None, "cache_size", -CACHE_KIB)?;
    Ok(())
}

#[cfg(feature = "engine")]
fn schema_version(connection: &Connection) -> rusqlite::Result<i64> {
    connection.pragma_query_value(None, "user_version", |row| row.get(0))
}

#[cfg(feature = "engine")]
fn prepare_schema(connection: &Connection) -> Result<(), OpenError> {
    let version = schema_version(connection)?;
    if version == SCHEMA {
        return Ok(());
    }
    if !matches!(version, 0..=2) {
        return Err(OpenError::Schema(version));
    }
    if version == 0 {
        connection.pragma_update(None, "auto_vacuum", "INCREMENTAL")?;
    }
    let transaction =
        rusqlite::Transaction::new_unchecked(connection, rusqlite::TransactionBehavior::Immediate)?;
    match schema_version(&transaction)? {
        0 => {
            let has_tables: bool =
                transaction.query_row("SELECT EXISTS(SELECT 1 FROM sqlite_schema)", [], |row| {
                    row.get(0)
                })?;
            if has_tables {
                return Err(OpenError::Schema(0));
            }
            transaction.execute_batch(SCHEMA_SQL)?;
            transaction.execute_batch(FTS_SQL)?;
            transaction.execute_batch(ATTACHMENT_INDEX_SQL)?;
        }
        1 => migrate_v1(&transaction)?,
        2 => {}
        SCHEMA => return Ok(()),
        version => return Err(OpenError::Schema(version)),
    }
    transaction.execute_batch(HISTORY_TEXT_SQL)?;
    transaction.pragma_update(None, "user_version", SCHEMA)?;
    transaction.commit()?;
    Ok(())
}

#[cfg(feature = "engine")]
fn migrate_v1(connection: &Connection) -> Result<(), OpenError> {
    #[derive(Deserialize)]
    struct IndexedFields {
        body: String,
        has_link: bool,
        attachments: Vec<serde::de::IgnoredAny>,
        #[serde(default)]
        media: Vec<serde::de::IgnoredAny>,
    }

    connection.execute_batch(
        "ALTER TABLE doc ADD COLUMN attachment INTEGER NOT NULL DEFAULT 0;
         DROP TRIGGER doc_deleted;
         DROP TABLE fts_vocab;
         DROP TABLE fts;",
    )?;
    connection.execute_batch(FTS_SQL)?;
    {
        let mut documents = connection.prepare("SELECT id, json FROM doc")?;
        let mut rows = documents.query([])?;
        let mut attachment = connection.prepare("UPDATE doc SET attachment = 1 WHERE id = ?1")?;
        let mut indexed_text =
            connection.prepare("INSERT INTO fts (rowid, text) VALUES (?1, ?2)")?;
        while let Some(row) = rows.next()? {
            let id: i64 = row.get(0)?;
            let json: Vec<u8> = row.get(1)?;
            let fields: IndexedFields = serde_json::from_slice(&json)
                .map_err(|source| OpenError::Document { id, source })?;
            if fields.has_link || !fields.attachments.is_empty() || !fields.media.is_empty() {
                attachment.execute([id])?;
            }
            indexed_text.execute((id, sable_search::matching::indexed_text(&fields.body)))?;
        }
    }
    connection.execute_batch(ATTACHMENT_INDEX_SQL)?;
    verify_index(connection)
}

#[cfg(feature = "engine")]
/// Checks that the full-text index is readable and covers the stored documents.
///
/// # Errors
/// Fails if FTS reports corruption or the rows differ.
pub fn verify_index(connection: &Connection) -> Result<(), OpenError> {
    connection.execute_batch("INSERT INTO fts (fts) VALUES ('integrity-check');")?;
    let (documents, indexed): (i64, i64) = connection.query_row(
        "SELECT (SELECT count(*) FROM doc),
                (SELECT count(*) FROM fts)",
        [],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    if documents != indexed {
        return Err(OpenError::Incomplete { indexed, documents });
    }
    let indexed = connection.query_row(
        "SELECT count(*) FROM doc JOIN fts ON fts.rowid = doc.id",
        [],
        |row| row.get(0),
    )?;
    if documents != indexed {
        return Err(OpenError::Incomplete { indexed, documents });
    }
    Ok(())
}

#[cfg(feature = "engine")]
const SCHEMA_SQL: &str =
    "CREATE TABLE meta (key TEXT PRIMARY KEY, value BLOB NOT NULL) WITHOUT ROWID;
                 CREATE TABLE room (
                     room_id TEXT PRIMARY KEY,
                     floor INTEGER NOT NULL DEFAULT 0
                 ) WITHOUT ROWID;
                 CREATE TABLE doc (
                     id INTEGER PRIMARY KEY,
                     room_id TEXT NOT NULL,
                     event_id TEXT NOT NULL,
                     ts INTEGER NOT NULL,
                     sender TEXT NOT NULL,
                     state INTEGER NOT NULL,
                     attachment INTEGER NOT NULL,
                     json BLOB NOT NULL
                 );
                 CREATE UNIQUE INDEX doc_by_event ON doc (room_id, event_id);
                 CREATE INDEX doc_by_age ON doc (room_id, ts, event_id);
                 CREATE INDEX doc_by_ts ON doc (ts);
                 CREATE TABLE classified (
                     room_id TEXT NOT NULL,
                     event_id TEXT NOT NULL,
                     ts INTEGER NOT NULL,
                     PRIMARY KEY (room_id, event_id)
                 ) WITHOUT ROWID;
                 CREATE INDEX classified_by_age ON classified (room_id, ts);
                 CREATE TABLE edit (
                     room_id TEXT NOT NULL,
                     edit_id TEXT NOT NULL,
                     target_id TEXT NOT NULL,
                     PRIMARY KEY (room_id, edit_id)
                 ) WITHOUT ROWID;
                 CREATE INDEX edit_by_target ON edit (room_id, target_id);
                 CREATE TABLE redacted (
                     room_id TEXT NOT NULL,
                     event_id TEXT NOT NULL,
                     PRIMARY KEY (room_id, event_id)
                 ) WITHOUT ROWID;
                 CREATE TABLE pending_edit (
                     room_id TEXT NOT NULL,
                     target_id TEXT NOT NULL,
                     edit_id TEXT NOT NULL,
                     event BLOB NOT NULL,
                     PRIMARY KEY (room_id, edit_id)
                 ) WITHOUT ROWID;
                 CREATE INDEX pending_edit_by_target ON pending_edit (room_id, target_id);";

#[cfg(feature = "engine")]
const FTS_SQL: &str = "
                 -- Terms arrive split by our tokenizer, so only white space may
                 -- separate them. The default categories also cut at marks and
                 -- symbols, which breaks Indic, Khmer, Myanmar and Lao words and
                 -- drops emoji.
                 CREATE VIRTUAL TABLE fts USING fts5(
                     text,
                     content = '',
                     contentless_delete = 1,
                     tokenize = \"unicode61 remove_diacritics 0 categories 'L* M* N* P* S* C*'\"
                 );
                 CREATE VIRTUAL TABLE fts_vocab USING fts5vocab(fts, row);
                 CREATE TRIGGER doc_deleted AFTER DELETE ON doc
                     BEGIN DELETE FROM fts WHERE rowid = old.id; END;";

#[cfg(feature = "engine")]
const ATTACHMENT_INDEX_SQL: &str =
    "CREATE INDEX doc_by_attachment ON doc (room_id, ts, event_id) WHERE attachment = 1;";

#[cfg(feature = "engine")]
const HISTORY_TEXT_SQL: &str = "
    CREATE VIRTUAL TABLE history_text USING fts5(
        folded, body UNINDEXED, tokenize='trigram case_sensitive 1', detail=none
    );
    CREATE TRIGGER history_text_deleted AFTER DELETE ON doc WHEN old.attachment = 1
        BEGIN DELETE FROM history_text WHERE rowid = old.id; END;
    CREATE TRIGGER history_text_updated AFTER UPDATE OF json ON doc WHEN old.attachment = 1
        BEGIN DELETE FROM history_text WHERE rowid = old.id; END;";

#[cfg(all(test, feature = "engine"))]
mod tests {
    use super::*;

    fn statement(sql: &str, params: Vec<Value>) -> Statement {
        Statement {
            sql: sql.to_owned(),
            params,
        }
    }

    #[test]
    fn every_kind_of_value_survives_the_wire() {
        let request = Request {
            id: 7,
            database: "account".to_owned(),
            remove: false,
            statements: vec![statement(
                "SELECT ?1, ?2, ?3, ?4, ?5",
                vec![
                    Value::Null,
                    Value::Integer(i64::MIN),
                    Value::Real(1.5),
                    Value::Text("สวัสดี".to_owned()),
                    Value::Blob(vec![0, 255, 7]),
                ],
            )],
        };

        let decoded: Request = decode(&encode(&request)).unwrap();

        assert_eq!(decoded.id, 7);
        assert_eq!(decoded.database, "account");
        assert_eq!(decoded.statements, request.statements);
    }

    #[test]
    fn a_response_carries_its_error_text() {
        let failed = Response {
            id: 3,
            result: Err("no such table".to_owned()),
        };
        let decoded: Response = decode(&encode(&failed)).unwrap();
        assert_eq!(decoded.result, Err("no such table".to_owned()));
    }

    #[test]
    fn a_batch_answers_per_statement_and_is_all_or_nothing() {
        let mut connection = Connection::open_in_memory().unwrap();
        prepare(&connection, false).unwrap();

        let answers = run_batch(
            &mut connection,
            &[
                statement(
                    "INSERT INTO meta (key, value) VALUES (?1, ?2)",
                    vec![Value::Text("a".to_owned()), Value::Blob(vec![1])],
                ),
                statement("SELECT key, value FROM meta", Vec::new()),
            ],
        )
        .unwrap();
        assert_eq!(answers[0], Rows::new());
        assert_eq!(
            answers[1],
            [vec![Value::Text("a".to_owned()), Value::Blob(vec![1])]]
        );

        let failed = run_batch(
            &mut connection,
            &[
                statement("DELETE FROM meta", Vec::new()),
                statement("SELECT * FROM missing", Vec::new()),
            ],
        );
        failed.unwrap_err();
        let kept = run_batch(
            &mut connection,
            &[statement("SELECT count(*) FROM meta", Vec::new())],
        )
        .unwrap();
        assert_eq!(kept[0], [vec![Value::Integer(1)]]);
    }

    fn version_one() -> rusqlite::Result<Connection> {
        let connection = Connection::open_in_memory()?;
        connection.pragma_update(None, "user_version", 1)?;
        connection.execute_batch(&SCHEMA_SQL.replace("attachment INTEGER NOT NULL,", ""))?;
        connection.execute_batch(
            "CREATE VIRTUAL TABLE fts USING fts5(
                 text, content = '', contentless_delete = 1,
                 tokenize = 'unicode61 remove_diacritics 0'
             );
             CREATE VIRTUAL TABLE fts_vocab USING fts5vocab(fts, row);
             CREATE TRIGGER doc_deleted AFTER DELETE ON doc
                 BEGIN DELETE FROM fts WHERE rowid = old.id; END;
             INSERT INTO room VALUES ('!room:example.org', 50);
             INSERT INTO meta VALUES ('crawl', x'0102');
             INSERT INTO classified VALUES ('!room:example.org', '$attachment', 100);
             INSERT INTO edit VALUES ('!room:example.org', '$revision', '$attachment');
             INSERT INTO redacted VALUES ('!room:example.org', '$redacted');
             INSERT INTO pending_edit VALUES
                 ('!room:example.org', '$target', '$pending', x'0103');
             INSERT INTO fts(rowid, text) VALUES(7, 'migration');",
        )?;
        Ok(connection)
    }

    #[test]
    fn upgrading_v1_keeps_rows_and_checkpoints_and_rebuilds_search() {
        let connection = version_one().unwrap();
        let json =
            r#"{"body":"migration 🎉","has_link":false,"attachments":[],"media":[[null,{}]]}"#
                .as_bytes();
        connection
            .execute(
                "INSERT INTO doc VALUES (7, '!room:example.org', '$attachment', 100,
                                         '@alice:example.org', 0, ?1)",
                [json],
            )
            .unwrap();

        prepare(&connection, false).unwrap();
        prepare(&connection, false).unwrap();

        let retained: (i64, Vec<u8>, i64, i64, i64, i64, i64) = connection
            .query_row(
                "SELECT (SELECT floor FROM room), (SELECT value FROM meta WHERE key = 'crawl'),
                        (SELECT count(*) FROM classified), (SELECT count(*) FROM edit),
                        (SELECT count(*) FROM redacted), (SELECT count(*) FROM pending_edit),
                        (SELECT attachment FROM doc)",
                [],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get(3)?,
                        row.get(4)?,
                        row.get(5)?,
                        row.get(6)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(retained, (50, vec![1, 2], 1, 1, 1, 1, 1));
        assert_eq!(schema_version(&connection).unwrap(), SCHEMA);
        let (id, bytes): (i64, Vec<u8>) = connection
            .query_row(
                "SELECT doc.id, doc.json FROM fts JOIN doc ON doc.id = fts.rowid
                 WHERE fts MATCH ?1",
                [r#""🎉""#],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap();
        assert_eq!(id, 7);
        assert_eq!(bytes, json);
        connection.execute("DELETE FROM doc", []).unwrap();
        let indexed: i64 = connection
            .query_row("SELECT count(*) FROM fts", [], |row| row.get(0))
            .unwrap();
        assert_eq!(indexed, 0);
    }

    #[test]
    fn a_failed_upgrade_rolls_back_and_can_be_retried() {
        let connection = version_one().unwrap();
        connection
            .execute_batch(
                "INSERT INTO doc VALUES (7, '!room:example.org', '$attachment', 100,
                                         '@alice:example.org', 0, x'01');",
            )
            .unwrap();
        assert!(matches!(
            prepare(&connection, false),
            Err(OpenError::Document { id: 7, .. })
        ));
        assert_eq!(schema_version(&connection).unwrap(), 1);
        let original: Vec<u8> = connection
            .query_row(
                "SELECT doc.json FROM fts JOIN doc ON doc.id = fts.rowid WHERE fts MATCH 'migration'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(original, [1]);
        connection
            .execute(
                "UPDATE doc SET json = ?1",
                [br#"{"body":"migration","has_link":false,"attachments":[]}"#.as_slice()],
            )
            .unwrap();
        prepare(&connection, false).unwrap();
        assert_eq!(schema_version(&connection).unwrap(), SCHEMA);
    }
}
