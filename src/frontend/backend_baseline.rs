//! Opt-in measurements of the production snapshot path using synthetic local data.
use std::hint::black_box;
use std::ops::Range;

use matrix_sdk::authentication::matrix::MatrixSession;
use matrix_sdk::config::{RequestConfig, SyncSettings};
use matrix_sdk::ruma::{MilliSecondsSinceUnixEpoch, UInt};
use matrix_sdk::{SessionMeta, SessionTokens};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::Barrier;
use tokio::task::JoinSet;

use super::*;
use crate::base::{EventLocation, MemberSummary, RoomInfo};
use crate::message::{MessageKey, MessageTimeStamp};
use crate::tests::{TEST_ROOM1_ID, TEST_USER1, mock_room1_message, mock_store};

const SCENARIOS: [(&str, usize, usize, usize); 3] = [
    ("small", 10, 100, 10),
    ("medium", 100, 5_000, 250),
    ("large", 500, 20_000, 2_000),
];

/// Count shared reader payloads once, separately from the cumulative logical
/// memberships exposed to each message. Pointer identity is never serialized.
fn projected_reader_storage(value: &Snapshot) -> Value {
    let mut pools = BTreeMap::new();
    for message in &value.messages {
        let count = message.read_by.storage_len();
        if count > 0 {
            pools.entry(message.read_by.storage_id()).or_insert(count);
        }
    }
    let shared_entries: usize = pools.values().sum();
    let marker_entries: usize =
        value.messages.iter().map(|message| message.read_markers.len()).sum();
    json!({"shared_read_by_pools":pools.len(),"shared_read_by_entries":shared_entries,
        "marker_entries":marker_entries,"reader_payload_entries":shared_entries+marker_entries,
        "visible_message_reader_handles":value.messages.len(),
        "scope":"structural retained entries; not allocated bytes or cumulative logical memberships"})
}

struct Server(tokio::task::JoinHandle<()>);

impl Server {
    async fn stop(mut self) {
        self.0.abort();
        if let Err(error) = (&mut self.0).await {
            assert!(error.is_cancelled(), "baseline server panicked: {error}");
        }
    }
}

fn room_id(index: usize) -> OwnedRoomId {
    if index == 0 {
        TEST_ROOM1_ID.clone()
    } else {
        format!("!baseline-{index}:example.com").try_into().unwrap()
    }
}

fn event_id(room: usize, index: usize) -> OwnedEventId {
    if room == 0 {
        format!("$baseline-{index}").try_into().unwrap()
    } else {
        format!("$baseline-room{room}-{index}").try_into().unwrap()
    }
}

fn append_messages(info: &mut RoomInfo, room: usize, indices: Range<usize>) {
    for index in indices {
        let id = event_id(room, index);
        let key = MessageKey {
            order: 0,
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
}

fn populate_readers(info: &mut RoomInfo, room: usize, events: usize, readers: usize) {
    assert!(events > 0 || readers == 0);
    for index in 0..readers {
        let user: OwnedUserId = format!("@reader-{index}:example.com").try_into().unwrap();
        info.memberships.insert(user.clone(), MemberSummary {
            user_id: user.clone(),
            display_name: Some(format!("Reader {index:05}")),
            avatar_url: None,
            membership: MembershipState::Join,
        });
        info.set_receipt(ReceiptThread::Main, user, event_id(room, events - 1));
    }
}

/// Timing distributions describe observations only; assertions test fixture integrity, not speed.
fn distribution(samples: &[Duration]) -> Value {
    assert!(!samples.is_empty());
    let mut nanos: Vec<_> = samples.iter().map(Duration::as_nanos).collect();
    nanos.sort_unstable();
    let percentile =
        |rank: usize| nanos[(nanos.len() * rank).div_ceil(100).saturating_sub(1)] as f64 / 1_000.0;
    json!({
        "samples": nanos.len(),
        "min_us": nanos[0] as f64 / 1_000.0,
        "median_us": percentile(50),
        "p95_us": percentile(95),
        "p99_us": percentile(99),
        "max_us": *nanos.last().unwrap() as f64 / 1_000.0,
    })
}

fn profile() -> &'static str {
    if cfg!(debug_assertions) {
        "debug"
    } else {
        "optimized"
    }
}

/// These are exact structural counts, not heap-byte or allocator-retention estimates.
fn retained_counts(store: &ProgramStore) -> Value {
    let rooms = &store.application.rooms;
    json!({
        "retained_room_models": rooms.len(),
        "loaded_main_messages": rooms.values().map(|info| info.get_thread(None).map_or(0, |messages| messages.len())).sum::<usize>(),
        "event_index_entries": rooms.values().map(|info| info.keys.len()).sum::<usize>(),
        "member_entries": rooms.values().map(|info| info.memberships.len()).sum::<usize>(),
        "receipt_users": rooms.values().flat_map(|info| info.user_receipts.values()).map(|users| users.len()).sum::<usize>(),
        "receipt_event_reader_entries": rooms.values().flat_map(|info| info.event_receipts.values()).flat_map(|events| events.values()).map(|readers| readers.len()).sum::<usize>(),
    })
}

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
    append_messages(&mut info, 0, 0..events);
    populate_readers(&mut info, 0, events, readers);
    store.application.rooms.insert(TEST_ROOM1_ID.clone(), info);
    (store, server)
}

