// Modified for ode in 2026; derived from iamb. See NOTICE for attribution.
//! Regression checks for the production ordered-cache reducer and projection installer.
use matrix_sdk::ruma::serde::Raw;
use matrix_sdk::ruma::{event_id, user_id};
use serde_json::{Value, json};

use super::*;

fn event(id: &str, ts: u64, body: &str) -> Value {
    json!({"type":"m.room.message","room_id":"!timeline:example.org","event_id":id,
        "sender":"@sender:example.org","origin_server_ts":ts,"content":{"msgtype":"m.text","body":body}})
}

fn timeline(value: Value) -> TimelineEvent {
    let mut value = value;
    value.as_object_mut().unwrap().remove("room_id");
    TimelineEvent::from_plaintext(Raw::from_json(serde_json::value::to_raw_value(&value).unwrap()))
}

fn projection(events: Vec<Value>) -> RoomInfo {
    let mut info = RoomInfo::default();
    info.reset_remote_timeline(
        events
            .iter()
            .map(|event| event["event_id"].as_str().unwrap().try_into().unwrap())
            .collect(),
    );
    let messages = events
        .into_iter()
        .map(|event| (serde_json::from_value(event).unwrap(), vec![], false.into()))
        .collect();
    let mut settings = crate::tests::mock_settings();
    settings.tunables.state_event_display = false;
    insert_msgs_and_receipts(messages, &mut info, &mut BTreeMap::new(), &settings);
    info
}

fn ids(info: &RoomInfo, root: Option<&EventId>) -> Vec<String> {
    info.get_thread(root)
        .into_iter()
        .flat_map(|messages| messages.values())
        .filter_map(|message| message.event.event_id().map(ToString::to_string))
        .collect()
}

#[test]
fn authoritative_order_ignores_server_clock_skew_and_keeps_thread_positions() {
    let root = event("$root", 9000, "root");
    let mut reply = event("$reply", 1, "reply");
    reply["content"]["m.relates_to"] =
        json!({"rel_type":"m.thread","event_id":"$root","is_falling_back":true});
    let info = projection(vec![root, reply, event("$last", 0, "last")]);
    assert_eq!(ids(&info, None), ["$root", "$last"]);
    assert_eq!(ids(&info, Some(event_id!("$root"))), ["$reply"]);
    assert!(info.get_message_key(event_id!("$root")) < info.get_message_key(event_id!("$reply")));
    assert!(info.get_message_key(event_id!("$reply")) < info.get_message_key(event_id!("$last")));
}

#[test]
fn hidden_state_and_thread_relations_have_ordered_receipt_anchors() {
    let mut reply = event("$reply", 1, "reply");
    reply["content"]["m.relates_to"] =
        json!({"rel_type":"m.thread","event_id":"$root","is_falling_back":true});
    let mut edit = event("$edit", 0, "* revised");
    edit["content"]["m.new_content"] = json!({"msgtype":"m.text","body":"revised"});
    edit["content"]["m.relates_to"] = json!({"rel_type":"m.replace","event_id":"$reply"});
    let reaction = json!({"type":"m.reaction","room_id":"!timeline:example.org","event_id":"$reaction","sender":"@sender:example.org","origin_server_ts":0,
        "content":{"m.relates_to":{"rel_type":"m.annotation","event_id":"$reply","key":"👍"}}});
    let state = json!({"type":"m.room.name","room_id":"!timeline:example.org","state_key":"","event_id":"$hidden","sender":"@sender:example.org","origin_server_ts":0,"content":{"name":"name"}});
    let info = projection(vec![event("$root", 9, "root"), reply, edit, reaction, state]);
    assert_eq!(ids(&info, None), ["$root"]);
    assert!(info.get_message_key(event_id!("$hidden")).is_some());
    assert_eq!(info.get_receipt_thread(event_id!("$hidden")), Some(ReceiptThread::Main));
    for id in [event_id!("$edit"), event_id!("$reaction")] {
        assert_eq!(
            info.get_receipt_thread(id),
            Some(ReceiptThread::Thread(event_id!("$root").to_owned()))
        );
        assert!(info.get_message_key(id) > info.get_message_key(event_id!("$reply")));
    }
}

