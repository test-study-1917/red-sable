use matrix_sdk::ruma::{event_id, room_id};
use matrix_sdk::test_utils::mocks::MatrixMockServer;
use serde_json::json;
use wiremock::matchers::{method, path, query_param, query_param_is_missing};
use wiremock::{Mock, ResponseTemplate};

use super::{HistoryProgress, Span, Store};
use crate::api::search::SearchOrder;
use crate::protocol::TimelineItemContentView;
use crate::search::IndexFilter;
use crate::search::crawl::{CrawlBatch, CrawlOutcome};
use crate::search::persist::Cover;

async fn open_search_store(session: &crate::SignedIn, directory: &std::path::Path) -> Store {
    let store = Store::open_account(directory.to_str().unwrap()).await;
    assert!(store.durable());
    session
        .state()
        .search_index
        .lock()
        .await
        .replace_store(store.clone());
    store
}

#[test]
fn missing_ranges_exclude_prior_coverage_but_include_evicted_history() {
    let mut progress = HistoryProgress::default();
    for (after, before) in [(40, 50), (10, 25), (20, 30), (51, 60)] {
        progress.cover(Span { after, before });
    }
    let gaps = progress.missing(
        Span {
            after: 0,
            before: 70,
        },
        16,
    );
    assert_eq!(
        gaps.iter()
            .map(|span| (span.after, span.before))
            .collect::<Vec<_>>(),
        [(61, 70), (31, 39), (0, 15),]
    );
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "a single persistent history lifecycle across two sessions"
)]
async fn shared_history_uses_a_saved_cursor_and_search_documents_after_reopen() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!persistent-history:example.org").to_owned();
    server.sync_joined_room(&client, &room_id).await;
    let directory = tempfile::tempdir().unwrap();
    let (core, _events) = crate::test_support::signed_in_core(&server, client.clone()).await;
    let session = core.signed_in().unwrap();
    let store = open_search_store(&session, directory.path()).await;
    let room_path = format!("/_matrix/client/v3/rooms/{room_id}/messages");
    Mock::given(method("GET"))
        .and(path(&room_path))
        .and(query_param_is_missing("from"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "start": "latest", "end": "resume", "chunk": [{
                "type": "m.room.message", "event_id": "$image", "sender": "@alice:example.org",
                "room_id": room_id, "origin_server_ts": 3000,
                "content": { "msgtype": "m.image", "body": "orchid.png", "url": "mxc://example.org/orchid", "info": { "mimetype": "image/png", "w": 80, "h": 60 } }
            }, {
                "type": "m.sticker", "event_id": "$sticker", "sender": "@alice:example.org",
                "room_id": room_id, "origin_server_ts": 2900,
                "content": { "body": "moai", "url": "mxc://example.org/moai", "info": {} }
            }],
        })))
        .expect(1)
        .mount(server.server())
        .await;
    let future = crate::now_ms() + 3_600_000;
    let first = session
        .extend_cached_history(&room_id, None, Some(future), None)
        .await
        .unwrap();
    let first_cursor = first.cursor.unwrap();
    assert!(first_cursor.through.unwrap() < future);
    assert_eq!(first_cursor.from, "resume");
    assert_eq!(
        first.items[0].event_id.as_deref(),
        Some(event_id!("$image"))
    );
    let hits = session
        .search_messages(
            "orchid",
            &IndexFilter::default(),
            SearchOrder::Oldest,
            10,
            0,
            0,
        )
        .await;
    assert_eq!(hits[0].event_id, event_id!("$image"));

    store.close().await;
    let (reopened, _events) = crate::test_support::signed_in_core(&server, client.clone()).await;
    let session = reopened.signed_in().unwrap();
    let store = open_search_store(&session, directory.path()).await;
    let previous = session
        .cached_history(&room_id, None, None, None)
        .await
        .unwrap();
    assert!(
        matches!(&previous.items[0].content, TimelineItemContentView::Image { source, width: Some(80), .. } if source == "mxc://example.org/orchid")
    );
    assert!(
        matches!(&previous.items[1].content, TimelineItemContentView::Sticker { source, body, .. } if source == "mxc://example.org/moai" && body == "moai")
    );
    Mock::given(method("GET"))
        .and(path(&room_path))
        .and(query_param("from", "resume"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "start": "resume", "chunk": [{
                "type": "m.room.message", "event_id": "$old", "sender": "@alice:example.org",
                "room_id": room_id, "origin_server_ts": 1000,
                "content": { "msgtype": "m.text", "body": "Older rooms remain searchable" }
            }],
        })))
        .expect(1)
        .mount(server.server())
        .await;
    let second = session
        .extend_cached_history(&room_id, None, Some(future), None)
        .await
        .unwrap();
    assert_eq!(second.items[0].event_id.as_deref(), Some(event_id!("$old")));
    assert!(second.cursor.is_none());

    let requests = server.server().received_requests().await.unwrap().len();
    let covered = session
        .extend_cached_history(&room_id, None, Some(future), None)
        .await
        .unwrap();
    assert!(covered.cursor.is_none());
    assert_eq!(
        server.server().received_requests().await.unwrap().len(),
        requests
    );
    assert_eq!(
        session
            .cached_history(&room_id, None, None, None)
            .await
            .unwrap()
            .items
            .len(),
        3
    );
    session.clear_cached_history(&room_id).await.unwrap();
    let cleared = session
        .cached_history(&room_id, None, None, None)
        .await
        .unwrap();
    assert!(cleared.items.is_empty());
    assert_eq!(
        cleared.clear_cutoff,
        store
            .cleared_history_rooms()
            .await
            .unwrap()
            .get(&room_id)
            .copied()
    );
    assert!(cleared.clear_cutoff.is_some());
    assert!(
        store
            .load_history_progress(&room_id)
            .await
            .unwrap()
            .is_empty()
    );
    assert!(
        session
            .search_messages(
                "orchid",
                &IndexFilter::default(),
                SearchOrder::Oldest,
                10,
                0,
                0
            )
            .await
            .is_empty()
    );
}

