//! Real SDK/HTTP regressions for bounded receipt delivery and account ownership.
use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use matrix_sdk::authentication::matrix::MatrixSession;
use matrix_sdk::ruma::api::MatrixVersion;
use matrix_sdk::ruma::{room_id, user_id};
use percent_encoding::percent_decode_str;
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use zeroize::Zeroizing;

use super::receipt_delivery::{ReceiptAdmission, ReceiptError, ReceiptSender};
use super::*;
use crate::secrets::{SecretContext, SecretError, UnlockInput};
use crate::session_persistence::SessionSupervisor;

const USER: &str = "@receipt-owner:example.org";
const ROOM: &str = "!receipt-delivery:example.org";
const PASSPHRASE: &str = "synthetic receipt protocol fixture passphrase";

#[derive(Clone, Copy)]
enum Scenario {
    Normal,
    HeldReceipt,
    FailedHeldReceipt,
    ReceiptRefresh,
}

#[derive(Clone, Debug)]
struct Receipt {
    room: String,
    kind: String,
    event: String,
    thread: Option<String>,
    old_token: bool,
    seen: tokio::time::Instant,
}

struct Control {
    receipts: StdMutex<Vec<Receipt>>,
    held_receipt: AtomicBool,
    release_receipt: Semaphore,
    refresh_receipt: bool,
    refresh_count: AtomicUsize,
    release_refresh: Semaphore,
    fail_first_receipt: bool,
    failure_at: StdMutex<Option<tokio::time::Instant>>,
    fail_logout: AtomicBool,
    logouts: AtomicUsize,
    expire_sync: AtomicBool,
    syncs: AtomicUsize,
}

impl Control {
    fn new(scenario: Scenario) -> Self {
        Self {
            receipts: StdMutex::new(Vec::new()),
            held_receipt: AtomicBool::new(matches!(
                scenario,
                Scenario::HeldReceipt | Scenario::FailedHeldReceipt
            )),
            release_receipt: Semaphore::new(0),
            refresh_receipt: matches!(scenario, Scenario::ReceiptRefresh),
            refresh_count: AtomicUsize::new(0),
            release_refresh: Semaphore::new(0),
            fail_first_receipt: matches!(scenario, Scenario::FailedHeldReceipt),
            failure_at: StdMutex::new(None),
            fail_logout: AtomicBool::new(false),
            logouts: AtomicUsize::new(0),
            expire_sync: AtomicBool::new(false),
            syncs: AtomicUsize::new(0),
        }
    }

    fn records(&self) -> Vec<Receipt> {
        self.receipts.lock().unwrap().clone()
    }
}

struct Fixture {
    client: Client,
    settings: Option<ApplicationSettings>,
    supervisor: SessionSupervisor,
    context: SecretContext,
    session_path: std::path::PathBuf,
    control: Arc<Control>,
    _server: TestTask,
    _directory: tempfile::TempDir,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.control.release_receipt.add_permits(4);
        self.control.release_refresh.add_permits(4);
    }
}

fn unlock(context: SecretContext) -> Result<Arc<crate::secrets::UnlockedAccount>, SecretError> {
    crate::secrets::unlock(context, UnlockInput::Passphrase(Zeroizing::new(PASSPHRASE.into())))
}

async fn wait_until(mut predicate: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !predicate() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .expect("receipt protocol fixture did not converge");
}

fn decode_segment(value: &str) -> String {
    percent_decode_str(value).decode_utf8().unwrap().into_owned()
}

fn recorded_receipt(path: &str, body: &Value, old_token: bool) -> Option<Receipt> {
    let parts = path.split('?').next()?.split('/').collect::<Vec<_>>();
    let position = parts.iter().position(|part| *part == "receipt")?;
    Some(Receipt {
        room: decode_segment(parts.get(position.checked_sub(1)?)?),
        kind: decode_segment(parts.get(position + 1)?),
        event: decode_segment(parts.get(position + 2)?),
        thread: body.get("thread_id").and_then(Value::as_str).map(ToOwned::to_owned),
        old_token,
        seen: tokio::time::Instant::now(),
    })
}

