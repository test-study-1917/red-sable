#![expect(
    clippy::expect_used,
    clippy::unwrap_used,
    reason = "the test helpers require known fixture data and fail fast"
)]

use std::io::{BufRead, BufReader, Seek, Write};
use std::sync::Arc;
use std::time::Duration;

use matrix_sdk::Client;
use matrix_sdk::config::SyncSettings;
use matrix_sdk::encryption::VerificationState;
use matrix_sdk::ruma::api::client::uiaa;
use matrix_sdk::ruma::{RoomId, event_id, room_id, user_id};
use matrix_sdk::store::RoomLoadSettings;
use matrix_sdk::test_utils::mocks::MatrixMockServer;
use sable_sql::{Value, statement};

use super::{Header, new_key, print_key};
use crate::protocol::{CoreEvent, RpcCode};
use crate::search::MessageIndex;
use crate::search::history::{HistoryProgress, Span};
use crate::search::store::Store;
use crate::search::tests::{document, in_restored_room};
use crate::{Core, SignedIn};

fn backup_room() -> &'static RoomId {
    room_id!("!search-backup:example.org")
}

async fn sqlite_index(session: &SignedIn, path: &std::path::Path) -> Store {
    let store = Store::open_account(path.to_str().unwrap()).await;
    assert!(store.durable(), "the fixture must use a real SQLite file");
    *session.state().search_index.lock().await = MessageIndex::with_store(store.clone());
    store
}

async fn export(session: &SignedIn, file: &mut std::fs::File) -> (String, String) {
    let backup = session.start_search_backup_export().await.unwrap();
    writeln!(file, "{}", backup.header).unwrap();
    loop {
        let next = session
            .next_search_backup_chunk(&backup.operation_id)
            .await
            .unwrap();
        writeln!(file, "{}", next.chunk).unwrap();
        if next.done {
            return (backup.header, backup.recovery_key);
        }
    }
}

async fn restore(session: &SignedIn, file: &mut std::fs::File, header: &str, key: Option<String>) {
    let operation = session
        .start_search_backup_import(header, key)
        .await
        .unwrap()
        .operation_id;
    for validate in [true, false] {
        file.rewind().unwrap();
        let mut lines = BufReader::new(&mut *file).lines();
        assert_eq!(
            lines.next().unwrap().unwrap(),
            header,
            "the file header matches"
        );
        for line in lines {
            session
                .import_search_backup_chunk(&operation, &line.unwrap())
                .await
                .unwrap();
        }
        if validate {
            session
                .check_search_backup_import(&operation)
                .await
                .unwrap();
        }
    }
    session
        .finish_search_backup_import(&operation)
        .await
        .unwrap();
}

async fn seed(store: &Store, room: &RoomId, count: usize) {
    for start in (0..count).step_by(128) {
        let documents = (start..(start + 128).min(count))
            .map(|n| {
                document(
                    &format!("indexed-{n:06}"),
                    if n == 0 {
                        "antiquarian lavender"
                    } else {
                        "retained conversations"
                    },
                    "@alice:example.org",
                    n as u64 + 1,
                    None,
                    Vec::new(),
                )
            })
            .collect::<Vec<_>>();
        let classified = documents
            .iter()
            .map(|document| (document.event_id.clone(), document.origin_server_ts))
            .collect();
        store
            .room(room)
            .await
            .unwrap()
            .import(documents, classified, Vec::new())
            .await
            .unwrap();
    }
}

async fn count(store: &Store, room: &RoomId) -> u64 {
    store
        .rows(statement!(
            "SELECT count(*) FROM doc WHERE room_id = ?1",
            room.as_str()
        ))
        .await
        .unwrap()
        .first()
        .and_then(|row| row.first())
        .and_then(Value::as_u64)
        .unwrap()
}

