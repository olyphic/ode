//! Local HTTP responses shared by account/storage and upload PTY tests.
//!
//! This provides bounded deterministic endpoints for failure and UI scenarios.
//! It is not a homeserver; real protocol integration belongs in tests/tuwunel. No HTTP passwords,
//! authorization headers, or session response bodies are logged or exposed by Debug.
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use axum::Router;
use axum::body::Body;
use axum::extract::{Request, State};
use axum::http::{HeaderMap, StatusCode, header};
use axum::response::{IntoResponse, Response};
use futures_util::StreamExt;
use percent_encoding::percent_decode_str;
use serde_json::{Value, json};
use tokio::runtime::Builder;
use tokio::sync::{Notify, oneshot};
use tokio::time::{sleep, timeout};

mod reference;
mod window;

const MAX_BODY: u64 = 128 * 1024 * 1024;
const GATE_TIMEOUT: Duration = Duration::from_secs(15);
const BODY_TIMEOUT: Duration = Duration::from_secs(30);

#[derive(Clone, Debug)]
pub struct Media {
    pub content_type: String,
    pub bytes: Vec<u8>,
}

/// Optional joined-room fixture data shared by /sync and member hydration endpoints.
/// Empty MatrixOptions.rooms preserves the original account/upload fixture behavior.
#[derive(Clone, Debug, Default)]
pub struct Room {
    pub state: Vec<Value>,
    pub timeline: Vec<Value>,
    pub ephemeral: Vec<Value>,
}

#[derive(Clone, Debug)]
pub struct MatrixOptions {
    pub recovery: bool,
    pub upload_limit: u64,
    pub reject_uploads: bool,
    pub echo_sent_messages: bool,
    pub extra_messages: Vec<Value>,
    pub media: BTreeMap<String, Media>,
    pub unavailable_media: BTreeSet<String>,
    pub rooms: BTreeMap<String, Room>,
}

impl Default for MatrixOptions {
    fn default() -> Self {
        Self {
            recovery: false,
            upload_limit: MAX_BODY,
            reject_uploads: false,
            echo_sent_messages: false,
            extra_messages: Vec::new(),
            media: BTreeMap::new(),
            unavailable_media: BTreeSet::new(),
            rooms: BTreeMap::new(),
        }
    }
}

/// A response gate captured by an individual request. Replacing a control does not release the
/// previous request; call release on its cloned handle. Fixture shutdown cancels all requests.
#[derive(Clone, Default)]
pub struct Gate(Arc<GateState>);

#[derive(Default)]
struct GateState {
    released: AtomicBool,
    changed: Notify,
}

impl Gate {
    pub fn closed() -> Self {
        Self::default()
    }

    pub fn release(&self) {
        self.0.released.store(true, Ordering::Release);
        self.0.changed.notify_waiters();
    }

