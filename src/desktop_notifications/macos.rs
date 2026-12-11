//! A live owner connection to the native per-session notification broker.
use std::collections::HashMap;
use std::ffi::CStr;
use std::fs;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex as SyncMutex};
use std::time::{Duration, UNIX_EPOCH};

use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::net::unix::OwnedWriteHalf;
use tokio::process::Command;
use tokio::sync::{Mutex, oneshot};
use unicode_segmentation::UnicodeSegmentation;

use super::{NativeAdapter, NotificationId, NotificationPresentation, ResponseSink};
#[path = "macos_bundle.rs"]
mod bundle;

const FRAME_LIMIT: usize = super::MAX_FRAME_BYTES;
const RECORD_LIMIT: usize = 128;
const IO_TIMEOUT: Duration = Duration::from_secs(10);
const SHOW_TIMEOUT: Duration = Duration::from_secs(105);

#[derive(Default)]
struct Adapter {
    connection: Arc<Mutex<Option<Arc<Connection>>>>,
}

struct Entry {
    sink: ResponseSink,
    delivered: Option<oneshot::Sender<Result<(), String>>>,
}

struct Connection {
    writer: Mutex<OwnedWriteHalf>,
    records: SyncMutex<HashMap<NotificationId, Entry>>,
    reader: SyncMutex<Option<tokio::task::JoinHandle<()>>>,
    closed: AtomicBool,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Response {
    version: u8,
    op: String,
    id: Option<String>,
    code: Option<String>,
}

#[derive(Serialize)]
struct Show {
    version: u8,
    op: &'static str,
    id: String,
    summary: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    body: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sound: Option<String>,
    expires_at: u64,
}

fn json_cost(text: &str) -> usize {
    text.bytes()
        .map(|byte| {
            match byte {
                b'"' | b'\\' | b'\n' | b'\r' | b'\t' | 8 | 12 => 2,
                0..=31 => 6,
                _ => 1,
            }
        })
        .sum()
}

fn fit(text: &str, budget: usize, byte_limit: usize) -> String {
    let mut cost = 0;
    let mut end = 0;
    for grapheme in text.graphemes(true) {
        let size = json_cost(grapheme);
        if size > budget - cost || grapheme.len() > byte_limit - end {
            break;
        }
        cost += size;
        end += grapheme.len();
    }
    text[..end].to_owned()
}

fn show_frame(
    id: &NotificationId,
    presentation: NotificationPresentation,
) -> Result<Vec<u8>, String> {
    let mut show = Show {
        version: 2,
        op: "show",
        id: id.as_str().to_owned(),
        summary: String::new(),
        body: presentation.body.as_ref().map(|_| String::new()),
        sound: presentation.sound_hint.as_deref().map(|sound| fit(sound, 512, 128)),
        expires_at: presentation
            .expires_at
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "Invalid macOS notification expiry.")?
            .as_secs(),
    };
    let baseline = serde_json::to_vec(&show)
        .map_err(|_| "Could not encode notification metadata.")?
        .len();
    let remaining = FRAME_LIMIT
        .checked_sub(baseline)
        .ok_or("Notification metadata exceeds the native frame bound.")?;
    show.summary = fit(&presentation.summary, remaining.min(2048), 2048);
    let remaining = remaining - json_cost(&show.summary);
    if let Some(body) = presentation.body {
        show.body = Some(fit(&body, remaining, remaining));
    }
    let frame = serde_json::to_vec(&show).map_err(|_| "Could not encode macOS notification.")?;
    if frame.len() > FRAME_LIMIT {
        return Err("Notification exceeds the native frame bound.".into());
    }
    Ok(frame)
}

