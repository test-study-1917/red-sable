use std::{collections::BTreeMap, sync::Arc};

use hashlink::LinkedHashSet;
use matrix_sdk::ruma::{OwnedEventId, owned_room_id, owned_user_id, push::Action, serde::Raw};
use matrix_sdk::{
    Client, Room,
    deserialized_responses::TimelineEvent,
    ruma::{
        event_id,
        events::AnySyncTimelineEvent,
        events::receipt::{ReceiptThread, ReceiptType},
        room_id,
    },
    test_utils::mocks::MatrixMockServer,
};
use matrix_sdk_test::{JoinedRoomBuilder, User, event_factory::EventFactory};
use matrix_sdk_ui::sync_service::SyncService;
use serde_json::json;
use wiremock::{
    Mock, ResponseTemplate,
    matchers::{method, path_regex, query_param, query_param_is_missing},
};

use super::{
    Entry, InboxScope, InboxUpdate, MAX_ENTRIES, PreviewEmote, RoomReadState, UnreadScan,
    is_unread, merge, preview, reply_event_id,
};
use crate::{
    Core, CoreEvent, api::notifications::InboxFilter, session::Session, store::MemorySessionStore,
};

async fn setup(server: &MatrixMockServer, notified: u64) -> (Arc<Core>, Client, Room) {
    let (core, client, room, _events) = setup_with_events(server, notified).await;
    (core, client, room)
}

async fn setup_with_events(
    server: &MatrixMockServer,
    notified: u64,
) -> (
    Arc<Core>,
    Client,
    Room,
    tokio::sync::mpsc::UnboundedReceiver<CoreEvent>,
) {
    let client = server.client_builder().build().await;
    let room_id = room_id!("!room:example.org");
    let factory = EventFactory::new().room(room_id).sender(User::Alice);
    server.mock_room_state_encryption().plain().mount().await;
    let room = server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room_id)
                .add_state_event(factory.member(client.user_id().unwrap()))
                .add_state_event(factory.member(User::Alice))
                .add_state_event(factory.power_levels())
                .set_unread_notifications_count(
                    json!({"notification_count": notified, "highlight_count": notified}),
                ),
        )
        .await;
    let (core, events) = Core::new("inbox", Box::new(MemorySessionStore::default()));
    crate::test_support::set_session(
        &core,
        Some(Session {
            account_id: "inbox".to_owned(),
            client: client.clone(),
            sync_service: Arc::new(SyncService::builder(client.clone()).build().await.unwrap()),
            homeserver: server.server().uri(),
            oauth: false,
            state: Arc::default(),
        }),
    );
    (core, client, room, events)
}

fn notifying(entries: Vec<Entry>) -> Vec<InboxUpdate> {
    entries
        .into_iter()
        .map(Box::new)
        .map(InboxUpdate::Notifies)
        .collect()
}

fn announced_inbox_change(mut events: tokio::sync::mpsc::UnboundedReceiver<CoreEvent>) -> bool {
    std::iter::from_fn(|| events.try_recv().ok())
        .any(|event| matches!(event, CoreEvent::InboxChanged))
}

fn message(event_id: &str, ts: u64, user: Option<&ruma::UserId>) -> serde_json::Value {
    json!({"type": "m.room.message", "event_id": event_id, "room_id": "!room:example.org",
            "sender": User::Alice, "origin_server_ts": ts,
            "content": {"msgtype": "m.text", "body": "hello", "m.mentions": {"user_ids": user.into_iter().collect::<Vec<_>>()}}})
}

#[tokio::test]
async fn an_unknown_encryption_state_hides_the_inbox_preview() {
    let server = MatrixMockServer::new().await;
    let (core, _client, room) = setup(&server, 1).await;
    assert!(room.encryption_state().is_unknown());
    let raw =
        Raw::<AnySyncTimelineEvent>::from_json_string(message("$message", 1, None).to_string())
            .unwrap();

    let entry = core
        .signed_in()
        .unwrap()
        .inbox_entry(&room, &raw, &[Action::Notify])
        .await
        .unwrap();
    assert!(entry.encrypted);
    assert!(entry.body.is_none());
}

#[tokio::test]
async fn recorded_notifications_reach_the_store_only_on_flush() {
    let server = MatrixMockServer::new().await;
    let (core, client, _room) = setup(&server, 1).await;
    let session = core.signed_in().unwrap();
    for (event, ts) in [("first", 100), ("second", 200)] {
        session
            .record_inbox(
                notifying(vec![entry(event, ts)]),
                BTreeMap::new(),
                BTreeMap::new(),
            )
            .await
            .unwrap();
    }
    assert_eq!(super::load(&client).await.unwrap().entries, []);

    session.flush_inbox().await.unwrap();

    let stored = super::load(&client).await.unwrap();
    assert_eq!(stored.entries.len(), 2);
    *session.state().inbox.cache.lock().await = super::InboxCache::default();
    assert_eq!(session.stored_inbox().await.unwrap().entries.len(), 2);
}

#[tokio::test]
async fn suspending_with_unsaved_notifications_saves_them_and_lets_sync_resume() {
    let server = MatrixMockServer::new().await;
    let (core, client, _room) = setup(&server, 1).await;
    let session = core.signed_in().unwrap();
    session
        .record_inbox(
            notifying(vec![entry("first", 100)]),
            BTreeMap::new(),
            BTreeMap::new(),
        )
        .await
        .unwrap();

    let cycle = async {
        core.update_app_active(false).await;
        core.update_app_active(true).await;
    };
    matrix_sdk::timeout::timeout(cycle, std::time::Duration::from_secs(5))
        .await
        .expect("suspending must not deadlock");

    assert_eq!(super::load(&client).await.unwrap().entries.len(), 1);
}

#[tokio::test]
async fn suspending_during_the_first_inbox_load_does_not_deadlock() {
    let server = MatrixMockServer::new().await;
    let (core, _client, _room) = setup(&server, 1).await;
    let session = core.signed_in().unwrap();
    let closing = core.activity.closing_stores().await;
    let record = session.record_inbox(
        notifying(vec![entry("first", 100)]),
        BTreeMap::new(),
        BTreeMap::new(),
    );
    tokio::pin!(record);
    assert!(futures_util::poll!(record.as_mut()).is_pending());

    matrix_sdk::timeout::timeout(
        core.update_app_active(false),
        std::time::Duration::from_secs(5),
    )
    .await
    .expect("suspending must not wait for the inbox a pending load holds");
    drop(closing);
    let recorded = record.await;
    assert_eq!(recorded.unwrap(), 1);
}

