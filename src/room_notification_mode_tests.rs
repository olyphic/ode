//! Housekeeping must preserve the pinned SDK's notification policy while sharing its reader.
use std::sync::atomic::{AtomicUsize, Ordering};

use matrix_sdk::authentication::matrix::MatrixSession;
use matrix_sdk::config::SyncSettings;
use matrix_sdk::ruma::api::MatrixVersion;
use matrix_sdk::ruma::{room_id, user_id};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;

const ROOM: &str = "!notification-mode:example.org";
const OTHER: &str = "!notification-other:example.org";
const INVITED: &str = "!notification-invite:example.org";
const KNOCKED: &str = "!notification-knock:example.org";
const LEFT: &str = "!notification-left:example.org";

#[derive(Clone, Copy)]
enum EncryptionReply {
    Encrypted,
    NotEncrypted,
    Failure,
}

struct Fixture {
    client: Client,
    responses: UnboundedSender<Value>,
    encryption_requests: Arc<AtomicUsize>,
    sync_sequence: AtomicUsize,
    _server: TestTask,
}

impl Fixture {
    async fn new(
        user: &str,
        rules: Value,
        joined: u64,
        invited: u64,
        reply: EncryptionReply,
    ) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (responses, receiver) = unbounded_channel::<Value>();
        let receiver = Arc::new(tokio::sync::Mutex::new(receiver));
        let encryption_requests = Arc::new(AtomicUsize::new(0));
        let counts = encryption_requests.clone();
        let server = TestTask(tokio::spawn(async move {
            let mut requests = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let Ok((mut stream, _)) = accepted else { return };
                        let receiver = receiver.clone();
                        let counts = counts.clone();
                        requests.spawn(async move {
                            let mut bytes = Vec::new();
                            let mut buffer = [0;4096];
                            while !bytes.windows(4).any(|part| part == b"\r\n\r\n") {
                                let size = stream.read(&mut buffer).await.unwrap_or(0);
                                if size == 0 || bytes.len()+size > 64*1024 { return; }
                                bytes.extend_from_slice(&buffer[..size]);
                            }
                            let header = String::from_utf8_lossy(&bytes);
                            let first = header.lines().next().unwrap_or("");
                            let (status, body) = if first.starts_with("GET /_matrix/client/v3/sync?") {
                                let response = tokio::time::timeout(Duration::from_secs(5), async {
                                    receiver.lock().await.recv().await
                                }).await.ok().flatten();
                                let Some(response) = response else { return };
                                ("200 OK",response)
                            } else if first.contains("/state/m.room.encryption") {
                                counts.fetch_add(1,Ordering::SeqCst);
                                match reply {
                                    EncryptionReply::Encrypted => ("200 OK",json!({"algorithm":"m.megolm.v1.aes-sha2"})),
                                    EncryptionReply::NotEncrypted => ("404 Not Found",json!({"errcode":"M_NOT_FOUND","error":"unencrypted test room"})),
                                    EncryptionReply::Failure => ("500 Internal Server Error",json!({"errcode":"M_UNKNOWN","error":"synthetic unavailable encryption state"})),
                                }
                            } else if first.contains("/keys/upload") {
                                ("200 OK",json!({"one_time_key_counts":{"signed_curve25519":50}}))
                            } else if first.contains("/keys/query") {
                                ("200 OK",json!({"device_keys":{},"failures":{}}))
                            } else {
                                ("200 OK",json!({}))
                            };
                            let body = body.to_string();
                            let response = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
                            let _ = stream.write_all(response.as_bytes()).await;
                        });
                    },
                    _ = requests.join_next(), if !requests.is_empty() => {},
                }
            }
        }));
        let client = Client::builder()
            .homeserver_url(url)
            .server_versions([MatrixVersion::V1_11])
            .request_config(RequestConfig::new().retry_limit(0).timeout(Duration::from_secs(3)))
            .build()
            .await
            .unwrap();
        client
            .restore_session(MatrixSession {
                meta: matrix_sdk::SessionMeta {
                    user_id: user.try_into().unwrap(),
                    device_id: "NOTIFICATIONMODES".into(),
                },
                tokens: matrix_sdk::SessionTokens {
                    access_token: "synthetic-notification-modes".into(),
                    refresh_token: None,
                },
            })
            .await
            .unwrap();
        let stripped = |id: &str, membership: &str| {
            json!([
                {"type":"m.room.name","state_key":"","sender":user,"content":{"name":id}},
                {"type":"m.room.member","state_key":user,"sender":user,"content":{"membership":membership}}
            ])
        };
        let mut initial = json!({
            "next_batch":"initial",
            "account_data":{"events":[{"type":"m.push_rules","content":{"global":rules}}]},
            "rooms":{
                "join":{ROOM:{
                    "summary":{"m.joined_member_count":joined,"m.invited_member_count":invited},
                    "state":{"events":[
                        {"type":"m.room.create","state_key":"","event_id":"$create","sender":user,"origin_server_ts":1,"content":{"creator":user,"room_version":"10"}},
                        {"type":"m.room.member","state_key":user,"event_id":"$self","sender":user,"origin_server_ts":2,"content":{"membership":"join"}},
                        {"type":"m.room.name","state_key":"","event_id":"$name","sender":user,"origin_server_ts":3,"content":{"name":"Notification mode fixture"}}
                    ]},"timeline":{"events":[],"limited":false}
                }},
                "invite":{INVITED:{"invite_state":{"events":stripped(INVITED,"invite")}}},
                "knock":{KNOCKED:{"knock_state":{"events":stripped(KNOCKED,"knock")}}},
                "leave":{LEFT:{"state":{"events":[
                    {"type":"m.room.member","state_key":user,"event_id":"$leave","sender":user,"origin_server_ts":4,"content":{"membership":"leave"}}
                ]},"timeline":{"events":[],"limited":false}}}
            }
        });
        let mut other = initial["rooms"]["join"][ROOM].clone();
        for (index, event) in
            other["state"]["events"].as_array_mut().unwrap().iter_mut().enumerate()
        {
            event["event_id"] = json!(format!("$other-{index}"));
        }
        initial["rooms"]["join"][OTHER] = other;
        responses.send(initial).unwrap();
        client.sync_once(SyncSettings::default()).await.unwrap();
        Self {
            client,
            responses,
            encryption_requests,
            sync_sequence: AtomicUsize::new(1),
            _server: server,
        }
    }

    fn room(&self) -> MatrixRoom {
        self.client.get_room(room_id!("!notification-mode:example.org")).unwrap()
    }

    async fn sync_rules(&self, rules: Value) {
        let sequence = self.sync_sequence.fetch_add(1, Ordering::SeqCst);
        self.responses
            .send(json!({"next_batch":format!("changed-rules-{sequence}"),"rooms":{},
            "account_data":{"events":[{"type":"m.push_rules","content":{"global":rules}}]}}))
            .unwrap();
        self.client.sync_once(SyncSettings::default()).await.unwrap();
    }

    async fn finish(&self) {
        self.client.encryption().wait_for_e2ee_initialization_tasks().await;
        self.client.close_refresh_admission().await;
    }
}