impl Fixture {
    async fn new(scenario: Scenario) -> Self {
        let control = Arc::new(Control::new(scenario));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server_control = control.clone();
        let initial = json!({"next_batch":"receipt-ready","rooms":{"join":{ROOM:{
            "state":{"events":[
                {"type":"m.room.create","state_key":"","event_id":"$receipt-create","sender":USER,"origin_server_ts":1,"content":{"creator":USER,"room_version":"10"}},
                {"type":"m.room.member","state_key":USER,"event_id":"$receipt-member","sender":USER,"origin_server_ts":2,"content":{"membership":"join"}},
                {"type":"m.room.name","state_key":"","event_id":"$receipt-name","sender":USER,"origin_server_ts":3,"content":{"name":"Receipt delivery fixture"}}
            ]},
            "timeline":{"events":(0..MIN_MSG_LOAD).map(|index|json!({
                "type":"m.room.message","event_id":format!("$receipt-seed-{index}"),
                "sender":"@remote:example.org","origin_server_ts":index+10,
                "content":{"msgtype":"m.text","body":"Synthetic cached message"}
            })).collect::<Vec<_>>(),"limited":false,"prev_batch":"before-receipts"}
        }}}});
        let server = TestTask(tokio::spawn(async move {
            let mut jobs = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let Ok((mut stream, _)) = accepted else { return };
                        let control = server_control.clone();
                        let initial = initial.clone();
                        jobs.spawn(async move {
                            let mut data = Vec::new();
                            let mut buffer = [0;4096];
                            let end = loop {
                                let count=stream.read(&mut buffer).await.unwrap_or(0);
                                if count==0 || data.len()+count>64*1024 { return }
                                data.extend_from_slice(&buffer[..count]);
                                if let Some(index)=data.windows(4).position(|bytes|bytes==b"\r\n\r\n") { break index+4 }
                            };
                            let headers=String::from_utf8_lossy(&data[..end]).into_owned();
                            let path=headers.lines().next().unwrap_or("").split_whitespace().nth(1).unwrap_or("").to_owned();
                            let size=headers.lines().find_map(|line|line.split_once(':').and_then(|(key,value)|key.eq_ignore_ascii_case("content-length").then(||value.trim().parse::<usize>().ok()).flatten())).unwrap_or(0);
                            if size>64*1024 { return }
                            while data.len()<end+size {
                                let count=stream.read(&mut buffer).await.unwrap_or(0);
                                if count==0 || data.len()+count>128*1024 { return }
                                data.extend_from_slice(&buffer[..count]);
                            }
                            let body=serde_json::from_slice::<Value>(&data[end..end+size]).unwrap_or(Value::Null);
                            let old_token=headers.to_ascii_lowercase().contains("bearer receipt-before");
                            let (status,body)=if let Some(record)=recorded_receipt(&path,&body,old_token) {
                                let first={let mut records=control.receipts.lock().unwrap(); assert!(records.len()<8192); let first=records.is_empty();records.push(record);first};
                                if control.held_receipt.swap(false,Ordering::SeqCst) { control.release_receipt.acquire().await.unwrap().forget(); }
                                if control.refresh_receipt && old_token {
                                    ("401 Unauthorized",json!({"errcode":"M_UNKNOWN_TOKEN","error":"synthetic receipt requires refresh"}))
                                } else if first && control.fail_first_receipt {
                                    *control.failure_at.lock().unwrap()=Some(tokio::time::Instant::now());
                                    ("503 Service Unavailable",json!({"errcode":"M_UNKNOWN","error":"synthetic receipt failure"}))
                                } else { ("200 OK",json!({})) }
                            } else if path.starts_with("/_matrix/client/v3/sync?") {
                                let first=control.syncs.fetch_add(1,Ordering::SeqCst)==0;
                                if first { ("200 OK",initial) }
                                else if control.expire_sync.load(Ordering::SeqCst) { ("401 Unauthorized",json!({"errcode":"M_UNKNOWN_TOKEN","error":"synthetic expired receipt session"})) }
                                else {
                                    tokio::time::sleep(Duration::from_millis(30)).await;
                                    ("200 OK",json!({"next_batch":"receipt-background","rooms":{}}))
                                }
                            } else if path=="/_matrix/client/v3/refresh" {
                                control.refresh_count.fetch_add(1,Ordering::SeqCst);
                                control.release_refresh.acquire().await.unwrap().forget();
                                ("200 OK",json!({"access_token":"receipt-after","refresh_token":"receipt-refresh-after"}))
                            } else if path=="/_matrix/client/v3/logout" {
                                control.logouts.fetch_add(1,Ordering::SeqCst);
                                if control.fail_logout.load(Ordering::SeqCst) { ("500 Internal Server Error",json!({"errcode":"M_UNKNOWN","error":"synthetic logout failure"})) }
                                else { ("200 OK",json!({})) }
                            } else if path.contains("/keys/upload") { ("200 OK",json!({"one_time_key_counts":{}})) }
                            else if path.contains("/keys/query") { ("200 OK",json!({"device_keys":{},"failures":{}})) }
                            else if path.contains("/state/m.room.encryption") { ("404 Not Found",json!({"errcode":"M_NOT_FOUND","error":"unencrypted receipt fixture"})) }
                            else if path.contains("/messages?") { ("200 OK",json!({"chunk":[],"start":"before-receipts"})) }
                            else if path.contains("/account/whoami") { ("200 OK",json!({"user_id":USER,"device_id":"RECEIPTS"})) }
                            else { ("200 OK",json!({})) };
                            let body=body.to_string();
                            let response=format!("HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
                            let _=stream.write_all(response.as_bytes()).await;
                        });
                    },
                    _ = jobs.join_next(), if !jobs.is_empty() => {},
                }
            }
        }));
        let client = Client::builder()
            .homeserver_url(&url)
            .server_versions([MatrixVersion::V1_11])
            .handle_refresh_tokens()
            .request_config(RequestConfig::new().retry_limit(0).timeout(Duration::from_secs(5)))
            .build()
            .await
            .unwrap();
        let directory = tempfile::tempdir().unwrap();
        let mut settings = crate::tests::mock_settings();
        settings.user_id = user_id!("@receipt-owner:example.org").to_owned();
        settings.profile.url = Some(url.parse().unwrap());
        settings.session_json = directory.path().join("profile/session.json");
        settings.device_json = directory.path().join("profile/device.json");
        settings.sqlite_dir = directory.path().join("profile/sqlite");
        settings.sqlite_cache_dir = directory.path().join("cache");
        settings.tunables.notifications.enabled = false;
        let context = settings.secret_context().unwrap();
        settings.unlocked = Some(unlock(context.clone()).unwrap());
        let supervisor = SessionSupervisor::default();
        supervisor.install(&mut settings, &client).unwrap();
        client
            .restore_session(MatrixSession {
                meta: matrix_sdk::SessionMeta {
                    user_id: settings.user_id.clone(),
                    device_id: "RECEIPTS".into(),
                },
                tokens: matrix_sdk::SessionTokens {
                    access_token: "receipt-before".into(),
                    refresh_token: matches!(scenario, Scenario::ReceiptRefresh)
                        .then(|| "receipt-refresh-before".into()),
                },
            })
            .await
            .unwrap();
        settings.persistence.as_ref().unwrap().checkpoint(&client).unwrap();
        Self {
            client,
            session_path: settings.session_json.clone(),
            settings: Some(settings),
            supervisor,
            context,
            control,
            _server: server,
            _directory: directory,
        }
    }

    async fn start(&mut self) -> (AsyncProgramStore, WorkerGuard) {
        let (store, guard) =
            ClientWorker::spawn_authenticated(self.client.clone(), self.settings.take().unwrap())
                .await
                .unwrap();
        store.lock().await.application.worker.activate().unwrap();
        (store, guard)
    }

    async fn finish(&self, store: AsyncProgramStore, guard: WorkerGuard) {
        drop(guard);
        drop(store);
        self.control.release_receipt.add_permits(4);
        self.control.release_refresh.add_permits(4);
        tokio::time::timeout(Duration::from_secs(10), self.supervisor.drain())
            .await
            .expect("receipt worker did not release its issued operations");
    }
}

