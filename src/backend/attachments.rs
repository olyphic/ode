//! Explicit durable exports. Opening is separately requested and content/type gated.
use std::fmt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use futures::future::BoxFuture;
use matrix_sdk::Client;
use matrix_sdk::media::{MediaFormat, MediaRequestParameters};
use matrix_sdk::ruma::events::room::MediaSource;
use matrix_sdk::ruma::events::room::message::{GalleryItemType, MessageType};
use sha2::{Digest, Sha256};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::audio::Target;
use super::model::{BackendEvent, MediaKind};
use super::publish::{Publisher, deliver};
use crate::message::MessageEvent;

pub const MAX_BYTES: u64 = 256 * 1024 * 1024;

#[derive(Clone)]
pub struct Attachment {
    pub source: MediaSource,
    pub filename: String,
    pub mime: Option<String>,
    pub size: Option<u64>,
    pub kind: MediaKind,
    revision: [u8; 32],
}
impl fmt::Debug for Attachment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Attachment")
            .field("kind", &self.kind)
            .field("source", &"[redacted]")
            .finish_non_exhaustive()
    }
}
impl PartialEq for Attachment {
    fn eq(&self, other: &Self) -> bool {
        self.filename == other.filename &&
            self.mime == other.mime &&
            self.size == other.size &&
            self.kind == other.kind &&
            self.revision == other.revision &&
            matches!((serde_json::to_value(&self.source), serde_json::to_value(&other.source)), (Ok(a),Ok(b)) if a==b)
    }
}
impl Eq for Attachment {}

struct RevisionWriter(Sha256);
impl std::io::Write for RevisionWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn caption_revision(value: &impl serde::Serialize) -> [u8; 32] {
    let mut writer = RevisionWriter(Sha256::new());
    serde_json::to_writer(&mut writer, value).expect("typed attachment caption serialization");
    writer.0.finalize().into()
}

pub fn current(event: &MessageEvent, item: Option<usize>) -> Option<Attachment> {
    if let MessageEvent::Sticker(sticker) = event {
        if item.is_some() {
            return None;
        }
        return Some(Attachment {
            source: sticker.content.source.clone().into(),
            filename: sticker.content.body.clone(),
            mime: sticker.content.info.mimetype.clone(),
            size: sticker.content.info.size.map(u64::from),
            kind: MediaKind::Image,
            revision: Sha256::digest(sticker.content.body.as_bytes()).into(),
        });
    }
    macro_rules! project {
        ($content:expr,$kind:expr) => {{
            let content = $content;
            let info = content.info.as_deref();
            Some(Attachment {
                source: content.source.clone(),
                filename: content.filename().to_owned(),
                mime: info.and_then(|info| info.mimetype.clone()),
                size: info.and_then(|info| info.size).map(u64::from),
                kind: $kind,
                revision: caption_revision(&(&content.body, &content.filename, &content.formatted)),
            })
        }};
    }
    let content = event.msgtype()?;
    if let Some(index) = item {
        let MessageType::Gallery(gallery) = content else {
            return None;
        };
        match gallery.itemtypes.get(index)? {
            GalleryItemType::Audio(c) => project!(c, MediaKind::Audio),
            GalleryItemType::Video(c) => project!(c, MediaKind::Video),
            GalleryItemType::Image(c) => project!(c, MediaKind::Image),
            GalleryItemType::File(c) => project!(c, MediaKind::File),
            _ => None,
        }
    } else {
        match content {
            MessageType::Audio(c) => project!(c, MediaKind::Audio),
            MessageType::Video(c) => project!(c, MediaKind::Video),
            MessageType::Image(c) => project!(c, MediaKind::Image),
            MessageType::File(c) => project!(c, MediaKind::File),
            _ => None,
        }
    }
}

pub fn can_offer_open(attachment: &Attachment) -> bool {
    let extension = std::path::Path::new(&attachment.filename)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    matches!(
        extension.as_str(),
        "png" |
            "jpg" |
            "jpeg" |
            "gif" |
            "webp" |
            "wav" |
            "ogg" |
            "opus" |
            "mp3" |
            "flac" |
            "mp4" |
            "m4a" |
            "mov" |
            "webm" |
            "pdf" |
            "txt"
    )
}