#[tokio::test]
#[ignore = "round-trips a 200,000-message SQLite index"]
async fn portable_search_backup_round_trips_two_hundred_thousand_messages() {
    let server = MatrixMockServer::new().await;
    let source =
        crate::test_support::session_for(&server, server.client_builder().build().await).await;
    let target =
        crate::test_support::session_for(&server, server.client_builder().build().await).await;
    let source_path = tempfile::tempdir().unwrap();
    let target_path = tempfile::tempdir().unwrap();
    let source_store = sqlite_index(&source, source_path.path()).await;
    let target_store = sqlite_index(&target, target_path.path()).await;
    let messages = 200_000;
    seed(&source_store, backup_room(), messages).await;

    let mut file = tempfile::tempfile().unwrap();
    let (header, key) = export(&source, &mut file).await;
    drop(source_store);
    drop(source);
    drop(source_path);
    restore(&target, &mut file, &header, Some(key.clone())).await;
    assert_eq!(count(&target_store, backup_room()).await, messages as u64);
    assert!(
        target_store
            .is_classified(backup_room(), "$indexed-199999")
            .await
            .unwrap()
    );
    let room = backup_room().to_owned();
    let index = target.state().search_index.lock().await;
    let old = in_restored_room(&index, &room, "antiquarian lavender", 5).await;
    assert_eq!(old.len(), 1);
    assert_eq!(old[0].event_id, "$indexed-000000");
    drop(index);
    restore(&target, &mut file, &header, Some(key)).await;
    assert_eq!(count(&target_store, backup_room()).await, messages as u64);
}

#[tokio::test]
async fn portable_search_backup_authenticates_account_key_order_and_eof_before_merging() {
    let server = MatrixMockServer::new().await;
    let source =
        crate::test_support::session_for(&server, server.client_builder().build().await).await;
    let target =
        crate::test_support::session_for(&server, server.client_builder().build().await).await;
    let source_path = tempfile::tempdir().unwrap();
    let target_path = tempfile::tempdir().unwrap();
    let source_store = sqlite_index(&source, source_path.path()).await;
    let target_store = sqlite_index(&target, target_path.path()).await;
    seed(&source_store, backup_room(), 2).await;
    let mut file = tempfile::tempfile().unwrap();
    let (header, key) = export(&source, &mut file).await;
    assert!(
        matches!(Header::parse(&header, user_id!("@someone-else:example.org")), Err(error) if matches!(error.code, RpcCode::SearchBackupWrongAccount))
    );

    file.rewind().unwrap();
    let frames = BufReader::new(&mut file)
        .lines()
        .skip(1)
        .collect::<Result<Vec<_>, _>>()
        .unwrap();
    assert!(!frames.iter().any(|line| line.contains("lavender")));
    let wrong_key = print_key(&new_key().unwrap());
    let wrong = target
        .start_search_backup_import(&header, Some(wrong_key))
        .await
        .unwrap()
        .operation_id;
    assert!(
        matches!(target.import_search_backup_chunk(&wrong, &frames[0]).await, Err(error) if matches!(error.code, RpcCode::InvalidBackup))
    );

    let start = target
        .start_search_backup_import(&header, Some(key.clone()))
        .await
        .unwrap()
        .operation_id;
    let (first, rest) = frames[0].split_at(1);
    let tampered = format!("{}{rest}", if first == "A" { "B" } else { "A" });
    for frame in [&tampered, &frames[1]] {
        assert!(
            matches!(target.import_search_backup_chunk(&start, frame).await, Err(error) if matches!(error.code, RpcCode::InvalidBackup))
        );
    }
    for frame in &frames[..frames.len() - 1] {
        target
            .import_search_backup_chunk(&start, frame)
            .await
            .unwrap();
    }
    assert!(
        matches!(target.check_search_backup_import(&start).await, Err(error) if matches!(error.code, RpcCode::InvalidBackup))
    );
    assert_eq!(count(&target_store, backup_room()).await, 0);

    target
        .import_search_backup_chunk(&start, frames.last().unwrap())
        .await
        .unwrap();
    target.check_search_backup_import(&start).await.unwrap();
    assert!(
        matches!(target.import_search_backup_chunk(&start, &tampered).await, Err(error) if matches!(error.code, RpcCode::InvalidBackup))
    );
    assert_eq!(count(&target_store, backup_room()).await, 0);
    restore(&target, &mut file, &header, Some(key)).await;
    assert_eq!(count(&target_store, backup_room()).await, 2);
}