fn send(
    sender: &ReceiptSender,
    thread: ReceiptThread,
    kind: ReceiptType,
    event: &str,
    sequence: u64,
) -> Result<ReceiptAdmission, ReceiptError> {
    sender.try_send(
        (
            room_id!("!receipt-delivery:example.org").to_owned(),
            thread,
            kind,
            event.try_into().unwrap(),
        ),
        sequence,
    )
}

#[tokio::test]
async fn held_http_coalesces_ten_thousand_updates_and_rejects_excess_keys_without_extra_requests() {
    let mut fixture = Fixture::new(Scenario::HeldReceipt).await;
    let (store, guard) = fixture.start().await;
    let sender = store.lock().await.application.worker.receipts.clone();
    assert!(matches!(
        send(&sender, ReceiptThread::Main, ReceiptType::Read, "$receipt-first", 1),
        Ok(ReceiptAdmission::Queued)
    ));
    wait_until(|| fixture.control.records().len() == 1).await;
    for sequence in 2..=10_001 {
        assert!(matches!(
            send(
                &sender,
                ReceiptThread::Main,
                ReceiptType::Read,
                &format!("$receipt-burst-{sequence}"),
                sequence
            ),
            Ok(ReceiptAdmission::Coalesced)
        ));
    }
    for index in 0..255 {
        assert!(matches!(
            send(
                &sender,
                ReceiptThread::Thread(format!("$receipt-thread-{index}").try_into().unwrap()),
                ReceiptType::ReadPrivate,
                &format!("$receipt-thread-event-{index}"),
                10_002 + index
            ),
            Ok(ReceiptAdmission::Queued)
        ));
    }
    assert!(matches!(
        send(
            &sender,
            ReceiptThread::Thread("$over-capacity-thread".try_into().unwrap()),
            ReceiptType::Read,
            "$over-capacity-event",
            20_000
        ),
        Err(ReceiptError::Full)
    ));
    assert_eq!(sender.stats().outstanding_keys, 256);
    assert_eq!(sender.stats().flight, 1);
    assert_eq!(fixture.control.records().len(), 1, "no background request per coalesced update");
    fixture.control.release_receipt.add_permits(1);
    wait_until(|| sender.stats().outstanding_keys == 0).await;
    let records = fixture.control.records();
    assert_eq!(records.len(), 257, "one flight, one latest replacement, and 255 other keys");
    assert!(records.iter().all(|record| record.room == ROOM));
    let main = records
        .iter()
        .filter(|record| record.thread.as_deref() == Some("main"))
        .collect::<Vec<_>>();
    assert_eq!(main.iter().map(|record| record.event.as_str()).collect::<Vec<_>>(), [
        "$receipt-first",
        "$receipt-burst-10001"
    ]);
    assert!(main.iter().all(|record| record.kind == "m.read"));
    for index in 0..255 {
        let record = records
            .iter()
            .find(|record| record.event == format!("$receipt-thread-event-{index}"))
            .unwrap();
        assert_eq!(record.kind, "m.read.private");
        let expected_thread = format!("$receipt-thread-{index}");
        assert_eq!(record.thread.as_deref(), Some(expected_thread.as_str()));
    }
    assert!(sender.stats().successful_keys <= 512);
    assert!(matches!(
        send(
            &sender,
            ReceiptThread::Thread("$over-capacity-thread".try_into().unwrap()),
            ReceiptType::Read,
            "$over-capacity-event",
            20_000
        ),
        Ok(ReceiptAdmission::Queued)
    ));
    wait_until(|| sender.stats().outstanding_keys == 0).await;
    assert_eq!(fixture.control.records().last().unwrap().event, "$over-capacity-event");
    fixture.finish(store, guard).await;
    assert!(sender.is_closed());
}