async fn write_frame(writer: &mut (impl AsyncWrite + Unpin), bytes: &[u8]) -> Result<(), String> {
    if bytes.is_empty() || bytes.len() > FRAME_LIMIT {
        return Err("Invalid native notification frame size.".into());
    }
    writer
        .write_all(&(bytes.len() as u32).to_be_bytes())
        .await
        .map_err(|_| "Notification broker write failed.")?;
    writer
        .write_all(bytes)
        .await
        .map_err(|_| "Notification broker write failed.".into())
}

async fn read_frame(reader: &mut (impl AsyncRead + Unpin)) -> Result<Response, String> {
    let length = reader.read_u32().await.map_err(|_| "Notification broker disconnected.")? as usize;
    if length == 0 || length > FRAME_LIMIT {
        return Err("Invalid notification broker frame size.".into());
    }
    let mut bytes = vec![0; length];
    reader
        .read_exact(&mut bytes)
        .await
        .map_err(|_| "Notification broker frame was interrupted.")?;
    let response: Response =
        serde_json::from_slice(&bytes).map_err(|_| "Invalid notification broker response.")?;
    if response.version != 2 {
        return Err(
            "Incompatible live macOS notification broker; restart Ode instances after upgrading."
                .into(),
        );
    }
    Ok(response)
}

fn socket_path() -> Result<PathBuf, String> {
    let mut bytes = vec![0u8; 4096];
    let length = unsafe {
        libc::confstr(libc::_CS_DARWIN_USER_TEMP_DIR, bytes.as_mut_ptr().cast(), bytes.len())
    };
    if length == 0 || length > bytes.len() {
        return Err("Could not locate macOS per-user runtime directory.".into());
    }
    let root = CStr::from_bytes_until_nul(&bytes)
        .map_err(|_| "Invalid macOS runtime directory.")?
        .to_str()
        .map_err(|_| "Invalid macOS runtime directory encoding.")?;
    let session = std::env::var("SECURITYSESSIONID")
        .ok()
        .filter(|value| {
            !value.is_empty() &&
                value.len() <= 16 &&
                value.bytes().all(|byte| byte.is_ascii_hexdigit())
        })
        .unwrap_or_else(|| "console".into());
    let directory = PathBuf::from(root)
        .join(format!("ode-notifications-{}-{session}", unsafe { libc::geteuid() }));
    fs::DirBuilder::new()
        .mode(0o700)
        .create(&directory)
        .or_else(|error| {
            if error.kind() == std::io::ErrorKind::AlreadyExists {
                Ok(())
            } else {
                Err(error)
            }
        })
        .map_err(|_| "Could not create notification broker directory.")?;
    let metadata = fs::symlink_metadata(&directory)
        .map_err(|_| "Could not inspect notification broker directory.")?;
    if !metadata.is_dir() ||
        metadata.file_type().is_symlink() ||
        metadata.uid() != unsafe { libc::geteuid() } ||
        metadata.mode() & 0o077 != 0
    {
        return Err("Unsafe notification broker directory.".into());
    }
    let path = directory.join("s");
    if path.as_os_str().len() >= 104 {
        return Err("Notification broker socket path exceeds the platform bound.".into());
    }
    if let Ok(metadata) = fs::symlink_metadata(&path) &&
        (!metadata.file_type().is_socket() || metadata.uid() != unsafe { libc::geteuid() })
    {
        return Err("Unsafe notification broker endpoint.".into());
    }
    Ok(path)
}

fn verify_peer(stream: &UnixStream) -> Result<(), String> {
    let mut uid = 0;
    let mut gid = 0;
    let status = unsafe { libc::getpeereid(stream.as_raw_fd(), &mut uid, &mut gid) };
    if status != 0 || uid != unsafe { libc::geteuid() } {
        return Err("Notification broker peer identity differs.".into());
    }
    Ok(())
}