#[test]
fn reset_discards_removed_messages_and_relations_preserving_room_metadata() {
    let reaction = json!({"type":"m.reaction","room_id":"!timeline:example.org","event_id":"$reaction","sender":"@sender:example.org","origin_server_ts":3,
        "content":{"m.relates_to":{"rel_type":"m.annotation","event_id":"$a","key":"👍"}}});
    let mut info = projection(vec![event("$a", 9, "a"), reaction]);
    info.name = Some("Preserved room".into());
    info.install_remote_timeline(
        projection(vec![event("$b", 1, "b")]),
        &info.user_receipts.clone(),
    );
    assert_eq!(ids(&info, None), ["$b"]);
    assert!(info.reactions.is_empty());
    assert!(info.get_message_key(event_id!("$a")).is_none());
    assert_eq!(info.name.as_deref(), Some("Preserved room"));
}

#[test]
fn reset_prefers_fresh_known_receipt_over_unchanged_removed_anchor() {
    let mut current = projection(vec![event("$a", 9, "a")]);
    let reader = user_id!("@reader:example.org").to_owned();
    current.set_receipt(ReceiptThread::Main, reader.clone(), event_id!("$a").to_owned());
    let baseline = current.user_receipts.clone();
    let mut prepared = projection(vec![event("$c", 1, "c")]);
    prepared.set_receipt(ReceiptThread::Main, reader.clone(), event_id!("$c").to_owned());
    current.install_remote_timeline(prepared, &baseline);
    assert_eq!(current.user_receipts[&ReceiptThread::Main][&reader], "$c");
}

#[test]
fn reset_preserves_receipt_that_advanced_during_preparation_to_unknown_event() {
    let mut current = projection(vec![event("$a", 9, "a")]);
    let reader = user_id!("@reader:example.org").to_owned();
    current.set_receipt(ReceiptThread::Main, reader.clone(), event_id!("$a").to_owned());
    let baseline = current.user_receipts.clone();
    current.set_receipt(ReceiptThread::Main, reader.clone(), event_id!("$future").to_owned());
    let mut prepared = projection(vec![event("$c", 1, "c")]);
    prepared.set_receipt(ReceiptThread::Main, reader.clone(), event_id!("$c").to_owned());
    current.install_remote_timeline(prepared, &baseline);
    assert_eq!(current.user_receipts[&ReceiptThread::Main][&reader], "$future");
}

#[test]
fn sdk_diff_reducer_handles_append_set_remove_clear_and_reset() {
    let a = || timeline(event("$a", 9, "a"));
    let b = || timeline(event("$b", 1, "b"));
    let c = || timeline(event("$c", 0, "c"));
    let mut events = eyeball_im::Vector::new();
    let appended = apply_timeline_diffs(&mut events, vec![
        VectorDiff::PushBack { value: a() },
        VectorDiff::Append { values: [b()].into_iter().collect() },
    ])
    .unwrap();
    assert_eq!(appended.len(), 2);
    assert!(
        apply_timeline_diffs(&mut events, vec![
            VectorDiff::Set { index: 0, value: c() },
            VectorDiff::Remove { index: 1 }
        ])
        .is_none()
    );
    assert_eq!(
        events
            .iter()
            .map(|event| event.event_id().unwrap().as_str())
            .collect::<Vec<_>>(),
        ["$c"]
    );
    assert!(apply_timeline_diffs(&mut events, vec![VectorDiff::Clear]).is_none());
    assert!(events.is_empty());
    assert!(
        apply_timeline_diffs(&mut events, vec![VectorDiff::Reset {
            values: [b(), a()].into_iter().collect()
        }])
        .is_none()
    );
    assert_eq!(
        events
            .iter()
            .map(|event| event.event_id().unwrap().as_str())
            .collect::<Vec<_>>(),
        ["$b", "$a"]
    );
}