#[tokio::test]
async fn failed_http_completion_keeps_latest_target_and_allows_other_scopes_during_backoff() {
    let mut fixture = Fixture::new(Scenario::FailedHeldReceipt).await;
    let (store, guard) = fixture.start().await;
    let sender = store.lock().await.application.worker.receipts.clone();
    send(&sender, ReceiptThread::Main, ReceiptType::Read, "$receipt-failed-old", 1).unwrap();
    wait_until(|| fixture.control.records().len() == 1).await;
    send(&sender, ReceiptThread::Main, ReceiptType::Read, "$receipt-recovered-latest", 2).unwrap();
    send(
        &sender,
        ReceiptThread::Thread("$independent-thread".try_into().unwrap()),
        ReceiptType::ReadPrivate,
        "$independent-private",
        3,
    )
    .unwrap();
    fixture.control.release_receipt.add_permits(1);
    wait_until(|| fixture.control.records().len() >= 2).await;
    let records = fixture.control.records();
    assert_eq!(
        records[1].event, "$independent-private",
        "failed key must not block another ready scope"
    );
    assert_eq!(records[1].kind, "m.read.private");
    wait_until(|| sender.stats().outstanding_keys == 0).await;
    let records = fixture.control.records();
    assert_eq!(records.iter().map(|record| record.event.as_str()).collect::<Vec<_>>(), [
        "$receipt-failed-old",
        "$independent-private",
        "$receipt-recovered-latest"
    ]);
    assert!(
        records[2]
            .seen
            .duration_since(fixture.control.failure_at.lock().unwrap().unwrap()) >=
            Duration::from_millis(1900),
        "superseding a failed key must preserve its two-second backoff"
    );
    fixture.finish(store, guard).await;
}