fn eligible(attachment: &Attachment, filename: &std::path::Path, bytes: &[u8]) -> bool {
    let extension = filename
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    let accepted: &[&str] = match extension.as_str() {
        "png" if bytes.starts_with(b"\x89PNG\r\n\x1a\n") => &["image/png"],
        "jpg" | "jpeg" if bytes.starts_with(b"\xff\xd8\xff") => &["image/jpeg"],
        "gif" if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") => &["image/gif"],
        "webp" if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WEBP") => {
            &["image/webp"]
        },
        "wav" if bytes.starts_with(b"RIFF") && bytes.get(8..12) == Some(b"WAVE") => {
            &["audio/wav", "audio/x-wav", "audio/wave"]
        },
        "ogg" | "opus" if bytes.starts_with(b"OggS") => {
            &["audio/ogg", "audio/opus", "application/ogg", "video/ogg"]
        },
        "mp3"
            if bytes.starts_with(b"ID3") ||
                bytes.first() == Some(&0xff) &&
                    bytes.get(1).is_some_and(|b| b & 0xe0 == 0xe0) =>
        {
            &["audio/mpeg", "audio/mp3"]
        },
        "flac" if bytes.starts_with(b"fLaC") => &["audio/flac", "audio/x-flac"],
        "mp4" | "mov" | "m4a" if bytes.get(4..8) == Some(b"ftyp") => {
            &["video/mp4", "audio/mp4", "video/quicktime"]
        },
        "webm" if bytes.starts_with(b"\x1a\x45\xdf\xa3") => &["video/webm", "audio/webm"],
        "pdf" if bytes.starts_with(b"%PDF-") => &["application/pdf"],
        "txt"
            if bytes.len() <= 1024 * 1024 &&
                std::str::from_utf8(bytes).is_ok_and(|text| {
                    text.chars().all(|c| !c.is_control() || matches!(c, '\n' | '\r' | '\t'))
                }) =>
        {
            &["text/plain"]
        },
        _ => return false,
    };
    attachment.mime.as_deref().is_none_or(|mime| {
        mime == "application/octet-stream" ||
            accepted.contains(&mime.split(';').next().unwrap_or("").trim())
    })
}

pub type Validator = Arc<dyn Fn(Target, Attachment) -> BoxFuture<'static, bool> + Send + Sync>;
struct Request {
    target: Target,
    attachment: Attachment,
    open: bool,
    prepared: Option<Arc<super::video::VideoFile>>,
    video_owner: Option<u64>,
}
pub struct Service {
    tx: mpsc::Sender<Request>,
    task: JoinHandle<()>,
    cancelled: Arc<AtomicBool>,
}
impl Service {
    pub fn start(
        client: Client,
        directory: Option<PathBuf>,
        proxy: Publisher,
        validate: Validator,
    ) -> Self {
        let (tx, mut rx) = mpsc::channel::<Request>(4);
        let cancelled = Arc::new(AtomicBool::new(false));
        let worker_cancelled = cancelled.clone();
        let task = tokio::spawn(async move {
            while let Some(request) = rx.recv().await {
                let result =
                    export(&client, directory.clone(), &validate, &request, &worker_cancelled)
                        .await;
                let event = if let Some(owner) = request.video_owner {
                    BackendEvent::VideoExternalOpened {
                        target: request.target,
                        owner,
                        result: result.map(|_| ()),
                    }
                } else {
                    BackendEvent::AttachmentExported {
                        target: request.target,
                        attachment: request.attachment,
                        open: request.open,
                        result,
                    }
                };
                if !deliver(&proxy, event).await {
                    break;
                }
            }
        });
        Self { tx, task, cancelled }
    }
    pub fn request(
        &self,
        target: Target,
        attachment: Attachment,
        open: bool,
    ) -> Result<(), String> {
        self.tx
            .try_send(Request {
                target,
                attachment,
                open,
                prepared: None,
                video_owner: None,
            })
            .map_err(|_| "Attachment export queue is busy or closed.".into())
    }
    pub fn request_video(
        &self,
        target: Target,
        attachment: Attachment,
        prepared: Option<Arc<super::video::VideoFile>>,
        owner: u64,
    ) -> Result<(), String> {
        self.tx
            .try_send(Request {
                target,
                attachment,
                open: true,
                prepared,
                video_owner: Some(owner),
            })
            .map_err(|_| "Attachment export queue is busy or closed.".into())
    }
    pub async fn shutdown(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        self.task.abort();
        let _ = (&mut self.task).await;
    }
}
impl Drop for Service {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Release);
        self.task.abort();
    }
}