#[tokio::test]
async fn the_crawler_and_export_take_turns_at_the_same_cursor() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!shared-cursor:example.org").to_owned();
    server.sync_joined_room(&client, &room_id).await;
    let (core, _events) = crate::test_support::signed_in_core(&server, client).await;
    let session = core.signed_in().unwrap();
    let directory = tempfile::tempdir().unwrap();
    let _store = open_search_store(&session, directory.path()).await;
    let room_path = format!("/_matrix/client/v3/rooms/{room_id}/messages");
    Mock::given(method("GET"))
        .and(path(&room_path))
        .and(query_param("from", "export-cursor"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "start": "export-cursor", "end": "after-empty", "chunk": []
        })))
        .expect(1)
        .mount(server.server())
        .await;
    let chunks = [
        (None, "$new", 3000, Some("export-cursor")),
        (Some("after-empty"), "$middle", 2000, Some("crawl-cursor")),
        (Some("crawl-cursor"), "$old", 1000, None),
    ];
    for (from, event_id, timestamp, next) in chunks {
        let mut mock = Mock::given(method("GET")).and(path(&room_path));
        if let Some(from) = from {
            mock = mock.and(query_param("from", from));
        }
        if from.is_none() {
            mock = mock.and(query_param_is_missing("from"));
        }
        let mut response = json!({
            "start": from.unwrap_or("latest"),
            "chunk": [{
                "type": "m.room.message", "event_id": event_id, "sender": "@alice:example.org",
                "room_id": room_id, "origin_server_ts": timestamp,
                "content": { "msgtype": "m.text", "body": "Cursor handoff" }
            }],
        });
        if let Some(next) = next {
            response["end"] = json!(next);
        }
        mock.respond_with(ResponseTemplate::new(200).set_body_json(response))
            .expect(1)
            .mount(server.server())
            .await;
    }

    let first = session
        .extend_cached_history(&room_id, None, None, None)
        .await
        .unwrap();
    assert_eq!(first.cursor.unwrap().from, "export-cursor");
    assert!(matches!(
        session.crawl_once(&room_id).await.unwrap(),
        CrawlOutcome::Batch(CrawlBatch {
            reached_start: false,
            ..
        })
    ));
    session.crawl_once(&room_id).await.unwrap();
    let resumed = session
        .extend_cached_history(&room_id, None, None, None)
        .await
        .unwrap();
    assert!(resumed.cursor.is_none());
    assert_eq!(
        resumed.items[0].event_id.as_deref(),
        Some(event_id!("$old"))
    );
    let cached = session
        .cached_history(&room_id, None, None, None)
        .await
        .unwrap();
    assert_eq!(cached.items.len(), 3);
}

