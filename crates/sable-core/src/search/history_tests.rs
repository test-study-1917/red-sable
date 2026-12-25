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