/// Opt-in end-to-end ingestion measurements, separate from ordinary correctness checks. The
/// existing snapshot baselines measure projections out of RoomInfo; this measures cache events
/// going into RoomInfo, including production receipt hydration and lock acquisition.
#[tokio::test]
#[ignore = "opt-in ingestion measurements; run serially with --nocapture"]
async fn ordered_cache_ingestion_baseline() {
    use matrix_sdk::SessionMeta;
    use matrix_sdk::ruma::api::MatrixVersion;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let sync = json!({"next_batch":"ingestion-baseline","rooms":{"join":{"!timeline:example.org":{
        "state":{"events":[
            {"type":"m.room.create","state_key":"","event_id":"$create","sender":"@sender:example.org","origin_server_ts":1,"content":{"creator":"@sender:example.org","room_version":"10"}},
            {"type":"m.room.member","state_key":"@sender:example.org","event_id":"$member","sender":"@sender:example.org","origin_server_ts":2,"content":{"membership":"join"}}
        ]},"timeline":{"events":[],"limited":false}
    }}}}).to_string();
    let server = TestTask(tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut headers = Vec::new();
            let mut buffer = [0; 4096];
            while !headers.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                let size = socket.read(&mut buffer).await.unwrap_or(0);
                if size == 0 || headers.len() + size > 65536 {
                    break;
                }
                headers.extend_from_slice(&buffer[..size]);
            }
            let body = if headers.starts_with(b"GET /_matrix/client/v3/sync?") {
                sync.as_str()
            } else {
                "{}"
            };
            let response = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
            let _ = socket.write_all(response.as_bytes()).await;
        }
    }));
    let client = Client::builder()
        .homeserver_url(url)
        .server_versions([MatrixVersion::V1_11])
        .with_threading_support(matrix_sdk::ThreadingSupport::Enabled { with_subscriptions: true })
        .request_config(RequestConfig::new().retry_limit(0))
        .build()
        .await
        .unwrap();
    client
        .restore_session(MatrixSession {
            meta: SessionMeta {
                user_id: user_id!("@sender:example.org").to_owned(),
                device_id: "INGESTION_BASELINE".into(),
            },
            tokens: matrix_sdk::SessionTokens {
                access_token: "synthetic-ingestion-token".into(),
                refresh_token: None,
            },
        })
        .await
        .unwrap();
    client.sync_once(SyncSettings::default()).await.unwrap();
    let room = client
        .get_room(matrix_sdk::ruma::room_id!("!timeline:example.org"))
        .unwrap();
    let mut program = crate::tests::mock_store().await;
    program.application.rooms.clear();
    program.application.worker.client = client.clone();
    let store = Arc::new(crate::store::StateStore::new(program));

    for (case, history) in [("small", 100), ("medium", 5_000), ("large", 20_000)] {
        let snapshot: Vec<_> = (0..history)
            .map(|index| {
                timeline(event(
                    &format!("$history-{index}"),
                    (history - index) as u64,
                    "Synthetic ingestion baseline message",
                ))
            })
            .collect();
        project_cached_timeline(&room, &store, snapshot.clone()).await;
        let mut rebuild_us = Vec::new();
        for _ in 0..5 {
            let started = Instant::now();
            project_cached_timeline(&room, &store, snapshot.clone()).await;
            rebuild_us.push(started.elapsed().as_micros());
        }
        let mut append_us = Vec::new();
        for batch in 0..5 {
            let appended: Vec<_> = (0..10)
                .map(|index| {
                    timeline(event(
                        &format!("$append-{case}-{batch}-{index}"),
                        1,
                        "New live message",
                    ))
                })
                .collect();
            let started = Instant::now();
            assert!(append_cached_timeline(&room, &store, appended).await);
            append_us.push(started.elapsed().as_micros());
        }
        rebuild_us.sort_unstable();
        append_us.sort_unstable();
        let locked = store.lock().await;
        let info = locked.application.rooms.get(room.room_id()).unwrap();
        assert_eq!(info.timeline_positions.len(), history + 50);
        assert_eq!(info.get_thread(None).unwrap().len(), history + 50);
        println!(
            "{}",
            json!({"baseline":"ordered_cache_ingestion","profile":if cfg!(debug_assertions) {"debug"} else {"optimized"},
            "case":case,"history_events":history,"append_batch_events":10,"samples":5,
            "full_rebuild_us":rebuild_us,"full_rebuild_median_us":rebuild_us[2],
            "append_us":append_us,"append_median_us":append_us[2],
            "sdk_store":"in_memory","readers":0,"includes":"event hydration, model preparation or append, lock acquisition and install; excludes network and renderer"})
        );
    }
    drop(store);
    drop(client);
    server.0.abort();
}