async fn connect(path: &Path) -> Result<Arc<Connection>, String> {
    let mut stream = match UnixStream::connect(path).await {
        Ok(stream) => stream,
        Err(_) => {
            let executable = bundle::install().await?;
            let mut child = Command::new(executable)
                .arg("--broker")
                .arg(path)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|_| "Could not start macOS notification broker.")?;
            // The per-session service owns its lifetime: final owner disconnect
            // withdraws that owner's records and exits after the idle grace.
            tokio::spawn(async move {
                let _ = child.wait().await;
            });
            let deadline = tokio::time::Instant::now() + IO_TIMEOUT;
            loop {
                if let Ok(stream) = UnixStream::connect(path).await {
                    break stream;
                }
                if tokio::time::Instant::now() >= deadline {
                    return Err("macOS notification broker startup timed out.".into());
                }
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        },
    };
    verify_peer(&stream)?;
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|_| "Could not create notification owner identity.")?;
    let instance: String = random.iter().map(|byte| format!("{byte:02x}")).collect();
    let hello =
        serde_json::to_vec(&serde_json::json!({"version":2,"op":"hello","instance":instance}))
            .map_err(|_| "Could not encode notification owner identity.")?;
    tokio::time::timeout(IO_TIMEOUT, async {
        write_frame(&mut stream, &hello).await?;
        let ready = read_frame(&mut stream).await?;
        if ready.op != "ready" {
            return Err("Notification broker rejected owner handshake.".to_owned());
        }
        Ok(())
    })
    .await
    .map_err(|_| "Notification broker handshake timed out.")??;
    let (mut read, write) = stream.into_split();
    let connection = Arc::new(Connection {
        writer: Mutex::new(write),
        records: SyncMutex::new(HashMap::new()),
        reader: SyncMutex::new(None),
        closed: AtomicBool::new(false),
    });
    let weak = Arc::downgrade(&connection);
    let reader = tokio::spawn(async move {
        loop {
            let response = read_frame(&mut read).await;
            let Some(connection) = weak.upgrade() else {
                return;
            };
            match response {
                Ok(response) => connection.response(response),
                Err(_) => {
                    connection.fail();
                    return;
                },
            }
        }
    });
    *connection.reader.lock().unwrap() = Some(reader);
    Ok(connection)
}

impl Connection {
    fn fail(&self) {
        self.closed.store(true, Ordering::Release);
        let entries = std::mem::take(&mut *self.records.lock().unwrap());
        for (id, mut entry) in entries {
            if let Some(delivered) = entry.delivered.take() {
                let _ = delivered.send(Err("macOS notification broker disconnected.".into()));
            }
            entry.sink.failed(&id);
        }
    }

    fn response(&self, response: Response) {
        let Some(id) = response.id.as_deref().and_then(NotificationId::parse) else {
            self.fail();
            return;
        };
        match response.op.as_str() {
            "delivered" => {
                if let Some(entry) = self.records.lock().unwrap().get_mut(&id) &&
                    let Some(delivered) = entry.delivered.take()
                {
                    let _ = delivered.send(Ok(()));
                }
            },
            "activated" | "closed" | "failed" => {
                let entry = self.records.lock().unwrap().remove(&id);
                if let Some(mut entry) = entry {
                    if let Some(delivered) = entry.delivered.take() {
                        let _ = delivered.send(if response.op == "activated" {
                            Ok(())
                        } else {
                            Err(format!(
                                "macOS notification was not delivered: {}",
                                response
                                    .code
                                    .as_deref()
                                    .filter(|code| {
                                        code.len() <= 64 &&
                                            code.bytes().all(|byte| {
                                                byte.is_ascii_alphanumeric() || byte == b'_'
                                            })
                                    })
                                    .unwrap_or("closed")
                            ))
                        });
                    }
                    match response.op.as_str() {
                        "activated" => {
                            entry.sink.activate(&id, None);
                        },
                        "closed" => entry.sink.closed(&id),
                        _ => entry.sink.failed(&id),
                    }
                }
            },
            _ => self.fail(),
        }
    }

