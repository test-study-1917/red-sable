use matrix_sdk::ruma::{room_id, user_id};
#[cfg(not(target_family = "wasm"))]
use matrix_sdk::test_utils::mocks::MatrixMockServer;
use matrix_sdk_test::async_test;

use super::{
    Cover, StoredCrawlRoom, forget_crawl, ignored_unchanged, load_crawl, save_crawl, save_ignored,
};
use crate::search::store::Store;

fn checkpoint() -> StoredCrawlRoom {
    StoredCrawlRoom {
        shared_resume: false,
        frontier: Some(9),
        frontier_until: None,
        gapped: false,
        token: Some("older".to_owned()),
        reached_start: false,
        cover: Some(Cover {
            anchor: None,
            from: 1,
            until: 2,
            resume: None,
            stops: false,
        }),
        hole: None,
    }
}

#[async_test]
async fn test_crawl_checkpoints_come_back_as_saved_until_forgotten() {
    let store = Store::memory();
    let rooms = [(room_id!("!crawl:localhost").to_owned(), checkpoint())].into();

    assert!(load_crawl(&store).await.rooms.is_empty());
    assert!(save_crawl(&store, rooms).await);

    let stored = load_crawl(&store).await;
    assert_eq!(stored.rooms.len(), 1);
    assert_eq!(
        stored.rooms[room_id!("!crawl:localhost")].token.as_deref(),
        Some("older")
    );

    assert!(forget_crawl(&store).await);
    assert!(load_crawl(&store).await.rooms.is_empty());
}

#[async_test]
async fn test_the_ignored_users_are_remembered_to_spot_a_change() {
    let store = Store::memory();
    let ignored = [user_id!("@troll:localhost").to_owned()];

    assert!(!ignored_unchanged(&store, &ignored).await);
    save_ignored(&store, &ignored).await;
    assert!(ignored_unchanged(&store, &ignored).await);
    assert!(!ignored_unchanged(&store, &[]).await);
}

#[cfg(not(target_family = "wasm"))]
#[async_test]
async fn test_imports_both_legacy_index_formats_before_reclaiming_source_values() {
    use super::migrate_legacy;
    use crate::search::tests::document;
    use serde_json::json;

    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let state = client.state_store();
    let room = room_id!("!chunks:localhost");
    let old = room_id!("!single:localhost");
    let chunk = format!("sable.search.chunk.{room}.3");
    let documents = json!([document(
        "kept",
        "migration evidence",
        "@alice:localhost",
        50,
        None,
        Vec::new()
    )]);
    let records = legacy_search_records(room, old);
    for (key, json) in &records {
        let bytes =
            miniz_oxide::deflate::compress_to_vec_zlib(&serde_json::to_vec(json).unwrap(), 6);
        state.set_custom_value(key.as_bytes(), bytes).await.unwrap();
    }
    let directory = tempfile::tempdir().unwrap();
    let store_id = directory.path().to_str().unwrap();
    let store = Store::open_account(store_id).await;
    assert!(store.durable());
    assert!(migrate_legacy(&store, &client, store_id).await.is_err());
    for (key, _) in &records {
        assert!(
            state
                .get_custom_value(key.as_bytes())
                .await
                .unwrap()
                .is_some()
        );
    }

    let chunk_bytes = serde_json::to_vec(&json!({"version": 5, "documents": documents,
        "classified": [["$kept", 50], ["$unsearchable", 52]]}))
    .unwrap();
    state
        .set_custom_value(chunk.as_bytes(), chunk_bytes)
        .await
        .unwrap();
    let memory = Store::memory();
    migrate_legacy(&memory, &client, store_id).await.unwrap();
    assert_eq!(memory.documents().await.unwrap(), 2);
    assert!(
        state
            .get_custom_value(chunk.as_bytes())
            .await
            .unwrap()
            .is_some()
    );
    migrate_legacy(&store, &client, store_id).await.unwrap();
    migrate_legacy(&store, &client, store_id).await.unwrap();
    for (key, _) in &records {
        assert!(
            state
                .get_custom_value(key.as_bytes())
                .await
                .unwrap()
                .is_none()
        );
    }
    assert!(
        state
            .get_custom_value(chunk.as_bytes())
            .await
            .unwrap()
            .is_none()
    );
    assert_eq!(store.documents().await.unwrap(), 2);
    assert_eq!(store.floor(room).await.unwrap(), 8);
    assert!(store.is_classified(room, "$unsearchable").await.unwrap());
    let mut transaction = store.room(room).await.unwrap();
    assert!(
        transaction
            .redacted
            .contains(<&ruma::EventId>::try_from("$redacted").unwrap())
    );
    assert_eq!(
        transaction
            .edit_target(<&ruma::EventId>::try_from("$edit").unwrap())
            .await
            .unwrap()
            .unwrap()
            .as_str(),
        "$kept"
    );
    assert_legacy_index(&store, room, old).await;
}

#[cfg(not(target_family = "wasm"))]
fn legacy_search_records(
    room: &ruma::RoomId,
    old: &ruma::RoomId,
) -> [(String, serde_json::Value); 5] {
    use serde_json::json;

    let oldest = json!([{
        "event_id": "$kept",
        "body": "migration evidence",
        "sender": "@alice:localhost",
        "origin_server_ts": 50,
        "attachment": "file",
        "has_link": false,
        "mentions": [],
    }]);
    [
        ("sable.search.rooms".to_owned(), json!([room, old])),
        (
            "sable.search.crawl".to_owned(),
            json!({"version": 1, "rooms": {room.as_str(): {"token": "older", "reached_start": false}}}),
        ),
        (
            "sable.search.ignored".to_owned(),
            json!(["@troll:localhost"]),
        ),
        (
            format!("sable.search.room.{room}"),
            json!({"version": 5, "floor": 8, "chunks": [{"id": 3, "count": 1}],
                           "edits": [["$edit", "$kept"]], "redacted": ["$redacted"]}),
        ),
        (
            format!("sable.search.documents.{old}"),
            json!({"version": 1, "documents": oldest, "classified": ["$kept"]}),
        ),
    ]
}

#[cfg(not(target_family = "wasm"))]
async fn assert_legacy_index(store: &Store, room: &ruma::RoomId, old: &ruma::RoomId) {
    use crate::api::search::SearchOrder;
    use crate::search::{IndexFilter, MessageIndex};

    let stored = load_crawl(store).await;
    assert_eq!(stored.rooms[room].token.as_deref(), Some("older"));
    assert!(stored.rooms[room].gapped);
    assert!(!stored.rooms[room].reached_start);
    let mut transaction = store.room(old).await.unwrap();
    let document = transaction
        .document(<&ruma::EventId>::try_from("$kept").unwrap())
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        document.attachments,
        [crate::protocol::SearchAttachment::File]
    );
    assert!(ignored_unchanged(store, &[user_id!("@troll:localhost").to_owned()]).await);
    store.close().await;
    assert!(!store.durable());
    store.reopen().await;
    assert!(store.durable());
    let index = MessageIndex::with_store(store.clone());
    assert_eq!(
        index
            .search(
                "migration",
                &IndexFilter::default(),
                SearchOrder::Rank,
                10,
                0
            )
            .len(),
        2
    );
}