fn explicit_rules(mode: RoomNotificationMode) -> Value {
    let mut rules = json!({"override":[],"content":[],"room":[],"sender":[],"underride":[]});
    if mode == RoomNotificationMode::Mute {
        rules["override"] = json!([{"rule_id":"synthetic-room-mute","default":false,"enabled":true,
            "conditions":[{"kind":"event_match","key":"room_id","pattern":ROOM}],"actions":[]}]);
    } else {
        rules["room"] = json!([{"rule_id":ROOM,"default":false,"enabled":true,
            "actions":if mode==RoomNotificationMode::AllMessages {json!(["notify"])} else {json!([])}}]);
    }
    rules
}

fn distinct_defaults() -> Value {
    // Deliberately different modes across both axes make an incorrect encryption or active-
    // member classification observable, rather than allowing identical defaults to mask it.
    json!({"override":[],"content":[],"room":[],"sender":[],"underride":[
        {"rule_id":".m.rule.room_one_to_one","default":true,"enabled":true,"conditions":[],"actions":["notify"]},
        {"rule_id":".m.rule.encrypted","default":true,"enabled":true,"conditions":[],"actions":["notify"]}
    ]})
}

#[tokio::test]
async fn explicit_room_modes_match_sdk_without_fetching_unknown_encryption() {
    for expected in [
        RoomNotificationMode::Mute,
        RoomNotificationMode::AllMessages,
        RoomNotificationMode::MentionsAndKeywordsOnly,
    ] {
        let fixture = Fixture::new(
            "@mode:example.org",
            explicit_rules(expected),
            2,
            0,
            EncryptionReply::Failure,
        )
        .await;
        let room = fixture.room();
        assert!(room.encryption_state().is_unknown());
        let mut pass = RoomNotificationModes::default();
        assert_eq!(pass.for_room(&room).await, Some(expected));
        assert_eq!(pass.for_room(&room).await, room.notification_mode().await);
        assert_eq!(fixture.encryption_requests.load(Ordering::SeqCst), 0);
        fixture.finish().await;
    }
}