    async fn write(&self, frame: &[u8]) -> Result<(), String> {
        if self.closed.load(Ordering::Acquire) {
            return Err("Notification broker connection is closed.".into());
        }
        let result = tokio::time::timeout(IO_TIMEOUT, async {
            write_frame(&mut *self.writer.lock().await, frame).await
        })
        .await
        .unwrap_or_else(|_| Err("Notification broker write timed out.".to_owned()));
        if result.is_err() {
            self.fail();
        }
        result
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        if let Some(reader) = self.reader.get_mut().unwrap().take() {
            reader.abort();
        }
        self.fail();
    }
}

impl Adapter {
    async fn connection(&self) -> Result<Arc<Connection>, String> {
        let mut current = self.connection.lock().await;
        if let Some(connection) = current.as_ref() &&
            !connection.closed.load(Ordering::Acquire)
        {
            return Ok(connection.clone());
        }
        let path = socket_path()?;
        let connection = connect(&path).await?;
        *current = Some(connection.clone());
        Ok(connection)
    }
}

impl NativeAdapter for Adapter {
    fn show(
        &self,
        id: NotificationId,
        presentation: NotificationPresentation,
        sink: ResponseSink,
    ) -> BoxFuture<'static, Result<(), String>> {
        let state = self.connection.clone();
        Box::pin(async move {
            let adapter = Adapter { connection: state };
            let frame = show_frame(&id, presentation)?;
            let connection = adapter.connection().await?;
            let (tx, rx) = oneshot::channel();
            {
                let mut records = connection.records.lock().unwrap();
                if records.len() >= RECORD_LIMIT || records.contains_key(&id) {
                    return Err("macOS notification owner record limit reached.".into());
                }
                records.insert(id.clone(), Entry { sink, delivered: Some(tx) });
            }
            if let Err(error) = connection.write(&frame).await {
                connection.records.lock().unwrap().remove(&id);
                return Err(error);
            }
            match tokio::time::timeout(SHOW_TIMEOUT, rx).await {
                Ok(Ok(result)) => result,
                _ => {
                    connection.records.lock().unwrap().remove(&id);
                    let frame = serde_json::to_vec(
                        &serde_json::json!({"version":2,"op":"close","id":id.as_str()}),
                    )
                    .map_err(|_| "Could not encode notification closure.")?;
                    let _ = connection.write(&frame).await;
                    Err("macOS notification authorization or delivery timed out.".into())
                },
            }
        })
    }

    fn close(&self, id: NotificationId) -> BoxFuture<'static, Result<(), String>> {
        let state = self.connection.clone();
        Box::pin(async move {
            let connection = state.lock().await.clone();
            let Some(connection) = connection else {
                return Ok(());
            };
            connection.records.lock().unwrap().remove(&id);
            let frame =
                serde_json::to_vec(&serde_json::json!({"version":2,"op":"close","id":id.as_str()}))
                    .map_err(|_| "Could not encode notification closure.")?;
            connection.write(&frame).await
        })
    }

    fn shutdown(&self) -> BoxFuture<'static, Result<(), String>> {
        let state = self.connection.clone();
        Box::pin(async move {
            if let Some(connection) = state.lock().await.take() {
                let frame = br#"{"version":2,"op":"disconnect"}"#;
                let _ = connection.write(frame).await;
                let _ = tokio::time::timeout(
                    Duration::from_secs(2),
                    connection.writer.lock().await.shutdown(),
                )
                .await;
                if let Some(reader) = connection.reader.lock().unwrap().take() {
                    reader.abort();
                }
                connection.fail();
            }
            Ok(())
        })
    }
}