#[tokio::test]
async fn the_inbox_can_be_limited_to_one_room() {
    let server = MatrixMockServer::new().await;
    let (core, _client, room) = setup(&server, 1).await;
    let session = core.signed_in().unwrap();
    session
        .record_inbox(
            notifying(vec![entry("here", 200)]),
            BTreeMap::new(),
            BTreeMap::new(),
        )
        .await
        .unwrap();

    let (here, _) = session
        .inbox_notifications(
            InboxFilter::All,
            true,
            30,
            None,
            InboxScope {
                room_id: Some(room.room_id()),
                ..InboxScope::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(here.len(), 1);
    let (elsewhere, _) = session
        .inbox_notifications(
            InboxFilter::All,
            true,
            30,
            None,
            InboxScope {
                room_id: Some(room_id!("!other:example.org")),
                ..InboxScope::default()
            },
        )
        .await
        .unwrap();
    assert!(elsewhere.is_empty());
}

#[tokio::test]
async fn the_inbox_can_be_searched_by_sender() {
    let server = MatrixMockServer::new().await;
    let (core, _client, _) = setup(&server, 1).await;
    let session = core.signed_in().unwrap();
    session
        .record_inbox(
            notifying(vec![entry("from-alice", 200)]),
            BTreeMap::new(),
            BTreeMap::new(),
        )
        .await
        .unwrap();

    for (query, found) in [("ALICE", 1), ("bob", 0), ("", 1)] {
        let (items, _) = session
            .inbox_notifications(
                InboxFilter::All,
                true,
                30,
                None,
                InboxScope {
                    query: Some(query),
                    ..InboxScope::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(items.len(), found, "{query}");
    }
}

#[tokio::test]
async fn mentions_read_one_receipt_set_and_pick_up_profile_changes_without_full_member_lookups() {
    let server = MatrixMockServer::new().await;
    let (client, reads) = crate::store_reads::counting_client(&server).await;
    let (core, _events) = crate::test_support::signed_in_core(&server, client.clone()).await;
    let session = core.signed_in().unwrap();
    let room_id = room_id!("!room:example.org");
    let factory = EventFactory::new().room(room_id).sender(User::Alice);
    for (name, event_id) in [("Alice", "$first"), ("Renamed", "$second")] {
        let room = server
            .sync_room(
                &client,
                JoinedRoomBuilder::new(room_id)
                    .add_state_event(factory.member(User::Alice).display_name(name))
                    .set_unread_notifications_count(
                        json!({"notification_count": 2, "highlight_count": 2}),
                    ),
            )
            .await;
        let raw =
            Raw::from_json_string(message(event_id, 200, client.user_id()).to_string()).unwrap();
        reads.reset();
        let mut entry = session
            .inbox_entry(&room, &raw, &[Action::Notify])
            .await
            .unwrap();
        assert_eq!(entry.sender_name.as_deref(), Some(name));
        assert_eq!(reads.state(), 0);
        entry.highlight = true;
        session
            .record_inbox(notifying(vec![entry]), BTreeMap::new(), BTreeMap::new())
            .await
            .unwrap();
    }
    reads.reset();
    let (items, _) = session
        .inbox_notifications(
            InboxFilter::Mentions,
            false,
            30,
            None,
            InboxScope::default(),
        )
        .await
        .unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(reads.of("get_user_room_receipt_event"), 4);
}

#[tokio::test]
async fn highlights_keep_inbox_notifications_unread() {
    let server = MatrixMockServer::new().await;
    let (core, client, room) = setup(&server, 1).await;
    let session = core.signed_in().unwrap();
    session
        .record_inbox(
            notifying(vec![entry("unread", 200)]),
            BTreeMap::new(),
            BTreeMap::new(),
        )
        .await
        .unwrap();
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room.room_id()).set_unread_notifications_count(
                json!({"notification_count": 0, "highlight_count": 1}),
            ),
        )
        .await;
    let (items, _) = session
        .inbox_notifications(InboxFilter::All, false, 30, None, InboxScope::default())
        .await
        .unwrap();
    assert_eq!(items.len(), 1);
    assert!(!items[0].read);
}

#[tokio::test]
async fn a_stored_encrypted_preview_is_hidden_once_the_setting_is_off() {
    let server = MatrixMockServer::new().await;
    let (core, _client, _room) = setup(&server, 1).await;
    let session = core.signed_in().unwrap();
    let stored = Entry {
        body: Some("secret".to_owned()),
        emotes: vec![PreviewEmote {
            alt: ":blob:".to_owned(),
            source: "mxc://example.org/blob".to_owned(),
            offset: 0,
        }],
        encrypted: true,
        ..entry("secret", 200)
    };
    session
        .record_inbox(notifying(vec![stored]), BTreeMap::new(), BTreeMap::new())
        .await
        .unwrap();
    core.settings
        .notification_content
        .store(true, std::sync::atomic::Ordering::Relaxed);

    core.settings
        .notification_encrypted_content
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let (items, _) = session
        .inbox_notifications(InboxFilter::All, false, 30, None, InboxScope::default())
        .await
        .unwrap();
    assert_eq!(items[0].body.as_deref(), Some("secret"));
    assert_eq!(items[0].emotes.len(), 1);

    core.settings
        .notification_encrypted_content
        .store(false, std::sync::atomic::Ordering::Relaxed);
    let (items, _) = session
        .inbox_notifications(InboxFilter::All, false, 30, None, InboxScope::default())
        .await
        .unwrap();
    assert_eq!(items[0].body, None);
    assert_eq!(items[0].emotes, []);
}

#[tokio::test]
async fn direct_filter_uses_current_room_status() {
    let server = MatrixMockServer::new().await;
    let (core, client, room) = setup(&server, 1).await;
    let session = core.signed_in().unwrap();
    session
        .record_inbox(
            notifying(vec![entry("unread", 200)]),
            BTreeMap::new(),
            BTreeMap::new(),
        )
        .await
        .unwrap();
    let factory = EventFactory::new().room(room.room_id()).sender(User::Alice);
    server
        .mock_sync()
        .ok_and_run(&client, |builder| {
            builder.add_global_account_data(factory.direct().add_user(User::Alice, room.room_id()));
        })
        .await;
    assert!(room.is_direct().await.unwrap());
    let (items, _) = session
        .inbox_notifications(InboxFilter::Direct, false, 30, None, InboxScope::default())
        .await
        .unwrap();
    assert_eq!(items.len(), 1);
    assert!(items[0].is_direct);
}

#[tokio::test]
async fn a_direct_room_records_messages_the_push_rules_did_not_notify() {
    let server = MatrixMockServer::new().await;
    let (core, client, room) = setup(&server, 0).await;
    let raw = serde_json::from_value(message("$bridged", 200, None)).unwrap();
    assert!(
        core.signed_in()
            .unwrap()
            .inbox_entry(&room, &raw, &[])
            .await
            .is_none()
    );
    let factory = EventFactory::new().room(room.room_id()).sender(User::Alice);
    server
        .mock_sync()
        .ok_and_run(&client, |builder| {
            builder.add_global_account_data(factory.direct().add_user(User::Alice, room.room_id()));
        })
        .await;
    let entry = core
        .signed_in()
        .unwrap()
        .inbox_entry(&room, &raw, &[])
        .await
        .unwrap();
    assert!(entry.is_direct);
}

#[tokio::test]
async fn a_room_rule_that_notifies_every_event_records_messages_and_upgrades_but_not_state_changes()
{
    let server = MatrixMockServer::new().await;
    let (core, _client, room) = setup(&server, 1).await;
    room.request_encryption_state().await.unwrap();
    core.settings
        .notification_content
        .store(true, std::sync::atomic::Ordering::Relaxed);
    let state = |event_id: &str, kind: &str, content: serde_json::Value| {
        json!({"type": kind, "state_key": "", "event_id": event_id,
            "sender": User::Alice, "origin_server_ts": 1, "content": content})
    };
    let record = async |event: serde_json::Value| {
        let raw = serde_json::from_value(event).unwrap();
        core.signed_in()
            .unwrap()
            .inbox_entry(&room, &raw, &[Action::Notify])
            .await
    };

    assert!(
        record(state("$name", "m.room.name", json!({"name": "new"})))
            .await
            .is_none()
    );
    assert!(
        record(state("$topic", "m.room.topic", json!({"topic": "new"})))
            .await
            .is_none()
    );
    assert!(
        record(state(
            "$create",
            "m.room.create",
            json!({"room_version": "11"})
        ))
        .await
        .is_none()
    );
    assert!(record(message("$message", 1, None)).await.is_some());
    let upgrade = record(state(
        "$upgrade",
        "m.room.tombstone",
        json!({"body": "moved", "replacement_room": "!new:example.org"}),
    ))
    .await
    .unwrap();
    assert_eq!(upgrade.body.as_deref(), Some("upgraded this room"));
}

#[tokio::test]
async fn a_thread_receipt_marks_its_replies_read_and_threads_filter_them() {
    let server = MatrixMockServer::new().await;
    let (core, client, room, mut events) = setup_with_events(&server, 0).await;
    let session = core.signed_in().unwrap();
    let factory = EventFactory::new().room(room.room_id()).sender(User::Alice);
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room.room_id()).add_receipt(
                factory
                    .read_receipts()
                    .add(
                        event_id!("$read-reply"),
                        client.user_id().unwrap(),
                        ReceiptType::Read,
                        ReceiptThread::Thread(event_id!("$root").to_owned()),
                    )
                    .into_event(),
            ),
        )
        .await;
    Mock::given(method("GET"))
        .and(path_regex("/event/.*read-reply$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(message("$read-reply", 250, None)))
        .mount(server.server())
        .await;
    let in_thread = |event: &str, ts| Entry {
        thread_root: Some(event_id!("$root").to_owned()),
        ..entry(event, ts)
    };
    session
        .record_inbox(
            notifying(vec![
                in_thread("seen", 200),
                in_thread("new", 300),
                entry("main", 100),
            ]),
            BTreeMap::new(),
            BTreeMap::new(),
        )
        .await
        .unwrap();

    let initial = session
        .focused_inbox(InboxFilter::Threads, false, 30, None, InboxScope::default())
        .await
        .unwrap();
    assert!(initial.items.is_empty());
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !matches!(events.recv().await.unwrap(), CoreEvent::InboxChanged) {}
    })
    .await
    .unwrap();
    let focused = session
        .focused_inbox(InboxFilter::Threads, true, 30, None, InboxScope::default())
        .await
        .unwrap();
    assert_eq!(focused.items.len(), 2);
    assert!(!focused.items[0].read);
    assert!(focused.items[1].read);

    let (items, _) = session
        .inbox_notifications(InboxFilter::Threads, true, 30, None, InboxScope::default())
        .await
        .unwrap();
    let read: Vec<_> = items
        .iter()
        .map(|item| (item.event_id.as_str(), item.read))
        .collect();
    assert_eq!(read, [("$new", false), ("$seen", true)]);
    assert!(
        items
            .iter()
            .all(|item| item.thread_root.as_deref() == Some("$root"))
    );

    session
        .inbox_notifications(InboxFilter::Threads, true, 30, None, InboxScope::default())
        .await
        .unwrap();
    let fetches = server
        .server()
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|request| request.url.path().ends_with("read-reply"))
        .count();
    assert_eq!(fetches, 1);
}