#[tokio::test]
async fn a_repeated_export_cursor_ends_the_crawl_without_replaying_the_page() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!same-cursor:example.org").to_owned();
    server.sync_joined_room(&client, &room_id).await;
    let (core, _events) = crate::test_support::signed_in_core(&server, client).await;
    let session = core.signed_in().unwrap();
    let directory = tempfile::tempdir().unwrap();
    let store = open_search_store(&session, directory.path()).await;
    let span = Span {
        after: 1000,
        before: 3000,
    };
    let mut history = HistoryProgress {
        head: Some(super::CheckedHead {
            event_id: None,
            through: span.before,
        }),
        ..Default::default()
    };
    history.cover(Span {
        after: 2001,
        ..span
    });
    history.scans.push(super::Scan {
        span,
        frontier: 2000,
        cursor: super::HistoryPageCursor {
            from: "export".into(),
            stop_at: Some(event_id!("$start").to_owned()),
            through: Some(span.before),
        },
    });
    store
        .save_history_progress(&room_id, &history)
        .await
        .unwrap();
    session
        .state()
        .search_crawl
        .lock()
        .advance(&room_id, Some("different".into()));
    Mock::given(method("GET"))
        .and(path(format!("/_matrix/client/v3/rooms/{room_id}/messages")))
        .and(query_param("from", "export"))
        .and(query_param_is_missing("filter"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "start": "export", "end": "export", "chunk": []
        })))
        .expect(1)
        .mount(server.server())
        .await;

    assert!(matches!(
        session.crawl_once(&room_id).await.unwrap(),
        CrawlOutcome::Batch(CrawlBatch {
            reached_start: true,
            exhausted: true,
            ..
        })
    ));
    assert!(!session.state().search_crawl.lock().has_token(&room_id));
}

#[tokio::test]
async fn export_uses_existing_peer_coverage_without_matrix_requests() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room_id = room_id!("!peer-coverage:example.org").to_owned();
    server.sync_joined_room(&client, &room_id).await;
    let (core, _events) = crate::test_support::signed_in_core(&server, client).await;
    let session = core.signed_in().unwrap();
    let directory = tempfile::tempdir().unwrap();
    let _store = open_search_store(&session, directory.path()).await;
    session.state().search_crawl.lock().cover(
        &room_id,
        Cover {
            from: 1000,
            until: 3001,
            resume: None,
            stops: false,
            anchor: None,
        },
    );
    let seen = server.server().received_requests().await.unwrap().len();
    let page = session
        .extend_cached_history(&room_id, Some(1000), Some(3000), None)
        .await
        .unwrap();
    assert!(page.items.is_empty());
    assert!(page.cursor.is_none());
    assert_eq!(
        server.server().received_requests().await.unwrap().len(),
        seen
    );
}