pub(super) fn adapter() -> Arc<dyn NativeAdapter> {
    Arc::new(Adapter::default())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn encoded_frame_budget_preserves_graphemes_and_metadata() {
        let id = NotificationId::parse("0123456789abcdef0123456789abcdef").unwrap();
        let presentation = NotificationPresentation {
            summary: "🙂".repeat(5000),
            body: Some("\u{0001}".repeat(20000)),
            sound_hint: None,
            expires_at: std::time::SystemTime::now() + Duration::from_secs(3600),
        };
        let frame = show_frame(&id, presentation).unwrap();
        assert!(frame.len() <= FRAME_LIMIT);
        let value: serde_json::Value = serde_json::from_slice(&frame).unwrap();
        assert_eq!(value["id"], id.as_str());
        assert_eq!(fit("👩‍💻x", 4, 4), "");
        assert_eq!(fit("a\u{301}b", 3, 3), "a\u{301}");
    }
    #[tokio::test]
    async fn framing_rejects_oversized_prefix_without_allocating_payload() {
        let (mut writer, mut reader) = tokio::io::duplex(8);
        writer.write_all(&((FRAME_LIMIT + 1) as u32).to_be_bytes()).await.unwrap();
        assert!(read_frame(&mut reader).await.is_err());
    }

    async fn hello(socket: &Path, instance: &str) -> UnixStream {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(5);
        let mut stream = loop {
            if let Ok(stream) = UnixStream::connect(socket).await {
                break stream;
            }
            assert!(tokio::time::Instant::now() < deadline, "protocol broker did not start");
            tokio::time::sleep(Duration::from_millis(20)).await;
        };
        verify_peer(&stream).unwrap();
        write_frame(
            &mut stream,
            &serde_json::to_vec(&serde_json::json!({"version":2,"op":"hello","instance":instance}))
                .unwrap(),
        )
        .await
        .unwrap();
        assert_eq!(read_frame(&mut stream).await.unwrap().op, "ready");
        stream
    }

    #[tokio::test]
    async fn native_protocol_broker_routes_same_token_by_owner_and_exits_after_disconnect() {
        let temporary = tempfile::tempdir().unwrap();
        let runtime = temporary.path().join("runtime");
        fs::DirBuilder::new().mode(0o700).create(&runtime).unwrap();
        let socket = runtime.join("s");
        let executable = bundle::test_install(&temporary.path().join("cache")).unwrap();
        let mut child = Command::new(executable)
            .arg("--broker-protocol-test")
            .arg(&socket)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let mut first = hello(&socket, "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa").await;
        let mut second = hello(&socket, "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb").await;
        let id = NotificationId::parse("0123456789abcdef0123456789abcdef").unwrap();
        for stream in [&mut first, &mut second] {
            let presentation = NotificationPresentation {
                summary: "Synthetic".into(),
                body: None,
                sound_hint: None,
                expires_at: std::time::SystemTime::now() + Duration::from_secs(3600),
            };
            write_frame(stream, &show_frame(&id, presentation).unwrap()).await.unwrap();
            assert_eq!(read_frame(stream).await.unwrap().op, "delivered");
        }
        let activate = serde_json::to_vec(
            &serde_json::json!({"version":2,"op":"test-activate","id":id.as_str()}),
        )
        .unwrap();
        write_frame(&mut first, &activate).await.unwrap();
        let response = read_frame(&mut first).await.unwrap();
        assert_eq!(response.op, "activated");
        assert_eq!(response.id.as_deref(), Some(id.as_str()));
        assert!(
            tokio::time::timeout(Duration::from_millis(100), read_frame(&mut second))
                .await
                .is_err()
        );
        // A duplicate close for a retired record is harmless and cannot close
        // the other owner's identical token.
        let close =
            serde_json::to_vec(&serde_json::json!({"version":2,"op":"close","id":id.as_str()}))
                .unwrap();
        write_frame(&mut first, &close).await.unwrap();
        write_frame(&mut second, &activate).await.unwrap();
        assert_eq!(read_frame(&mut second).await.unwrap().op, "activated");
        drop(first);
        drop(second);
        let status = tokio::time::timeout(Duration::from_secs(5), child.wait())
            .await
            .unwrap()
            .unwrap();
        assert!(status.success());
        assert!(!socket.exists());
    }
}