#[tokio::test]
async fn portable_search_backup_preserves_newer_edits_tombstones_and_history_coverage() {
    let server = MatrixMockServer::new().await;
    let source =
        crate::test_support::session_for(&server, server.client_builder().build().await).await;
    let target =
        crate::test_support::session_for(&server, server.client_builder().build().await).await;
    let source_path = tempfile::tempdir().unwrap();
    let target_path = tempfile::tempdir().unwrap();
    let source_store = sqlite_index(&source, source_path.path()).await;
    let target_store = sqlite_index(&target, target_path.path()).await;
    let sender = "@alice:example.org";
    let old = document("edited", "older content", sender, 101, None, Vec::new());
    let gone = document("gone", "redacted content", sender, 102, None, Vec::new());
    let kept = document("kept", "original content", sender, 104, None, Vec::new());
    let newer = crate::search::Document {
        edited_at: Some(111),
        edit_id: Some(event_id!("$edit").to_owned()),
        body: "newer revision".to_owned(),
        ..old.clone()
    };
    let mut source_tx = source_store.room(backup_room()).await.unwrap();
    source_tx.record_redacted(&gone.event_id);
    source_tx
        .import(vec![old, kept], Vec::new(), Vec::new())
        .await
        .unwrap();
    let mut target_tx = target_store.room(backup_room()).await.unwrap();
    target_tx
        .import(vec![newer, gone], Vec::new(), Vec::new())
        .await
        .unwrap();
    let mut source_range = HistoryProgress::default();
    source_range.cover(Span {
        after: 100,
        before: 200,
    });
    source_store
        .save_history_progress(backup_room(), &source_range)
        .await
        .unwrap();
    let mut target_range = HistoryProgress::default();
    target_range.cover(Span {
        after: 190,
        before: 300,
    });
    target_store
        .save_history_progress(backup_room(), &target_range)
        .await
        .unwrap();

    let mut file = tempfile::tempfile().unwrap();
    let (header, key) = export(&source, &mut file).await;
    for _ in 0..2 {
        restore(&target, &mut file, &header, Some(key.clone())).await;
    }
    let room = backup_room().to_owned();
    let index = target.state().search_index.lock().await;
    let results = in_restored_room(&index, &room, "newer revision", 5).await;
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].event_id, "$edited");
    assert!(
        in_restored_room(&index, &room, "redacted", 5)
            .await
            .is_empty()
    );
    assert!(
        target_store
            .room(&room)
            .await
            .unwrap()
            .document(event_id!("$gone"))
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(count(&target_store, backup_room()).await, 2);
    assert!(
        target_store
            .load_history_progress(backup_room())
            .await
            .unwrap()
            .missing(
                Span {
                    after: 100,
                    before: 300
                },
                0,
            )
            .is_empty()
    );
}

async fn attach(
    client: Client,
    name: &str,
) -> (Arc<Core>, tokio::sync::mpsc::UnboundedReceiver<CoreEvent>) {
    let (core, events) = Core::new(name, Box::new(crate::store::MemorySessionStore::default()));
    crate::test_support::set_session(
        &core,
        Some(crate::session::Session {
            account_id: name.to_owned(),
            homeserver: client.homeserver().to_string(),
            oauth: false,
            state: Arc::default(),
            sync_service: Arc::new(
                matrix_sdk_ui::sync_service::SyncService::builder(client.clone())
                    .build()
                    .await
                    .unwrap(),
            ),
            client,
        }),
    );
    core.signed_in()
        .unwrap()
        .watch_search_backup(core.lifecycle.current());
    (core, events)
}