#[tokio::test]
async fn local_history_walks_equal_timestamps_across_joined_rooms_without_backfill() {
    use super::local::LocalHistoryFilter;
    use crate::protocol::RoomAttachmentKind;
    use crate::search::tests::document;

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let first = room_id!("!one:example.org");
    let second = room_id!("!two:example.org");
    for room in [first, second] {
        server.sync_joined_room(&client, room).await;
    }
    let dir = tempfile::tempdir().unwrap();
    let (core, _events) = crate::test_support::signed_in_core(&server, client).await;
    let session = core.signed_in().unwrap();
    let store = open_search_store(&session, dir.path()).await;
    Mock::given(method("GET"))
        .and(wiremock::matchers::path_regex(r"/rooms/[^/]+/messages$"))
        .respond_with(ResponseTemplate::new(500))
        .expect(0)
        .mount(server.server())
        .await;
    for (room, seed) in [
        (first, "first"),
        (second, "second"),
        (room_id!("!gone:example.org"), "gone"),
    ] {
        let mut tx = store.room(room).await.unwrap();
        tx.upsert(&document(
            seed,
            "这份预算盘点 https://example.org/report",
            "@alice:example.org",
            42,
            None,
            vec![],
        ))
        .await
        .unwrap();
        tx.commit().await.unwrap();
    }
    // A full page of non-matches at exactly the same time must not hide the matching tail.
    let mut tx = store.room(second).await.unwrap();
    for i in 0..super::HISTORY_BATCH {
        tx.upsert(&document(
            &format!("other-{i}"),
            "other",
            "@bob:example.org",
            42,
            None,
            vec![],
        ))
        .await
        .unwrap();
    }
    tx.upsert(&document(
        "out-of-range",
        "预算 https://example.org",
        "@alice:example.org",
        43,
        None,
        vec![],
    ))
    .await
    .unwrap();
    tx.commit().await.unwrap();
    let filter = LocalHistoryFilter {
        query: "预算".into(),
        sender: "ALICE".into(),
        kind: Some(RoomAttachmentKind::Link),
        search_text_attachments: false,
    };
    let page = session
        .local_history(Some(42), Some(42), None, &filter)
        .await
        .unwrap();
    assert!(page.items.is_empty());
    assert!(page.cursor.is_some());
    let next = session
        .local_history(Some(42), Some(42), page.cursor, &filter)
        .await
        .unwrap();
    assert!(next.cursor.is_none());
    assert_eq!(
        next.items
            .iter()
            .map(|item| (item.room_id.as_str(), item.event_id.as_str()))
            .collect::<Vec<_>>(),
        [(second.as_str(), "$second"), (first.as_str(), "$first")]
    );
    let images = LocalHistoryFilter {
        kind: Some(RoomAttachmentKind::Media),
        ..filter
    };
    let page = session
        .local_history(Some(43), Some(43), None, &images)
        .await
        .unwrap();
    assert!(page.items.is_empty() && page.cursor.is_none());
}