#[tokio::test]
async fn a_room_receipt_reads_thread_replies_in_a_room_without_notifications() {
    let server = MatrixMockServer::new().await;
    let (core, client, room) = setup(&server, 0).await;
    let session = core.signed_in().unwrap();
    let factory = EventFactory::new().room(room.room_id()).sender(User::Alice);
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room.room_id()).add_receipt(
                factory
                    .read_receipts()
                    .add(
                        event_id!("$read"),
                        client.user_id().unwrap(),
                        ReceiptType::Read,
                        ReceiptThread::Unthreaded,
                    )
                    .into_event(),
            ),
        )
        .await;
    Mock::given(method("GET"))
        .and(path_regex("/event/.*read$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(message("$read", 250, None)))
        .mount(server.server())
        .await;
    let in_thread = |event: &str, ts| Entry {
        thread_root: Some(event_id!("$root").to_owned()),
        ..entry(event, ts)
    };
    session
        .record_inbox(
            notifying(vec![in_thread("seen", 200), in_thread("new", 300)]),
            BTreeMap::new(),
            BTreeMap::new(),
        )
        .await
        .unwrap();

    let (items, _) = session
        .inbox_notifications(InboxFilter::All, true, 30, None, InboxScope::default())
        .await
        .unwrap();
    let read: Vec<_> = items
        .iter()
        .map(|item| (item.event_id.as_str(), item.read))
        .collect();
    assert_eq!(read, [("$new", false), ("$seen", true)]);
}

#[tokio::test]
async fn a_main_timeline_receipt_leaves_thread_replies_unread() {
    let server = MatrixMockServer::new().await;
    let (core, client, room) = setup(&server, 0).await;
    let session = core.signed_in().unwrap();
    let factory = EventFactory::new().room(room.room_id()).sender(User::Alice);
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room.room_id()).add_receipt(
                factory
                    .read_receipts()
                    .add(
                        event_id!("$read"),
                        client.user_id().unwrap(),
                        ReceiptType::Read,
                        ReceiptThread::Main,
                    )
                    .into_event(),
            ),
        )
        .await;
    Mock::given(method("GET"))
        .and(path_regex("/event/.*read$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(message("$read", 250, None)))
        .mount(server.server())
        .await;
    session
        .record_inbox(
            notifying(vec![Entry {
                thread_root: Some(event_id!("$root").to_owned()),
                ..entry("mention", 200)
            }]),
            BTreeMap::new(),
            BTreeMap::new(),
        )
        .await
        .unwrap();

    let (items, _) = session
        .inbox_notifications(InboxFilter::All, false, 30, None, InboxScope::default())
        .await
        .unwrap();
    assert_eq!(items.len(), 1);
}

#[tokio::test]
async fn a_mention_after_the_receipt_stays_unread_when_the_server_clears_its_counts() {
    let server = MatrixMockServer::new().await;
    let (core, client, room) = setup(&server, 0).await;
    let session = core.signed_in().unwrap();
    let factory = EventFactory::new().room(room.room_id()).sender(User::Alice);
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room.room_id()).add_receipt(
                factory
                    .read_receipts()
                    .add(
                        event_id!("$read"),
                        client.user_id().unwrap(),
                        ReceiptType::Read,
                        ReceiptThread::Unthreaded,
                    )
                    .into_event(),
            ),
        )
        .await;
    Mock::given(method("GET"))
        .and(path_regex("/event/.*read$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(message("$read", 150, None)))
        .mount(server.server())
        .await;
    let mention = |event: &str, ts| Entry {
        highlight: true,
        ..entry(event, ts)
    };
    session
        .record_inbox(
            notifying(vec![
                mention("seen", 100),
                mention("ping", 200),
                entry("after", 300),
            ]),
            BTreeMap::new(),
            BTreeMap::new(),
        )
        .await
        .unwrap();

    let (items, _) = session
        .inbox_notifications(
            InboxFilter::Mentions,
            false,
            30,
            None,
            InboxScope::default(),
        )
        .await
        .unwrap();

    assert_eq!(
        items
            .iter()
            .map(|item| item.event_id.as_str())
            .collect::<Vec<_>>(),
        ["$ping"]
    );
}

#[test]
fn an_entry_stored_before_threads_were_recorded_is_not_in_a_thread() {
    let stored = json!({"room_id": "!room:example.org", "event_id": "$old", "ts": 1,
            "sender": "@alice:example.org", "sender_name": null, "body": null,
            "highlight": false, "is_direct": false, "encrypted": false});
    let entry: Entry = serde_json::from_value(stored).unwrap();
    assert_eq!(entry.thread_root, None);
    assert!(!super::matches(&entry, InboxFilter::Threads));
}

#[tokio::test]
async fn delayed_receipt_does_not_hide_a_newer_unread_message() {
    let server = MatrixMockServer::new().await;
    let (core, client, room) = setup(&server, 1).await;
    let session = core.signed_in().unwrap();
    let factory = EventFactory::new().room(room.room_id()).sender(User::Alice);
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room.room_id())
                .add_receipt(
                    factory
                        .read_receipts()
                        .add_with_timestamp(
                            event_id!("$read"),
                            client.user_id().unwrap(),
                            ReceiptType::Read,
                            ReceiptThread::Unthreaded,
                            Some(ruma::MilliSecondsSinceUnixEpoch(300u32.into())),
                        )
                        .into_event(),
                )
                .set_unread_notifications_count(
                    json!({"notification_count": 1, "highlight_count": 1}),
                ),
        )
        .await;
    Mock::given(method("GET"))
        .and(path_regex("/event/.*read$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(message("$read", 100, None)))
        .expect(1)
        .mount(server.server())
        .await;
    session
        .record_inbox(
            notifying(vec![entry("unread", 200)]),
            BTreeMap::new(),
            BTreeMap::new(),
        )
        .await
        .unwrap();

    for _ in 0..2 {
        let (items, _) = session
            .inbox_notifications(InboxFilter::All, false, 30, None, InboxScope::default())
            .await
            .unwrap();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].event_id, "$unread");
        assert!(!items[0].read);
    }
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room.room_id())
                .add_receipt(
                    factory
                        .read_receipts()
                        .add(
                            event_id!("$unavailable"),
                            client.user_id().unwrap(),
                            ReceiptType::Read,
                            ReceiptThread::Unthreaded,
                        )
                        .into_event(),
                )
                .set_unread_notifications_count(
                    json!({"notification_count": 0, "highlight_count": 0}),
                ),
        )
        .await;
    let (items, _) = session
        .inbox_notifications(InboxFilter::All, true, 30, None, InboxScope::default())
        .await
        .unwrap();
    assert_eq!(items.len(), 1);
    assert!(items[0].read);
}

#[tokio::test]
async fn an_unfetchable_receipt_event_falls_back_to_the_receipt_time() {
    let server = MatrixMockServer::new().await;
    let (core, client, room) = setup(&server, 1).await;
    let session = core.signed_in().unwrap();
    let factory = EventFactory::new().room(room.room_id()).sender(User::Alice);
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room.room_id())
                .add_receipt(
                    factory
                        .read_receipts()
                        .add_with_timestamp(
                            event_id!("$gone"),
                            client.user_id().unwrap(),
                            ReceiptType::Read,
                            ReceiptThread::Unthreaded,
                            Some(ruma::MilliSecondsSinceUnixEpoch(150u32.into())),
                        )
                        .into_event(),
                )
                .set_unread_notifications_count(
                    json!({"notification_count": 1, "highlight_count": 1}),
                ),
        )
        .await;
    Mock::given(method("GET"))
        .and(path_regex("/event/.*gone$"))
        .respond_with(
            ResponseTemplate::new(404)
                .set_body_json(json!({"errcode": "M_NOT_FOUND", "error": "gone"})),
        )
        .mount(server.server())
        .await;
    session
        .record_inbox(
            notifying(vec![entry("old", 100), entry("new", 200)]),
            BTreeMap::new(),
            BTreeMap::new(),
        )
        .await
        .unwrap();

    let (items, _) = session
        .inbox_notifications(InboxFilter::All, false, 30, None, InboxScope::default())
        .await
        .unwrap();

    assert_eq!(
        items
            .iter()
            .map(|item| item.event_id.as_str())
            .collect::<Vec<_>>(),
        ["$new"]
    );

    session
        .inbox_notifications(InboxFilter::All, false, 30, None, InboxScope::default())
        .await
        .unwrap();
    let fetches = server
        .server()
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter(|request| request.url.path().ends_with("gone"))
        .count();
    assert_eq!(fetches, 1);
}

#[tokio::test]
async fn focused_inbox_corrects_a_receipt_estimate_when_the_same_target_becomes_available() {
    let server = MatrixMockServer::new().await;
    let (core, client, room, mut events) = setup_with_events(&server, 1).await;
    let session = core.signed_in().unwrap();
    let factory = EventFactory::new().room(room.room_id()).sender(User::Alice);
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room.room_id()).add_receipt(
                factory
                    .read_receipts()
                    .add_with_timestamp(
                        event_id!("$old"),
                        client.user_id().unwrap(),
                        ReceiptType::Read,
                        ReceiptThread::Unthreaded,
                        Some(ruma::MilliSecondsSinceUnixEpoch(300u32.into())),
                    )
                    .into_event(),
            ),
        )
        .await;
    session
        .record_inbox(
            notifying(vec![
                Entry {
                    kind: "mention".to_owned(),
                    ..entry("mention-after-receipt", 400)
                },
                Entry {
                    kind: "mention".to_owned(),
                    ..entry("mention-before-receipt", 200)
                },
            ]),
            BTreeMap::new(),
            BTreeMap::new(),
        )
        .await
        .unwrap();

    let unavailable =
        Mock::given(method("GET"))
            .and(path_regex("/event/.*old$"))
            .respond_with(ResponseTemplate::new(404).set_body_json(
                json!({"errcode": "M_NOT_FOUND", "error": "temporarily unavailable"}),
            ))
            .expect(1)
            .mount_as_scoped(server.server())
            .await;
    let unread = || session.focused_inbox(InboxFilter::All, false, 30, None, InboxScope::default());
    assert!(unread().await.unwrap().items.is_empty());
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !matches!(events.recv().await.unwrap(), CoreEvent::InboxChanged) {}
    })
    .await
    .unwrap();
    drop(unavailable);

    Mock::given(method("GET"))
        .and(path_regex("/event/.*old$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(message("$old", 100, None)))
        .expect(1)
        .mount(server.server())
        .await;
    // Keep mentions newer than the estimate visible while re-fetching the target.
    let estimated = unread().await.unwrap();
    assert_eq!(estimated.items.len(), 1);
    assert_eq!(estimated.items[0].event_id, "$mention-after-receipt");
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while !matches!(events.recv().await.unwrap(), CoreEvent::InboxChanged) {}
    })
    .await
    .unwrap();
    let page = unread().await.unwrap();
    assert_eq!(page.items.len(), 2);
    assert_eq!(page.items[1].event_id, "$mention-before-receipt");
    assert_eq!(page.counts.unwrap().mentions, 2);
}

fn unread_sync(room: &Room, event: &serde_json::Value, notified: u64) -> JoinedRoomBuilder {
    JoinedRoomBuilder::new(room.room_id())
        .add_timeline_event(
            Raw::new(event)
                .unwrap()
                .cast_unchecked::<AnySyncTimelineEvent>(),
        )
        .set_unread_notifications_count(json!({"notification_count": notified}))
}

#[tokio::test]
async fn sync_extends_an_unread_scan_without_downloading_covered_pages() {
    let server = MatrixMockServer::new().await;
    let (core, client, room) = setup(&server, 1).await;
    let session = core.signed_in().unwrap();
    let old = message("$old", 100, client.user_id());
    let head = message("$head", 200, None);
    server
        .sync_room(&client, unread_sync(&room, &head, 1))
        .await;
    let first = Mock::given(method("GET"))
        .and(path_regex("/messages$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "start": "latest", "end": "older", "chunk": [head, old], "state": []
        })))
        .expect(1)
        .mount_as_scoped(server.server())
        .await;
    session.backfill_inbox(false, None).await.unwrap();

    let replacement = message("$replacement", 500, client.user_id());
    for (event, count) in [
        (message("$plain", 300, None), 1),
        (message("$new", 400, client.user_id()), 2),
        (replacement.clone(), 2),
    ] {
        server
            .sync_room(&client, unread_sync(&room, &event, count))
            .await;
        session.backfill_inbox(false, None).await.unwrap();
    }
    drop(first);

    let missed = message("$missed", 600, client.user_id());
    let latest = message("$latest", 700, None);
    server
        .sync_room(
            &client,
            unread_sync(&room, &latest, 3)
                .set_timeline_limited()
                .set_timeline_prev_batch("gap"),
        )
        .await;
    Mock::given(method("GET"))
        .and(path_regex("/messages$"))
        .and(query_param_is_missing("from"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "start": "latest", "end": "covered", "chunk": [latest, missed, replacement], "state": []
        })))
        .expect(1)
        .mount(server.server())
        .await;
    session.backfill_inbox(false, None).await.unwrap();
    let stored = session.stored_inbox().await.unwrap();
    assert_eq!(
        stored.unread_scans[room.room_id()].from.as_deref(),
        Some("older")
    );
    assert_eq!(
        stored
            .entries
            .iter()
            .filter(|entry| entry.is_mention())
            .map(|entry| entry.event_id.as_str())
            .collect::<Vec<_>>(),
        ["$missed", "$replacement", "$new", "$old"]
    );
}

