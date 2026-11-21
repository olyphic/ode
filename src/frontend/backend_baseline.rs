//! Opt-in measurements of the production snapshot path using synthetic local data.
use std::hint::black_box;

use matrix_sdk::authentication::matrix::MatrixSession;
use matrix_sdk::config::{RequestConfig, SyncSettings};
use matrix_sdk::ruma::{MilliSecondsSinceUnixEpoch, UInt};
use matrix_sdk::{SessionMeta, SessionTokens};
use serde_json::json;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;
use crate::base::{EventLocation, MemberSummary, RoomInfo};
use crate::message::{MessageKey, MessageTimeStamp};
use crate::tests::{TEST_ROOM1_ID, TEST_USER1, mock_room1_message, mock_store};

struct Server(tokio::task::JoinHandle<()>);

impl Drop for Server {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn fixture(rooms: usize, events: usize, readers: usize) -> (ProgramStore, Server) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    let mut joined = serde_json::Map::new();
    for index in 0..rooms {
        let id = if index == 0 {
            TEST_ROOM1_ID.to_string()
        } else {
            format!("!baseline-{index}:example.com")
        };
        joined.insert(id, json!({
            "state":{"events":[
                {"type":"m.room.create","state_key":"","event_id":format!("$create-{index}"),"sender":TEST_USER1.as_str(),"origin_server_ts":1,"content":{"creator":TEST_USER1.as_str(),"room_version":"10"}},
                {"type":"m.room.member","state_key":TEST_USER1.as_str(),"event_id":format!("$join-{index}"),"sender":TEST_USER1.as_str(),"origin_server_ts":2,"content":{"membership":"join"}},
                {"type":"m.room.name","state_key":"","event_id":format!("$name-{index}"),"sender":TEST_USER1.as_str(),"origin_server_ts":3,"content":{"name":format!("Baseline {index:04}")}}
            ]},
            "timeline":{"events":[],"limited":false}
        }));
    }
    let sync = json!({"next_batch":"baseline","rooms":{"join":joined}}).to_string();
    let server = Server(tokio::spawn(async move {
        while let Ok((mut socket, _)) = listener.accept().await {
            let mut header = Vec::new();
            let mut buffer = [0; 4096];
            while !header.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                let size = socket.read(&mut buffer).await.unwrap_or(0);
                if size == 0 || header.len() + size > 64 * 1024 {
                    break;
                }
                header.extend_from_slice(&buffer[..size]);
            }
            let body = if header.starts_with(b"GET /_matrix/client/v3/sync?") {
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
        .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11])
        .request_config(RequestConfig::new().retry_limit(0))
        .build()
        .await
        .unwrap();
    client
        .restore_session(MatrixSession {
            meta: SessionMeta {
                user_id: TEST_USER1.clone(),
                device_id: "SYNTHETIC_BASELINE".into(),
            },
            tokens: SessionTokens {
                access_token: "synthetic-baseline-token".into(),
                refresh_token: None,
            },
        })
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(20), client.sync_once(SyncSettings::default()))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(client.rooms().len(), rooms);

    let mut store = mock_store().await;
    store.application.worker.client = client;
    store.application.rooms.clear();
    let mut info = RoomInfo::default();
    for index in 0..events {
        let id: OwnedEventId = format!("$baseline-{index}").try_into().unwrap();
        let key = MessageKey {
            ts: MessageTimeStamp(MilliSecondsSinceUnixEpoch(UInt::new(index as u64 + 10).unwrap())),
            id: id.clone().into(),
        };
        let message = mock_room1_message(
            matrix_sdk::ruma::events::room::message::RoomMessageEventContent::text_plain(
                "Synthetic message with a https://example.org/link and ordinary text.",
            ),
            TEST_USER1.clone(),
            key.clone(),
        );
        info.keys.insert(id, EventLocation::Message(None, key.clone()));
        info.get_thread_mut(None).insert(key, message);
    }
    let last: OwnedEventId = format!("$baseline-{}", events - 1).try_into().unwrap();
    for index in 0..readers {
        let user: OwnedUserId = format!("@reader-{index}:example.com").try_into().unwrap();
        info.memberships.insert(user.clone(), MemberSummary {
            user_id: user.clone(),
            display_name: Some(format!("Reader {index:05}")),
            avatar_url: None,
            membership: MembershipState::Join,
        });
        info.set_receipt(ReceiptThread::Main, user, last.clone());
    }
    store.application.rooms.insert(TEST_ROOM1_ID.clone(), info);
    (store, server)
}

#[tokio::test]
#[ignore = "opt-in snapshot measurements; run serially with --nocapture"]
async fn snapshot_scaling_baseline() {
    // History and membership are populated for the active room; SDK room-list state covers all rooms.
    for (name, rooms, events, readers) in [
        ("small", 10, 100, 10),
        ("medium", 100, 5_000, 250),
        ("large", 500, 20_000, 2_000),
    ] {
        let (store, mut server) = fixture(rooms, events, readers).await;
        let store = Mutex::new(store);
        let view = Some(ViewKey { room: TEST_ROOM1_ID.to_string(), thread: None });
        let mut samples = Vec::new();
        let mut reader_entries = 0;
        let mut visible = 0;
        for iteration in 0..11 {
            let locked = store.lock().await;
            let started = Instant::now();
            let value = snapshot(&locked, view.clone(), PAGE_SIZE);
            let elapsed = started.elapsed();
            assert_eq!(value.rooms.len(), rooms);
            visible = value.messages.len();
            reader_entries = value.messages.iter().map(|message| message.read_by.len()).sum();
            black_box(&value);
            drop(locked);
            if iteration > 0 {
                samples.push(elapsed.as_micros());
            }
        }
        samples.sort_unstable();
        println!(
            "{}",
            json!({
                "scenario":name,"rooms":rooms,"active_history":events,"members_and_readers":readers,
                "visible_messages":visible,"projected_reader_entries":reader_entries,
                "samples":samples.len(),"snapshot_median_us":samples[samples.len()/2],
                "snapshot_max_us":samples.last(),"profile":if cfg!(debug_assertions) {"debug"} else {"optimized"}
            })
        );
        // Await fixture teardown rather than leaving a listener alive between scenarios.
        server.0.abort();
        let _ = (&mut server.0).await;
    }
}