#[tokio::test]
async fn failed_logout_keeps_receipt_admission_open_but_successful_logout_seals_and_cleans_up() {
    let mut fixture = Fixture::new(Scenario::Normal).await;
    let (store, guard) = fixture.start().await;
    let requester = store.lock().await.application.worker.clone();
    let sender = requester.receipts.clone();
    fixture.control.fail_logout.store(true, Ordering::SeqCst);
    let request = requester.clone();
    assert!(
        tokio::task::spawn_blocking(move || request.logout(USER.into()))
            .await
            .unwrap()
            .is_err()
    );
    assert!(!sender.is_closed());
    assert!(fixture.session_path.is_file());
    send(&sender, ReceiptThread::Main, ReceiptType::Read, "$after-failed-logout", 1).unwrap();
    wait_until(|| sender.stats().outstanding_keys == 0).await;
    assert_eq!(fixture.control.records().len(), 1);
    fixture.control.fail_logout.store(false, Ordering::SeqCst);
    let request = requester.clone();
    assert!(
        tokio::task::spawn_blocking(move || request.logout(USER.into()))
            .await
            .unwrap()
            .is_ok()
    );
    assert!(sender.is_closed());
    assert!(matches!(
        send(&sender, ReceiptThread::Main, ReceiptType::Read, "$after-successful-logout", 2),
        Err(ReceiptError::Closed)
    ));
    assert!(!fixture.session_path.exists());
    drop(requester);
    fixture.finish(store, guard).await;
    assert!(!fixture.session_path.exists(), "retirement must not recreate revoked credentials");
    assert_eq!(fixture.control.logouts.load(Ordering::SeqCst), 2);
    assert_eq!(fixture.control.records().len(), 1);
}