#[tokio::test]
async fn another_limited_sync_finishes_the_pending_gap_before_fetching_the_new_one() {
    let server = MatrixMockServer::new().await;
    let (core, client, room) = setup(&server, 1).await;
    let session = core.signed_in().unwrap();
    let scan = UnreadScan {
        notified: 1,
        found: 1,
        complete: true,
        head: Some(event_id!("$middle").to_owned()),
        gap: Some(super::UnreadGap {
            until: event_id!("$initial").to_owned(),
            from: Some("resume".to_owned()),
        }),
        ..Default::default()
    };
    session
        .record_inbox(
            notifying(vec![entry("initial", 100)]),
            BTreeMap::new(),
            BTreeMap::from([(room.room_id().to_owned(), scan)]),
        )
        .await
        .unwrap();
    let latest = message("$latest", 400, client.user_id());
    server
        .sync_room(
            &client,
            unread_sync(&room, &latest, 3)
                .set_timeline_limited()
                .set_timeline_prev_batch("another-gap"),
        )
        .await;
    Mock::given(method("GET"))
        .and(path_regex("/messages$"))
        .and(query_param("from", "resume"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "start": "resume", "end": "older", "state": [],
            "chunk": [message("$missed", 200, client.user_id()), message("$initial", 100, None)]
        })))
        .expect(1)
        .mount(server.server())
        .await;
    Mock::given(method("GET"))
        .and(path_regex("/messages$"))
        .and(query_param_is_missing("from"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "start": "latest", "end": "covered", "state": [],
            "chunk": [latest, message("$middle", 300, None)]
        })))
        .expect(1)
        .mount(server.server())
        .await;
    assert_eq!(
        session.backfill_inbox(false, None).await.unwrap(),
        (2, false)
    );
    let stored = session.stored_inbox().await.unwrap();
    let scan = &stored.unread_scans[room.room_id()];
    assert_eq!(scan.head.as_deref(), Some(event_id!("$latest")));
    assert!(scan.gap.is_none());
}

#[tokio::test]
async fn a_notification_ahead_of_sync_cannot_fill_the_quota_for_an_older_mention() {
    let server = MatrixMockServer::new().await;
    let (core, client, room) = setup(&server, 1).await;
    let session = core.signed_in().unwrap();
    let mut head = message("$head", 200, None);
    head["sender"] = json!(client.user_id().unwrap());
    server
        .sync_room(&client, unread_sync(&room, &head, 1))
        .await;
    let newer = message("$newer", 300, client.user_id());
    Mock::given(method("GET"))
        .and(path_regex("/messages$"))
        .and(query_param_is_missing("from"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "start": "latest", "end": "older", "chunk": [newer, head], "state": []
        })))
        .expect(1)
        .mount(server.server())
        .await;
    Mock::given(method("GET"))
        .and(path_regex("/messages$"))
        .and(query_param("from", "older"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "start": "older", "chunk": [message("$old", 100, client.user_id())], "state": []
        })))
        .expect(1)
        .mount(server.server())
        .await;
    assert_eq!(
        session.backfill_inbox(false, None).await.unwrap(),
        (2, false)
    );
    server
        .sync_room(&client, unread_sync(&room, &newer, 2))
        .await;
    assert_eq!(
        session.backfill_inbox(false, None).await.unwrap(),
        (0, false)
    );
}

#[tokio::test]
async fn unread_backfill_resumes_after_five_empty_pages() {
    let server = MatrixMockServer::new().await;
    let (core, client, room) = setup(&server, 1).await;
    let session = core.signed_in().unwrap();
    for page in 0..6 {
        let mock = Mock::given(method("GET")).and(path_regex("/messages$"));
        let mock = if page == 0 {
            mock.and(query_param_is_missing("from"))
                .and(query_param("limit", "50"))
        } else {
            mock.and(query_param("from", format!("p{page}")))
                .and(query_param("limit", "100"))
        };
        let mut event = message(
            &format!("$p{page}"),
            1000 - page,
            if page == 5 { client.user_id() } else { None },
        );
        if page < 5 {
            event["sender"] = json!(client.user_id().unwrap());
        }
        if page == 0 {
            server
                .sync_room(&client, unread_sync(&room, &event, 1))
                .await;
        }
        mock.respond_with(ResponseTemplate::new(200).set_body_json(json!({
                "start": format!("p{page}"), "end": format!("p{}", page + 1), "chunk": [event], "state": []
            }))).expect(1).mount(server.server()).await;
    }

    assert_eq!(
        session.backfill_inbox(false, None).await.unwrap(),
        (0, true)
    );
    let mut newer = message("$newer", 1100, None);
    newer["sender"] = json!(client.user_id().unwrap());
    server
        .sync_room(&client, unread_sync(&room, &newer, 1))
        .await;
    assert_eq!(
        session.backfill_inbox(false, None).await.unwrap(),
        (1, false)
    );
    assert_eq!(
        session.backfill_inbox(false, None).await.unwrap(),
        (0, false)
    );
    let (items, _) = session
        .inbox_notifications(InboxFilter::All, false, 30, None, InboxScope::default())
        .await
        .unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].event_id, "$p5");
}

#[tokio::test]
async fn backfill_fetch_errors_are_reported_and_can_be_retried() {
    let server = MatrixMockServer::new().await;
    let (core, client, _) = setup(&server, 1).await;
    let session = core.signed_in().unwrap();
    let failure = Mock::given(method("GET"))
        .and(path_regex("/messages$"))
        .respond_with(
            ResponseTemplate::new(403)
                .set_body_json(json!({"errcode": "M_FORBIDDEN", "error": "denied"})),
        )
        .mount_as_scoped(server.server())
        .await;
    session.backfill_inbox(false, None).await.unwrap_err();
    drop(failure);
    Mock::given(method("GET")).and(path_regex("/messages$"))
            .respond_with(ResponseTemplate::new(200).set_body_json(json!({"start": "p0", "chunk": [message("$retry", 100, client.user_id())], "state": []})))
            .mount(server.server()).await;
    assert_eq!(
        session.backfill_inbox(false, None).await.unwrap(),
        (1, false)
    );
}

#[tokio::test]
async fn unread_backfill_reaches_rooms_beyond_the_first_batch() {
    let server = MatrixMockServer::new().await;
    let (core, client, _) = setup(&server, 1).await;
    let session = core.signed_in().unwrap();
    for index in 0..6 {
        let name = if index == 0 {
            "room".to_owned()
        } else {
            format!("extra{index}")
        };
        if index > 0 {
            let room_id = ruma::RoomId::parse(format!("!{name}:example.org")).unwrap();
            let factory = EventFactory::new().room(&room_id).sender(User::Alice);
            server
                .sync_room(
                    &client,
                    JoinedRoomBuilder::new(&room_id)
                        .add_state_event(factory.member(client.user_id().unwrap()))
                        .add_state_event(factory.member(User::Alice))
                        .add_state_event(factory.power_levels())
                        .set_unread_notifications_count(
                            json!({"notification_count": 1, "highlight_count": 1}),
                        ),
                )
                .await;
        }
        Mock::given(method("GET")).and(path_regex(format!("/rooms/.*{name}.*?/messages$")))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({"start": "p0", "chunk": [message(&format!("${name}"), 100, client.user_id())], "state": []})))
                .expect(1).mount(server.server()).await;
    }
    assert_eq!(
        session.backfill_inbox(false, None).await.unwrap(),
        (5, true)
    );
    assert_eq!(
        session.backfill_inbox(false, None).await.unwrap(),
        (1, false)
    );
    assert_eq!(
        session
            .inbox_notifications(InboxFilter::All, false, 30, None, InboxScope::default())
            .await
            .unwrap()
            .0
            .len(),
        6
    );
}

#[tokio::test]
async fn backfill_can_be_limited_to_one_room() {
    let server = MatrixMockServer::new().await;
    let (core, client, room) = setup(&server, 1).await;
    let session = core.signed_in().unwrap();
    let other = matrix_sdk::ruma::room_id!("!other:example.org");
    let factory = EventFactory::new().room(other).sender(User::Alice);
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(other)
                .add_state_event(factory.member(client.user_id().unwrap()))
                .add_state_event(factory.member(User::Alice))
                .add_state_event(factory.power_levels())
                .set_unread_notifications_count(
                    json!({"notification_count": 1, "highlight_count": 1}),
                ),
        )
        .await;
    for (name, calls) in [("room", 1), ("other", 0)] {
        Mock::given(method("GET")).and(path_regex(format!("/rooms/.*{name}.*?/messages$")))
                .respond_with(ResponseTemplate::new(200).set_body_json(json!({"start": "p0", "chunk": [message(&format!("${name}"), 100, client.user_id())], "state": []})))
                .expect(calls).mount(server.server()).await;
    }

    assert_eq!(
        session
            .backfill_inbox(false, Some(room.room_id()))
            .await
            .unwrap(),
        (1, false)
    );
}

#[tokio::test]
async fn a_cached_notification_does_not_stop_backfill_before_a_missing_one() {
    let server = MatrixMockServer::new().await;
    let (core, client, room) = setup(&server, 2).await;
    let session = core.signed_in().unwrap();
    let known = serde_json::from_value(message("$known", 200, client.user_id())).unwrap();
    session
        .record_live_inbox(&room, &known, &[Action::Notify], session.generation())
        .await;
    for (from, end, id, ts) in [
        (None, Some("older"), "$known", 200),
        (Some("older"), None, "$missing", 100),
    ] {
        let mock = Mock::given(method("GET")).and(path_regex("/messages$"));
        let mock = mock.and(query_param("limit", "50"));
        let mock = if let Some(from) = from {
            mock.and(query_param("from", from))
        } else {
            mock.and(query_param_is_missing("from"))
        };
        mock.respond_with(ResponseTemplate::new(200).set_body_json(json!({"start": "p0", "end": end, "chunk": [message(id, ts, client.user_id())], "state": []})))
                .expect(1).mount(server.server()).await;
    }
    assert_eq!(
        session.backfill_inbox(false, None).await.unwrap(),
        (1, false)
    );
    assert_eq!(
        session
            .inbox_notifications(InboxFilter::All, false, 30, None, InboxScope::default())
            .await
            .unwrap()
            .0
            .len(),
        2
    );
}