#[tokio::test]
async fn sdk_defaults_preserve_encryption_and_two_active_members_including_invites() {
    for encrypted in [false, true] {
        for (joined, invited) in [(1, 1), (2, 0), (2, 1), (3, 0)] {
            let fixture = Fixture::new(
                "@mode:example.org",
                distinct_defaults(),
                joined,
                invited,
                if encrypted {
                    EncryptionReply::Encrypted
                } else {
                    EncryptionReply::NotEncrypted
                },
            )
            .await;
            let room = fixture.room();
            assert_eq!(room.active_members_count(), joined + invited);
            assert!(!room.is_direct().await.unwrap());
            let expected = if encrypted != (joined + invited == 2) {
                RoomNotificationMode::AllMessages
            } else {
                RoomNotificationMode::MentionsAndKeywordsOnly
            };
            let mut pass = RoomNotificationModes::default();
            assert_eq!(pass.for_room(&room).await, Some(expected));
            assert_eq!(pass.for_room(&room).await, room.notification_mode().await);
            assert_eq!(room.encryption_state().is_encrypted(), encrypted);
            assert_eq!(fixture.encryption_requests.load(Ordering::SeqCst), 1);
            fixture.finish().await;
        }
    }
}

#[tokio::test]
async fn nonjoined_rooms_match_sdk_without_initializing_a_push_rule_reader() {
    let fixture = Fixture::new(
        "@mode:example.org",
        explicit_rules(RoomNotificationMode::Mute),
        2,
        0,
        EncryptionReply::Failure,
    )
    .await;
    let mut pass = RoomNotificationModes::default();
    for id in [INVITED, KNOCKED, LEFT] {
        let id: OwnedRoomId = id.try_into().unwrap();
        let room = fixture.client.get_room(&id).unwrap();
        assert_ne!(room.state(), MatrixRoomState::Joined);
        assert_eq!(pass.for_room(&room).await, None);
        assert_eq!(room.notification_mode().await, None);
    }
    assert!(pass.settings.is_none());
    assert_eq!(pass.for_room(&fixture.room()).await, Some(RoomNotificationMode::Mute));
    assert!(pass.settings.is_some());
    assert_eq!(fixture.encryption_requests.load(Ordering::SeqCst), 0);
    fixture.finish().await;
}