struct PendingFile {
    path: PathBuf,
    committed: bool,
}
impl Drop for PendingFile {
    fn drop(&mut self) {
        if !self.committed {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

async fn export(
    client: &Client,
    directory: Option<PathBuf>,
    validate: &Validator,
    request: &Request,
    cancelled: &Arc<AtomicBool>,
) -> Result<PathBuf, String> {
    const STALE: &str = "This attachment changed or is no longer available in this conversation.";
    if !(validate)(request.target.clone(), request.attachment.clone()).await {
        return Err(STALE.into());
    }
    if request.attachment.size.is_some_and(|size| size > MAX_BYTES) {
        return Err("Attachment exceeds the 256 MiB export limit.".into());
    }
    let directory = directory.ok_or("No download directory configured")?;
    let parameters = MediaRequestParameters {
        source: request.attachment.source.clone(),
        format: MediaFormat::File,
    };
    let media = client.media();
    let bytes = if let Some(file) = request.prepared.clone() {
        tokio::task::spawn_blocking(move || {
            use std::io::Read;
            let input = std::fs::File::open(file.path())
                .map_err(|_| "Cached video is no longer available.")?;
            let mut bytes = Vec::new();
            input
                .take(MAX_BYTES + 1)
                .read_to_end(&mut bytes)
                .map_err(|_| "Could not read the cached video.")?;
            Ok::<_, String>(bytes)
        })
        .await
        .map_err(|_| "Could not prepare the cached video.")??
    } else {
        tokio::time::timeout(Duration::from_secs(120), media.get_media_content(&parameters, true))
            .await
            .map_err(|_| "Attachment export timed out.")?
            .map_err(|_| "Could not download this attachment.")?
    };
    if bytes.len() as u64 > MAX_BYTES {
        return Err("Attachment exceeds the 256 MiB export limit.".into());
    }
    if !(validate)(request.target.clone(), request.attachment.clone()).await {
        return Err(STALE.into());
    }
    let attachment = request.attachment.clone();
    let open = request.open;
    let (mut pending, may_open) = tokio::task::spawn_blocking(move || {
        let path = super::runtime::save_download(&directory, &attachment.filename, &bytes)?;
        let allowed = eligible(&attachment, &path, &bytes);
        Ok::<_, String>((PendingFile { path, committed: false }, allowed))
    })
    .await
    .map_err(|_| "Attachment save failed.")??;
    if !(validate)(request.target.clone(), request.attachment.clone()).await {
        return Err(STALE.into());
    }
    pending.committed = true;
    let path = pending.path.clone();
    if open {
        if super::audio_process::device_busy() {
            return Err(format!(
                "Saved to {}; stop playback before opening externally.",
                path.display()
            ));
        }
        if !may_open {
            return Err(format!(
                "Saved to {}; external opening is unavailable for this file type.",
                path.display()
            ));
        }
        // The export survives launcher return and Ode exit. Blocking tasks can stay queued
        // after their async owner is aborted, so admission belongs inside the task, too.
        let launch = path.clone();
        queue_launch(
            path.clone(),
            request.target.clone(),
            request.attachment.clone(),
            validate.clone(),
            cancelled.clone(),
            move || open::that(launch).map_err(|_| ()),
        )
        .await
        .map_err(|_| format!("Saved to {}; external opening failed.", path.display()))??;
    }
    Ok(path)
}

fn queue_launch(
    path: PathBuf,
    target: Target,
    attachment: Attachment,
    validate: Validator,
    cancelled: Arc<AtomicBool>,
    launch: impl FnOnce() -> Result<(), ()> + Send + 'static,
) -> JoinHandle<Result<(), String>> {
    let runtime = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let stale = || {
            format!(
                "Saved to {}; external opening cancelled because this attachment is no longer active.",
                path.display()
            )
        };
        if cancelled.load(Ordering::Acquire) ||
            !runtime.block_on(validate(target, attachment)) ||
            cancelled.load(Ordering::Acquire)
        {
            return Err(stale());
        }
        if super::audio_process::device_busy() {
            return Err(format!(
                "Saved to {}; stop playback before opening externally.",
                path.display()
            ));
        }
        // This acquire is the launch admission point. Retirement before it rejects the
        // queued launch; an OS dispatch already admitted cannot be recalled. Never wait
        // for the OS launcher from Service::shutdown or hold model locks across it.
        if cancelled.load(Ordering::Acquire) {
            return Err(stale());
        }
        launch().map_err(|_| format!("Saved to {}; external opening failed.", path.display()))
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    fn queued_launch_case(shutdown: bool) {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(1)
            .max_blocking_threads(1)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(async {
            let directory = tempfile::tempdir().unwrap();
            let path = directory.path().join("saved.txt");
            std::fs::write(&path, b"durable export").unwrap();
            let valid = Arc::new(AtomicBool::new(true));
            let cancelled = Arc::new(AtomicBool::new(false));
            let launched = Arc::new(AtomicBool::new(false));
            let (started_tx, started_rx) = std::sync::mpsc::channel();
            let (release_tx, release_rx) = std::sync::mpsc::channel();
            let blocker = tokio::task::spawn_blocking(move || {
                started_tx.send(()).unwrap();
                release_rx.recv().unwrap();
            });
            started_rx.recv().unwrap();
            let validator: Validator = {
                let valid = valid.clone();
                Arc::new(move |_, _| {
                    let valid = valid.clone();
                    Box::pin(async move { valid.load(Ordering::Acquire) })
                })
            };
            let launch = queue_launch(
                path.clone(),
                Target {
                    view: super::super::model::ViewKey {
                        room: "!test:example.org".into(),
                        thread: None,
                    },
                    event: "$test".into(),
                    item: Some(5),
                    owner: 0,
                },
                file("saved.txt", "text/plain"),
                validator,
                cancelled.clone(),
                {
                    let launched = launched.clone();
                    move || {
                        launched.store(true, Ordering::Release);
                        Ok(())
                    }
                },
            );
            if shutdown {
                // Exercise the actual Service Drop hook: aborting its async task alone
                // would leave the queued blocking launch alive.
                let (tx, _rx) = mpsc::channel(1);
                let service = Service {
                    tx,
                    task: tokio::spawn(std::future::pending()),
                    cancelled,
                };
                drop(service);
            } else {
                valid.store(false, Ordering::Release);
            }
            release_tx.send(()).unwrap();
            blocker.await.unwrap();
            let error = launch.await.unwrap().unwrap_err();
            assert!(error.contains("Saved to"));
            assert!(!launched.load(Ordering::Acquire));
            assert_eq!(std::fs::read(path).unwrap(), b"durable export");
        });
    }

    #[test]
    fn queued_external_launch_revalidates_source_and_view_after_pool_wait() {
        queued_launch_case(false);
    }

    #[test]
    fn account_shutdown_cancels_queued_external_launch_without_deleting_saved_file() {
        queued_launch_case(true);
    }

    #[test]
    fn a_formatted_caption_edit_retires_the_export_descriptor() {
        let event =
            |formatted: &str| {
                MessageEvent::Original(Box::new(serde_json::from_value(serde_json::json!({
            "type":"m.room.message", "room_id":"!room:example.org", "event_id":"$file",
            "sender":"@user:example.org", "origin_server_ts":1700000000000u64,
            "content":{"msgtype":"m.file", "body":"A caption", "filename":"sample.pdf",
                "url":"mxc://example.org/file", "format":"org.matrix.custom.html",
                "formatted_body":formatted, "info":{"mimetype":"application/pdf"}}
        })).unwrap()), Default::default())
            };
        assert_ne!(
            current(&event("A caption"), None),
            current(&event("<span data-mx-spoiler>A caption</span>"), None)
        );
    }

    fn file(name: &str, mime: &str) -> Attachment {
        Attachment {
            source: MediaSource::Plain("mxc://example.org/file".into()),
            filename: name.into(),
            mime: Some(mime.into()),
            size: None,
            kind: MediaKind::File,
            revision: [0; 32],
        }
    }
    #[test]
    fn association_cannot_grant_execution_from_names_or_sender_mime() {
        assert!(!eligible(
            &file("a.exe", "application/pdf"),
            std::path::Path::new("a.exe"),
            b"%PDF-1.7"
        ));
        assert!(!eligible(
            &file("a.pdf", "application/pdf"),
            std::path::Path::new("a.pdf"),
            b"MZ executable"
        ));
        assert!(!eligible(&file("a.pdf", "text/html"), std::path::Path::new("a.pdf"), b"%PDF-1.7"));
        assert!(eligible(
            &file("a.pdf", "application/pdf"),
            std::path::Path::new("a-2.pdf"),
            b"%PDF-1.7"
        ));
        assert!(!eligible(
            &file("a.txt", "text/plain"),
            std::path::Path::new("a.txt"),
            b"\0binary"
        ));
    }
}