#[tokio::test]
async fn local_history_checks_the_body_and_exact_sender_after_prefiltering() {
    use super::local::LocalHistoryFilter;
    use crate::search::tests::document;

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room = room_id!("!local:example.org");
    server.sync_joined_room(&client, room).await;
    let dir = tempfile::tempdir().unwrap();
    let (core, _events) = crate::test_support::signed_in_core(&server, client).await;
    let session = core.signed_in().unwrap();
    let store = open_search_store(&session, dir.path()).await;
    let mut tx = store.room(room).await.unwrap();
    for (id, body, sender) in [
        ("hit", "项目预算 \"ÄBC\" 2026", "@alice:example.org"),
        ("other", "项目预算 \"ÄBC\" 2026", "@bob:example.org"),
        ("metadata-2026", "项目预算", "@alice:example.org"),
    ] {
        tx.upsert(&document(id, body, sender, 42, None, vec![]))
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();
    for query in ["预算 \"äbc\" 2026", "äbc", "2026"] {
        let filter = LocalHistoryFilter {
            query: query.into(),
            sender: "@alice:example.org".into(),
            kind: None,
            search_text_attachments: false,
        };
        let page = session
            .local_history(None, None, None, &filter)
            .await
            .unwrap();
        assert_eq!(page.items.len(), 1, "{query}");
        assert_eq!(page.items[0].event_id, event_id!("$hit"), "{query}");
    }
}

#[tokio::test]
async fn history_documents_seek_without_skipping_timestamp_ties_or_widening_the_span() {
    use super::HistoryCacheCursor;
    use crate::search::tests::document;

    let dir = tempfile::tempdir().unwrap();
    let store = Store::open_account(dir.path().to_str().unwrap()).await;
    let room = room_id!("!seek:example.org");
    let mut tx = store.room(room).await.unwrap();
    for (id, ts) in [("new", 44), ("c", 42), ("b", 42), ("a", 42), ("old", 41)] {
        tx.upsert(&document(id, "body", "@a:example.org", ts, None, vec![]))
            .await
            .unwrap();
    }
    tx.commit().await.unwrap();

    for (timestamp, before) in [(42, 50), (43, 42)] {
        let cursor = HistoryCacheCursor {
            timestamp,
            event_id: event_id!("$c").to_owned(),
        };
        let docs = store
            .history_documents(room, Span { after: 42, before }, Some(&cursor))
            .await
            .unwrap();
        let ids: Vec<_> = docs.iter().map(|doc| doc.event_id.as_str()).collect();
        if timestamp == 42 {
            assert_eq!(ids, ["$b", "$a"]);
        } else {
            assert_eq!(ids, ["$c", "$b", "$a"]);
        }
    }
}

fn text_file_document(source: &str, filename: &str) -> crate::search::Document {
    let mut document = crate::search::tests::document(
        "file",
        filename,
        "@alice:example.org",
        42,
        Some(crate::protocol::SearchAttachment::File),
        vec![],
    );
    document.media.push((
        None,
        crate::protocol::RoomAttachmentContentView::File {
            filename: filename.to_owned(),
            source: source.to_owned(),
            mime: None,
            size: None,
        },
    ));
    document
}

#[tokio::test]
async fn history_indexes_cached_files_locally_and_forgets_replaced_files() {
    use super::local::LocalHistoryFilter;
    use crate::protocol::RoomAttachmentKind;
    use matrix_sdk::ruma::api::MatrixVersion;
    let server = MatrixMockServer::new().await;
    let client = server
        .client_builder()
        .server_versions(vec![MatrixVersion::V1_11])
        .build()
        .await;
    let room = room_id!("!files:example.org").to_owned();
    server.sync_joined_room(&client, &room).await;
    let dir = tempfile::tempdir().unwrap();
    let (core, _events) = crate::test_support::signed_in_core(&server, client).await;
    let session = core.signed_in().unwrap();
    let store = open_search_store(&session, dir.path()).await;
    let source = "mxc://example.org/daily";
    let mut tx = store.room(&room).await.unwrap();
    let document = text_file_document(source, "Daily.MD");
    tx.upsert(&document).await.unwrap();
    tx.commit().await.unwrap();
    let message = "\u{feff}# 🌏\r\n年度预算 BUDGET \"A\"";
    Mock::given(method("GET"))
        .and(path("/_matrix/client/v1/media/download/example.org/daily"))
        .respond_with(ResponseTemplate::new(200).set_body_string(message))
        .expect(1)
        .mount(server.server())
        .await;
    let ids = [document.event_id.clone()];
    let unavailable = session
        .history_attachments(&room, &ids, "预算", false)
        .await
        .unwrap();
    assert!(!unavailable.items[0].cached);
    let mut filter = LocalHistoryFilter {
        query: "预算".into(),
        sender: "alice".into(),
        kind: Some(RoomAttachmentKind::File),
        search_text_attachments: true,
    };
    let page = session
        .local_history(None, None, None, &filter)
        .await
        .unwrap();
    assert!(page.items.is_empty());
    session
        .fetch_media(source.to_owned(), 0, 0, false)
        .await
        .unwrap();
    let page = session
        .local_history(Some(42), Some(42), None, &filter)
        .await
        .unwrap();
    let hit = page.items[0]
        .attachment
        .as_ref()
        .unwrap()
        .hit
        .as_ref()
        .unwrap();
    assert_eq!(hit.start, 7);
    assert_eq!(hit.snippet, "# 🌏\n年度预算 BUDGET \"A\"");
    filter.search_text_attachments = false;
    let page = session
        .local_history(Some(42), Some(42), None, &filter)
        .await
        .unwrap();
    assert!(page.items.is_empty());
    filter.query = "daily.md".into();
    let page = session
        .local_history(Some(42), Some(42), None, &filter)
        .await
        .unwrap();
    assert_eq!(page.items[0].event_id, ids[0]);
    assert!(page.items[0].attachment.is_none());
    session.forget_media(source.to_owned()).await.unwrap();
    filter.search_text_attachments = true;
    for query in ["预", "年度预算", "Budget", "\"A\""] {
        filter.query = query.into();
        let page = session
            .local_history(None, None, None, &filter)
            .await
            .unwrap();
        assert_eq!(page.items.len(), 1, "{query}");
        assert_eq!(page.items[0].event_id, ids[0]);
    }
    let hits = session
        .search_messages(
            "预算",
            &IndexFilter::default(),
            SearchOrder::Oldest,
            10,
            0,
            0,
        )
        .await;
    assert!(hits.is_empty());
    let mut tx = store.room(&room).await.unwrap();
    tx.upsert(&text_file_document("mxc://example.org/other", "Daily.MD"))
        .await
        .unwrap();
    tx.commit().await.unwrap();
    let changed = session
        .history_attachments(&room, &ids, "预算", false)
        .await
        .unwrap();
    assert!(!changed.items[0].cached);
    assert!(changed.items[0].hit.is_none());
}

#[tokio::test]
async fn history_only_downloads_encrypted_files_on_request_and_clears_their_index() {
    use matrix_sdk::ruma::{self, api::MatrixVersion};
    use std::io::Read;
    let server = MatrixMockServer::new().await;
    let client = server
        .client_builder()
        .server_versions(vec![MatrixVersion::V1_11])
        .build()
        .await;
    let room = room_id!("!files:example.org").to_owned();
    server.sync_joined_room(&client, &room).await;
    let dir = tempfile::tempdir().unwrap();
    let (core, _events) = crate::test_support::signed_in_core(&server, client).await;
    let session = core.signed_in().unwrap();
    let store = open_search_store(&session, dir.path()).await;
    let mut plaintext = std::io::Cursor::new("👋新闻 check");
    let mut encryptor = matrix_sdk_base::crypto::AttachmentEncryptor::new(&mut plaintext);
    let mut ciphertext = Vec::new();
    encryptor.read_to_end(&mut ciphertext).unwrap();
    let keys = encryptor.finish();
    let file = ruma::events::room::EncryptedFile::new(
        ruma::OwnedMxcUri::from("mxc://example.org/sealed"),
        keys.encryption_info,
        keys.hashes,
    );
    let source =
        serde_json::to_string(&ruma::events::room::MediaSource::Encrypted(Box::new(file))).unwrap();
    Mock::given(method("GET"))
        .and(path("/_matrix/client/v1/media/download/example.org/sealed"))
        .respond_with(ResponseTemplate::new(200).set_body_bytes(ciphertext))
        .expect(1)
        .mount(server.server())
        .await;
    let mut tx = store.room(&room).await.unwrap();
    let document = text_file_document(&source, "daily.txt");
    tx.upsert(&document).await.unwrap();
    tx.commit().await.unwrap();
    let ids = [document.event_id.clone()];
    let local = session
        .history_attachments(&room, &ids, "新闻", false)
        .await
        .unwrap();
    assert!(!local.items[0].cached);
    let downloaded = session
        .history_attachments(&room, &ids, "新闻", true)
        .await
        .unwrap();
    assert_eq!(downloaded.items[0].hit.as_ref().unwrap().start, 2);
    session.forget_media(source).await.unwrap();
    let indexed = session
        .history_attachments(&room, &ids, "check", false)
        .await
        .unwrap();
    assert!(indexed.items[0].hit.is_some());
    session.clear_cached_history(&room).await.unwrap();
    assert_eq!(
        store
            .rows(sable_sql::statement!("SELECT rowid FROM history_text"))
            .await
            .unwrap(),
        sable_sql::Rows::new()
    );
}
