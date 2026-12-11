use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use matrix_sdk::authentication::matrix::MatrixSession;
use matrix_sdk::config::{RequestConfig, SyncSettings};
use matrix_sdk::ruma::api::MatrixVersion;
use matrix_sdk::ruma::{owned_device_id, owned_user_id, room_id};
use matrix_sdk::{SessionMeta, SessionTokens};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;
use crate::backend::publish::{EventSink, PublishError};

const OTHER: &str = "@other:example.org";
const ROOM: &str = "!direct:example.org";

struct Fixture {
    client: Client,
    requests: Arc<Mutex<Vec<(String, Value)>>>,
    create_gate: Arc<Semaphore>,
    fail_create: Arc<AtomicBool>,
    server: JoinHandle<()>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Fixture {
    async fn new(existing: bool) -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let observed = requests.clone();
        let create_gate = Arc::new(Semaphore::new(0));
        let gate = create_gate.clone();
        let fail_create = Arc::new(AtomicBool::new(false));
        let failure = fail_create.clone();
        let server = tokio::spawn(async move {
            let mut connections = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let Ok((mut socket, _)) = accepted else { break };
                        let observed = observed.clone();
                        let gate = gate.clone();
                        let failure = failure.clone();
                        connections.spawn(async move {
                            let mut bytes = Vec::new();
                            let (headers_end, length) = loop {
                                let mut buffer = [0; 4096];
                                let n = socket.read(&mut buffer).await.unwrap();
                                if n == 0 { return; }
                                bytes.extend_from_slice(&buffer[..n]);
                                assert!(bytes.len() < 1024 * 1024);
                                if let Some(start) = bytes.windows(4).position(|part| part == b"\r\n\r\n") {
                                    let end = start + 4;
                                    let headers = String::from_utf8_lossy(&bytes[..end]);
                                    let length = headers.lines().find_map(|line| {
                                        line.split_once(':').filter(|(name, _)| name.eq_ignore_ascii_case("content-length"))
                                            .map(|(_, value)| value.trim().parse::<usize>().unwrap())
                                    }).unwrap_or(0);
                                    break (end, length);
                                }
                            };
                            while bytes.len() < headers_end + length {
                                let mut buffer = [0; 4096];
                                let n = socket.read(&mut buffer).await.unwrap();
                                if n == 0 { return; }
                                bytes.extend_from_slice(&buffer[..n]);
                            }
                            let line = String::from_utf8_lossy(&bytes[..headers_end]).lines().next().unwrap().to_owned();
                            let content = serde_json::from_slice::<Value>(&bytes[headers_end..headers_end + length]).unwrap_or(Value::Null);
                            observed.lock().unwrap().push((line.clone(), content));
                            let (status, body) = if line.contains("/createRoom ") {
                                gate.acquire().await.unwrap().forget();
                                if failure.swap(false, Ordering::SeqCst) {
                                    ("403 Forbidden", json!({"errcode":"M_FORBIDDEN", "error":"Synthetic invite failure"}))
                                } else { ("200 OK", json!({"room_id":ROOM})) }
                            } else if line.contains("/sync?") {
                                ("200 OK", json!({
                                    "next_batch":"initial", "account_data":{"events":[{"type":"m.direct","content":{OTHER:[ROOM]}}]},
                                    "rooms":{"join":{ROOM:{"state":{"events":[
                                        {"type":"m.room.create","state_key":"","sender":"@you:example.org","event_id":"$create","origin_server_ts":1,"content":{"creator":"@you:example.org","room_version":"10"}},
                                        {"type":"m.room.member","state_key":"@you:example.org","sender":"@you:example.org","event_id":"$self","origin_server_ts":2,"content":{"membership":"join"}},
                                        {"type":"m.room.member","state_key":OTHER,"sender":OTHER,"event_id":"$other","origin_server_ts":3,"content":{"membership":"join"}}
                                    ]}, "timeline":{"events":[],"limited":false}}}}
                                }))
                            } else if line.contains("/keys/upload") {
                                ("200 OK", json!({"one_time_key_counts":{}}))
                            } else if line.contains("/keys/query") {
                                ("200 OK", json!({"device_keys":{},"failures":{}}))
                            } else { ("200 OK", json!({})) };
                            let body = body.to_string();
                            let response = format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                            let _ = socket.write_all(response.as_bytes()).await;
                        });
                    },
                    _ = connections.join_next(), if !connections.is_empty() => {},
                }
            }
        });
        let client = Client::builder()
            .homeserver_url(url)
            .server_versions([MatrixVersion::V1_11])
            .request_config(RequestConfig::new().retry_limit(0).timeout(Duration::from_secs(5)))
            .build()
            .await
            .unwrap();
        client
            .restore_session(MatrixSession {
                meta: SessionMeta {
                    user_id: owned_user_id!("@you:example.org"),
                    device_id: owned_device_id!("DIRECT"),
                },
                tokens: SessionTokens {
                    access_token: "synthetic-direct-message-token".into(),
                    refresh_token: None,
                },
            })
            .await
            .unwrap();
        if existing {
            client.sync_once(SyncSettings::default()).await.unwrap();
        }
        Self { client, requests, create_gate, fail_create, server }
    }

    fn creates(&self) -> Vec<Value> {
        self.requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(line, _)| line.contains("/createRoom "))
            .map(|(_, content)| content.clone())
            .collect()
    }
}

struct Sink(mpsc::Sender<BackendEvent>);
impl EventSink for Sink {
    fn try_send(&self, event: BackendEvent) -> Result<(), PublishError> {
        self.0.try_send(event).map_err(|error| {
            match error {
                mpsc::error::TrySendError::Full(_) => PublishError::Full,
                mpsc::error::TrySendError::Closed(_) => PublishError::Closed,
            }
        })
    }
    fn bell(&self) -> Result<(), PublishError> {
        Ok(())
    }
}