#[test]
fn redacted_reply_replacement_retains_known_thread_scope() {
    let mut reply = event("$reply", 1, "reply");
    reply["content"]["m.relates_to"] =
        json!({"rel_type":"m.thread","event_id":"$root","is_falling_back":true});
    let mut current = projection(vec![event("$root", 9, "root"), reply.clone()]);
    let mut redacted = reply;
    redacted["content"] = json!({});
    redacted["unsigned"] = json!({"redacted_because":{"type":"m.room.redaction","event_id":"$redaction","sender":"@sender:example.org","origin_server_ts":2,"redacts":"$reply","content":{}}});
    let order = vec![
        event_id!("$root").to_owned(),
        event_id!("$reply").to_owned(),
    ];
    let mut prepared = RoomInfo::default();
    prepared.reset_remote_timeline(order);
    prepared.timeline_scopes = current.timeline_scopes.clone();
    insert_msgs_and_receipts(
        vec![
            (serde_json::from_value(event("$root", 9, "root")).unwrap(), vec![], false.into()),
            (serde_json::from_value(redacted).unwrap(), vec![], false.into()),
        ],
        &mut prepared,
        &mut BTreeMap::new(),
        &crate::tests::mock_settings(),
    );
    current.install_remote_timeline(prepared, &current.user_receipts.clone());
    assert_eq!(ids(&current, None), ["$root"]);
    assert_eq!(ids(&current, Some(event_id!("$root"))), ["$reply"]);
    assert!(matches!(
        current.get_event(event_id!("$reply")).unwrap().event,
        MessageEvent::Redacted(..)
    ));
}

#[test]
fn raw_relation_metadata_survives_typed_redacted_content() {
    let mut redacted = event("$reply", 1, "reply");
    redacted["content"] =
        json!({"m.relates_to":{"rel_type":"m.thread","event_id":"$root","is_falling_back":true}});
    redacted["unsigned"] = json!({"redacted_because":{"type":"m.room.redaction","event_id":"$redaction","sender":"@sender:example.org","origin_server_ts":2,"redacts":"$reply","content":{}}});
    let scopes = raw_thread_scopes(&[timeline(redacted)]);
    assert_eq!(scopes[event_id!("$reply")], ReceiptThread::Thread(event_id!("$root").to_owned()));
}