#[tokio::test]
async fn a_silent_reaction_does_not_hide_an_unread_mention() {
    let server = MatrixMockServer::new().await;
    let (core, client, _) = setup(&server, 1).await;
    let session = core.signed_in().unwrap();
    let mut original = message("$original", 50, None);
    original["sender"] = json!(client.user_id().unwrap());
    Mock::given(method("GET"))
        .and(path_regex("/event/.*original$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(original))
        .mount(server.server())
        .await;
    let reaction = json!({
        "type": "m.reaction",
        "room_id": "!room:example.org",
        "event_id": "$reaction",
        "sender": User::Alice,
        "origin_server_ts": 200,
        "content": {"m.relates_to": {
            "rel_type": "m.annotation", "event_id": "$original", "key": "👍"
        }}
    });
    Mock::given(method("GET"))
        .and(path_regex("/messages$"))
        .and(query_param_is_missing("from"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "start": "latest", "end": "older", "chunk": [reaction], "state": []
        })))
        .mount(server.server())
        .await;
    Mock::given(method("GET"))
        .and(path_regex("/messages$"))
        .and(query_param("from", "older"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "start": "older", "chunk": [message("$mention", 100, client.user_id())], "state": []
        })))
        .mount(server.server())
        .await;

    assert_eq!(
        session.backfill_inbox(false, None).await.unwrap(),
        (2, false)
    );
    let page = session
        .focused_inbox(InboxFilter::All, false, 30, None, InboxScope::default())
        .await
        .unwrap();
    assert_eq!(
        page.items
            .iter()
            .map(|item| item.event_id.as_str())
            .collect::<Vec<_>>(),
        ["$mention"]
    );
    let counts = page.counts.unwrap();
    assert_eq!((counts.total, counts.mentions), (1, 1));
    assert!(!counts.room_events);
}

#[tokio::test]
async fn revealing_an_edits_original_does_not_repeat_unread_backfill() {
    use matrix_sdk::ruma::events::room::message::RoomMessageEventContent;
    use matrix_sdk_base::{RoomInfoNotableUpdateReasons, latest_event::LatestEventValue};

    let server = MatrixMockServer::new().await;
    let (core, client, room) = setup(&server, 1).await;
    let session = core.signed_in().unwrap();
    let factory = EventFactory::new().room(room.room_id()).sender(User::Alice);
    let edit = factory
        .text_msg("edited")
        .edit(
            event_id!("$original"),
            RoomMessageEventContent::text_plain("edited").into(),
        )
        .event_id(event_id!("$edit"));
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room.room_id())
                .set_timeline_limited()
                .set_timeline_prev_batch("older")
                .add_timeline_event(edit)
                .set_unread_notifications_count(
                    json!({"notification_count": 1, "highlight_count": 1}),
                ),
        )
        .await;

    let original = message("$original", 100, client.user_id());
    Mock::given(method("GET"))
        .and(path_regex("/messages$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "start": "latest", "chunk": [original], "state": []
        })))
        .expect(1)
        .mount(server.server())
        .await;
    assert_eq!(
        session.backfill_inbox(false, None).await.unwrap(),
        (1, false)
    );
    let stored = session.stored_inbox().await.unwrap();
    assert_eq!(
        stored.unread_scans[room.room_id()].head.as_deref(),
        Some(event_id!("$edit"))
    );

    room.update_and_save_room_info(|mut info| {
        info.set_latest_event(LatestEventValue::Remote(TimelineEvent::from_plaintext(
            Raw::from_json_string(original.to_string()).unwrap(),
        )));
        (info, RoomInfoNotableUpdateReasons::LATEST_EVENT)
    })
    .await
    .unwrap();
    assert_eq!(
        session
            .backfill_inbox(false, Some(room.room_id()))
            .await
            .unwrap(),
        (0, false)
    );
}

#[test]
fn a_gap_preserves_the_cursor_but_a_new_read_boundary_restarts_the_scan() {
    let mut scan = UnreadScan::for_room(None, 100, 1, Some(event_id!("$old")), false);
    scan.complete = true;
    scan.from = Some("old-page".to_owned());
    let fresh = UnreadScan::for_room(Some(&scan), 100, 1, Some(event_id!("$new")), false);
    assert_eq!(fresh.gap.unwrap().until, event_id!("$old"));
    assert_eq!(fresh.from, scan.from);
    let fresh = UnreadScan::for_room(Some(&scan), 200, 1, scan.head.as_deref(), false);
    assert!(!fresh.complete);
    assert!(fresh.from.is_none());
    assert!(fresh.gap.is_none());
}

fn entry(event: &str, ts: u64) -> Entry {
    Entry {
        room_id: owned_room_id!("!room:example.org"),
        event_id: OwnedEventId::try_from(format!("${event}")).unwrap(),
        ts,
        sender: owned_user_id!("@alice:example.org"),
        sender_name: None,
        body: None,
        emotes: Vec::new(),
        highlight: false,
        is_direct: false,
        encrypted: false,
        undecryptable: false,
        thread_root: None,
        reply: false,
        reply_to_own: None,
        kind: String::new(),
        target_event_id: None,
        reaction_key: None,
        keyword: None,
        activity: super::InboxActivity::Legacy,
    }
}

#[test]
fn only_real_replies_count_as_replies() {
    let is_reply = |relation: serde_json::Value| {
        reply_event_id(&json!({ "m.relates_to": relation })).is_some()
    };

    assert!(is_reply(json!({ "m.in_reply_to": { "event_id": "$p" } })));
    assert!(!is_reply(json!({
        "rel_type": "m.thread",
        "event_id": "$root",
        "is_falling_back": true,
        "m.in_reply_to": { "event_id": "$p" },
    })));
    assert!(is_reply(json!({
        "rel_type": "m.thread",
        "event_id": "$root",
        "is_falling_back": false,
        "m.in_reply_to": { "event_id": "$p" },
    })));
    assert!(!is_reply(json!({})));
}

#[test]
fn merge_skips_known_events_and_keeps_newest_first() {
    let mut entries = vec![entry("a", 10), entry("b", 30)];

    let added = merge(
        &mut entries,
        notifying(vec![entry("a", 10), entry("c", 20)]),
        &mut LinkedHashSet::new(),
    );

    assert_eq!(added, 1);
    let order: Vec<u64> = entries.iter().map(|entry| entry.ts).collect();
    assert_eq!(order, vec![30, 20, 10]);
}

#[test]
fn merge_replaces_an_undecryptable_entry_with_its_decrypted_version() {
    let mut stale = entry("a", 10);
    stale.undecryptable = true;
    stale.highlight = true;
    let mut decrypted = entry("a", 10);
    decrypted.body = Some("hello".to_owned());
    let mut entries = vec![stale];

    let changed = merge(
        &mut entries,
        notifying(vec![decrypted.clone()]),
        &mut LinkedHashSet::new(),
    );

    assert_eq!(changed, 1);
    assert_eq!(entries, vec![decrypted.clone()]);

    let mut still_encrypted = entry("a", 10);
    still_encrypted.undecryptable = true;
    assert_eq!(
        merge(
            &mut entries,
            notifying(vec![still_encrypted]),
            &mut LinkedHashSet::new()
        ),
        0
    );
    assert_eq!(entries, vec![decrypted]);
}

fn placeholder(event: &str, ts: u64) -> Entry {
    Entry {
        undecryptable: true,
        ..entry(event, ts)
    }
}

fn redaction() -> serde_json::Value {
    json!({"type": "m.room.redaction", "event_id": "$deleted", "redacts": "$message",
           "room_id": "!room:example.org", "sender": User::Alice, "origin_server_ts": 200,
           "content": {"redacts": "$message"}})
}

#[tokio::test]
async fn a_decrypted_event_that_no_longer_notifies_leaves_the_inbox() {
    let server = MatrixMockServer::new().await;
    let (core, _client, room, events) = setup_with_events(&server, 1).await;
    let session = core.signed_in().unwrap();
    session
        .record_inbox(
            notifying(vec![placeholder("deleted", 200)]),
            BTreeMap::new(),
            BTreeMap::new(),
        )
        .await
        .unwrap();
    let revision = session.state().inbox.cache.lock().await.revision;
    let redaction =
        TimelineEvent::from_plaintext(Raw::from_json_string(redaction().to_string()).unwrap());

    session
        .refresh_undecryptable_inbox_entry(&room, &redaction, &[], core.lifecycle.current())
        .await;

    assert_eq!(session.stored_inbox().await.unwrap().entries, []);
    assert!(session.state().inbox.cache.lock().await.revision > revision);
    assert!(announced_inbox_change(events));
}

#[tokio::test]
async fn a_decrypted_event_that_still_notifies_replaces_its_placeholder() {
    let server = MatrixMockServer::new().await;
    let (core, _client, room, events) = setup_with_events(&server, 1).await;
    let session = core.signed_in().unwrap();
    session
        .record_inbox(
            notifying(vec![placeholder("message", 200)]),
            BTreeMap::new(),
            BTreeMap::new(),
        )
        .await
        .unwrap();
    let decrypted = TimelineEvent::from_plaintext(
        Raw::from_json_string(message("$message", 200, None).to_string()).unwrap(),
    );

    session
        .refresh_undecryptable_inbox_entry(
            &room,
            &decrypted,
            &[Action::Notify],
            core.lifecycle.current(),
        )
        .await;

    let entries = session.stored_inbox().await.unwrap().entries;
    assert_eq!(entries.len(), 1);
    assert!(!entries[0].undecryptable);
    assert!(announced_inbox_change(events));
}

fn encrypted(event_id: &str, ts: u64) -> serde_json::Value {
    json!({"type": "m.room.encrypted", "event_id": event_id, "room_id": "!room:example.org",
           "sender": User::Alice, "origin_server_ts": ts,
           "content": {"algorithm": "m.megolm.v1.aes-sha2", "ciphertext": "AwgAEnAC", "sender_key": "SENDERKEY",
                       "device_id": "DEVICE", "session_id": "SESSION"}})
}

async fn backfill_one(server: &MatrixMockServer, event: serde_json::Value) {
    Mock::given(method("GET"))
        .and(path_regex("/messages$"))
        .respond_with(
            ResponseTemplate::new(200)
                .set_body_json(json!({"start": "p0", "chunk": [event], "state": []})),
        )
        .expect(1)
        .mount(server.server())
        .await;
}