#[tokio::test]
async fn receipt_refresh_is_durable_after_guard_drop_and_retires_queued_targets() {
    let mut fixture = Fixture::new(Scenario::ReceiptRefresh).await;
    let (store, guard) = fixture.start().await;
    let sender = store.lock().await.application.worker.receipts.clone();
    send(&sender, ReceiptThread::Main, ReceiptType::Read, "$before-retirement", 1).unwrap();
    wait_until(|| fixture.control.refresh_count.load(Ordering::SeqCst) == 1).await;
    send(&sender, ReceiptThread::Main, ReceiptType::Read, "$queued-at-retirement", 2).unwrap();
    send(
        &sender,
        ReceiptThread::Thread("$retired-thread".try_into().unwrap()),
        ReceiptType::ReadPrivate,
        "$other-retired-target",
        3,
    )
    .unwrap();
    drop(guard);
    assert!(sender.is_closed(), "retirement must seal before the issued refresh settles");
    assert!(matches!(
        send(&sender, ReceiptThread::Main, ReceiptType::Read, "$late-admission", 4),
        Err(ReceiptError::Closed)
    ));
    drop(store);
    assert!(matches!(unlock(fixture.context.clone()), Err(SecretError::AccountBusy)));
    assert!(
        tokio::time::timeout(Duration::from_millis(50), fixture.supervisor.drain())
            .await
            .is_err()
    );
    fixture.control.release_refresh.add_permits(1);
    tokio::time::timeout(Duration::from_secs(10), fixture.supervisor.drain())
        .await
        .unwrap();
    let reopened = unlock(fixture.context.clone())
        .expect("settled receipt refresh must release the profile lease");
    let saved: MatrixSession = match matrix_sdk::AuthSession::from(
        reopened.read_session(&fixture.session_path).unwrap(),
    ) {
        matrix_sdk::AuthSession::Matrix(session) => session,
        _ => panic!("Matrix fixture"),
    };
    assert_eq!(saved.tokens.access_token, "receipt-after");
    assert_eq!(saved.tokens.refresh_token.as_deref(), Some("receipt-refresh-after"));
    let disk = std::fs::read_to_string(&fixture.session_path).unwrap();
    assert!(!disk.contains("receipt-after"));
    assert!(!disk.contains("receipt-refresh-after"));
    let records = fixture.control.records();
    assert_eq!(records.iter().map(|record| record.event.as_str()).collect::<Vec<_>>(), [
        "$before-retirement",
        "$before-retirement"
    ]);
    assert!(records[0].old_token && !records[1].old_token);
}

#[tokio::test]
async fn final_session_expiry_seals_receipts_while_an_issued_http_request_is_still_owned() {
    let mut fixture = Fixture::new(Scenario::HeldReceipt).await;
    let (store, guard) = fixture.start().await;
    let requester = store.lock().await.application.worker.clone();
    let sender = requester.receipts.clone();
    send(&sender, ReceiptThread::Main, ReceiptType::Read, "$held-at-expiry", 1).unwrap();
    wait_until(|| fixture.control.records().len() == 1).await;
    send(
        &sender,
        ReceiptThread::Thread("$expiry-thread".try_into().unwrap()),
        ReceiptType::ReadPrivate,
        "$queued-at-expiry",
        2,
    )
    .unwrap();
    fixture.control.expire_sync.store(true, Ordering::SeqCst);
    wait_until(|| *requester.connection_status.borrow() == SyncConnectionState::SessionExpired)
        .await;
    assert!(
        sender.is_closed(),
        "final auth failure must reject admission before an unrelated issued request finishes"
    );
    assert!(matches!(
        send(&sender, ReceiptThread::Main, ReceiptType::Read, "$late-at-expiry", 3),
        Err(ReceiptError::Closed)
    ));
    fixture.control.release_receipt.add_permits(1);
    drop(requester);
    fixture.finish(store, guard).await;
    assert!(sender.is_closed());
    assert_eq!(
        fixture.control.records().len(),
        1,
        "retired queued scopes must not issue another authenticated request"
    );
}