#[tokio::test]
async fn one_pass_preserves_distinct_modes_for_multiple_joined_rooms() {
    let mut rules = explicit_rules(RoomNotificationMode::Mute);
    rules["room"] = json!([{"rule_id":OTHER,"default":false,"enabled":true,"actions":["notify"]}]);
    let fixture = Fixture::new("@mode:example.org", rules, 2, 0, EncryptionReply::Failure).await;
    let mut pass = RoomNotificationModes::default();
    for (id, expected) in [
        (ROOM, RoomNotificationMode::Mute),
        (OTHER, RoomNotificationMode::AllMessages),
        (ROOM, RoomNotificationMode::Mute),
    ] {
        let id: OwnedRoomId = id.try_into().unwrap();
        let room = fixture.client.get_room(&id).unwrap();
        assert_eq!(pass.for_room(&room).await, Some(expected));
        assert_eq!(pass.for_room(&room).await, room.notification_mode().await);
    }
    assert_eq!(fixture.encryption_requests.load(Ordering::SeqCst), 0);
    fixture.finish().await;
}

#[tokio::test]
async fn unavailable_unknown_encryption_remains_none_like_sdk() {
    let fixture =
        Fixture::new("@mode:example.org", distinct_defaults(), 2, 0, EncryptionReply::Failure)
            .await;
    let room = fixture.room();
    assert!(room.encryption_state().is_unknown());
    let mut pass = RoomNotificationModes::default();
    assert_eq!(pass.for_room(&room).await, None);
    assert_eq!(pass.for_room(&room).await, room.notification_mode().await);
    assert!(room.encryption_state().is_unknown());
    assert_eq!(fixture.encryption_requests.load(Ordering::SeqCst), 3);
    fixture.finish().await;
}

#[tokio::test]
async fn synced_push_rules_update_a_shared_reader_and_the_next_pass() {
    let fixture = Fixture::new(
        "@mode:example.org",
        explicit_rules(RoomNotificationMode::AllMessages),
        2,
        0,
        EncryptionReply::Failure,
    )
    .await;
    let room = fixture.room();
    let mut pass = RoomNotificationModes::default();
    assert_eq!(pass.for_room(&room).await, Some(RoomNotificationMode::AllMessages));
    for mode in [
        RoomNotificationMode::Mute,
        RoomNotificationMode::MentionsAndKeywordsOnly,
    ] {
        fixture.sync_rules(explicit_rules(mode)).await;
        assert_eq!(pass.for_room(&room).await, Some(mode));
        assert_eq!(pass.for_room(&room).await, room.notification_mode().await);
        let mut next_pass = RoomNotificationModes::default();
        assert_eq!(next_pass.for_room(&room).await, Some(mode));
    }
    assert_eq!(fixture.encryption_requests.load(Ordering::SeqCst), 0);
    fixture.finish().await;
}

#[tokio::test]
async fn housekeeping_passes_do_not_share_an_accounts_push_rules() {
    let alice = Fixture::new(
        user_id!("@alice-mode:example.org").as_str(),
        explicit_rules(RoomNotificationMode::Mute),
        2,
        0,
        EncryptionReply::Failure,
    )
    .await;
    let bob = Fixture::new(
        user_id!("@bob-mode:example.org").as_str(),
        explicit_rules(RoomNotificationMode::AllMessages),
        2,
        0,
        EncryptionReply::Failure,
    )
    .await;
    let mut alice_pass = RoomNotificationModes::default();
    let mut bob_pass = RoomNotificationModes::default();
    assert_eq!(alice_pass.for_room(&alice.room()).await, Some(RoomNotificationMode::Mute));
    assert_eq!(bob_pass.for_room(&bob.room()).await, Some(RoomNotificationMode::AllMessages));
    alice
        .sync_rules(explicit_rules(RoomNotificationMode::MentionsAndKeywordsOnly))
        .await;
    assert_eq!(
        alice_pass.for_room(&alice.room()).await,
        Some(RoomNotificationMode::MentionsAndKeywordsOnly)
    );
    assert_eq!(bob_pass.for_room(&bob.room()).await, Some(RoomNotificationMode::AllMessages));
    alice.finish().await;
    bob.finish().await;
}