#[tokio::test]
async fn a_backfilled_decrypted_copy_that_no_longer_notifies_removes_its_placeholder() {
    let server = MatrixMockServer::new().await;
    let (core, _client, _room) = setup(&server, 1).await;
    let session = core.signed_in().unwrap();
    session
        .record_inbox(
            notifying(vec![placeholder("deleted", 200)]),
            BTreeMap::new(),
            BTreeMap::new(),
        )
        .await
        .unwrap();
    backfill_one(&server, redaction()).await;

    assert_eq!(
        session.backfill_inbox(false, None).await.unwrap(),
        (1, false)
    );
    assert_eq!(session.stored_inbox().await.unwrap().entries, []);
}

#[tokio::test]
async fn a_backfilled_copy_that_is_still_undecryptable_keeps_its_placeholder() {
    let server = MatrixMockServer::new().await;
    let (core, _client, _room) = setup(&server, 1).await;
    let session = core.signed_in().unwrap();
    session
        .record_inbox(
            notifying(vec![placeholder("message", 200)]),
            BTreeMap::new(),
            BTreeMap::new(),
        )
        .await
        .unwrap();
    backfill_one(&server, encrypted("$message", 200)).await;

    session.backfill_inbox(false, None).await.unwrap();

    assert_eq!(
        session.stored_inbox().await.unwrap().entries,
        [placeholder("message", 200)]
    );
}

#[tokio::test]
async fn a_backfilled_deleted_encrypted_copy_removes_its_placeholder() {
    let server = MatrixMockServer::new().await;
    let (core, _client, _room) = setup(&server, 1).await;
    let session = core.signed_in().unwrap();
    session
        .record_inbox(
            notifying(vec![placeholder("message", 200)]),
            BTreeMap::new(),
            BTreeMap::new(),
        )
        .await
        .unwrap();
    let mut deleted = encrypted("$message", 200);
    deleted["content"] = json!({});
    deleted["unsigned"] = json!({"redacted_because": {
        "type": "m.room.redaction", "event_id": "$deletion", "redacts": "$message",
        "sender": User::Alice, "origin_server_ts": 300, "content": {"redacts": "$message"}
    }});
    backfill_one(&server, deleted).await;

    session.backfill_inbox(false, None).await.unwrap();

    assert_eq!(session.stored_inbox().await.unwrap().entries, []);
}

#[tokio::test]
async fn a_copy_that_is_still_encrypted_or_does_not_parse_says_nothing_about_its_entry() {
    let server = MatrixMockServer::new().await;
    let (core, _client, room) = setup(&server, 1).await;
    let still_encrypted =
        Raw::<AnySyncTimelineEvent>::from_json_string(encrypted("$message", 200).to_string())
            .unwrap();
    let mut malformed = message("$message", 200, None);
    malformed["origin_server_ts"] = json!("yesterday");
    let malformed = Raw::from_json_string(malformed.to_string()).unwrap();

    assert!(
        core.signed_in()
            .unwrap()
            .inbox_update(&room, &still_encrypted, &[])
            .await
            .is_none()
    );
    assert!(
        core.signed_in()
            .unwrap()
            .inbox_update(&room, &malformed, &[])
            .await
            .is_none()
    );
}

#[tokio::test]
async fn a_decrypted_event_that_does_not_parse_keeps_its_placeholder() {
    let server = MatrixMockServer::new().await;
    let (core, _client, room) = setup(&server, 1).await;
    let session = core.signed_in().unwrap();
    session
        .record_inbox(
            notifying(vec![placeholder("message", 200)]),
            BTreeMap::new(),
            BTreeMap::new(),
        )
        .await
        .unwrap();
    let mut malformed = message("$message", 200, None);
    malformed["origin_server_ts"] = json!("yesterday");
    let malformed =
        TimelineEvent::from_plaintext(Raw::from_json_string(malformed.to_string()).unwrap());

    session
        .refresh_undecryptable_inbox_entry(&room, &malformed, &[], core.lifecycle.current())
        .await;

    assert_eq!(
        session.stored_inbox().await.unwrap().entries,
        [placeholder("message", 200)]
    );
}

#[test]
fn a_stale_undecryptable_copy_does_not_bring_back_a_silenced_placeholder() {
    let mut entries = vec![placeholder("a", 10)];
    let mut dropped = LinkedHashSet::new();

    let changed = merge(
        &mut entries,
        vec![InboxUpdate::Silent(event_id!("$a").to_owned())],
        &mut dropped,
    );
    assert_eq!(changed, 1);
    assert_eq!(entries, []);

    assert_eq!(
        merge(
            &mut entries,
            notifying(vec![placeholder("a", 10)]),
            &mut dropped
        ),
        0
    );
    assert_eq!(entries, []);
}

#[test]
fn a_silent_copy_leaves_a_decrypted_entry_alone() {
    let mut entries = vec![entry("a", 10)];

    let changed = merge(
        &mut entries,
        vec![InboxUpdate::Silent(event_id!("$a").to_owned())],
        &mut LinkedHashSet::new(),
    );

    assert_eq!(changed, 0);
    assert_eq!(entries, vec![entry("a", 10)]);
}

#[tokio::test]
async fn a_backfilled_redacted_copy_removes_a_decrypted_entry() {
    let server = MatrixMockServer::new().await;
    let (core, _client, _room) = setup(&server, 1).await;
    let session = core.signed_in().unwrap();
    session
        .record_inbox(
            notifying(vec![entry("message", 200)]),
            BTreeMap::new(),
            BTreeMap::new(),
        )
        .await
        .unwrap();
    backfill_one(
        &server,
        json!({"type": "m.room.message", "event_id": "$message", "room_id": "!room:example.org",
               "sender": User::Alice, "origin_server_ts": 200, "content": {},
               "unsigned": {"redacted_because": {"type": "m.room.redaction", "event_id": "$redaction",
                   "sender": User::Alice, "origin_server_ts": 300, "redacts": "$message",
                   "content": {"redacts": "$message"}}}}),
    )
    .await;

    assert_eq!(
        session.backfill_inbox(false, None).await.unwrap(),
        (1, false)
    );
    assert_eq!(session.stored_inbox().await.unwrap().entries, []);
}

#[tokio::test]
async fn a_live_redaction_removes_the_entry_it_deletes() {
    let server = MatrixMockServer::new().await;
    let (core, client, room, events) = setup_with_events(&server, 1).await;
    let session = core.signed_in().unwrap();
    session
        .record_inbox(
            notifying(vec![entry("message", 200)]),
            BTreeMap::new(),
            BTreeMap::new(),
        )
        .await
        .unwrap();
    session.watch_inbox_redactions(core.lifecycle.current());

    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room.room_id()).add_timeline_event(
                Raw::new(
                    &json!({"type": "m.room.redaction", "event_id": "$redaction",
                    "sender": User::Alice, "origin_server_ts": 300, "redacts": "$message",
                    "content": {"redacts": "$message"}}),
                )
                .unwrap()
                .cast_unchecked(),
            ),
        )
        .await;

    assert_eq!(session.stored_inbox().await.unwrap().entries, []);
    assert!(announced_inbox_change(events));
}

#[test]
fn a_redacted_copy_removes_a_decrypted_entry_for_good() {
    let mut entries = vec![entry("a", 10)];
    let mut dropped = LinkedHashSet::new();

    let changed = merge(
        &mut entries,
        vec![InboxUpdate::Redacted(event_id!("$a").to_owned())],
        &mut dropped,
    );
    assert_eq!(changed, 1);
    assert_eq!(
        merge(&mut entries, notifying(vec![entry("a", 10)]), &mut dropped),
        0
    );
    assert_eq!(entries, []);
}

#[tokio::test]
async fn a_deletion_recorded_first_keeps_a_later_copy_of_its_event_out() {
    let server = MatrixMockServer::new().await;
    let (core, _client, _room) = setup(&server, 1).await;
    let session = core.signed_in().unwrap();
    session
        .record_inbox(
            vec![InboxUpdate::Redacted(event_id!("$message").to_owned())],
            BTreeMap::new(),
            BTreeMap::new(),
        )
        .await
        .unwrap();

    let added = session
        .record_inbox(
            notifying(vec![entry("message", 200)]),
            BTreeMap::new(),
            BTreeMap::new(),
        )
        .await
        .unwrap();

    assert_eq!(added, 0);
    assert_eq!(session.stored_inbox().await.unwrap().entries, []);
}

#[test]
fn merge_drops_the_oldest_past_the_cap() {
    let mut entries: Vec<Entry> = (0..MAX_ENTRIES as u64)
        .map(|index| entry(&format!("e{index}"), index + 1))
        .collect();

    merge(
        &mut entries,
        notifying(vec![entry("newest", u64::MAX)]),
        &mut LinkedHashSet::new(),
    );

    assert_eq!(entries.len(), MAX_ENTRIES);
    assert_eq!(entries.first().map(|entry| entry.ts), Some(u64::MAX));
    assert!(entries.iter().all(|entry| entry.ts != 1));
}

#[test]
fn unread_stops_at_the_receipt_and_the_server_count() {
    let mut state = RoomReadState {
        receipt_ts: Some(15),
        remaining: 1,
    };

    assert!(is_unread(&entry("new", 30), &mut state));
    assert!(!is_unread(&entry("newer-than-receipt", 20), &mut state));
    assert!(!is_unread(&entry("old", 10), &mut state));
}

#[test]
fn previews_are_truncated_on_characters() {
    let long = "é".repeat(200);

    let short = preview(long);

    assert_eq!(short.chars().count(), 121);
    assert!(short.ends_with('…'));
}

#[test]
fn previews_are_truncated_on_whole_grapheme_clusters() {
    let lead = "a".repeat(super::PREVIEW_LIMIT - 1);

    assert_eq!(preview(format!("{lead}🇫🇷🇫🇷")), format!("{lead}…"));
}

#[test]
fn an_emote_past_a_cluster_the_preview_drops_is_dropped() {
    let emote = |alt: &str, offset| PreviewEmote {
        alt: alt.to_owned(),
        source: "mxc://x/e".to_owned(),
        offset,
    };
    let lead = "a".repeat(super::PREVIEW_LIMIT - 1);
    let body = format!("{lead}👍🏽b");
    let at = u32::try_from(lead.len()).unwrap();

    assert_eq!(
        super::preview_with_emotes(body, vec![emote("a", 0), emote("👍🏽", at)]),
        (format!("{lead}…"), vec![emote("a", 0)])
    );
}