#[test]
fn redacted_edit_remains_a_hidden_relation_after_projection_replacement() {
    let root = event("$root", 9, "root");
    let mut edit = event("$edit", 1, "* revised");
    edit["content"]["m.new_content"] = json!({"msgtype":"m.text","body":"revised"});
    edit["content"]["m.relates_to"] = json!({"rel_type":"m.replace","event_id":"$root"});
    let mut current = projection(vec![root.clone(), edit.clone()]);
    assert!(current.hidden_relations.contains(event_id!("$edit")));
    edit["content"] = json!({});
    edit["unsigned"] = json!({"redacted_because":{"type":"m.room.redaction","event_id":"$redaction","sender":"@sender:example.org","origin_server_ts":2,"redacts":"$edit","content":{}}});
    let mut prepared = RoomInfo::default();
    prepared
        .reset_remote_timeline(vec![event_id!("$root").to_owned(), event_id!("$edit").to_owned()]);
    prepared.timeline_scopes = current.timeline_scopes.clone();
    prepared.hidden_relations = current.hidden_relations.clone();
    insert_msgs_and_receipts(
        vec![
            (serde_json::from_value(root).unwrap(), vec![], false.into()),
            (serde_json::from_value(edit).unwrap(), vec![], false.into()),
        ],
        &mut prepared,
        &mut BTreeMap::new(),
        &crate::tests::mock_settings(),
    );
    current.install_remote_timeline(prepared, &current.user_receipts.clone());
    assert_eq!(ids(&current, None), ["$root"]);
    assert!(current.get_message_key(event_id!("$edit")).is_some());
    assert!(current.hidden_relations.contains(event_id!("$edit")));
}

#[tokio::test]
async fn stale_page_completion_cannot_overwrite_a_newer_observed_gap_status() {
    let mut store = crate::tests::mock_store().await;
    let room = crate::tests::TEST_ROOM1_ID.clone();
    let info = store.application.rooms.get_mut(&room).unwrap();
    info.fetching = true;
    // The observer has published the new gap after an older request reached the old EOF.
    info.reached_timeline_start = false;
    load_insert(room.clone(), Ok(true), &mut store, vec![]);
    let info = store.application.rooms.get(&room).unwrap();
    assert!(!info.reached_timeline_start);
    assert!(!info.fetching);
}

#[test]
fn receipt_scope_resolution_indexes_targets_before_hydrating_hidden_relations() {
    let mut reply = event("$reply", 1, "reply");
    reply["content"]["m.relates_to"] =
        json!({"rel_type":"m.thread","event_id":"$root","is_falling_back":true});
    let mut edit = event("$edit", 0, "* revised");
    edit["content"]["m.new_content"] = json!({"msgtype":"m.text","body":"revised"});
    edit["content"]["m.relates_to"] = json!({"rel_type":"m.replace","event_id":"$reply"});
    let reaction = json!({"type":"m.reaction","room_id":"!timeline:example.org","event_id":"$reaction","sender":"@sender:example.org","origin_server_ts":0,
        "content":{"m.relates_to":{"rel_type":"m.annotation","event_id":"$edit","key":"👍"}}});
    // The related event may occur later in a supplied cache batch; lookups cannot rely on the
    // event's own relation being an m.thread relation, or on timestamp/insertion order.
    let events = vec![reaction, edit, reply]
        .into_iter()
        .map(|event| serde_json::from_value(event).unwrap())
        .collect::<Vec<_>>();
    let mut scopes = HashMap::new();
    resolve_timeline_scopes(&events, &mut scopes);
    for id in [
        event_id!("$reply"),
        event_id!("$edit"),
        event_id!("$reaction"),
    ] {
        assert_eq!(scopes[id], ReceiptThread::Thread(event_id!("$root").to_owned()));
    }
}

#[test]
fn decoded_original_without_relation_overrides_an_older_encrypted_thread_hint() {
    let events =
        vec![serde_json::from_value(event("$decrypted", 1, "plain main message")).unwrap()];
    let mut scopes = HashMap::from([(
        event_id!("$decrypted").to_owned(),
        ReceiptThread::Thread(event_id!("$old-hint").to_owned()),
    )]);
    resolve_timeline_scopes(&events, &mut scopes);
    assert_eq!(scopes[event_id!("$decrypted")], ReceiptThread::Main);
}
