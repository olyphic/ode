//! SDK-to-model regressions for timeline identity, encryption, and thread routing.
use std::sync::Arc;
use std::time::Duration;

use matrix_sdk::authentication::matrix::MatrixSession;
use matrix_sdk::config::{RequestConfig, SyncSettings};
use matrix_sdk::ruma::api::MatrixVersion;
use matrix_sdk::ruma::{device_id, event_id, room_id, user_id};
use matrix_sdk::{Client, SessionMeta, SessionTokens};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::{Mutex, mpsc};

use crate::base::AsyncProgramStore;

struct Fixture {
    client: Client,
    store: AsyncProgramStore,
    sync: mpsc::Sender<Value>,
    token: Mutex<Option<String>>,
    server: tokio::task::JoinHandle<()>,
    bridge: tokio::task::JoinHandle<()>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.bridge.abort();
        self.server.abort();
    }
}

impl Fixture {
    async fn new() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (sync, receive) = mpsc::channel::<Value>(8);
        let receive = Arc::new(Mutex::new(receive));
        let server = tokio::spawn(async move {
            let mut requests = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let Ok((mut stream, _)) = accepted else { return };
                        let receive = receive.clone();
                        requests.spawn(async move {
                            let mut header = Vec::new();
                            let mut bytes = [0; 4096];
                            while !header.windows(4).any(|part| part == b"\r\n\r\n") {
                                let n = stream.read(&mut bytes).await.unwrap_or(0);
                                if n == 0 || header.len() + n > 64 * 1024 { return }
                                header.extend_from_slice(&bytes[..n]);
                            }
                            let line = String::from_utf8_lossy(&header);
                            let body = if line.starts_with("GET /_matrix/client/v3/sync?") {
                                let Some(body) = receive.lock().await.recv().await else { return };
                                body
                            } else if line.contains("/keys/upload") {
                                json!({"one_time_key_counts":{}})
                            } else if line.contains("/keys/query") {
                                json!({"device_keys":{},"failures":{}})
                            } else {
                                json!({})
                            }.to_string();
                            let reply = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                            let _ = stream.write_all(reply.as_bytes()).await;
                        });
                    },
                    _ = requests.join_next(), if !requests.is_empty() => {},
                }
            }
        });
        let client = Client::builder()
            .homeserver_url(url)
            .with_threading_support(matrix_sdk::ThreadingSupport::Enabled {
                with_subscriptions: false,
            })
            .server_versions([MatrixVersion::V1_11])
            .request_config(RequestConfig::new().retry_limit(0).timeout(Duration::from_secs(3)))
            .build()
            .await
            .unwrap();
        client
            .restore_session(MatrixSession {
                meta: SessionMeta {
                    user_id: user_id!("@local:example.org").to_owned(),
                    device_id: "CONTRACT".into(),
                },
                tokens: SessionTokens {
                    access_token: "synthetic-timeline-token".into(),
                    refresh_token: None,
                },
            })
            .await
            .unwrap();
        client.event_cache().subscribe().unwrap();
        let updates = client.event_cache().subscribe_to_room_generic_updates();
        let mut program = crate::tests::mock_store().await;
        program.application.worker.client = client.clone();
        program.application.settings.tunables.state_event_display = false;
        let store = Arc::new(crate::store::StateStore::new(program));
        let bridge = tokio::spawn({
            let client = client.clone();
            let store = store.clone();
            async move { crate::worker::subscribe_event_cache_forever(&client, &store, updates).await }
        });
        Self {
            client,
            store,
            sync,
            token: Mutex::new(None),
            server,
            bridge,
        }
    }

    async fn sync(&self, batch: &str, events: Vec<Value>, first: bool) {
        let state = if first {
            json!([
                {"type":"m.room.create","event_id":"$create","sender":"@local:example.org","state_key":"","origin_server_ts":1,"content":{"creator":"@local:example.org","room_version":"10"}},
                {"type":"m.room.member","event_id":"$self","sender":"@local:example.org","state_key":"@local:example.org","origin_server_ts":2,"content":{"membership":"join"}},
                {"type":"m.room.member","event_id":"$remote","sender":"@remote:example.org","state_key":"@remote:example.org","origin_server_ts":3,"content":{"membership":"join"}},
                {"type":"m.room.encryption","event_id":"$encryption","sender":"@local:example.org","state_key":"","origin_server_ts":4,"content":{"algorithm":"m.megolm.v1.aes-sha2"}}
            ])
        } else {
            json!([])
        };
        self.sync.send(json!({"next_batch":batch,"rooms":{"join":{"!contract:example.org":{
            "state":{"events":state},"timeline":{"events":events,"limited":false,"prev_batch":"before"}
        }}}})).await.unwrap();
        let mut settings = SyncSettings::default().timeout(Duration::ZERO);
        let mut token = self.token.lock().await;
        if let Some(token) = token.as_ref() {
            settings = settings.token(token.clone());
        }
        self.client.sync_once(settings).await.unwrap();
        *token = Some(batch.to_owned());
    }

    async fn wait_for(&self, predicate: impl Fn(&crate::base::RoomInfo) -> bool) {
        tokio::time::timeout(Duration::from_secs(8), async {
            loop {
                {
                    let store = self.store.lock().await;
                    if store
                        .application
                        .rooms
                        .get(room_id!("!contract:example.org"))
                        .is_some_and(&predicate)
                    {
                        return;
                    }
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("SDK cache update must converge to the expected room projection");
    }
}

fn message(id: &str, ts: u64, content: Value) -> Value {
    json!({"type":"m.room.message","event_id":id,"sender":"@remote:example.org","origin_server_ts":ts,"content":content})
}

#[tokio::test]
async fn cache_clear_preserves_pending_send_until_its_acknowledged_event_is_projected() {
    use matrix_sdk::ruma::events::room::message::RoomMessageEventContent;
    use matrix_sdk::send_queue::RoomSendQueueUpdate;

    let fixture = Fixture::new().await;
    fixture
        .sync(
            "first",
            vec![message(
                "$old",
                20,
                json!({"msgtype":"m.text","body":"old remote"}),
            )],
            true,
        )
        .await;
    fixture.wait_for(|info| info.get_event(event_id!("$old")).is_some()).await;
    fixture.client.send_queue().set_enabled(false).await;
    let room = fixture.client.get_room(room_id!("!contract:example.org")).unwrap();
    let _handle = room
        .send_queue()
        .send(RoomMessageEventContent::text_plain("pending survives reset").into())
        .await
        .unwrap();
    crate::worker::restore_sendqueue_echoes(&fixture.client, &fixture.store).await;
    let transaction = fixture.client.send_queue().local_echoes().await.unwrap()[room.room_id()][0]
        .transaction_id
        .clone();
    fixture.client.event_cache().clear_all_rooms().await.unwrap();
    fixture
        .wait_for(|info| {
            info.get_event(event_id!("$old")).is_none() && info.get_thread(None).unwrap().len() == 1
        })
        .await;
    {
        let mut store = fixture.store.lock().await;
        let info = store.application.rooms.get_mut(room_id!("!contract:example.org")).unwrap();
        crate::worker::apply_sendqueue_update(
            user_id!("@local:example.org"),
            info,
            RoomSendQueueUpdate::SentEvent {
                transaction_id: transaction,
                event_id: event_id!("$acknowledged").to_owned(),
            },
        );
        assert_eq!(
            info.get_thread(None).unwrap().len(),
            1,
            "acknowledgement alone must not erase the visible pending card"
        );
    }
    let mut remote =
        message("$acknowledged", 1, json!({"msgtype":"m.text","body":"pending survives reset"}));
    remote["sender"] = json!("@local:example.org");
    // Deliberately omit unsigned.transaction_id: the earlier SentEvent supplies identity.
    fixture.sync("second", vec![remote], false).await;
    fixture
        .wait_for(|info| info.get_event(event_id!("$acknowledged")).is_some())
        .await;
    let store = fixture.store.lock().await;
    let info = &store.application.rooms[room_id!("!contract:example.org")];
    let messages = info.get_thread(None).unwrap();
    assert_eq!(messages.len(), 1);
    assert_eq!(messages.keys().next().unwrap().id.to_string(), "$acknowledged");
    assert!(info.local_send.is_empty());
}

#[tokio::test]
async fn lagged_room_subscription_recovers_authoritative_order_then_accepts_more_events() {
    let fixture = Fixture::new().await;
    fixture
        .sync(
            "initial",
            vec![message(
                "$first",
                1000,
                json!({"msgtype":"m.text","body":"first"}),
            )],
            true,
        )
        .await;
    fixture
        .wait_for(|info| info.get_event(event_id!("$first")).is_some())
        .await;
    let room = fixture.client.get_room(room_id!("!contract:example.org")).unwrap();
    let (cache, _keep_alive) = room.event_cache().await.unwrap();
    let (_, mut probe) = cache.subscribe().await.unwrap();
    // A real room subscriber has capacity 32. Block projection while more than twice
    // that many SDK updates arrive, proving the underlying stream actually lagged.
    let held = fixture.store.lock().await;
    for index in 0..72u64 {
        fixture
            .sync(
                &format!("burst-{index}"),
                vec![message(
                    &format!("$burst-{index}"),
                    100 - index,
                    json!({"msgtype":"m.text","body":format!("burst {index}")}),
                )],
                false,
            )
            .await;
    }
    tokio::time::timeout(Duration::from_secs(8), async {
        while cache.events().await.unwrap().len() != 73 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(matches!(probe.recv().await, Err(tokio::sync::broadcast::error::RecvError::Lagged(_))));
    drop(held);
    fixture.wait_for(|info| info.get_thread(None).unwrap().len() == 73).await;
    fixture
        .sync(
            "after-lag",
            vec![message(
                "$last",
                0,
                json!({"msgtype":"m.text","body":"after recovery"}),
            )],
            false,
        )
        .await;
    fixture.wait_for(|info| info.get_event(event_id!("$last")).is_some()).await;
    let store = fixture.store.lock().await;
    let info = &store.application.rooms[room_id!("!contract:example.org")];
    let actual = info
        .get_thread(None)
        .unwrap()
        .keys()
        .map(|key| key.id.to_string())
        .collect::<Vec<_>>();
    let expected = std::iter::once("$first".to_owned())
        .chain((0..72).map(|i| format!("$burst-{i}")))
        .chain(std::iter::once("$last".to_owned()))
        .collect::<Vec<_>>();
    assert_eq!(actual, expected);
}

#[tokio::test]
async fn delayed_key_routes_an_encrypted_reply_into_its_thread_without_duplicating_it() {
    let room = room_id!("!contract:example.org");
    let source =
        matrix_sdk_crypto::OlmMachine::new(user_id!("@remote:example.org"), device_id!("SOURCE"))
            .await;
    source
        .share_room_key(room, std::iter::empty(), matrix_sdk_crypto::EncryptionSettings::default())
        .await
        .unwrap();
    let content = json!({"msgtype":"m.text","body":"decrypted thread reply","m.relates_to":{
        "rel_type":"m.thread","event_id":"$root","is_falling_back":true,"m.in_reply_to":{"event_id":"$root"}
    }});
    let plaintext =
        matrix_sdk::ruma::serde::Raw::from_json(serde_json::value::to_raw_value(&content).unwrap());
    let encrypted = source
        .encrypt_room_event_raw(room, "m.room.message", &plaintext)
        .await
        .unwrap();
    let keys = source.store().export_room_keys(|_| true).await.unwrap();
    let mut reply =
        message("$encrypted-reply", 1, serde_json::to_value(encrypted.content).unwrap());
    reply["type"] = json!("m.room.encrypted");
    let fixture = Fixture::new().await;
    fixture
        .sync(
            "first",
            vec![
                message("$root", 9000, json!({"msgtype":"m.text","body":"thread root"})),
                reply,
                message("$last", 2, json!({"msgtype":"m.text","body":"last main message"})),
            ],
            true,
        )
        .await;
    fixture
        .wait_for(|info| info.get_message_key(event_id!("$encrypted-reply")).is_some())
        .await;
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("synthetic-keys.txt");
    std::fs::write(
        &path,
        matrix_sdk_crypto::encrypt_room_key_export(&keys, "synthetic passphrase", 1).unwrap(),
    )
    .unwrap();
    assert_eq!(
        fixture
            .client
            .encryption()
            .import_room_keys(path, "synthetic passphrase")
            .await
            .unwrap()
            .imported_count,
        1
    );
    fixture
        .wait_for(|info| {
            info.get_thread(Some(event_id!("$root"))).is_some_and(|thread| {
                thread.values().any(|msg| msg.event.body() == "decrypted thread reply")
            })
        })
        .await;
    {
        let store = fixture.store.lock().await;
        let info = &store.application.rooms[room];
        let main = info.get_thread(None).unwrap();
        assert_eq!(main.keys().map(|key| key.id.to_string()).collect::<Vec<_>>(), [
            "$root", "$last"
        ]);
        let thread = info.get_thread(Some(event_id!("$root"))).unwrap();
        assert_eq!(thread.len(), 1);
        assert_eq!(thread.keys().next().unwrap().id.to_string(), "$encrypted-reply");
    }
    // Rebuilding the cache for an unrelated arrival must preserve decryption and routing.
    fixture
        .sync(
            "second",
            vec![message(
                "$later",
                0,
                json!({"msgtype":"m.text","body":"later main message"}),
            )],
            false,
        )
        .await;
    fixture
        .wait_for(|info| info.get_message_key(event_id!("$later")).is_some())
        .await;
    let store = fixture.store.lock().await;
    let info = &store.application.rooms[room];
    assert_eq!(info.get_thread(Some(event_id!("$root"))).unwrap().len(), 1);
    assert_eq!(
        info.get_thread(None)
            .unwrap()
            .keys()
            .map(|key| key.id.to_string())
            .collect::<Vec<_>>(),
        ["$root", "$last", "$later"]
    );
    drop(store);
    // A server-controlled plaintext edit must not impersonate the author of an
    // authenticated encrypted reply, even when its sender and target match.
    fixture
        .sync(
            "plaintext-forgery",
            vec![message(
                "$forged-plaintext-edit",
                100,
                json!({"msgtype":"m.text","body":"* forged plaintext edit",
                    "m.new_content":{"msgtype":"m.text","body":"forged plaintext edit"},
                    "m.relates_to":{"rel_type":"m.replace","event_id":"$encrypted-reply"}}),
            )],
            false,
        )
        .await;
    fixture
        .wait_for(|info| {
            info.timeline_positions.contains_key(event_id!("$forged-plaintext-edit")) &&
                info.get_event(event_id!("$encrypted-reply")).is_some_and(|message| {
                    message.was_encrypted && message.event.body() == "decrypted thread reply"
                })
        })
        .await;
    let edit_content = json!({"msgtype":"m.text","body":"* edited thread reply",
        "m.new_content":{"msgtype":"m.text","body":"edited thread reply"},
        "m.relates_to":{"rel_type":"m.replace","event_id":"$encrypted-reply"}});
    let encrypted_edit = source
        .encrypt_room_event_raw(
            room,
            "m.room.message",
            &matrix_sdk::ruma::serde::Raw::from_json(
                serde_json::value::to_raw_value(&edit_content).unwrap(),
            ),
        )
        .await
        .unwrap();
    let mut edit =
        message("$reply-edit", 101, serde_json::to_value(encrypted_edit.content).unwrap());
    edit["type"] = json!("m.room.encrypted");
    fixture.sync("third", vec![edit], false).await;
    fixture
        .wait_for(|info| {
            info.get_event(event_id!("$encrypted-reply"))
                .is_some_and(|message| message.event.body() == "edited thread reply")
        })
        .await;
    fixture
        .sync(
            "fourth",
            vec![json!({"type":"m.room.redaction","event_id":"$redact-edit",
                "sender":"@remote:example.org","origin_server_ts":101,
                "redacts":"$reply-edit","content":{}})],
            false,
        )
        .await;
    fixture
        .wait_for(|info| {
            info.get_event(event_id!("$encrypted-reply"))
                .is_some_and(|message| message.event.body() == "decrypted thread reply")
        })
        .await;
    let store = fixture.store.lock().await;
    let info = &store.application.rooms[room];
    assert_eq!(info.get_thread(Some(event_id!("$root"))).unwrap().len(), 1);
    assert_eq!(info.get_thread(None).unwrap().len(), 3);
    drop(store);
    fixture
        .sync(
            "fifth",
            vec![json!({"type":"m.room.redaction","event_id":"$redact-reply",
                "sender":"@remote:example.org","origin_server_ts":102,
                "redacts":"$encrypted-reply","content":{}})],
            false,
        )
        .await;
    fixture
        .wait_for(|info| {
            info.get_event(event_id!("$encrypted-reply")).is_some_and(|message| {
                matches!(
                    message.event,
                    crate::message::MessageEvent::Redacted(..) |
                        crate::message::MessageEvent::EncryptedRedacted(..)
                )
            })
        })
        .await;
    let store = fixture.store.lock().await;
    let info = &store.application.rooms[room];
    assert_eq!(info.get_thread(Some(event_id!("$root"))).unwrap().len(), 1);
    assert_eq!(info.get_thread(None).unwrap().len(), 3);
}

#[tokio::test]
async fn cached_room_power_levels_authorize_poll_moderators_without_trusting_event_flags() {
    for unstable in [false, true] {
        let fixture = Fixture::new().await;
        let poll_type = if unstable {
            "org.matrix.msc3381.poll.start"
        } else {
            "m.poll.start"
        };
        let end_type = if unstable {
            "org.matrix.msc3381.poll.end"
        } else {
            "m.poll.end"
        };
        let poll_content = if unstable {
            json!({"org.matrix.msc1767.text":"Poll authority",
                "org.matrix.msc3381.poll.start":{"question":{"org.matrix.msc1767.text":"Poll authority"},
                "answers":[{"id":"a","org.matrix.msc1767.text":"Yes"},{"id":"b","org.matrix.msc1767.text":"No"}]}})
        } else {
            json!({"m.text":[{"body":"Poll authority"}],
                "m.poll":{"question":{"m.text":[{"body":"Poll authority"}]},
                "answers":[{"m.id":"a","m.text":[{"body":"Yes"}]},{"m.id":"b","m.text":[{"body":"No"}]}]}})
        };
        let end_content = if unstable {
            json!({"org.matrix.msc1767.text":"Closed","m.relates_to":{"rel_type":"m.reference","event_id":"$authority-poll"}})
        } else {
            json!({"m.text":[{"body":"Closed"}],"m.relates_to":{"rel_type":"m.reference","event_id":"$authority-poll"}})
        };
        fixture.sync("poll-authority", vec![
            json!({"type":"m.room.power_levels","event_id":"$powers","sender":"@local:example.org","state_key":"","origin_server_ts":1,
                "content":{"users":{"@local:example.org":100,"@moderator:example.org":50},"users_default":0,"redact":50}}),
            json!({"type":poll_type,"event_id":"$authority-poll","sender":"@remote:example.org","origin_server_ts":2,"content":poll_content}),
            // Network event fields cannot invent cached moderation authority.
            json!({"type":end_type,"event_id":"$member-end","sender":"@ordinary:example.org","origin_server_ts":3,
                "sender_can_redact":true,"content":end_content.clone()}),
        ], true).await;
        fixture
            .wait_for(|info| {
                info.timeline_positions.contains_key(event_id!("$member-end")) &&
                    info.get_event(event_id!("$authority-poll")).is_some_and(|message| {
                        message.event.body().contains("Poll authority") &&
                            !message.event.body().contains("Ended:")
                    })
            })
            .await;
        fixture.sync("poll-moderator", vec![
            json!({"type":end_type,"event_id":"$moderator-end","sender":"@moderator:example.org","origin_server_ts":4,"content":end_content}),
        ], false).await;
        fixture
            .wait_for(|info| {
                info.get_event(event_id!("$authority-poll"))
                    .is_some_and(|message| message.event.body().contains("Ended:"))
            })
            .await;
    }
}