#[tokio::test]
async fn logging_out_while_suspended_with_unsaved_notifications_finishes() {
    let server = MatrixMockServer::new().await;
    let (core, _client, _room) = setup(&server, 1).await;
    let session = core.signed_in().unwrap();
    session
        .record_inbox(
            notifying(vec![entry("first", 100)]),
            BTreeMap::new(),
            BTreeMap::new(),
        )
        .await
        .unwrap();
    *core.accounts.lock().await = Some(crate::session::AccountRegistry::empty());
    core.activity.close_stores_when_suspended();
    core.update_app_active(false).await;
    session.state().inbox.cache.lock().await.revision += 1;

    matrix_sdk::timeout::timeout(Box::pin(core.logout()), std::time::Duration::from_secs(15))
        .await
        .expect("a logout while the stores are closed must not wait for them")
        .unwrap();
}

#[tokio::test]
async fn marking_a_notification_seen_wakes_the_inbox_persister() {
    let server = MatrixMockServer::new().await;
    let (core, client, _room) = setup(&server, 1).await;
    tokio::time::pause();
    let session = core.signed_in().unwrap();
    session.watch_inbox_persist();
    session
        .record_inbox(
            notifying(vec![entry("first", 100)]),
            BTreeMap::new(),
            BTreeMap::new(),
        )
        .await
        .unwrap();
    tokio::time::sleep(super::INBOX_FLUSH_INTERVAL * 2).await;
    let stored = super::load(&client).await.unwrap();
    let event_id = event_id!("$first");
    assert_eq!(stored.entries[0].event_id, event_id);
    assert!(stored.seen_notifications.is_empty());

    session
        .mark_notifications_seen(Some(vec![event_id.to_owned()]))
        .await
        .unwrap();
    tokio::time::sleep(super::INBOX_FLUSH_INTERVAL * 2).await;

    let stored = super::load(&client).await.unwrap();
    assert!(stored.seen_notifications.contains(event_id));
}

#[tokio::test]
async fn mark_all_stays_read_after_reload_and_late_backfill() {
    let server = MatrixMockServer::new().await;
    let (core, client, _) = setup(&server, 4).await;
    let session = core.signed_in().unwrap();
    session.mark_notifications_seen(None).await.unwrap();
    let cutoff = super::load(&client).await.unwrap().seen_through;
    assert!(cutoff > 0);
    session.state().inbox.cache.lock().await.stored = None;
    let mention = |id, ts| Entry {
        kind: "mention".to_owned(),
        ..entry(id, ts)
    };
    session
        .record_inbox(
            notifying(vec![
                mention("older", cutoff - 1),
                mention("later", cutoff + 1),
            ]),
            BTreeMap::new(),
            BTreeMap::new(),
        )
        .await
        .unwrap();
    let page = session
        .focused_inbox(InboxFilter::All, false, 30, None, InboxScope::default())
        .await
        .unwrap();
    assert_eq!(page.counts.unwrap().total, 1);
    assert_eq!(page.items.len(), 1);
    assert_eq!(page.items[0].event_id, "$later");
}

#[tokio::test]
async fn leaving_a_joined_room_invalidates_the_inbox_without_writing_notifications() {
    let server = MatrixMockServer::new().await;
    let client = server.client_builder().build().await;
    let room = server
        .sync_joined_room(&client, room_id!("!left:example.org"))
        .await;
    let (core, mut events) = crate::test_support::signed_in_core(&server, client).await;
    core.signed_in()
        .unwrap()
        .watch_inbox_memberships(core.lifecycle.current());
    room.update_and_save_room_info(|mut info| {
        info.mark_as_left();
        (
            info,
            matrix_sdk_base::RoomInfoNotableUpdateReasons::MEMBERSHIP,
        )
    })
    .await
    .unwrap();
    assert!(matches!(
        tokio::time::timeout(std::time::Duration::from_secs(5), events.recv())
            .await
            .unwrap(),
        Some(CoreEvent::InboxChanged)
    ));
}

#[tokio::test]
async fn sync_records_inbox_events_while_session_retirement_is_queued() {
    use std::time::Duration;

    let server = MatrixMockServer::new().await;
    let (core, client, room) = setup(&server, 1).await;
    let session = core.signed_in().unwrap();
    session.watch_notifications(session.generation()).await;
    let (held, started) = tokio::sync::oneshot::channel();
    let (resume, ready) = tokio::sync::oneshot::channel();
    core.supervise_later("hold the session supervisor", move |_, _| {
        Box::pin(async move {
            let _ = held.send(());
            let _ = ready.await;
        })
    });
    started.await.unwrap();
    let mut retirement = std::pin::pin!(
        core.supervise("retire inbox session in test", |core, supervised| {
            Box::pin(async move { core.take_session(&supervised).await })
        })
    );
    assert!(futures_util::poll!(&mut retirement).is_pending());

    let raw = Raw::new(&message(
        "$while-retiring",
        crate::now_ms(),
        client.user_id(),
    ))
    .unwrap()
    .cast_unchecked::<AnySyncTimelineEvent>();
    tokio::time::timeout(
        Duration::from_secs(4),
        server.sync_room(
            &client,
            JoinedRoomBuilder::new(room.room_id()).add_timeline_event(raw),
        ),
    )
    .await
    .expect("the SDK timeline handler must finish while retirement is queued");
    resume.send(()).unwrap();
    assert!(retirement.await.unwrap().is_some());
    assert_eq!(
        super::load(&client).await.unwrap().entries[0].event_id,
        "$while-retiring"
    );
}

#[tokio::test]
async fn receipt_time_clears_unread_mentions_and_keeps_focused_history() {
    let server = MatrixMockServer::new().await;
    let (core, client, room) = setup(&server, 1).await;
    let session = core.signed_in().unwrap();
    let factory = EventFactory::new().room(room.room_id()).sender(User::Alice);
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room.room_id())
                .add_receipt(
                    factory
                        .read_receipts()
                        .add_with_timestamp(
                            event_id!("$old"),
                            client.user_id().unwrap(),
                            ReceiptType::Read,
                            ReceiptThread::Unthreaded,
                            Some(ruma::MilliSecondsSinceUnixEpoch(150u32.into())),
                        )
                        .into_event(),
                )
                .set_unread_notifications_count(
                    json!({"notification_count": 1, "highlight_count": 1}),
                ),
        )
        .await;
    session
        .record_inbox(
            notifying(vec![
                Entry {
                    kind: "mention".to_owned(),
                    highlight: true,
                    ..entry("old", 100)
                },
                entry("new", 200),
            ]),
            BTreeMap::new(),
            BTreeMap::new(),
        )
        .await
        .unwrap();

    let page = session
        .focused_inbox(InboxFilter::All, false, 30, None, InboxScope::default())
        .await
        .unwrap();
    assert!(page.items.is_empty());
    assert_eq!(page.counts.unwrap().total, 0);
    assert!(
        !server
            .received_requests()
            .await
            .unwrap()
            .iter()
            .any(|request| { request.url.path().contains("/event/") })
    );

    let (items, _) = session
        .inbox_notifications(InboxFilter::All, false, 30, None, InboxScope::default())
        .await
        .unwrap();
    assert_eq!(
        items
            .iter()
            .map(|item| item.event_id.as_str())
            .collect::<Vec<_>>(),
        ["$new"]
    );
    let room_scope = InboxScope {
        room_id: Some(room.room_id()),
        ..InboxScope::default()
    };
    let (mentions, _) = session
        .inbox_notifications(InboxFilter::Mentions, false, 30, None, room_scope)
        .await
        .unwrap();
    assert!(mentions.is_empty());

    session
        .mark_notifications_seen(Some(vec![event_id!("$old").to_owned()]))
        .await
        .unwrap();
    let page = session
        .focused_inbox(InboxFilter::All, true, 30, None, InboxScope::default())
        .await
        .unwrap();
    let items = page.items;
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].event_id, "$old");
    assert!(items[0].read);
}