#[tokio::test]
async fn cumulative_reader_details_share_storage_through_snapshot_publication() {
    let (store, server) = fixture(10, 100, 10).await;
    let value = snapshot(
        &store,
        Some(ViewKey { room: TEST_ROOM1_ID.to_string(), thread: None }),
        PAGE_SIZE,
    );
    assert_eq!(value.messages.iter().map(|message| message.read_by.len()).sum::<usize>(), 1000);
    let retained = projected_reader_storage(&value);
    assert_eq!(retained["shared_read_by_pools"], 1);
    assert_eq!(retained["shared_read_by_entries"], 10);
    assert_eq!(retained["reader_payload_entries"], 20);
    let published = value.clone();
    assert_eq!(value.messages[0].read_by.storage_id(), published.messages[0].read_by.storage_id());
    assert_eq!(published.messages[0].read_by.iter().count(), 10);
    server.stop().await;
}

#[tokio::test]
#[ignore = "opt-in snapshot measurements; run serially with --nocapture"]
async fn snapshot_scaling_baseline() {
    // Preserve the original active-room-only workload for debug/optimized comparisons.
    for (name, rooms, events, readers) in SCENARIOS {
        let (store, server) = fixture(rooms, events, readers).await;
        let store = Mutex::new(store);
        let view = Some(ViewKey { room: TEST_ROOM1_ID.to_string(), thread: None });
        let mut construction = Vec::new();
        let mut lock_wait = Vec::new();
        let mut lock_hold = Vec::new();
        let mut unchanged_compare = Vec::new();
        let mut publication_clone = Vec::new();
        let mut previous = None;
        let mut reader_entries = 0;
        let mut visible = 0;
        for iteration in 0..11 {
            let requested = Instant::now();
            let locked = store.lock().await;
            let acquired = Instant::now();
            let value = snapshot(&locked, view.clone(), PAGE_SIZE);
            let constructed = Instant::now();
            drop(locked);
            let released = Instant::now();
            assert_eq!(value.rooms.len(), rooms);
            visible = value.messages.len();
            reader_entries = value.messages.iter().map(|message| message.read_by.len()).sum();
            let compared = Instant::now();
            if let Some(previous) = &previous {
                assert!(previous == &value, "unchanged fixture produced a different projection");
            }
            let compare_time = compared.elapsed();
            // Production compares unchanged snapshots and clones only when publication changes.
            // This separate forced clone measures changed-publication cost for the same payload.
            let cloning = Instant::now();
            let published = value.clone();
            let clone_time = cloning.elapsed();
            black_box(&published);
            drop(published);
            previous = Some(value);
            if iteration > 0 {
                construction.push(constructed.duration_since(acquired));
                lock_wait.push(acquired.duration_since(requested));
                lock_hold.push(released.duration_since(acquired));
                unchanged_compare.push(compare_time);
                publication_clone.push(clone_time);
            }
        }
        let locked = store.lock().await;
        let counts = retained_counts(&locked);
        drop(locked);
        let reader_storage = projected_reader_storage(previous.as_ref().expect("snapshot samples"));
        println!(
            "{}",
            json!({
                "benchmark":"snapshot_scaling", "scenario":name, "rooms":rooms,
                "active_history":events, "members_and_readers":readers,
                "populated_history_rooms":1, "visible_messages":visible,
                "projected_reader_entries":reader_entries, "retained":counts,
                "projected_reader_storage":reader_storage,
                "snapshot":distribution(&construction),
                "lock_wait":distribution(&lock_wait), "lock_hold":distribution(&lock_hold),
                "unchanged_compare":distribution(&unchanged_compare),
                "changed_publication_clone":distribution(&publication_clone),
                "profile":profile(), "debug_assertions":cfg!(debug_assertions),
                "scope":"production snapshot and clone; excludes AppProxy delivery, renderer, media, server I/O"
            })
        );
        drop(previous);
        server.stop().await;
    }
}