async fn sync_until<T>(client: &Client, mut ready: impl FnMut() -> Option<T>) -> T {
    tokio::time::timeout(Duration::from_secs(20), async {
        loop {
            client
                .sync_once(SyncSettings::default().timeout(Duration::from_millis(100)))
                .await
                .unwrap();
            if let Some(result) = ready() {
                return result;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("the Matrix device received the expected state")
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs SABLE_TEST_HOMESERVER"]
#[expect(
    clippy::too_many_lines,
    reason = "one sequential encrypted approval flow"
)]
async fn live_verified_device_explicitly_unlocks_only_the_requested_backup() {
    let base = std::env::var("SABLE_TEST_HOMESERVER").unwrap();
    let account = crate::live_member_tests::register(
        &reqwest::Client::new(),
        &base,
        &format!("searchbackup{}", crate::now_ms()),
    )
    .await;
    let source_path = tempfile::tempdir().unwrap();
    let target_path = tempfile::tempdir().unwrap();
    let source = Client::builder()
        .homeserver_url(&base)
        .sqlite_store(source_path.path(), Some("source test passphrase"))
        .build()
        .await
        .unwrap();
    let target = Client::builder()
        .homeserver_url(&base)
        .build()
        .await
        .unwrap();
    for client in [&source, &target] {
        client
            .matrix_auth()
            .login_username(&account.user_id, "pw-pw-pw-1")
            .send()
            .await
            .unwrap();
        client.sync_once(SyncSettings::default()).await.unwrap();
        client
            .encryption()
            .wait_for_e2ee_initialization_tasks()
            .await;
    }
    let (writer, _) = attach(source.clone(), "search-backup-source").await;
    let source_session = writer.signed_in().unwrap();
    let source_store = sqlite_index(&source_session, source_path.path()).await;
    seed(&source_store, backup_room(), 8).await;
    let mut file = tempfile::tempfile().unwrap();
    let (header, _) = export(&source_session, &mut file).await;
    let mut other_file = tempfile::tempfile().unwrap();
    let (other_header, _) = export(&source_session, &mut other_file).await;
    let (reader, mut responses) = attach(target.clone(), "search-backup-target").await;
    let target_session = reader.signed_in().unwrap();
    let target_store = sqlite_index(&target_session, target_path.path()).await;
    assert!(
        matches!(target_session.request_search_backup_key(&header).await,
        Err(error) if matches!(error.code, RpcCode::SearchBackupUnverified))
    );

    let matrix_user = source.user_id().unwrap().to_owned();
    if let Err(error) = source.encryption().bootstrap_cross_signing(None).await {
        let mut auth = uiaa::Password::new(
            uiaa::UserIdentifier::Matrix(uiaa::MatrixUserIdentifier::new(account.user_id)),
            "pw-pw-pw-1".to_owned(),
        );
        auth.session = error
            .as_uiaa_response()
            .expect("cross-signing UIAA")
            .session
            .clone();
        source
            .encryption()
            .bootstrap_cross_signing(Some(uiaa::AuthData::Password(auth)))
            .await
            .unwrap();
    }
    source
        .encryption()
        .request_user_identity(&matrix_user)
        .await
        .unwrap();
    source
        .encryption()
        .get_device(&matrix_user, target.device_id().unwrap())
        .await
        .unwrap()
        .unwrap()
        .verify()
        .await
        .unwrap();
    target
        .encryption()
        .request_user_identity(&matrix_user)
        .await
        .unwrap();
    sync_until(&target, || {
        (target.encryption().verification_state().get() == VerificationState::Verified)
            .then_some(())
    })
    .await;
    target
        .encryption()
        .get_device(&matrix_user, source.device_id().unwrap())
        .await
        .unwrap()
        .unwrap()
        .set_local_trust(matrix_sdk_base::crypto::LocalTrust::Verified)
        .await
        .unwrap();

    let matrix_session = source.matrix_auth().session().unwrap();
    drop(source_store);
    drop(source_session);
    drop(writer);
    drop(source);
    let source = Client::builder()
        .homeserver_url(&base)
        .sqlite_store(source_path.path(), Some("source test passphrase"))
        .build()
        .await
        .unwrap();
    source
        .matrix_auth()
        .restore_session(matrix_session, RoomLoadSettings::default())
        .await
        .unwrap();
    source
        .encryption()
        .request_user_identity(&matrix_user)
        .await
        .unwrap();
    sync_until(&source, || {
        (source.encryption().verification_state().get() == VerificationState::Verified)
            .then_some(())
    })
    .await;
    let (writer, _) = attach(source.clone(), "search-backup-reopened").await;
    let source_session = writer.signed_in().unwrap();
    assert_eq!(
        count(&source_session.search_store().await, backup_room()).await,
        0
    );

    let inspected = target_session.inspect_search_backup(&header).unwrap();
    for approved in [false, true] {
        target_session
            .request_search_backup_key(&header)
            .await
            .unwrap();
        let request = sync_until(&source, || {
            source_session.search_backup_requests().into_iter().next()
        })
        .await;
        assert_eq!(request.backup_id, inspected.backup_id);
        assert_eq!(request.device_id, target.device_id().unwrap().as_str());
        assert!(
            target_session
                .start_search_backup_import(&header, None)
                .await
                .is_err()
        );
        source_session
            .respond_to_search_backup_request(&request.request_id, approved)
            .await
            .unwrap();
        let response = sync_until(&target, || {
            while let Ok(event) = responses.try_recv() {
                if let CoreEvent::SearchBackupResponse {
                    backup_id,
                    approved,
                } = event
                {
                    return Some((backup_id, approved));
                }
            }
            None
        })
        .await;
        assert_eq!(response, (inspected.backup_id.clone(), approved));
        assert!(
            target_session
                .start_search_backup_import(&other_header, None)
                .await
                .is_err()
        );
    }
    restore(&target_session, &mut file, &header, None).await;
    assert_eq!(count(&target_store, backup_room()).await, 8);
    assert!(
        target_session
            .start_search_backup_import(&header, None)
            .await
            .is_err()
    );
}