async fn completion(receiver: &mut mpsc::Receiver<BackendEvent>) -> (u64, Result<String, String>) {
    let event = tokio::time::timeout(Duration::from_secs(5), receiver.recv())
        .await
        .unwrap()
        .unwrap();
    let BackendEvent::DirectMessageOpened { request, result } = event else {
        panic!("wrong completion")
    };
    (request, result)
}

#[test]
fn direct_message_full_user_id_validation_and_rejections_are_correlated() {
    for value in [
        "alice",
        "@alice",
        "#room:example.org",
        "matrix:u/alice:example.org",
        "",
        "@:example.org",
    ] {
        assert!(validate_user(value).is_err(), "accepted {value:?}");
    }
    assert_eq!(validate_user("  @alice:example.org  ").unwrap().as_str(), "@alice:example.org");
    for reason in [
        crate::backend::command_queue::BUSY,
        crate::backend::command_queue::CLOSED,
    ] {
        assert!(matches!(crate::backend::command_queue::rejection(
            super::super::model::Intent::StartDirectMessage { user: OTHER.into(), request: 7 }, reason),
            BackendEvent::DirectMessageOpened { request: 7, result: Err(error) } if error == reason));
    }
}

#[tokio::test]
async fn direct_message_reuses_existing_joined_room_without_creation() {
    let fixture = Fixture::new(true).await;
    assert!(fixture.client.get_room(room_id!("!direct:example.org")).is_some());
    assert_eq!(open(&fixture.client, OTHER).await.unwrap(), ROOM);
    assert!(fixture.creates().is_empty());
}

#[tokio::test]
async fn direct_message_creation_uses_sdk_private_encrypted_invitation() {
    let fixture = Fixture::new(false).await;
    fixture.create_gate.add_permits(1);
    assert_eq!(open(&fixture.client, OTHER).await.unwrap(), ROOM);
    let requests = fixture.creates();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["invite"], json!([OTHER]));
    assert_eq!(requests[0]["is_direct"], true);
    assert_eq!(requests[0]["preset"], "trusted_private_chat");
    assert!(requests[0]["initial_state"].as_array().unwrap().iter().any(|event| {
        event["type"] == "m.room.encryption" &&
            event["content"]["algorithm"] == "m.megolm.v1.aes-sha2"
    }));
}

#[tokio::test]
async fn direct_message_service_rejects_duplicates_and_recovers_after_failure() {
    let fixture = Fixture::new(false).await;
    fixture.fail_create.store(true, Ordering::SeqCst);
    let (sender, mut receiver) = mpsc::channel(2);
    let mut service = Service::start(fixture.client.clone(), Publisher::new(Sink(sender)));
    assert!(service.request(OTHER.into(), 1));
    assert!(!service.request(OTHER.into(), 2));
    fixture.create_gate.add_permits(1);
    let (request, result) = completion(&mut receiver).await;
    assert_eq!(request, 1);
    assert!(result.unwrap_err().contains("Synthetic invite failure"));
    tokio::time::timeout(Duration::from_secs(1), async {
        while service.slot.available_permits() == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    fixture.create_gate.add_permits(1);
    assert!(service.request(OTHER.into(), 3));
    let (request, result) = completion(&mut receiver).await;
    assert_eq!(request, 3);
    assert_eq!(result.unwrap(), ROOM);
    assert_eq!(fixture.creates().len(), 2);
    service.shutdown().await;
}

#[tokio::test]
async fn direct_message_service_backpressure_and_shutdown_release_ownership() {
    let fixture = Fixture::new(false).await;
    let (sender, mut receiver) = mpsc::channel(1);
    sender.try_send(BackendEvent::Notice("full".into())).unwrap();
    let mut service = Service::start(fixture.client.clone(), Publisher::new(Sink(sender)));
    assert!(service.request("invalid".into(), 4));
    tokio::task::yield_now().await;
    assert!(!service.request(OTHER.into(), 5));
    receiver.recv().await.unwrap();
    assert!(completion(&mut receiver).await.1.is_err());
    tokio::time::timeout(Duration::from_secs(1), async {
        while service.slot.available_permits() == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(service.request(OTHER.into(), 6));
    tokio::time::timeout(Duration::from_secs(1), async {
        while fixture.creates().is_empty() {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(1), service.shutdown())
        .await
        .unwrap();
    assert_eq!(service.slot.available_permits(), 1);
    assert!(receiver.try_recv().is_err());
}

#[tokio::test]
async fn direct_message_expired_session_is_rejected_before_creation() {
    let fixture = Fixture::new(false).await;
    let mut program = crate::tests::mock_store().await;
    program.application.worker.client = fixture.client.clone();
    let (_status, expired) =
        tokio::sync::watch::channel(crate::worker::SyncConnectionState::SessionExpired);
    program.application.worker.connection_status = expired;
    let settings = program.application.settings.clone();
    let store = Arc::new(crate::store::StateStore::new(program));
    let (sender, mut receiver) = mpsc::channel(128);
    let mut backend = crate::backend::runtime::start(store, settings, Publisher::new(Sink(sender)));
    backend
        .tx
        .send(super::super::model::Intent::StartDirectMessage { user: OTHER.into(), request: 27 })
        .unwrap();
    let result = tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(BackendEvent::DirectMessageOpened { request: 27, result }) =
                receiver.recv().await
            {
                break result;
            }
        }
    })
    .await
    .unwrap();
    assert_eq!(result.unwrap_err(), crate::backend::context::SESSION_EXPIRED);
    assert!(fixture.creates().is_empty());
    tokio::time::timeout(Duration::from_secs(1), backend.shutdown())
        .await
        .unwrap();
}