#[derive(Default)]
struct LockSamples {
    wait: Vec<Duration>,
    hold: Vec<Duration>,
}

enum ContentionResult {
    Writer(LockSamples),
    Projection(LockSamples, usize),
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "opt-in synthetic-writer shared-lock contention measurements; run serially"]
async fn lock_contention_baseline() {
    const SAMPLES: usize = 40;
    const BATCH: usize = 10;
    for (name, rooms, events, readers) in SCENARIOS {
        let (store, server) = fixture(rooms, events, readers).await;
        let store = Arc::new(crate::store::StateStore::new(store));
        let barrier = Arc::new(Barrier::new(2));
        let mut tasks = JoinSet::new();
        tasks.spawn({
            let store = store.clone();
            let barrier = barrier.clone();
            async move {
                let mut samples = LockSamples {
                    wait: Vec::with_capacity(SAMPLES),
                    hold: Vec::with_capacity(SAMPLES),
                };
                barrier.wait().await;
                for iteration in 0..SAMPLES {
                    let requested = Instant::now();
                    let mut locked = store.lock().await;
                    let acquired = Instant::now();
                    let info = locked.application.rooms.get_mut(&*TEST_ROOM1_ID).unwrap();
                    let start = events + iteration * BATCH;
                    append_messages(info, 0, start..start + BATCH);
                    // Hold a stable receipt-heavy projection size while emulating one message +
                    // receipt update batch. This is a controlled model writer, not SDK sync.
                    for index in 0..readers {
                        let user: OwnedUserId =
                            format!("@reader-{index}:example.com").try_into().unwrap();
                        info.set_receipt(ReceiptThread::Main, user, event_id(0, start + BATCH - 1));
                    }
                    drop(locked);
                    let released = Instant::now();
                    samples.wait.push(acquired.duration_since(requested));
                    samples.hold.push(released.duration_since(acquired));
                    tokio::task::yield_now().await;
                }
                ContentionResult::Writer(samples)
            }
        });
        tasks.spawn({
            let store = store.clone();
            let barrier = barrier.clone();
            async move {
                let mut samples = LockSamples {
                    wait: Vec::with_capacity(SAMPLES),
                    hold: Vec::with_capacity(SAMPLES),
                };
                let mut reader_entries = 0;
                let view = Some(ViewKey { room: TEST_ROOM1_ID.to_string(), thread: None });
                barrier.wait().await;
                for _ in 0..SAMPLES {
                    let requested = Instant::now();
                    let locked = store.lock().await;
                    let acquired = Instant::now();
                    let value = snapshot(&locked, view.clone(), PAGE_SIZE);
                    drop(locked);
                    let released = Instant::now();
                    samples.wait.push(acquired.duration_since(requested));
                    samples.hold.push(released.duration_since(acquired));
                    assert_eq!(value.rooms.len(), rooms);
                    reader_entries =
                        value.messages.iter().map(|message| message.read_by.len()).sum();
                    black_box(&value);
                    drop(value);
                    tokio::task::yield_now().await;
                }
                ContentionResult::Projection(samples, reader_entries)
            }
        });
        let mut writer = None;
        let mut projection = None;
        let mut projected_reader_entries = 0;
        tokio::time::timeout(Duration::from_secs(60), async {
            while let Some(result) = tasks.join_next().await {
                match result.expect("contention measurement task failed") {
                    ContentionResult::Writer(samples) => writer = Some(samples),
                    ContentionResult::Projection(samples, readers) => {
                        projection = Some(samples);
                        projected_reader_entries = readers;
                    },
                }
            }
        })
        .await
        .expect("contention measurement exceeded its deadline");
        let writer = writer.expect("writer did not finish");
        let projection = projection.expect("projection did not finish");
        assert_eq!(writer.wait.len(), SAMPLES);
        assert_eq!(projection.wait.len(), SAMPLES);
        let locked = store.lock().await;
        assert_eq!(
            locked.application.rooms[&*TEST_ROOM1_ID].get_thread(None).unwrap().len(),
            events + SAMPLES * BATCH
        );
        let counts = retained_counts(&locked);
        let reader_storage = projected_reader_storage(&snapshot(
            &locked,
            Some(ViewKey { room: TEST_ROOM1_ID.to_string(), thread: None }),
            PAGE_SIZE,
        ));
        drop(locked);
        println!(
            "{}",
            json!({
                "benchmark":"lock_contention", "scenario":name, "rooms":rooms,
                "initial_active_history":events, "members_and_readers":readers,
                "writer_batches":SAMPLES, "messages_per_batch":BATCH,
                "receipt_updates_per_batch":readers, "runtime_worker_threads":2,
                "producer_mode":"saturated_without_interval", "projection_mode":"saturated_without_interval",
                "writer_wait":distribution(&writer.wait), "writer_hold":distribution(&writer.hold),
                "projection_wait":distribution(&projection.wait), "projection_hold":distribution(&projection.hold),
                "projected_reader_entries":projected_reader_entries, "retained":counts,
                "projected_reader_storage":reader_storage,
                "profile":profile(), "debug_assertions":cfg!(debug_assertions),
                "scope":"controlled model writer and production projection; excludes real SDK sync, server I/O, renderer"
            })
        );
        server.stop().await;
    }
}