    async fn wait(&self) {
        let _ = timeout(GATE_TIMEOUT, async {
            loop {
                // Register first, then check the flag, so release cannot be lost between them.
                let changed = self.0.changed.notified();
                tokio::pin!(changed);
                changed.as_mut().enable();
                if self.0.released.load(Ordering::Acquire) {
                    break;
                }
                changed.await;
            }
        })
        .await;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UploadAttempt {
    pub authorized: bool,
    pub size: u64,
    pub filename: Option<String>,
    pub rejected: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UploadRead {
    pub total: u64,
    pub received: u64,
    pub done: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageRequest {
    pub authorized: bool,
    pub body: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SentMessage {
    pub sender: String,
    pub content: Value,
    pub event_id: String,
    pub transaction_id: String,
    pub timestamp: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpRequest {
    pub method: String,
    pub path: String,
    pub authorized: bool,
    pub status: u16,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaTransaction {
    pub method: String,
    pub path: String,
    pub status: u16,
    pub response_keys: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AvatarRequest {
    pub id: String,
    pub authorized: bool,
    pub route: String,
    pub status: u16,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub method: Option<String>,
}

/// Coherent, owned observations. Session tokens and request passwords are deliberately absent.
#[derive(Clone, Debug, Default)]
pub struct MatrixSnapshot {
    pub logins: BTreeMap<String, usize>,
    pub logouts: Vec<String>,
    pub server_accounts: BTreeSet<String>,
    pub account_deactivations: Vec<String>,
    pub sensitive_writes: Vec<(String, String)>,
    pub recovery_fetches: usize,
    pub uploads: Vec<UploadAttempt>,
    pub upload_reads: Vec<UploadRead>,
    pub message_requests: Vec<MessageRequest>,
    pub message_sends: Vec<bool>,
    pub message_contents: Vec<SentMessage>,
    pub media_configs: Vec<(String, bool)>,
    pub media_requests: BTreeMap<String, Vec<bool>>,
    pub media_transactions: Vec<MediaTransaction>,
    pub avatar_requests: Vec<AvatarRequest>,
    pub receipt_posts: Vec<HttpRequest>,
    pub requests: Vec<HttpRequest>,
    pub sequence: u64,
    pub history_events_served: usize,
    /// Distinct configured historical IDs actually included in successful responses.
    pub history_ids_served: BTreeMap<String, BTreeSet<String>>,
    /// Raw historical-event deliveries; repeated responses may count the same ID again.
    pub history_via_messages: usize,
    pub history_via_context: usize,
    pub timeline_updates_served: usize,
    pub history_requests_started: usize,
    pub history_requests_completed: usize,
    pub context_requests_started: usize,
    pub context_events_served: usize,
    pub forward_events_served: usize,
}

struct Controls {
    upload_gate: Option<Gate>,
    message_gate: Option<Gate>,
    upload_read_delay: Duration,
    upload_read_chunk: usize,
    logout_failure: bool,
    media_unavailable: bool,
    corrupt_media: BTreeMap<String, Vec<u8>>,
    sync_delay: Option<Duration>,
    sync_unavailable: bool,
    sync_unauthorized: bool,
    incremental_sync: bool,
    coherent_device_keys: bool,
    room_history: BTreeMap<String, Vec<Value>>,
    timeline_updates: VecDeque<(String, Vec<Value>, bool)>,
    timeline_archive: BTreeMap<String, Vec<Value>>,
    context_gate: Option<Gate>,
    history_gate: Option<Gate>,
}

impl Default for Controls {
    fn default() -> Self {
        Self {
            upload_gate: None,
            message_gate: None,
            upload_read_delay: Duration::ZERO,
            upload_read_chunk: 16 * 1024,
            logout_failure: false,
            media_unavailable: false,
            corrupt_media: BTreeMap::new(),
            sync_delay: None,
            sync_unavailable: false,
            sync_unauthorized: false,
            incremental_sync: false,
            coherent_device_keys: false,
            room_history: BTreeMap::new(),
            timeline_updates: VecDeque::new(),
            timeline_archive: BTreeMap::new(),
            context_gate: None,
            history_gate: None,
        }
    }
}

struct Inner {
    options: MatrixOptions,
    controls: Controls,
    snapshot: MatrixSnapshot,
    tokens: BTreeMap<String, String>,
    // Public DeviceKeys messages only, never uploaded one-time keys or complete HTTP bodies.
    device_keys: BTreeMap<String, BTreeMap<String, Value>>,
}

type Shared = Arc<Mutex<Inner>>;

fn locked(inner: &Shared) -> MutexGuard<'_, Inner> {
    // An assertion in a caller cannot poison fixture state while a request holds its lock.
    inner.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn check_room_events(events: &[Value], maximum: usize) -> Result<()> {
    anyhow::ensure!(events.len() <= maximum, "Too many fixture room events");
    let size: usize = events.iter().map(|event| event.to_string().len()).sum();
    anyhow::ensure!(size <= 16 * 1024 * 1024, "Fixture room events exceed size bound");
    Ok(())
}

fn room_members(room: &Room) -> Vec<Value> {
    room.state
        .iter()
        .filter(|event| event["type"] == "m.room.member")
        .cloned()
        .collect()
}

fn store_public_device_keys(
    inner: &mut Inner,
    user: &str,
    payload: &Value,
) -> Result<(), (StatusCode, &'static str)> {
    let Some(device) = payload.get("device_keys") else {
        // Subsequent one-time-key uploads must not erase the device's public identity.
        return Ok(());
    };
    let invalid = (StatusCode::BAD_REQUEST, "M_BAD_JSON");
    let object = device.as_object().ok_or(invalid)?;
    if object.get("user_id").and_then(Value::as_str) != Some(user) {
        return Err((StatusCode::FORBIDDEN, "M_FORBIDDEN"));
    }
    let id = object.get("device_id").and_then(Value::as_str).ok_or(invalid)?;
    let fields = [
        "user_id",
        "device_id",
        "algorithms",
        "keys",
        "signatures",
        "unsigned",
    ];
    let algorithms = object.get("algorithms").and_then(Value::as_array).ok_or(invalid)?;
    let keys = object.get("keys").and_then(Value::as_object).ok_or(invalid)?;
    let signatures = object.get("signatures").and_then(Value::as_object).ok_or(invalid)?;
    if id.is_empty() ||
        id.len() > 255 ||
        device.to_string().len() > 64 * 1024 ||
        !object.keys().all(|key| fields.contains(&key.as_str())) ||
        algorithms.is_empty() ||
        algorithms.len() > 16 ||
        !algorithms.iter().all(|algorithm| {
            algorithm
                .as_str()
                .is_some_and(|value| !value.is_empty() && value.len() <= 255)
        }) ||
        keys.is_empty() ||
        keys.len() > 16 ||
        !keys
            .values()
            .all(|key| key.as_str().is_some_and(|value| value.len() <= 1024)) ||
        signatures.len() > 16 ||
        !signatures.values().all(|signatures| {
            signatures.as_object().is_some_and(|values| {
                values.len() <= 16 &&
                    values.values().all(|signature| {
                        signature.as_str().is_some_and(|value| value.len() <= 1024)
                    })
            })
        }) ||
        object.get("unsigned").is_some_and(|unsigned| !unsigned.is_object())
    {
        return Err(invalid);
    }
    let devices = inner.device_keys.get(user);
    if (devices.is_none() && inner.device_keys.len() >= 256) ||
        devices.is_some_and(|devices| !devices.contains_key(id) && devices.len() >= 16)
    {
        return Err((StatusCode::BAD_REQUEST, "M_LIMIT_EXCEEDED"));
    }
    // Retain the supplied public message exactly, including signatures; never invent keys or
    // alter signed fields. The real SDK validates this response in the live steady cases.
    inner
        .device_keys
        .entry(user.to_owned())
        .or_default()
        .insert(id.to_owned(), device.clone());
    Ok(())
}

fn public_device_key_query(inner: &Inner, payload: &Value) -> Option<Value> {
    let requested = payload.get("device_keys")?.as_object()?;
    if requested.len() > 256 {
        return None;
    }
    let mut users = serde_json::Map::new();
    for (user, ids) in requested {
        let ids = ids.as_array()?;
        if !ids
            .iter()
            .all(|id| id.as_str().is_some_and(|id| !id.is_empty() && id.len() <= 255))
        {
            return None;
        }
        let mut result = serde_json::Map::new();
        if let Some(devices) = inner.device_keys.get(user) {
            for (id, device) in devices {
                if ids.is_empty() ||
                    ids.iter().any(|requested| requested.as_str() == Some(id.as_str()))
                {
                    result.insert(id.clone(), device.clone());
                }
            }
        }
        // The explicit empty result also marks a legitimate no-device user's query complete.
        users.insert(user.clone(), Value::Object(result));
    }
    Some(json!({"device_keys":users,"failures":{}}))
}

pub struct MatrixFixture {
    url: String,
    state: Shared,
    shutdown: Option<oneshot::Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl MatrixFixture {
    pub fn start(options: MatrixOptions) -> Result<Self> {
        anyhow::ensure!(options.rooms.len() <= 256, "Too many fixture rooms");
        for room in options.rooms.values() {
            check_room_events(&room.state, 512)?;
            check_room_events(&room.timeline, 512)?;
            check_room_events(&room.ephemeral, 32)?;
        }
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0))?;
        listener.set_nonblocking(true)?;
        let url = format!("http://{}", listener.local_addr()?);
        let state = Arc::new(Mutex::new(Inner {
            snapshot: MatrixSnapshot {
                media_requests: options.media.keys().map(|key| (key.clone(), Vec::new())).collect(),
                ..Default::default()
            },
            options,
            controls: Controls::default(),
            tokens: BTreeMap::new(),
            device_keys: BTreeMap::new(),
        }));
        let server_state = state.clone();
        let (shutdown, stopped) = oneshot::channel();
        let (ready, startup) = std::sync::mpsc::sync_channel(1);
        let thread = thread::Builder::new().name("ode-matrix-fixture".into()).spawn(move || {
            let runtime = match Builder::new_multi_thread().worker_threads(2).enable_all().build() {
                Ok(runtime) => runtime,
                Err(error) => {
                    let _ = ready.send(Err(error));
                    return;
                },
            };
            runtime.block_on(async {
                let listener = match tokio::net::TcpListener::from_std(listener) {
                    Ok(listener) => listener,
                    Err(error) => {
                        let _ = ready.send(Err(error));
                        return;
                    },
                };
                let router = Router::new().fallback(respond).with_state(server_state);
                let _ = ready.send(Ok(()));
                tokio::select! {
                    _ = axum::serve(listener, router) => {},
                    _ = stopped => {},
                }
            });
            // Cancels body streams and gated requests, rather than waiting for HTTP graceful drain.
            runtime.shutdown_timeout(Duration::from_secs(1));
        })?;
        startup
            .recv_timeout(Duration::from_secs(5))
            .context("Matrix fixture did not start")??;
        Ok(Self {
            url,
            state,
            shutdown: Some(shutdown),
            thread: Some(thread),
        })
    }

    pub fn url(&self) -> &str {
        &self.url
    }

    pub fn snapshot(&self) -> MatrixSnapshot {
        locked(&self.state).snapshot.clone()
    }

    /// Inspect only synthetic uploaded media, never HTTP/session response bodies.
    /// Upload request bodies are bounded by MAX_BODY before they enter this store.
    pub fn uploaded_media(&self, uri: &str) -> Result<Media> {
        let id = uri
            .strip_prefix("mxc://example.invalid/fixture-upload-")
            .context("Expected an owned uploaded-media URI")?;
        anyhow::ensure!(
            !id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit()),
            "Invalid uploaded-media ID"
        );
        locked(&self.state)
            .options
            .media
            .get(&format!("fixture-upload-{id}"))
            .cloned()
            .context("Uploaded media is missing")
    }

    /// Synthetic token formula, usable for redaction before the first sign-in attempt.
    pub fn token_for(&self, user: &str) -> String {
        format!("fixture-{user}")
    }

    /// Active synthetic tokens only. Register with the terminal redactor; never print this list.
    pub fn tokens(&self) -> Vec<String> {
        locked(&self.state).tokens.keys().cloned().collect()
    }

    pub fn revoke_sessions(&self, user: &str) {
        locked(&self.state).tokens.retain(|_, owner| owner != user);
    }

    pub fn set_logout_failure(&self, failure: bool) {
        locked(&self.state).controls.logout_failure = failure;
    }

    /// Replace exactly the next successful response for an existing media ID. Authentication and
    /// request observations remain real; later responses return the original fixture bytes.
    pub fn corrupt_next_media(&self, id: &str, bytes: Vec<u8>) -> Result<()> {
        anyhow::ensure!(
            bytes.len() as u64 <= MAX_BODY,
            "Corrupt media response exceeds fixture bound"
        );
        let mut inner = locked(&self.state);
        anyhow::ensure!(inner.options.media.contains_key(id), "Unknown fixture media ID");
        inner.controls.corrupt_media.insert(id.to_owned(), bytes);
        Ok(())
    }

    /// Fail downloads while leaving account/sync endpoints available for saved-profile tests.
    pub fn set_media_downloads_unavailable(&self, unavailable: bool) {
        locked(&self.state).controls.media_unavailable = unavailable;
    }

    pub fn set_media_available(&self, id: &str, available: bool) -> Result<()> {
        let mut inner = locked(&self.state);
        anyhow::ensure!(inner.options.media.contains_key(id), "Unknown fixture media ID");
        if available {
            inner.options.unavailable_media.remove(id);
        } else {
            inner.options.unavailable_media.insert(id.to_owned());
        }
        Ok(())
    }

    pub fn set_room_ephemeral(&self, id: &str, events: Vec<Value>) -> Result<()> {
        check_room_events(&events, 32)?;
        let mut inner = locked(&self.state);
        let room = inner.options.rooms.get_mut(id).context("Unknown fixture room ID")?;
        room.ephemeral = events;
        Ok(())
    }

    pub fn set_room_state(&self, id: &str, events: Vec<Value>) -> Result<()> {
        check_room_events(&events, 512)?;
        let mut inner = locked(&self.state);
        let room = inner.options.rooms.get_mut(id).context("Unknown fixture room ID")?;
        room.state = events;
        Ok(())
    }

    /// Opt-in baseline controls. Defaults preserve the existing full-sync fixture behavior.
    pub fn set_sync_delay(&self, delay: Duration) -> Result<()> {
        anyhow::ensure!(delay <= Duration::from_secs(3), "Fixture sync delay exceeds bound");
        locked(&self.state).controls.sync_delay = Some(delay);
        Ok(())
    }

    pub fn set_sync_unavailable(&self, unavailable: bool) {
        locked(&self.state).controls.sync_unavailable = unavailable;
    }

    /// Simulate a final expired session independently of a temporary homeserver outage.
    pub fn set_sync_unauthorized(&self, unauthorized: bool) {
        locked(&self.state).controls.sync_unauthorized = unauthorized;
    }

    /// After the initial response, send empty incremental updates for a truly unchanged account.
    pub fn set_incremental_sync(&self, incremental: bool) {
        locked(&self.state).controls.incremental_sync = incremental;
    }

    /// Opt in to retaining authenticated public device-key uploads and serving coherent key
    /// queries. Default false preserves the existing account/smoke fixture responses. Enable
    /// before signing in; neither this control nor the uploaded public keys enter snapshots.
    pub fn set_coherent_device_keys(&self, enabled: bool) {
        locked(&self.state).controls.coherent_device_keys = enabled;
    }

    /// Deliver one bounded room timeline batch on the next successful incremental sync.
    /// Only explicit callers enable scripted updates; existing fixtures retain their behavior.
    /// An outage leaves these queued, so reconnect tests cannot lose their controlled events.
    pub fn queue_room_timeline(&self, id: &str, events: Vec<Value>, limited: bool) -> Result<()> {
        check_room_events(&events, 512)?;
        let mut inner = locked(&self.state);
        anyhow::ensure!(inner.options.rooms.contains_key(id), "Unknown fixture room ID");
        anyhow::ensure!(
            inner.controls.timeline_updates.len() < 32,
            "Too many queued timeline updates"
        );
        inner.controls.incremental_sync = true;
        inner.controls.timeline_updates.push_back((id.to_owned(), events, limited));
        Ok(())
    }

    /// Bounded, newest-first older events, served in requested pages by /messages.
    pub fn set_room_history(&self, id: &str, events: Vec<Value>) -> Result<()> {
        check_room_events(&events, 512)?;
        let mut inner = locked(&self.state);
        anyhow::ensure!(inner.options.rooms.contains_key(id), "Unknown fixture room ID");
        inner.controls.room_history.insert(id.to_owned(), events);
        Ok(())
    }

    pub fn set_upload_limit(&self, limit: u64) {
        locked(&self.state).options.upload_limit = limit;
    }

    pub fn set_reject_uploads(&self, reject: bool) {
        locked(&self.state).options.reject_uploads = reject;
    }

    pub fn set_upload_gate(&self, gate: Option<Gate>) {
        locked(&self.state).controls.upload_gate = gate;
    }

    pub fn set_message_gate(&self, gate: Option<Gate>) {
        locked(&self.state).controls.message_gate = gate;
    }

    /// Hold context responses while unrelated sync requests continue normally.
    pub fn set_context_gate(&self, gate: Option<Gate>) {
        locked(&self.state).controls.context_gate = gate;
    }

    /// Hold authorized history requests independently of the SDK's chosen endpoint.
    pub fn set_history_gate(&self, gate: Option<Gate>) {
        locked(&self.state).controls.history_gate = gate;
    }

    pub fn set_upload_read_delay(&self, delay: Duration) {
        locked(&self.state).controls.upload_read_delay = delay;
    }

    pub fn set_upload_read_chunk(&self, bytes: usize) {
        locked(&self.state).controls.upload_read_chunk = bytes.clamp(1, 1024 * 1024);
    }
}

impl Drop for MatrixFixture {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

async fn read_body(body: Body, shared: &Shared, upload: bool, length: u64) -> Result<Vec<u8>> {
    anyhow::ensure!(length <= MAX_BODY, "fixture request exceeds its bounded body limit");
    let (delay, chunk, progress) = {
        let mut inner = locked(shared);
        let delay = if upload {
            inner.controls.upload_read_delay
        } else {
            Duration::ZERO
        };
        let progress = if upload && !delay.is_zero() {
            let index = inner.snapshot.upload_reads.len();
            inner.snapshot.upload_reads.push(UploadRead {
                total: length,
                received: 0,
                done: false,
            });
            Some(index)
        } else {
            None
        };
        (delay, inner.controls.upload_read_chunk, progress)
    };
    let mut stream = body.into_data_stream();
    let mut bytes = Vec::with_capacity(length.min(1024 * 1024) as usize);
    while let Some(frame) = stream.next().await {
        let frame = frame?;
        anyhow::ensure!(
            (bytes.len() as u64) + frame.len() as u64 <= MAX_BODY,
            "fixture request exceeds its bounded body limit"
        );
        for part in frame.chunks(chunk) {
            bytes.extend_from_slice(part);
            if let Some(index) = progress {
                locked(shared).snapshot.upload_reads[index].received = bytes.len() as u64;
            }
            if !delay.is_zero() {
                sleep(delay).await;
            }
        }
    }
    if let Some(index) = progress {
        locked(shared).snapshot.upload_reads[index].done = true;
    }
    Ok(bytes)
}

fn json_response(status: StatusCode, value: &Value) -> Response {
    (
        status,
        [
            (header::CONTENT_TYPE, "application/json"),
            (header::CONNECTION, "close"),
        ],
        value.to_string(),
    )
        .into_response()
}

fn unknown_token() -> Value {
    json!({"errcode":"M_UNKNOWN_TOKEN","error":"Synthetic session revoked"})
}

fn timestamp() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

fn sync_snapshot(inner: &mut Inner, user: &str) -> Value {
    inner.snapshot.sequence += 1;
    let sequence = inner.snapshot.sequence;
    let name = user.trim_start_matches('@').split(':').next().unwrap_or("alice");
    let display_name = name
        .chars()
        .enumerate()
        .map(|(index, letter)| {
            if index == 0 {
                letter.to_uppercase().collect::<String>()
            } else {
                letter.to_string()
            }
        })
        .collect::<String>();
    let event = |kind: &str, content: Value, key: Option<&str>| {
        let mut event = json!({"type":kind,"content":content,"sender":user,
            "event_id":format!("${name}-{kind}"),"origin_server_ts":1_700_000_000_000u64});
        if let Some(key) = key {
            event["state_key"] = key.into();
        }
        event
    };
    let state = vec![
        event("m.room.create", json!({"creator":user,"room_version":"10"}), Some("")),
        event("m.room.name", json!({"name":format!("Mock {display_name}")}), Some("")),
        event("m.room.member", json!({"membership":"join","displayname":display_name}), Some(user)),
    ];
    let mut timeline = vec![event(
        "m.room.message",
        json!({"msgtype":"m.text","body":format!("Local conversation for {name}")}),
        None,
    )];
    for (index, content) in inner.options.extra_messages.iter().enumerate() {
        let mut extra = event("m.room.message", content.clone(), None);
        extra["event_id"] = format!("${name}-extra-{index}").into();
        timeline.push(extra);
    }
    if inner.options.echo_sent_messages {
        for sent in inner.snapshot.message_contents.iter().filter(|sent| sent.sender == user) {
            timeline.push(json!({"type":"m.room.message","content":sent.content,"sender":user,
                "event_id":sent.event_id,"origin_server_ts":sent.timestamp,
                "unsigned":{"transaction_id":sent.transaction_id}}));
        }
    }
    let account_data = if inner.options.recovery {
        vec![
            json!({"type":"m.secret_storage.default_key","content":{"key":"fixture-recovery-key"}}),
        ]
    } else {
        Vec::new()
    };
    let mut response = json!({"next_batch":format!("s{sequence}"),"rooms":{"join":{format!("!{name}:example.invalid"):{
        "state":{"events":state},"timeline":{"events":timeline,"limited":false,"prev_batch":"t0"},
        "summary":{"m.joined_member_count":1},"unread_notifications":{"notification_count":0,"highlight_count":0}}}},
        "account_data":{"events":account_data},"to_device":{"events":[]},
        "device_lists":{"changed":[],"left":[]},"device_one_time_keys_count":{"signed_curve25519":50}});
    if !inner.options.rooms.is_empty() {
        let joined = inner
            .options
            .rooms
            .iter()
            .map(|(id, room)| {
                let members = room
                    .state
                    .iter()
                    .filter(|event| {
                        event["type"] == "m.room.member" && event["content"]["membership"] == "join"
                    })
                    .count();
                (
                    id.clone(),
                    json!({
                        "state":{"events":room.state},
                        "timeline":{"events":room.timeline,"limited":false,"prev_batch":"t0"},
                        "ephemeral":{"events":room.ephemeral},
                        "summary":{"m.joined_member_count":members},
                        "unread_notifications":{"notification_count":0,"highlight_count":0}
                    }),
                )
            })
            .collect::<serde_json::Map<_, _>>();
        response["rooms"]["join"] = Value::Object(joined);
    }
    if let Some(rooms) = response["rooms"]["join"].as_object() {
        for (room, value) in rooms {
            if let Some(events) = value["timeline"]["events"].as_array() {
                window::record(inner, room, events);
            }
        }
    }
    response
}

async fn respond(State(shared): State<Shared>, request: Request) -> Response {
    let method = request.method().as_str().to_owned();
    let path = request.uri().path().to_owned();
    let decoded_path = percent_decode_str(&path).decode_utf8_lossy().into_owned();
    let query: BTreeMap<String, String> =
        url::form_urlencoded::parse(request.uri().query().unwrap_or("").as_bytes())
            .into_owned()
            .collect();
    let room_id = decoded_path
        .split("/rooms/")
        .nth(1)
        .and_then(|suffix| suffix.split('/').next());
    let headers = request.headers().clone();
    let length = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .unwrap_or("")
        .strip_prefix("Bearer ")
        .unwrap_or("")
        .to_owned();
    let upload = path.ends_with("/upload") && path.contains("/media/");
    let body = match timeout(BODY_TIMEOUT, read_body(request.into_body(), &shared, upload, length))
        .await
    {
        Ok(Ok(body)) => body,
        _ => {
            return json_response(
                StatusCode::REQUEST_TIMEOUT,
                &json!({"errcode":"M_UNKNOWN","error":"Synthetic request body exceeded fixture bounds"}),
            );
        },
    };
    let payload: Value = serde_json::from_slice(&body).unwrap_or_else(|_| json!({}));
    let sync_request = path.ends_with("/sync");
    let (sync_unavailable, sync_unauthorized, incremental_sync) = if sync_request {
        let (delay, unavailable, unauthorized, incremental) = {
            let inner = locked(&shared);
            (
                inner.controls.sync_delay.unwrap_or_else(|| {
                    if query.contains_key("since") {
                        Duration::from_millis(200)
                    } else {
                        Duration::ZERO
                    }
                }),
                inner.controls.sync_unavailable,
                inner.controls.sync_unauthorized,
                inner.controls.incremental_sync,
            )
        };
        sleep(delay).await;
        (unavailable, unauthorized, incremental && query.contains_key("since"))
    } else {
        (false, false, false)
    };
    let (user, authorized) = {
        let inner = locked(&shared);
        (
            inner
                .tokens
                .get(&token)
                .cloned()
                .unwrap_or_else(|| "@alice:example.invalid".into()),
            inner.tokens.contains_key(&token),
        )
    };
    let is_history = decoded_path.contains("/context/") || path.ends_with("/messages");
    if is_history {
        let gate = {
            let mut inner = locked(&shared);
            inner.snapshot.history_requests_started += 1;
            inner.controls.history_gate.clone()
        };
        if let Some(gate) = gate {
            gate.wait().await;
        }
    }
    if decoded_path.contains("/context/") {
        let gate = {
            let mut inner = locked(&shared);
            inner.snapshot.context_requests_started += 1;
            inner.controls.context_gate.clone()
        };
        if let Some(gate) = gate {
            gate.wait().await;
        }
    }
    if method != "GET" &&
        [
            "/account_data/m.secret_storage.",
            "/room_keys/version",
            "/keys/device_signing/upload",
        ]
        .iter()
        .any(|part| decoded_path.contains(part))
    {
        locked(&shared)
            .snapshot
            .sensitive_writes
            .push((method.clone(), path.clone()));
    }
    let mut status = StatusCode::OK;
    let mut result = json!({});
    let mut media_reply = None;
    if path.contains("/media/download/") ||
        path.contains("/media/v3/download/") ||
        path.contains("/media/thumbnail/") ||
        path.contains("/media/v3/thumbnail/")
    {
        let id = decoded_path.rsplit('/').next().unwrap_or_default();
        let mut inner = locked(&shared);
        if let Some(mut media) = inner.options.media.get(id).cloned() {
            inner
                .snapshot
                .media_requests
                .entry(id.to_owned())
                .or_default()
                .push(authorized);
            if inner.controls.media_unavailable || inner.options.unavailable_media.contains(id) {
                status = StatusCode::NOT_FOUND;
                result = json!({"errcode":"M_NOT_FOUND","error":"Fixture media is unavailable"});
            } else {
                if let Some(bytes) = inner.controls.corrupt_media.remove(id) {
                    media.bytes = bytes;
                }
                media_reply = Some(media);
            }
            if id.starts_with("receipt-avatar-") || path.contains("/thumbnail/") {
                inner.snapshot.avatar_requests.push(AvatarRequest {
                    id: id.to_owned(),
                    authorized,
                    route: if path.contains("/thumbnail/") {
                        "thumbnail".into()
                    } else {
                        "download".into()
                    },
                    status: status.as_u16(),
                    width: query.get("width").and_then(|value| value.parse().ok()),
                    height: query.get("height").and_then(|value| value.parse().ok()),
                    method: query.get("method").cloned(),
                });
            }
        }
    } else if path.ends_with("/config") && path.contains("/media/") {
        let mut inner = locked(&shared);
        inner.snapshot.media_configs.push((path.clone(), authorized));
        result = json!({"m.upload.size":inner.options.upload_limit});
    } else if upload {
        let (rejected, gate, index) = {
            let mut inner = locked(&shared);
            let rejected = inner.options.reject_uploads;
            inner.snapshot.uploads.push(UploadAttempt {
                authorized,
                size: length,
                filename: query.get("filename").cloned(),
                rejected,
            });
            (rejected, inner.controls.upload_gate.clone(), inner.snapshot.uploads.len())
        };
        if let Some(gate) = gate {
            gate.wait().await;
        }
        if rejected {
            status = StatusCode::PAYLOAD_TOO_LARGE;
            result = json!({"errcode":"M_TOO_LARGE","error":"Synthetic attachment too large."});
        } else {
            let id = format!("fixture-upload-{index}");
            let content_type = headers
                .get(header::CONTENT_TYPE)
                .and_then(|value| value.to_str().ok())
                .unwrap_or("application/octet-stream")
                .to_owned();
            let mut inner = locked(&shared);
            inner.options.media.insert(id.clone(), Media { content_type, bytes: body });
            inner.snapshot.media_requests.insert(id.clone(), Vec::new());
            result = json!({"content_uri":format!("mxc://example.invalid/{id}")});
        }
    } else if path.contains("/send/m.room.message/") && method == "PUT" {
        let gate = {
            let mut inner = locked(&shared);
            inner.snapshot.message_requests.push(MessageRequest {
                authorized,
                body: payload.get("body").and_then(Value::as_str).map(str::to_owned),
            });
            inner.controls.message_gate.clone()
        };
        if let Some(gate) = gate {
            gate.wait().await;
        }
        let mut inner = locked(&shared);
        inner.snapshot.message_sends.push(authorized);
        let event_id = format!("$fixture-sent-{}", inner.snapshot.message_sends.len());
        inner.snapshot.message_contents.push(SentMessage {
            sender: user.clone(),
            content: payload,
            event_id: event_id.clone(),
            transaction_id: decoded_path.rsplit('/').next().unwrap_or_default().to_owned(),
            timestamp: timestamp(),
        });
        result = json!({"event_id":event_id});
    } else if path.ends_with("/versions") {
        result = json!({"versions":["v1.11"],"unstable_features":{}});
    } else if path.ends_with("/login") && method == "POST" {
        let login_user = payload
            .pointer("/identifier/user")
            .and_then(Value::as_str)
            .unwrap_or("@alice:example.invalid")
            .to_owned();
        let login_token = format!("fixture-{login_user}");
        let mut inner = locked(&shared);
        inner.tokens.insert(login_token.clone(), login_user.clone());
        inner.snapshot.server_accounts.insert(login_user.clone());
        *inner.snapshot.logins.entry(login_user.clone()).or_default() += 1;
        result = json!({"user_id":login_user,"device_id":"SMOKEDEVICE","access_token":login_token});
    } else if path.ends_with("/login") {
        result = json!({"flows":[{"type":"m.login.password"}]});
    } else if path.ends_with("/account/deactivate") {
        let mut inner = locked(&shared);
        inner.snapshot.account_deactivations.push(user.clone());
        inner.snapshot.server_accounts.remove(&user);
    } else if path.ends_with("/logout") && method == "POST" {
        let mut inner = locked(&shared);
        if inner.controls.logout_failure {
            status = StatusCode::INTERNAL_SERVER_ERROR;
            result = json!({"errcode":"M_UNKNOWN","error":"Synthetic logout failed"});
        } else {
            inner.snapshot.logouts.push(user.clone());
            inner.tokens.remove(&token);
        }
    } else if path.ends_with("/account/whoami") {
        if authorized {
            result = json!({"user_id":user,"device_id":"SMOKEDEVICE"});
        } else {
            status = StatusCode::UNAUTHORIZED;
            result = unknown_token();
        }
    } else if path.ends_with("/capabilities") {
        result = json!({"capabilities":{}});
    } else if path.ends_with("/sync") {
        if sync_unauthorized {
            status = StatusCode::UNAUTHORIZED;
            result = json!({"errcode":"M_UNKNOWN_TOKEN", "soft_logout":true,
                "error":"Controlled synthetic expired session"});
        } else if sync_unavailable {
            status = StatusCode::SERVICE_UNAVAILABLE;
            result = json!({"errcode":"M_UNKNOWN","error":"Controlled synthetic sync outage"});
        } else if incremental_sync {
            let mut inner = locked(&shared);
            inner.snapshot.sequence += 1;
            result = json!({"next_batch":format!("s{}",inner.snapshot.sequence),"rooms":{"join":{}},
                "to_device":{"events":[]},"device_lists":{"changed":[],"left":[]},
                "device_one_time_keys_count":{"signed_curve25519":50}});
            if let Some((room, events, limited)) = inner.controls.timeline_updates.pop_front() {
                inner.snapshot.timeline_updates_served += 1;
                window::record(&mut inner, &room, &events);
                result["rooms"]["join"][room] = json!({
                    "timeline":{"events":events,"limited":limited,"prev_batch":"t0"}
                });
            }
        } else {
            result = sync_snapshot(&mut locked(&shared), &user);
        }
    } else if path.ends_with("/keys/upload") {
        let mut inner = locked(&shared);
        let rejected = if !inner.controls.coherent_device_keys {
            None
        } else if !authorized {
            Some((StatusCode::UNAUTHORIZED, "M_UNKNOWN_TOKEN"))
        } else if method != "POST" {
            Some((StatusCode::METHOD_NOT_ALLOWED, "M_UNRECOGNIZED"))
        } else {
            store_public_device_keys(&mut inner, &user, &payload).err()
        };
        if let Some((rejected, kind)) = rejected {
            status = rejected;
            result = json!({"errcode":kind,"error":"Synthetic public device-key upload rejected"});
        } else {
            result = json!({"one_time_key_counts":{"signed_curve25519":50}});
        }
    } else if path.ends_with("/keys/query") {
        let inner = locked(&shared);
        if !inner.controls.coherent_device_keys {
            result = json!({"device_keys":{},"failures":{}});
        } else if !authorized {
            status = StatusCode::UNAUTHORIZED;
            result = unknown_token();
        } else if method != "POST" {
            status = StatusCode::METHOD_NOT_ALLOWED;
            result = json!({"errcode":"M_UNRECOGNIZED","error":"Public device-key queries require POST"});
        } else if let Some(response) = public_device_key_query(&inner, &payload) {
            result = response;
        } else {
            status = StatusCode::BAD_REQUEST;
            result = json!({"errcode":"M_BAD_JSON","error":"Synthetic public device-key query rejected"});
        }
    } else if path.ends_with("/keys/claim") {
        result = json!({"one_time_keys":{},"failures":{}});
    } else if path.ends_with("/filter") {
        result = json!({"filter_id":"0"});
    } else if path.ends_with("/joined_members") {
        let inner = locked(&shared);
        if let Some(room) = room_id.and_then(|id| inner.options.rooms.get(id)) {
            let joined = room_members(room)
                .iter()
                .filter(|event| event["content"]["membership"] == "join")
                .filter_map(|event| {
                    let id = event["state_key"].as_str()?;
                    let mut member = serde_json::Map::new();
                    if let Some(name) = event["content"].get("displayname") {
                        member.insert("display_name".into(), name.clone());
                    }
                    if let Some(avatar) = event["content"].get("avatar_url") {
                        member.insert("avatar_url".into(), avatar.clone());
                    }
                    Some((id.to_owned(), Value::Object(member)))
                })
                .collect::<serde_json::Map<_, _>>();
            result = json!({"joined":joined});
        } else {
            result = json!({"joined":{&user:{"display_name":user.trim_start_matches('@').split(':').next().unwrap_or("alice")}}});
        }
    } else if path.ends_with("/members") {
        let inner = locked(&shared);
        result = json!({"chunk":room_id.and_then(|id| inner.options.rooms.get(id)).map(room_members).unwrap_or_default()});
    } else if method == "GET" && decoded_path.contains("/event/") {
        let inner = locked(&shared);
        let event = decoded_path.split("/event/").nth(1).unwrap_or_default();
        if let Some(value) = room_id.and_then(|room| reference::event(&inner, room, event)) {
            result = value;
        } else {
            status = StatusCode::NOT_FOUND;
            result = json!({"errcode":"M_NOT_FOUND","error":"Unknown synthetic event"});
        }
    } else if let Some(event) = decoded_path.split("/context/").nth(1) {
        let mut inner = locked(&shared);
        if let Some(context) =
            room_id.and_then(|room| window::context(&mut inner, room, event, &query))
        {
            result = context;
        } else {
            status = StatusCode::NOT_FOUND;
            result = json!({"errcode":"M_NOT_FOUND","error":"Unknown synthetic context event"});
        }
    } else if path.ends_with("/messages") &&
        query.get("from").is_some_and(|token| token.starts_with("window-"))
    {
        let mut inner = locked(&shared);
        result = room_id
            .and_then(|room| window::messages(&mut inner, room, &query))
            .unwrap_or_else(|| json!({"chunk":[]}));
    } else if decoded_path.contains("/relations/") && decoded_path.ends_with("/m.thread") {
        let mut inner = locked(&shared);
        let root = decoded_path
            .split("/relations/")
            .nth(1)
            .and_then(|value| value.split('/').next());
        result = room_id
            .zip(root)
            .map(|(room, root)| window::thread(&mut inner, room, root, &query))
            .unwrap_or_else(|| json!({"chunk":[]}));
    } else if path.ends_with("/messages") {
        let mut inner = locked(&shared);
        if let Some(history) = room_id.and_then(|id| inner.controls.room_history.get(id)) {
            let start = query.get("from").map(String::as_str).unwrap_or("t0");
            let offset = start
                .strip_prefix("baseline-history-")
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(0)
                .min(history.len());
            let limit = query
                .get("limit")
                .and_then(|value| value.parse::<usize>().ok())
                .unwrap_or(50)
                .clamp(1, 512);
            let end = offset.saturating_add(limit).min(history.len());
            let served = history[offset..end].to_vec();
            result = json!({"start":start,"end":(end < history.len()).then(||format!("baseline-history-{end}")),
                "chunk":served});
            inner.snapshot.history_events_served += end - offset;
            if let Some(room) = room_id {
                window::record_history_served(&mut inner, room, &served, false);
            }
        } else {
            result = json!({"start":"t0","end":"t0","chunk":[]});
        }
    } else if decoded_path.trim_end_matches('/').ends_with("/state/m.room.encryption") {
        status = StatusCode::NOT_FOUND;
        result = json!({"errcode":"M_NOT_FOUND","error":"Synthetic room is not encrypted"});
    } else if method == "GET" &&
        locked(&shared).options.recovery &&
        path.ends_with("/account_data/m.secret_storage.default_key")
    {
        result = json!({"key":"fixture-recovery-key"});
    } else if method == "GET" &&
        locked(&shared).options.recovery &&
        path.ends_with("/account_data/m.secret_storage.key.fixture-recovery-key")
    {
        locked(&shared).snapshot.recovery_fetches += 1;
        result = json!({"algorithm":"m.secret_storage.v1.aes-hmac-sha2","iv":"AAAAAAAAAAAAAAAAAAAAAA","mac":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"});
    } else if method == "GET" && (path.contains("/account_data/") || path.contains("/room_keys/")) {
        status = StatusCode::NOT_FOUND;
        result = json!({"errcode":"M_NOT_FOUND","error":"No fixture data"});
    }
    {
        let mut inner = locked(&shared);
        inner.snapshot.requests.push(HttpRequest {
            method: method.clone(),
            path: path.clone(),
            authorized,
            status: status.as_u16(),
        });
        if method == "POST" &&
            (decoded_path.contains("/receipt/") || decoded_path.ends_with("/read_markers"))
        {
            inner.snapshot.receipt_posts.push(HttpRequest {
                method: method.clone(),
                path: path.clone(),
                authorized,
                status: status.as_u16(),
            });
        }
        if path.contains("/media/") || path.contains("/state/") {
            let response_keys = if media_reply.is_some() {
                vec!["binary".into()]
            } else {
                result
                    .as_object()
                    .map(|object| object.keys().cloned().collect())
                    .unwrap_or_default()
            };
            inner.snapshot.media_transactions.push(MediaTransaction {
                method,
                path,
                status: status.as_u16(),
                response_keys,
            });
        }
    }
    if is_history {
        locked(&shared).snapshot.history_requests_completed += 1;
    }
    if let Some(media) = media_reply {
        let mut headers = HeaderMap::new();
        if let Ok(content_type) = media.content_type.parse() {
            headers.insert(header::CONTENT_TYPE, content_type);
        }
        headers.insert(header::CONNECTION, "close".parse().unwrap());
        (status, headers, media.bytes).into_response()
    } else {
        json_response(status, &result)
    }
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::TcpStream;
    use std::time::Instant;

    use super::*;

    #[test]
    fn held_history_does_not_block_sync_and_completion_follows_release() {
        let server = MatrixFixture::start(MatrixOptions::default()).unwrap();
        server.set_sync_delay(Duration::ZERO).unwrap();
        let gate = Gate::closed();
        server.set_history_gate(Some(gate.clone()));
        let url = server.url().to_owned();
        let pending = std::thread::spawn(move || {
            request(
                &url,
                "GET",
                "/_matrix/client/v3/rooms/!fixture:example.invalid/messages?dir=b",
                "",
                b"",
            )
            .unwrap()
        });
        let until = Instant::now() + Duration::from_secs(3);
        while server.snapshot().history_requests_started == 0 && Instant::now() < until {
            std::thread::yield_now();
        }
        assert_eq!(server.snapshot().history_requests_started, 1);
        assert_eq!(server.snapshot().history_requests_completed, 0);
        let sync = request(server.url(), "GET", "/_matrix/client/v3/sync", "", b"").unwrap();
        assert_eq!(sync.status, 200);
        assert_eq!(server.snapshot().history_requests_completed, 0);
        gate.release();
        assert_eq!(pending.join().unwrap().status, 200);
        assert_eq!(server.snapshot().history_requests_completed, 1);
    }

    #[test]
    fn scripted_timeline_batches_survive_outage_and_are_consumed_once() {
        let room = "!timeline:example.invalid";
        let server = MatrixFixture::start(MatrixOptions {
            rooms: BTreeMap::from([(room.into(), Room::default())]),
            ..Default::default()
        })
        .unwrap();
        server.set_sync_delay(Duration::ZERO).unwrap();
        let events = vec![json!({"type":"m.room.message","event_id":"$skewed",
            "sender":"@alice:example.invalid","origin_server_ts":1,
            "content":{"msgtype":"m.text","body":"Scripted fixture anchor"}})];
        server.queue_room_timeline(room, events.clone(), true).unwrap();
        assert!(
            server
                .queue_room_timeline("!unknown:example.invalid", vec![], false)
                .is_err()
        );
        assert!(server.queue_room_timeline(room, vec![json!({}); 513], false).is_err());
        // Initial sync must not consume a batch intended for an already subscribed timeline.
        let initial = request(server.url(), "GET", "/_matrix/client/v3/sync", "", b"").unwrap();
        assert!(
            initial.json()["rooms"]["join"][room]["timeline"]["events"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert_eq!(server.snapshot().timeline_updates_served, 0);
        server.set_sync_unavailable(true);
        let failed =
            request(server.url(), "GET", "/_matrix/client/v3/sync?since=s1", "", b"").unwrap();
        assert_eq!(failed.status, 503);
        assert_eq!(server.snapshot().timeline_updates_served, 0);
        server.set_sync_unavailable(false);
        let updated = request(server.url(), "GET", "/_matrix/client/v3/sync?since=s1", "", b"")
            .unwrap()
            .json();
        assert_eq!(updated["rooms"]["join"][room]["timeline"]["events"], json!(events));
        assert_eq!(updated["rooms"]["join"][room]["timeline"]["limited"], true);
        let empty = request(server.url(), "GET", "/_matrix/client/v3/sync?since=s2", "", b"")
            .unwrap()
            .json();
        assert_eq!(empty["rooms"]["join"], json!({}));
        assert_eq!(server.snapshot().timeline_updates_served, 1);
        for _ in 0..32 {
            server.queue_room_timeline(room, vec![], false).unwrap();
        }
        assert!(server.queue_room_timeline(room, vec![], false).is_err());
    }

    struct Reply {
        status: u16,
        body: Vec<u8>,
    }

    impl Reply {
        fn json(&self) -> Value {
            serde_json::from_slice(&self.body).unwrap()
        }
    }

    fn request(url: &str, method: &str, path: &str, token: &str, body: &[u8]) -> Result<Reply> {
        let address = url.strip_prefix("http://").context("not a local fixture URL")?;
        let mut stream = TcpStream::connect(address)?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        write!(
            stream,
            "{method} {path} HTTP/1.1\r\nHost: {address}\r\nConnection: close\r\nContent-Type: application/json\r\nContent-Length: {}\r\n",
            body.len()
        )?;
        if !token.is_empty() {
            write!(stream, "Authorization: Bearer {token}\r\n")?;
        }
        stream.write_all(b"\r\n")?;
        stream.write_all(body)?;
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes)?;
        let split = bytes
            .windows(4)
            .position(|part| part == b"\r\n\r\n")
            .context("fixture closed without a response")?;
        let status = std::str::from_utf8(&bytes[..split])?
            .split_whitespace()
            .nth(1)
            .context("missing HTTP status")?
            .parse()?;
        Ok(Reply { status, body: bytes[split + 4..].to_vec() })
    }

    fn login(server: &MatrixFixture) -> String {
        let token = server.token_for("@alice:example.invalid");
        let response = request(server.url(), "POST", "/_matrix/client/v3/login", "", br#"{"identifier":{"user":"@alice:example.invalid"},"password":"synthetic-never-logged"}"#).unwrap();
        assert_eq!(response.status, 200);
        assert!(response.json()["access_token"] == token);
        token
    }

    fn public_device_upload(user: &str, device: &str, marker: &str) -> Value {
        // An opaque public DeviceKeys message, including signatures. The fixture must echo
        // the posted object exactly; live SDK cases supply genuinely generated signed keys.
        json!({"device_keys":{
            "user_id":user,"device_id":device,
            "algorithms":["m.olm.v1.curve25519-aes-sha2","m.megolm.v1.aes-sha2"],
            "keys":{(format!("curve25519:{device}")):format!("public-curve-{marker}"),
                (format!("ed25519:{device}")):format!("public-ed-{marker}")},
            "signatures":{(user):{(format!("ed25519:{device}")):format!("public-signature-{marker}")}},
            "unsigned":{"device_display_name":"Synthetic public device"}
        }})
    }

    fn post_json(server: &MatrixFixture, path: &str, token: &str, value: &Value) -> Reply {
        request(server.url(), "POST", path, token, &serde_json::to_vec(value).unwrap()).unwrap()
    }

    #[test]
    fn coherent_device_keys_are_opt_in_preserve_public_uploads_and_filter_queries() {
        const ALICE: &str = "@alice:example.invalid";
        const BOB: &str = "@bob:example.invalid";
        let server = MatrixFixture::start(MatrixOptions::default()).unwrap();
        let alice = login(&server);
        let first = public_device_upload(ALICE, "FIRST", "first");
        let all_alice = json!({"device_keys":{(ALICE):[]}});
        assert_eq!(
            post_json(&server, "/_matrix/client/v3/keys/upload", &alice, &first).status,
            200
        );
        assert_eq!(
            post_json(&server, "/_matrix/client/v3/keys/query", &alice, &all_alice).json(),
            json!({"device_keys":{},"failures":{}}),
            "legacy fixtures must keep their original empty key-query response"
        );
        server.set_coherent_device_keys(true);
        assert_eq!(
            post_json(&server, "/_matrix/client/v3/keys/query", &alice, &all_alice).json(),
            json!({"device_keys":{(ALICE):{}},"failures":{}}),
            "uploads made before opting in must not have been retained"
        );
        let second = public_device_upload(ALICE, "SECOND", "second");
        for payload in [&first, &second] {
            let response = post_json(&server, "/_matrix/client/v3/keys/upload", &alice, payload);
            assert_eq!(response.status, 200);
            assert_eq!(response.json()["one_time_key_counts"]["signed_curve25519"], 50);
        }
        let bob_login = post_json(
            &server,
            "/_matrix/client/v3/login",
            "",
            &json!({
                "identifier":{"user":BOB},"password":"synthetic-never-logged"
            }),
        );
        assert_eq!(bob_login.status, 200);
        let bob = server.token_for(BOB);
        let third = public_device_upload(BOB, "THIRD", "third");
        assert_eq!(post_json(&server, "/_matrix/client/v3/keys/upload", &bob, &third).status, 200);
        let query = json!({"device_keys":{(ALICE):[],(BOB):[],"@no-devices:example.invalid":[]}});
        let expected = json!({"device_keys":{
            (ALICE):{"FIRST":first["device_keys"],"SECOND":second["device_keys"]},
            (BOB):{"THIRD":third["device_keys"]},"@no-devices:example.invalid":{}
        },"failures":{}});
        assert_eq!(
            post_json(&server, "/_matrix/client/v3/keys/query", &alice, &query).json(),
            expected
        );
        let selected = post_json(
            &server,
            "/_matrix/client/v3/keys/query",
            &alice,
            &json!({
                "device_keys":{(ALICE):["SECOND","UNKNOWN"],(BOB):["UNKNOWN"]}
            }),
        );
        assert_eq!(
            selected.json(),
            json!({"device_keys":{
            (ALICE):{"SECOND":second["device_keys"]},(BOB):{}
        },"failures":{}})
        );

        let otk_only = post_json(
            &server,
            "/_matrix/client/v3/keys/upload",
            &alice,
            &json!({
                "one_time_keys":{"signed_curve25519:fixture":{"key":"synthetic-unused-one-time-key"}}
            }),
        );
        assert_eq!(otk_only.status, 200);
        assert_eq!(otk_only.json()["one_time_key_counts"]["signed_curve25519"], 50);
        let forged = public_device_upload(BOB, "THIRD", "must-not-replace");
        assert_eq!(post_json(&server, "/_matrix/client/v3/keys/upload", "", &first).status, 401);
        assert_eq!(post_json(&server, "/_matrix/client/v3/keys/query", "", &query).status, 401);
        assert_eq!(
            post_json(&server, "/_matrix/client/v3/keys/upload", &alice, &forged).status,
            403
        );
        let mut non_public = first.clone();
        non_public["device_keys"]["private_key"] = "synthetic-rejected-private-field".into();
        assert_eq!(
            post_json(&server, "/_matrix/client/v3/keys/upload", &alice, &non_public).status,
            400
        );
        assert_eq!(
            post_json(&server, "/_matrix/client/v3/keys/query", &alice, &query).json(),
            expected
        );
        server.set_coherent_device_keys(false);
        assert_eq!(
            post_json(&server, "/_matrix/client/v3/keys/query", &alice, &query).json(),
            json!({"device_keys":{},"failures":{}})
        );
    }

    #[test]
    fn coherent_device_key_capacity_and_size_rejections_preserve_existing_entries() {
        const ALICE: &str = "@alice:example.invalid";
        let server = MatrixFixture::start(MatrixOptions::default()).unwrap();
        server.set_coherent_device_keys(true);
        let token = login(&server);
        for index in 0..16 {
            let device = public_device_upload(ALICE, &format!("DEVICE{index}"), "stored");
            assert_eq!(
                post_json(&server, "/_matrix/client/v3/keys/upload", &token, &device).status,
                200
            );
        }
        let query = json!({"device_keys":{(ALICE):[]}});
        let original = post_json(&server, "/_matrix/client/v3/keys/query", &token, &query).json();
        assert_eq!(original["device_keys"][ALICE].as_object().unwrap().len(), 16);
        let excess = public_device_upload(ALICE, "EXCESS", "rejected");
        assert_eq!(
            post_json(&server, "/_matrix/client/v3/keys/upload", &token, &excess).status,
            400
        );
        let mut oversized = public_device_upload(ALICE, "DEVICE0", "must-not-replace");
        oversized["device_keys"]["unsigned"]["device_display_name"] = "x".repeat(64 * 1024).into();
        assert_eq!(
            post_json(&server, "/_matrix/client/v3/keys/upload", &token, &oversized).status,
            400
        );
        assert_eq!(
            post_json(&server, "/_matrix/client/v3/keys/query", &token, &query).json(),
            original
        );
    }

    fn wait_for(mut condition: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !condition() {
            assert!(Instant::now() < deadline, "fixture condition did not become true");
            thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn live_baseline_controls_preserve_initial_state_then_page_history_and_recover_sync() {
        let room_id = "!baseline:example.invalid";
        let server = MatrixFixture::start(MatrixOptions {
            rooms: BTreeMap::from([(room_id.into(), Room {
                timeline: vec![json!({"type":"m.room.message","event_id":"$current","content":{"body":"current"}})],
                ..Default::default()
            })]),
            ..Default::default()
        }).unwrap();
        let token = login(&server);
        server.set_sync_delay(Duration::ZERO).unwrap();
        assert!(server.set_sync_delay(Duration::from_secs(4)).is_err());
        server.set_incremental_sync(true);
        server
            .set_room_history(room_id, vec![
                json!({"event_id":"$older-1"}),
                json!({"event_id":"$older-2"}),
            ])
            .unwrap();
        let first = request(server.url(), "GET", "/_matrix/client/v3/sync", &token, b"")
            .unwrap()
            .json();
        assert_eq!(
            first["rooms"]["join"][room_id]["timeline"]["events"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        let unchanged =
            request(server.url(), "GET", "/_matrix/client/v3/sync?since=s1", &token, b"")
                .unwrap()
                .json();
        assert!(unchanged["rooms"]["join"].as_object().unwrap().is_empty());
        server.set_sync_unavailable(true);
        assert_eq!(
            request(server.url(), "GET", "/_matrix/client/v3/sync?since=s2", &token, b"")
                .unwrap()
                .status,
            503
        );
        server.set_sync_unavailable(false);
        assert_eq!(
            request(server.url(), "GET", "/_matrix/client/v3/sync?since=s2", &token, b"")
                .unwrap()
                .status,
            200
        );
        let first = request(
            server.url(),
            "GET",
            "/_matrix/client/v3/rooms/%21baseline%3Aexample.invalid/messages?from=t0&limit=1",
            &token,
            b"",
        )
        .unwrap()
        .json();
        assert_eq!(first["chunk"][0]["event_id"], "$older-1");
        assert_eq!(first["end"], "baseline-history-1");
        let last = request(server.url(),"GET","/_matrix/client/v3/rooms/%21baseline%3Aexample.invalid/messages?from=baseline-history-1&limit=1",&token,b"").unwrap().json();
        assert_eq!(last["chunk"][0]["event_id"], "$older-2");
        assert!(last["end"].is_null());
        assert_eq!(server.snapshot().history_events_served, 2);
        assert_eq!(server.snapshot().history_via_messages, 2);
        assert_eq!(server.snapshot().history_ids_served[room_id].len(), 2);
        assert!(
            server
                .snapshot()
                .requests
                .iter()
                .any(|request| request.path.ends_with("/sync") && request.status == 503)
        );
    }

    #[test]
    fn room_overrides_receipts_profiles_and_avatar_routes_share_coherent_http_state() {
        let room_id = "!receipts:example.invalid";
        let bob = "@bob:example.invalid";
        let members = vec![json!({"type":"m.room.member","state_key":bob,
            "sender":"@alice:example.invalid","event_id":"$member-bob","origin_server_ts":1,
            "content":{"membership":"join","displayname":"Bob Baker","avatar_url":"mxc://example.invalid/receipt-avatar-bob"}})];
        let initial = json!({"type":"m.receipt","content":{"$one":{"m.read":{bob:{"ts":2,"thread_id":"main"}}}}});
        let server = MatrixFixture::start(MatrixOptions {
            rooms:BTreeMap::from([
                (room_id.into(),Room {
                    state:members.clone(),
                    timeline:vec![json!({"type":"m.room.message","event_id":"$one","sender":"@alice:example.invalid","origin_server_ts":1,"content":{"msgtype":"m.text","body":"First anchor"}})],
                    ephemeral:vec![initial.clone()],
                }),
                ("!space:example.invalid".into(),Room {state:vec![json!({"type":"m.room.create","state_key":"","content":{"type":"m.space"}})],..Default::default()}),
            ]),
            media:BTreeMap::from([
                ("receipt-avatar-bob".into(),Media {content_type:"image/png".into(),bytes:b"Bob PNG bytes".to_vec()}),
                ("receipt-avatar-carol".into(),Media {content_type:"image/png".into(),bytes:vec![]}),
            ]),
            unavailable_media:BTreeSet::from(["receipt-avatar-carol".into()]),
            ..Default::default()
        }).unwrap();
        let token = login(&server);
        let sync = request(server.url(), "GET", "/_matrix/client/v3/sync", &token, b"")
            .unwrap()
            .json();
        let room = &sync["rooms"]["join"][room_id];
        assert_eq!(sync["rooms"]["join"].as_object().unwrap().len(), 2);
        assert_eq!(room["summary"]["m.joined_member_count"], 1);
        assert_eq!(room["state"]["events"], json!(members));
        assert_eq!(room["ephemeral"]["events"], json!([initial]));
        let members_path = "/_matrix/client/v3/rooms/%21receipts%3Aexample.invalid/members";
        let joined_path = "/_matrix/client/v3/rooms/%21receipts%3Aexample.invalid/joined_members";
        assert_eq!(
            request(server.url(), "GET", members_path, &token, b"").unwrap().json()["chunk"],
            json!(members)
        );
        let joined = request(server.url(), "GET", joined_path, &token, b"").unwrap().json();
        assert_eq!(joined["joined"][bob]["display_name"], "Bob Baker");
        assert_eq!(joined["joined"][bob]["avatar_url"], "mxc://example.invalid/receipt-avatar-bob");

        let moved = json!({"type":"m.receipt","content":{"$two":{"m.read":{bob:{"ts":3,"thread_id":"main"}}}}});
        server.set_room_ephemeral(room_id, vec![moved.clone()]).unwrap();
        let next = request(server.url(), "GET", "/_matrix/client/v3/sync?since=s1", &token, b"")
            .unwrap()
            .json();
        assert_eq!(next["rooms"]["join"][room_id]["ephemeral"]["events"], json!([moved]));
        assert_eq!(next["rooms"]["join"][room_id]["timeline"], room["timeline"]);
        let mut changed = members;
        changed[0]["content"] = json!({"membership":"join","displayname":"Bob Updated"});
        changed[0]["event_id"] = "$member-bob-updated".into();
        server.set_room_state(room_id, changed).unwrap();
        let updated = request(server.url(), "GET", joined_path, &token, b"").unwrap().json();
        assert_eq!(updated["joined"][bob]["display_name"], "Bob Updated");
        assert!(updated["joined"][bob].get("avatar_url").is_none());
        server.set_room_ephemeral(room_id, vec![]).unwrap();
        let stopped = request(server.url(), "GET", "/_matrix/client/v3/sync?since=s2", &token, b"")
            .unwrap()
            .json();
        assert_eq!(stopped["rooms"]["join"][room_id]["ephemeral"]["events"], json!([]));
        assert!(server.set_room_ephemeral("!missing:example.invalid", vec![]).is_err());
        assert!(server.set_room_ephemeral(room_id, vec![json!({}); 33]).is_err());

        let avatar = "/_matrix/client/v1/media/thumbnail/example.invalid/receipt-avatar-bob?width=64&height=64&method=crop";
        assert_eq!(
            request(server.url(), "GET", avatar, &token, b"").unwrap().body,
            b"Bob PNG bytes"
        );
        assert_eq!(request(server.url(),"GET","/_matrix/client/v1/media/thumbnail/example.invalid/receipt-avatar-carol?width=64&height=64&method=crop",&token,b"").unwrap().status,404);
        server.set_media_available("receipt-avatar-bob", false).unwrap();
        assert_eq!(request(server.url(), "GET", avatar, &token, b"").unwrap().status, 404);
        for path in [
            "/_matrix/client/v3/rooms/%21receipts%3Aexample.invalid/receipt/m.read/%24one",
            "/_matrix/client/v3/rooms/%21receipts%3Aexample.invalid/read_markers",
        ] {
            assert_eq!(request(server.url(), "POST", path, &token, b"{}").unwrap().status, 200);
        }
        let snapshot = server.snapshot();
        assert_eq!(snapshot.avatar_requests.len(), 3);
        assert!(snapshot.avatar_requests.iter().all(|item| {
            item.authorized &&
                item.route == "thumbnail" &&
                item.width == Some(64) &&
                item.height == Some(64) &&
                item.method.as_deref() == Some("crop")
        }));
        assert_eq!(snapshot.avatar_requests.iter().map(|item| item.status).collect::<Vec<_>>(), [
            200, 404, 404
        ]);
        assert_eq!(snapshot.media_requests["receipt-avatar-bob"], [true, true]);
        assert_eq!(snapshot.receipt_posts.len(), 2);
        assert!(snapshot.receipt_posts.iter().all(|request| {
            request.authorized && request.method == "POST" && request.status == 200
        }));
    }

    #[test]
    fn corrupt_media_is_one_shot_and_disabled_downloads_still_record_real_attempts() {
        let server = MatrixFixture::start(MatrixOptions {
            media: BTreeMap::from([("fixture-png".into(), Media {
                content_type: "image/png".into(),
                bytes: b"original PNG bytes".to_vec(),
            })]),
            ..Default::default()
        })
        .unwrap();
        let token = login(&server);
        let path = "/_matrix/client/v1/media/download/example.invalid/fixture-png";
        assert!(server.corrupt_next_media("missing", vec![]).is_err());
        server
            .corrupt_next_media("fixture-png", b"corrupt PNG bytes".to_vec())
            .unwrap();
        let first = request(server.url(), "GET", path, &token, b"").unwrap();
        assert_eq!((first.status, first.body), (200, b"corrupt PNG bytes".to_vec()));
        let second = request(server.url(), "GET", path, &token, b"").unwrap();
        assert_eq!((second.status, second.body), (200, b"original PNG bytes".to_vec()));
        server.set_media_downloads_unavailable(true);
        let unavailable = request(server.url(), "GET", path, &token, b"").unwrap();
        assert_eq!(unavailable.status, 404);
        assert_eq!(unavailable.json()["errcode"], "M_NOT_FOUND");
        server.set_media_downloads_unavailable(false);
        assert_eq!(
            request(server.url(), "GET", path, "", b"").unwrap().body,
            b"original PNG bytes"
        );
        let snapshot = server.snapshot();
        assert_eq!(snapshot.media_requests["fixture-png"], [true, true, true, false]);
        assert_eq!(
            snapshot
                .media_transactions
                .iter()
                .map(|entry| entry.status)
                .collect::<Vec<_>>(),
            [200, 200, 404, 200]
        );
    }

    #[test]
    fn login_logout_recovery_and_sensitive_routes_keep_coherent_observations() {
        let server =
            MatrixFixture::start(MatrixOptions { recovery: true, ..Default::default() }).unwrap();
        let token = login(&server);
        let who =
            request(server.url(), "GET", "/_matrix/client/v3/account/whoami", &token, b"").unwrap();
        assert_eq!(who.status, 200);
        assert_eq!(who.json()["user_id"], "@alice:example.invalid");
        let sync = request(server.url(), "GET", "/_matrix/client/v3/sync", &token, b"")
            .unwrap()
            .json();
        assert_eq!(
            sync["rooms"]["join"]["!alice:example.invalid"]["timeline"]["events"][0]["content"]["body"],
            "Local conversation for alice"
        );
        assert_eq!(sync["account_data"]["events"][0]["content"]["key"], "fixture-recovery-key");
        let key = request(
            server.url(),
            "GET",
            "/_matrix/client/v3/user/alice/account_data/m.secret_storage.key.fixture-recovery-key",
            &token,
            b"",
        )
        .unwrap()
        .json();
        assert_eq!(key["algorithm"], "m.secret_storage.v1.aes-hmac-sha2");
        for path in [
            "/_matrix/client/v3/user/alice/account_data/m.secret_storage.default_key",
            "/_matrix/client/v3/room_keys/version",
            "/_matrix/client/v3/keys/device_signing/upload",
        ] {
            assert_eq!(request(server.url(), "PUT", path, &token, b"{}").unwrap().status, 200);
        }
        let before = server.snapshot();
        assert_eq!(before.recovery_fetches, 1);
        assert_eq!(before.sensitive_writes.len(), 3);
        assert_eq!(before.logins.get("@alice:example.invalid"), Some(&1));
        assert!(format!("{before:?}").find("synthetic-never-logged").is_none());
        assert!(format!("{before:?}").find(&token).is_none());
        server.set_logout_failure(true);
        assert_eq!(
            request(server.url(), "POST", "/_matrix/client/v3/logout", &token, b"{}")
                .unwrap()
                .status,
            500
        );
        assert!(server.snapshot().logouts.is_empty());
        assert_eq!(server.tokens().len(), 1);
        server.set_logout_failure(false);
        assert_eq!(
            request(server.url(), "POST", "/_matrix/client/v3/logout", &token, b"{}")
                .unwrap()
                .status,
            200
        );
        assert_eq!(
            request(server.url(), "GET", "/_matrix/client/v3/account/whoami", &token, b"")
                .unwrap()
                .status,
            401
        );
        let snapshot = server.snapshot();
        assert_eq!(snapshot.logouts, ["@alice:example.invalid"]);
        assert!(snapshot.server_accounts.contains("@alice:example.invalid"));
        assert!(snapshot.account_deactivations.is_empty());
        assert!(server.tokens().is_empty());
    }

    #[test]
    fn rejected_upload_captures_its_response_and_later_upload_download_is_authenticated() {
        let server =
            MatrixFixture::start(MatrixOptions { reject_uploads: true, ..Default::default() })
                .unwrap();
        let token = login(&server);
        let gate = Gate::closed();
        server.set_upload_gate(Some(gate.clone()));
        let url = server.url().to_owned();
        let request_token = token.clone();
        let pending = thread::spawn(move || {
            request(
                &url,
                "POST",
                "/_matrix/media/v3/upload?filename=first%20fixture.bin",
                &request_token,
                b"first fixture",
            )
        });
        wait_for(|| server.snapshot().uploads.len() == 1);
        assert!(!pending.is_finished());
        assert_eq!(server.snapshot().uploads[0], UploadAttempt {
            authorized: true,
            size: 13,
            filename: Some("first fixture.bin".into()),
            rejected: true
        });
        server.set_reject_uploads(false);
        server.set_upload_gate(None);
        gate.release();
        assert_eq!(pending.join().unwrap().unwrap().status, 413);
        let uploaded = request(
            server.url(),
            "POST",
            "/_matrix/media/v3/upload?filename=accepted.bin",
            &token,
            b"accepted bytes",
        )
        .unwrap();
        assert_eq!(uploaded.status, 200);
        assert_eq!(uploaded.json()["content_uri"], "mxc://example.invalid/fixture-upload-2");
        let observed = server.uploaded_media("mxc://example.invalid/fixture-upload-2").unwrap();
        assert_eq!(observed.bytes, b"accepted bytes");
        assert_eq!(observed.content_type, "application/json");
        for uri in [
            "mxc://elsewhere.invalid/fixture-upload-2",
            "mxc://example.invalid/fixture-upload-1",
            "mxc://example.invalid/fixture-upload-2/../1",
            "mxc://example.invalid/video-original",
        ] {
            assert!(server.uploaded_media(uri).is_err());
        }
        let downloaded = request(
            server.url(),
            "GET",
            "/_matrix/client/v1/media/download/example.invalid/fixture-upload-2",
            &token,
            b"",
        )
        .unwrap();
        assert_eq!(downloaded.body, b"accepted bytes");
        assert_eq!(server.snapshot().media_requests["fixture-upload-2"], [true]);
        assert_eq!(
            server
                .snapshot()
                .uploads
                .iter()
                .map(|attempt| attempt.rejected)
                .collect::<Vec<_>>(),
            [true, false]
        );
    }

    #[test]
    fn gated_message_only_echoes_after_ack_with_its_exact_transaction_id() {
        let server =
            MatrixFixture::start(MatrixOptions { echo_sent_messages: true, ..Default::default() })
                .unwrap();
        let token = login(&server);
        let gate = Gate::closed();
        server.set_message_gate(Some(gate.clone()));
        let url = server.url().to_owned();
        let request_token = token.clone();
        let pending = thread::spawn(move || {
            request(
                &url,
                "PUT",
                "/_matrix/client/v3/rooms/room/send/m.room.message/transaction%2Bwith%3Asuffix",
                &request_token,
                br#"{"msgtype":"m.text","body":"held fixture message"}"#,
            )
        });
        wait_for(|| !server.snapshot().message_requests.is_empty());
        assert!(!pending.is_finished());
        assert!(server.snapshot().message_contents.is_empty());
        let before = request(server.url(), "GET", "/_matrix/client/v3/sync?since=s1", &token, b"")
            .unwrap()
            .json();
        assert_eq!(
            before["rooms"]["join"]["!alice:example.invalid"]["timeline"]["events"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        server.set_message_gate(None);
        gate.release();
        assert_eq!(pending.join().unwrap().unwrap().json()["event_id"], "$fixture-sent-1");
        let after = request(server.url(), "GET", "/_matrix/client/v3/sync?since=s2", &token, b"")
            .unwrap()
            .json();
        let event = &after["rooms"]["join"]["!alice:example.invalid"]["timeline"]["events"][1];
        assert_eq!(event["unsigned"]["transaction_id"], "transaction+with:suffix");
        assert_eq!(event["content"]["body"], "held fixture message");
        let snapshot = server.snapshot();
        assert_eq!(snapshot.message_contents.len(), 1);
        assert_eq!(snapshot.message_sends, [true]);
        assert_eq!(snapshot.message_requests[0].body.as_deref(), Some("held fixture message"));
        assert_eq!(snapshot.sequence, 2);
    }

    #[test]
    fn partial_upload_progress_reads_actual_body_and_drop_cancels_a_held_response() {
        let server = MatrixFixture::start(MatrixOptions::default()).unwrap();
        let token = login(&server);
        server.set_upload_read_delay(Duration::from_millis(10));
        server.set_upload_read_chunk(4096);
        server.set_upload_gate(Some(Gate::closed()));
        let url = server.url().to_owned();
        let pending = thread::spawn(move || {
            request(&url, "POST", "/_matrix/media/v3/upload", &token, &vec![b'P'; 256 * 1024])
        });
        wait_for(|| {
            server
                .snapshot()
                .upload_reads
                .first()
                .is_some_and(|read| read.received > 0 && read.received < read.total)
        });
        assert!(server.snapshot().uploads.is_empty());
        wait_for(|| server.snapshot().upload_reads[0].done);
        let read = server.snapshot().upload_reads[0].clone();
        assert_eq!(read.received, 256 * 1024);
        assert_eq!(read.total, read.received);
        assert!(!pending.is_finished());
        let start = Instant::now();
        drop(server);
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "fixture shutdown waited for a held response"
        );
        assert!(pending.join().unwrap().is_err());
    }
}