#[tokio::test]
#[expect(
    clippy::too_many_lines,
    reason = "one scenario exercises overlapping categories, room counts and read state"
)]
async fn focused_counts_exclude_room_badges_and_count_each_reply_once() {
    let server = MatrixMockServer::new().await;
    let (core, client, room) = setup(&server, 8).await;
    let session = core.signed_in().unwrap();
    let factory = EventFactory::new().room(room.room_id()).sender(User::Alice);
    server
        .sync_room(
            &client,
            JoinedRoomBuilder::new(room.room_id())
                .set_joined_members_count(2)
                .set_unread_notifications_count(
                    json!({ "notification_count": 8, "highlight_count": 8 }),
                )
                .add_state_event(factory.create(User::Alice, ruma::RoomVersionId::V11))
                .add_state_event(factory.power_levels().set_users([(User::Alice, 100i32)])),
        )
        .await;
    let mut original = message("$original", 100, None);
    original["sender"] = json!(client.user_id().unwrap());
    Mock::given(method("GET"))
        .and(path_regex("/event/.*original$"))
        .respond_with(ResponseTemplate::new(200).set_body_json(original))
        .mount(server.server())
        .await;
    let mut reply = message("$reply", 400, client.user_id());
    reply["content"]["m.relates_to"] = json!({
        "rel_type": "m.thread", "event_id": "$root",
        "m.in_reply_to": { "event_id": "$original" }
    });
    let mut explicit = reply.clone();
    explicit["event_id"] = json!("$explicit");
    explicit["origin_server_ts"] = json!(450);
    explicit["content"]["format"] = json!("org.matrix.custom.html");
    explicit["content"]["formatted_body"] = json!(format!(
        "<a href=\"https://matrix.to/#/{}\">You</a>, see this",
        client.user_id().unwrap()
    ));
    let explicit = session
        .inbox_entry(&room, &serde_json::from_value(explicit).unwrap(), &[])
        .await
        .unwrap();
    assert!(explicit.is_mention());
    let reply = session
        .inbox_entry(&room, &serde_json::from_value(reply).unwrap(), &[])
        .await
        .unwrap();
    assert_eq!(reply.reply_to_own, Some(true));
    assert_eq!(
        reply.target_event_id.as_deref(),
        Some(event_id!("$original"))
    );
    assert!(!reply.is_mention());
    let ordinary = serde_json::from_value(message("$ordinary", 500, None)).unwrap();
    assert!(session.inbox_entry(&room, &ordinary, &[]).await.is_none());
    let ordinary = session
        .inbox_entry(&room, &ordinary, &[Action::Notify])
        .await
        .unwrap();
    let state = serde_json::from_value(json!({
        "type": "m.room.tombstone", "event_id": "$upgrade", "sender": User::Alice, "state_key": "",
        "origin_server_ts": 600, "content": {"body": "moved", "replacement_room": "!new:example.org"}
    }))
    .unwrap();
    let state = session
        .inbox_entry(&room, &state, &[Action::Notify])
        .await
        .unwrap();
    assert!(!ordinary.is_direct);
    let mut room_mention = message("$room-mention", 150, None);
    room_mention["content"]["body"] = json!("@room please review");
    room_mention["content"]["m.mentions"] = json!({ "room": true });
    let room_mention = session
        .inbox_entry(&room, &serde_json::from_value(room_mention).unwrap(), &[])
        .await
        .unwrap();
    assert_eq!(room_mention.kind, "mention");

    session
        .record_inbox(
            notifying(vec![
                reply,
                explicit,
                Entry {
                    thread_root: Some(event_id!("$root").to_owned()),
                    ..entry("thread-only", 350)
                },
                state,
                ordinary,
                room_mention,
                Entry {
                    kind: "mention".to_owned(),
                    ..entry("mention", 300)
                },
                Entry {
                    kind: "keyword".to_owned(),
                    ..entry("keyword", 200)
                },
            ]),
            BTreeMap::new(),
            BTreeMap::new(),
        )
        .await
        .unwrap();
    let page = session
        .focused_inbox(InboxFilter::All, false, 2, None, InboxScope::default())
        .await
        .unwrap();
    assert_eq!(
        page.items
            .iter()
            .map(|item| item.event_id.as_str())
            .collect::<Vec<_>>(),
        ["$explicit", "$reply"]
    );
    assert!(page.has_more);
    let counts = page.counts.unwrap();
    assert_eq!(
        (
            counts.replies,
            counts.mentions,
            counts.threads,
            counts.direct
        ),
        (2, 4, 3, false)
    );
    assert_eq!((counts.all, counts.total), (5, 6));
    assert!(counts.room_messages && counts.room_events);
    assert_eq!(page.items[0].kind, "mention");
    for filter in [
        InboxFilter::Mentions,
        InboxFilter::Replies,
        InboxFilter::Threads,
    ] {
        let page = session
            .focused_inbox(filter, false, 10, None, InboxScope::default())
            .await
            .unwrap();
        assert!(page.items.iter().any(|item| item.event_id == "$explicit"));
    }
    session
        .mark_notifications_seen(Some(vec![event_id!("$ordinary").to_owned()]))
        .await
        .unwrap();
    let counts = session
        .focused_inbox(InboxFilter::All, false, 0, None, InboxScope::default())
        .await
        .unwrap()
        .counts
        .unwrap();
    assert!(!counts.room_messages && counts.room_events);
    session.mark_notifications_seen(None).await.unwrap();
    let page = session
        .focused_inbox(InboxFilter::Mentions, false, 0, None, InboxScope::default())
        .await
        .unwrap();
    let counts = page.counts.unwrap();
    assert_eq!((counts.replies, counts.mentions, counts.threads), (0, 0, 0));
    assert_eq!(
        (
            counts.all,
            counts.total,
            counts.room_messages,
            counts.room_events
        ),
        (0, 0, false, false)
    );
    assert_eq!(room.unread_notification_counts().notification_count, 8);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn backfill_cannot_commit_entries_or_cursors_to_a_replacement_account() {
    use std::time::Duration;

    let server = MatrixMockServer::new().await;
    let (core, first, room) = setup(&server, 1).await;
    let first_session = core.signed_in().unwrap();
    let second = server
        .client_builder()
        .logged_in_with_token(
            "second-token".to_owned(),
            owned_user_id!("@second:example.org"),
            ruma::owned_device_id!("SECOND"),
        )
        .build()
        .await;
    server.sync_joined_room(&second, room.room_id()).await;
    let second_session = Session {
        account_id: "second".to_owned(),
        client: second.clone(),
        sync_service: Arc::new(SyncService::builder(second.clone()).build().await.unwrap()),
        homeserver: server.server().uri(),
        oauth: false,
        state: Arc::default(),
    };
    let second_entries = vec![entry("second", 100)];
    let second_cursor =
        BTreeMap::from([(room.room_id().to_owned(), Some("second-cursor".to_owned()))]);
    let mut stored = super::Stored {
        entries: second_entries.clone(),
        cursors: second_cursor.clone(),
        ..Default::default()
    };
    super::write(&second, super::encode(&mut stored).unwrap())
        .await
        .unwrap();

    let (arrived, release) = block_backfill(&server, &first).await;
    let backfill = tokio::spawn({
        let session = core.signed_in().unwrap();
        async move { session.backfill_inbox(true, None).await }
    });
    tokio::time::timeout(Duration::from_secs(4), arrived.notified())
        .await
        .unwrap();
    // Use the real detach/reset path. It must not wait for the HTTP request.
    tokio::time::timeout(
        Duration::from_secs(4),
        core.supervise("retire inbox session in test", |core, supervised| {
            Box::pin(async move { core.take_session(&supervised).await })
        }),
    )
    .await
    .unwrap()
    .unwrap()
    .unwrap();
    core.lifecycle.set_current(2);
    crate::test_support::set_session(&core, Some(second_session));
    let second_session = core.signed_in().unwrap();
    assert_eq!(
        second_session.stored_inbox().await.unwrap().cursors,
        second_cursor
    );
    release.send(()).unwrap();
    let error = backfill.await.unwrap().unwrap_err();
    assert!(matches!(error.code, crate::protocol::RpcCode::Unavailable));

    let cached = second_session.stored_inbox().await.unwrap();
    assert_eq!(cached.entries, second_entries);
    assert_eq!(cached.cursors, second_cursor);
    let new_entry = entry("new-second", 300);
    second_session
        .record_inbox(
            notifying(vec![new_entry.clone()]),
            BTreeMap::new(),
            BTreeMap::new(),
        )
        .await
        .unwrap();
    first_session.flush_inbox().await.unwrap();
    assert_eq!(super::load(&first).await.unwrap().entries, []);
    second_session.flush_inbox().await.unwrap();
    let stored = super::load(&second).await.unwrap();
    assert_eq!(stored.entries, [vec![new_entry], second_entries].concat());
    assert_eq!(stored.cursors, second_cursor);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn retirement_persists_backfill_committed_before_inbox_detach() {
    use std::time::Duration;

    let server = MatrixMockServer::new().await;
    let (core, client, room) = setup(&server, 1).await;
    let (arrived, release) = block_backfill(&server, &client).await;
    let backfill = tokio::spawn({
        let session = core.signed_in().unwrap();
        async move { session.backfill_inbox(true, None).await }
    });
    tokio::time::timeout(Duration::from_secs(4), arrived.notified())
        .await
        .unwrap();
    let (held, started) = tokio::sync::oneshot::channel();
    let (resume, ready) = tokio::sync::oneshot::channel();
    core.supervise_later("hold the session supervisor", move |_, _| {
        Box::pin(async move {
            let _ = held.send(());
            let _ = ready.await;
        })
    });
    started.await.unwrap();
    let mut retirement = std::pin::pin!(
        core.supervise("retire inbox session in test", |core, supervised| {
            Box::pin(async move { core.take_session(&supervised).await })
        })
    );
    assert!(futures_util::poll!(&mut retirement).is_pending());
    release.send(()).unwrap();
    assert_eq!(backfill.await.unwrap().unwrap(), (1, false));
    assert_eq!(super::load(&client).await.unwrap().entries, []);
    resume.send(()).unwrap();
    retirement.await.unwrap().unwrap();
    let stored = super::load(&client).await.unwrap();
    assert_eq!(stored.entries[0].event_id, "$first");
    assert_eq!(
        stored.cursors,
        BTreeMap::from([(room.room_id().to_owned(), None)])
    );
}

async fn block_backfill(
    server: &MatrixMockServer,
    client: &Client,
) -> (Arc<tokio::sync::Notify>, std::sync::mpsc::SyncSender<()>) {
    let arrived = Arc::new(tokio::sync::Notify::new());
    let (release, wait) = std::sync::mpsc::sync_channel(1);
    let wait = parking_lot::Mutex::new(wait);
    let response = ResponseTemplate::new(200).set_body_json(json!({
        "start": "first-start", "chunk": [message("$first", 200, client.user_id())], "state": [],
    }));
    Mock::given(method("GET"))
        .and(path_regex("/messages$"))
        .respond_with({
            let arrived = arrived.clone();
            move |_: &wiremock::Request| {
                arrived.notify_one();
                wait.lock()
                    .recv_timeout(std::time::Duration::from_secs(10))
                    .unwrap();
                response.clone()
            }
        })
        .expect(1)
        .mount(server.server())
        .await;
    (arrived, release)
}

#[test]
fn a_truncated_preview_keeps_only_the_emotes_still_whole() {
    let tf = |offset| PreviewEmote {
        alt: "tf".to_owned(),
        source: "mxc://x/tf".to_owned(),
        offset,
    };
    let limit = u32::try_from(super::PREVIEW_LIMIT).unwrap();
    let body = format!("{} tf tf", "a".repeat(super::PREVIEW_LIMIT - 5));
    let (text, emotes) = super::preview_with_emotes(body, vec![tf(limit - 4), tf(limit - 1)]);
    assert!(text.ends_with(" tf t…"));
    assert_eq!(emotes, [tf(limit - 4)]);
    assert_eq!(
        super::preview_with_emotes("hi tf".to_owned(), vec![tf(3)]),
        ("hi tf".to_owned(), vec![tf(3)])
    );
}

#[test]
fn a_stored_entry_drops_emotes_from_before_offsets() {
    let mut stored = serde_json::to_value(Entry {
        emotes: vec![PreviewEmote {
            alt: ":blob:".to_owned(),
            source: "mxc://example.org/blob".to_owned(),
            offset: 3,
        }],
        ..entry("e", 1)
    })
    .unwrap();
    let placed: Entry = serde_json::from_value(stored.clone()).unwrap();
    assert_eq!(placed.emotes.len(), 1);
    stored["emotes"][0]
        .as_object_mut()
        .unwrap()
        .remove("offset");
    let legacy: Entry = serde_json::from_value(stored).unwrap();
    assert_eq!(legacy.emotes, Vec::new());
}