#[tokio::test]
#[ignore = "opt-in room-switch/history-growth structural measurements; run serially"]
async fn history_retention_baseline() {
    const POPULATED_ROOMS: usize = 4;
    const STAGES: usize = 4;
    for (name, rooms, events, readers) in SCENARIOS {
        let (mut store, server) = fixture(rooms, 0, 0).await;
        // Reproduce the model state resulting from loading history in four rooms. SDK room-list
        // state is real, but history is seeded directly: this does not time the HTTP paginator.
        store.application.rooms.clear();
        for stage in 1..=STAGES {
            let prior = events * (stage - 1) / STAGES;
            let loaded = events * stage / STAGES;
            for room in 0..POPULATED_ROOMS {
                let info = store.application.rooms.entry(room_id(room)).or_default();
                append_messages(info, room, prior..loaded);
                populate_readers(info, room, loaded, readers);
            }
            let before = retained_counts(&store);
            let mut fixed_window = Vec::new();
            let mut expanded_window = Vec::new();
            let mut reader_entries = 0;
            for _ in 0..2 {
                for room in 0..POPULATED_ROOMS {
                    let view = Some(ViewKey { room: room_id(room).to_string(), thread: None });
                    let started = Instant::now();
                    let value = snapshot(&store, view.clone(), PAGE_SIZE);
                    fixed_window.push(started.elapsed());
                    assert_eq!(value.messages.len(), loaded.min(PAGE_SIZE));
                    black_box(&value);
                    drop(value);
                    let started = Instant::now();
                    let value = snapshot(&store, view, PAGE_SIZE * stage);
                    expanded_window.push(started.elapsed());
                    assert_eq!(value.messages.len(), loaded.min(PAGE_SIZE * stage));
                    reader_entries =
                        value.messages.iter().map(|message| message.read_by.len()).sum();
                    black_box(&value);
                }
            }
            let after = retained_counts(&store);
            assert_eq!(before, after, "room switching or projection changed retained model counts");
            assert_eq!(after["loaded_main_messages"], events * stage / STAGES * POPULATED_ROOMS);
            assert_eq!(after["event_index_entries"], after["loaded_main_messages"]);
            assert_eq!(after["member_entries"], readers * POPULATED_ROOMS);
            assert_eq!(after["receipt_users"], readers * POPULATED_ROOMS);
            let reader_storage = projected_reader_storage(&snapshot(
                &store,
                Some(ViewKey {
                    room: room_id(POPULATED_ROOMS - 1).to_string(),
                    thread: None,
                }),
                PAGE_SIZE * stage,
            ));
            println!(
                "{}",
                json!({
                    "benchmark":"history_retention", "scenario":name, "rooms":rooms,
                    "populated_history_rooms":POPULATED_ROOMS, "stage":stage,
                    "loaded_events_per_room":loaded, "members_and_readers_per_populated_room":readers,
                    "room_switches":POPULATED_ROOMS * 2,
                    "fixed_window_limit":PAGE_SIZE, "expanded_window_limit":PAGE_SIZE * stage,
                    "fixed_window_snapshot":distribution(&fixed_window),
                    "expanded_window_snapshot":distribution(&expanded_window),
                    "expanded_projected_reader_entries":reader_entries,
                    "projected_reader_storage":reader_storage,
                    "retained":after, "profile":profile(), "debug_assertions":cfg!(debug_assertions),
                    "scope":"direct history hydration and production projection; structural counts are not heap/RSS bytes"
                })
            );
        }
        server.stop().await;
    }
}
