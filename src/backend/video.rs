//! Authenticated video downloads into short-lived private files, shared by native players.
//!
//! The SDK buffers complete media responses. Metadata is checked before fetching and actual bytes
//! immediately afterward; the byte limit is not a streaming network/allocation limit.
use std::collections::VecDeque;
use std::fmt;
use std::io::Write;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use futures::FutureExt;
use matrix_sdk::Client;
use matrix_sdk::media::{MediaFormat, MediaRequestParameters};
use matrix_sdk::ruma::events::room::MediaSource;
use matrix_sdk::ruma::events::room::message::MessageType;
use sha2::{Digest, Sha256};
pub(super) use temp::Scope as TempScope;
use tokio::sync::{mpsc, oneshot, watch};
use tokio::task::{JoinHandle, JoinSet};

use super::audio::Target;
use super::media::ImageAttachment;
use super::model::BackendEvent;
use super::publish::{Publisher, deliver};
use crate::message::MessageEvent;

#[path = "video_temp.rs"]
pub(super) mod temp;

pub const MAX_FILE_BYTES: usize = 128 * 1024 * 1024;
pub const MAX_CACHE_BYTES: usize = 256 * 1024 * 1024;
pub const MAX_CACHE_FILES: usize = 4;
const MAX_PENDING: usize = 16;
const PARALLEL_LOADS: usize = 2;
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);

#[derive(Clone)]
pub struct VideoAttachment {
    pub source: MediaSource,
    pub filename: String,
    pub caption_revision: [u8; 32],
    pub thumbnail: Option<ImageAttachment>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub duration_ms: Option<u64>,
    pub size: Option<u64>,
    pub mime: Option<String>,
}

impl fmt::Debug for VideoAttachment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VideoAttachment")
            .field("source", &"[Matrix media source]")
            .field("filename", &self.filename)
            .field("thumbnail", &self.thumbnail)
            .field("width", &self.width)
            .field("height", &self.height)
            .field("duration_ms", &self.duration_ms)
            .field("size", &self.size)
            .field("mime", &self.mime)
            .finish()
    }
}

impl PartialEq for VideoAttachment {
    fn eq(&self, other: &Self) -> bool {
        self.filename == other.filename &&
            self.caption_revision == other.caption_revision &&
            self.thumbnail == other.thumbnail &&
            self.width == other.width &&
            self.height == other.height &&
            self.duration_ms == other.duration_ms &&
            self.size == other.size &&
            self.mime == other.mime &&
            match (serde_json::to_value(&self.source), serde_json::to_value(&other.source)) {
                (Ok(a), Ok(b)) => a == b,
                _ => false,
            }
    }
}
impl Eq for VideoAttachment {}

pub fn attachment(event: &MessageEvent) -> Option<VideoAttachment> {
    current(event, None)
}

pub fn current(event: &MessageEvent, item: Option<usize>) -> Option<VideoAttachment> {
    if let Some(index) = item {
        use matrix_sdk::ruma::events::room::message::GalleryItemType;
        let MessageType::Gallery(content) = event.msgtype()? else {
            return None;
        };
        let GalleryItemType::Video(content) = content.itemtypes.get(index)? else {
            return None;
        };
        Some(from_content(content))
    } else {
        let MessageType::Video(content) = event.msgtype()? else {
            return None;
        };
        Some(from_content(content))
    }
}

pub(super) fn from_content(
    content: &matrix_sdk::ruma::events::room::message::VideoMessageEventContent,
) -> VideoAttachment {
    let mut revision = CaptionHashWriter(Sha256::new());
    // Hash the complete typed caption without copying an unbounded serialized value.
    // Changes beyond any display clipping still retire stale media controls.
    serde_json::to_writer(&mut revision, &(&content.body, &content.filename, &content.formatted))
        .expect("typed caption serialization");
    let info = content.info.as_deref();
    let thumbnail = info.and_then(|info| {
        let source = info.thumbnail_source.as_ref()?.clone();
        let metadata = info.thumbnail_info.as_deref();
        Some(ImageAttachment {
            source,
            width: metadata
                .and_then(|meta| meta.width)
                .map(|n| u32::try_from(n).unwrap_or(u32::MAX)),
            height: metadata
                .and_then(|meta| meta.height)
                .map(|n| u32::try_from(n).unwrap_or(u32::MAX)),
            mime: metadata.and_then(|meta| meta.mimetype.clone()),
            size: metadata.and_then(|meta| meta.size).map(u64::from),
        })
    });
    VideoAttachment {
        source: content.source.clone(),
        filename: content.filename().to_owned(),
        caption_revision: revision.0.finalize().into(),
        thumbnail,
        width: info
            .and_then(|info| info.width)
            .map(|n| u32::try_from(n).unwrap_or(u32::MAX)),
        height: info
            .and_then(|info| info.height)
            .map(|n| u32::try_from(n).unwrap_or(u32::MAX)),
        duration_ms: info
            .and_then(|info| info.duration)
            .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)),
        size: info.and_then(|info| info.size).map(u64::from),
        mime: info.and_then(|info| info.mimetype.clone()),
    }
}

struct CaptionHashWriter(Sha256);
impl Write for CaptionHashWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// The final Arc owner removes this decrypted file. Players must retain their Arc while using it.
pub struct VideoFile {
    file: tempfile::NamedTempFile,
    _workspace: temp::Workspace,
    size: usize,
    attachment: Option<VideoAttachment>,
}
impl VideoFile {
    pub fn path(&self) -> &Path {
        self.file.path()
    }

    pub fn len(&self) -> usize {
        self.size
    }

    pub fn is_empty(&self) -> bool {
        self.size == 0
    }

    pub fn matches_attachment(&self, attachment: &VideoAttachment) -> bool {
        self.attachment.as_ref() == Some(attachment)
    }

    /// Prepare bounded local bytes for a player without exposing or reusing a caller's filename.
    #[cfg(test)]
    pub fn from_bytes(bytes: Vec<u8>, filename: &str) -> Result<Arc<Self>, String> {
        private_file(TempScope::isolated()?, bytes, suffix(filename, None))
    }

    #[cfg(test)]
    pub fn from_attachment_bytes(
        bytes: Vec<u8>,
        attachment: &VideoAttachment,
    ) -> Result<Arc<Self>, String> {
        prepared_file(TempScope::isolated()?, bytes, attachment.clone())
    }
}
impl fmt::Debug for VideoFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VideoFile")
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}

pub(super) fn suffix(filename: &str, mime: Option<&str>) -> &'static str {
    let extension = Path::new(filename)
        .extension()
        .and_then(|value| value.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "mp4" => ".mp4",
        "mov" => ".mov",
        "m4v" => ".m4v",
        "webm" => ".webm",
        "mkv" => ".mkv",
        "avi" => ".avi",
        "ogv" => ".ogv",
        "mpeg" | "mpg" => ".mpeg",
        _ => {
            match mime {
                Some("video/mp4") => ".mp4",
                Some("video/quicktime") => ".mov",
                Some("video/webm") => ".webm",
                Some("video/ogg") => ".ogv",
                _ => ".video",
            }
        },
    }
}

pub(super) fn private_file(
    scope: TempScope,
    bytes: Vec<u8>,
    suffix: &str,
) -> Result<Arc<VideoFile>, String> {
    validate_length(bytes.len())?;
    // The file and its account-scoped workspace lease survive until the final player Arc drops.
    // Abandoned workspaces can be reclaimed on the same account's next media preparation.
    let workspace = scope.prepare()?;
    let mut file = workspace.file(suffix)?;
    file.write_all(&bytes)
        .and_then(|_| file.flush())
        .map_err(|_| "Could not prepare this video for playback. Try again.".to_owned())?;
    Ok(Arc::new(VideoFile {
        file,
        _workspace: workspace,
        size: bytes.len(),
        attachment: None,
    }))
}

fn prepared_file(
    scope: TempScope,
    bytes: Vec<u8>,
    attachment: VideoAttachment,
) -> Result<Arc<VideoFile>, String> {
    let extension = suffix(&attachment.filename, attachment.mime.as_deref());
    let mut file = private_file(scope, bytes, extension)?;
    Arc::get_mut(&mut file)
        .expect("newly prepared file has one owner")
        .attachment = Some(attachment);
    Ok(file)
}

fn validate_length(size: usize) -> Result<(), String> {
    if size == 0 || size > MAX_FILE_BYTES {
        return Err(
            "This video is empty or too large to play here. Download the attachment instead."
                .into(),
        );
    }
    Ok(())
}

async fn fetch(
    client: Client,
    video: VideoAttachment,
    mut cancellation: Option<watch::Receiver<bool>>,
) -> Result<Arc<VideoFile>, String> {
    if video.size.is_some_and(|size| size > MAX_FILE_BYTES as u64) {
        return Err("This video is too large to play here. Download the attachment instead.".into());
    }
    let media = client.media();
    let request = MediaRequestParameters {
        source: video.source.clone(),
        format: MediaFormat::File,
    };
    let download = tokio::time::timeout(DOWNLOAD_TIMEOUT, media.get_media_content(&request, false));
    let bytes = tokio::select! {
        biased;
        _ = cancelled(&mut cancellation) => return Err("Video loading stopped.".into()),
        bytes = download => bytes,
    }
    .map_err(|_| "Video download timed out. Try again.".to_owned())?
    .map_err(|_| {
        "Could not download or decrypt this video. Try again or download the attachment.".to_owned()
    })?;
    let scope = TempScope::for_client(&client)?;
    tokio::task::spawn_blocking(move || prepared_file(scope, bytes, video))
        .await
        .map_err(|_| "Could not prepare this video for playback. Try again.".to_owned())?
}

async fn cancelled(cancellation: &mut Option<watch::Receiver<bool>>) {
    if let Some(cancellation) = cancellation {
        if !*cancellation.borrow_and_update() {
            let _ = cancellation.changed().await;
        }
    } else {
        std::future::pending::<()>().await;
    }
}

/// The SDK media store returns decoded upload bytes, including when its on-disk records are
/// encrypted. This reads local storage only and never fetches the MXC or decrypts those bytes again.
async fn cached_original(
    client: &Client,
    video: &VideoAttachment,
    mut cancellation: watch::Receiver<bool>,
) -> Option<Arc<VideoFile>> {
    let request = MediaRequestParameters {
        source: video.source.clone(),
        format: MediaFormat::File,
    };
    let bytes = tokio::select! {
        biased;
        _=super::video_poster::stop(&mut cancellation)=>return None,
        bytes=super::image_cache::read(client,&request)=>bytes?,
    };
    if bytes.is_empty() || bytes.len() > 32 * 1024 * 1024 {
        return None;
    }
    let video = video.clone();
    let scope = TempScope::for_client(client).ok()?;
    tokio::task::spawn_blocking(move || prepared_file(scope, bytes, video))
        .await
        .ok()?
        .ok()
}

#[derive(Clone)]
struct Request {
    target: Target,
    video: VideoAttachment,
}
impl Request {
    fn same(&self, other: &Self) -> bool {
        self.target == other.target && self.video == other.video
    }
}
type Loaded = Result<Arc<VideoFile>, String>;
#[derive(Default)]
struct Cache {
    entries: VecDeque<(Request, Arc<VideoFile>)>,
    bytes: usize,
}
impl Cache {
    fn get(&mut self, request: &Request) -> Option<Arc<VideoFile>> {
        let index = self.entries.iter().position(|(other, _)| other.same(request))?;
        let entry = self.entries.remove(index)?;
        let file = entry.1.clone();
        self.entries.push_back(entry);
        Some(file)
    }
    fn put(&mut self, request: Request, file: Arc<VideoFile>) {
        if file.is_empty() {
            return;
        }
        if let Some(index) = self.entries.iter().position(|(other, _)| other.same(&request)) {
            self.bytes -= self.entries.remove(index).unwrap().1.size;
        }
        self.bytes += file.size;
        self.entries.push_back((request, file));
        while self.entries.len() > MAX_CACHE_FILES || self.bytes > MAX_CACHE_BYTES {
            let Some((_, file)) = self.entries.pop_front() else {
                break;
            };
            self.bytes -= file.size;
        }
    }
}

#[derive(Clone)]
enum Command {
    Video(Request),
    Poster(Request, bool),
}
#[derive(Clone)]
enum PosterKind {
    Probe(bool),
    Build(Arc<VideoFile>),
}
#[derive(Clone)]
struct PosterWork {
    request: Request,
    kind: PosterKind,
}
impl PosterWork {
    fn same(&self, other: &Self) -> bool {
        self.request.same(&other.request) &&
            match (&self.kind, &other.kind) {
                (PosterKind::Probe(a), PosterKind::Probe(b)) => a == b,
                (PosterKind::Build(_), PosterKind::Build(_)) => true,
                _ => false,
            }
    }
}

fn enqueue_original(request: Request, queue: &mut VecDeque<Request>, running: &[Request]) {
    if !running.iter().chain(queue.iter()).any(|other| other.same(&request)) {
        queue.push_back(request);
    }
}

fn enqueue_poster_file(
    request: Request,
    file: Arc<VideoFile>,
    queue: &mut VecDeque<PosterWork>,
    running: &[PosterWork],
) -> bool {
    if request.video.thumbnail.is_some() {
        return true;
    }
    let work = PosterWork { request, kind: PosterKind::Build(file) };
    if running.iter().chain(queue.iter()).any(|other| other.same(&work)) {
        return true;
    }
    let held: Vec<_> = running
        .iter()
        .chain(queue.iter())
        .filter_map(|work| {
            match &work.kind {
                PosterKind::Build(file) => Some(file.len()),
                _ => None,
            }
        })
        .collect();
    let PosterKind::Build(file) = &work.kind else {
        unreachable!()
    };
    if queue.len() >= MAX_PENDING ||
        held.len() >= 2 ||
        held.iter().sum::<usize>() + file.len() > MAX_FILE_BYTES
    {
        return false;
    }
    queue.push_front(work);
    true
}

async fn send_or_stop(
    shutdown: &mut oneshot::Receiver<()>,
    future: impl std::future::Future<Output = bool>,
) -> bool {
    tokio::select! {biased; _=shutdown=>false, result=future=>result}
}

pub struct Service {
    tx: mpsc::Sender<Command>,
    task: Option<JoinHandle<()>>,
    shutdown: Option<oneshot::Sender<()>>,
}
impl Drop for Service {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
    }
}
impl Service {
    pub fn start(client: Client, proxy: Publisher) -> Self {
        let (tx, mut rx) = mpsc::channel::<Command>(MAX_PENDING);
        let (shutdown_tx, mut shutdown_rx) = oneshot::channel();
        let task = tokio::spawn(async move {
            let (cancel, cancelled) = watch::channel(false);
            let mut queue = VecDeque::<Request>::new();
            let mut running = Vec::<Request>::new();
            let mut jobs = JoinSet::new();
            let mut poster_queue = VecDeque::<PosterWork>::new();
            let mut poster_running = Vec::<PosterWork>::new();
            let mut poster_jobs = JoinSet::new();
            let mut cache = Cache::default();
            loop {
                while jobs.len() < PARALLEL_LOADS {
                    let Some(request) = queue.pop_front() else {
                        break;
                    };
                    running.push(request.clone());
                    let client = client.clone();
                    let cancelled = cancelled.clone();
                    jobs.spawn(async move {
                        let result = std::panic::AssertUnwindSafe(fetch(
                            client,
                            request.video.clone(),
                            Some(cancelled),
                        ))
                        .catch_unwind()
                        .await
                        .unwrap_or_else(|_| {
                            Err("Could not prepare this video for playback. Try again.".into())
                        });
                        (request, result)
                    });
                }
                // One extractor at a time; queued/running private-file leases also have a byte cap.
                if poster_jobs.is_empty() &&
                    let Some(work) = poster_queue.pop_front()
                {
                    poster_running.push(work.clone());
                    let client = client.clone();
                    let mut cancelled = cancelled.clone();
                    poster_jobs.spawn(async move {
                        let operation=async {
                            match &work.kind {
                                PosterKind::Probe(_)=> {
                                    let hit=tokio::select! {
                                        biased;
                                        _=super::video_poster::stop(&mut cancelled)=>None,
                                        hit=super::video_poster::cached(&client,&work.request.video)=>hit,
                                    };
                                    let original=if hit.is_none() {
                                        cached_original(&client,&work.request.video,cancelled.clone()).await
                                    } else {None};
                                    (Ok(hit),original)
                                },
                                PosterKind::Build(file)=>(super::video_poster::generate(client,work.request.video.clone(),file.clone(),cancelled).await,None),
                            }
                        };
                        let (result,original)=std::panic::AssertUnwindSafe(operation).catch_unwind().await
                            .unwrap_or_else(|_|(Err("Could not generate a video thumbnail. Use Play instead.".into()),None));
                        (work,result,original)
                    });
                }
                tokio::select! {
                    biased;
                    _=&mut shutdown_rx=>break,
                    command=rx.recv(), if queue.len()<MAX_PENDING && poster_queue.len()<MAX_PENDING=> {
                        let Some(command)=command else {break};
                        match command {
                            Command::Video(request)=> {
                                if let Some(file)=cache.get(&request) {
                                    if !send_or_stop(&mut shutdown_rx,publish(&proxy,request.clone(),Ok(file.clone()))).await {break;}
                                    if !enqueue_poster_file(request.clone(),file,&mut poster_queue,&poster_running)
                                        && !send_or_stop(&mut shutdown_rx,publish_poster(&proxy,request,Ok(None))).await {break;}
                                } else {enqueue_original(request,&mut queue,&running);}
                            },
                            Command::Poster(request,allow_download)=> {
                                if request.video.thumbnail.is_some() {
                                    if !send_or_stop(&mut shutdown_rx,publish_poster(&proxy,request,Ok(None))).await {break;}
                                    continue;
                                }
                                if let Some(file)=cache.get(&request) {
                                    if allow_download && !send_or_stop(&mut shutdown_rx,publish(&proxy,request.clone(),Ok(file.clone()))).await {break;}
                                    if !enqueue_poster_file(request.clone(),file,&mut poster_queue,&poster_running)
                                        && !send_or_stop(&mut shutdown_rx,publish_poster(&proxy,request,Ok(None))).await {break;}
                                } else {
                                    let work=PosterWork {request,kind:PosterKind::Probe(allow_download)};
                                    if !poster_running.iter().chain(poster_queue.iter()).any(|other|other.same(&work)) {poster_queue.push_back(work);}
                                }
                            },
                        }
                    },
                    result=jobs.join_next(), if !jobs.is_empty()=> {
                        if let Some(Ok((request,result)))=result {
                            running.retain(|other|!other.same(&request));
                            if let Ok(file)=&result {cache.put(request.clone(),file.clone());}
                            if !send_or_stop(&mut shutdown_rx,publish(&proxy,request.clone(),result.clone())).await {break;}
                            match result {
                                Ok(file)=> {
                                    if !enqueue_poster_file(request.clone(),file,&mut poster_queue,&poster_running)
                                        && !send_or_stop(&mut shutdown_rx,publish_poster(&proxy,request,Ok(None))).await {break;}
                                },
                                Err(error)=>if !send_or_stop(&mut shutdown_rx,publish_poster(&proxy,request,Err(error))).await {break;},
                            }
                        }
                    },
                    result=poster_jobs.join_next(), if !poster_jobs.is_empty()=> {
                        if let Some(Ok((work,result,original)))=result {
                            poster_running.retain(|other|!other.same(&work));
                            match (&work.kind,&result) {
                                (PosterKind::Probe(allow_download),Ok(None))=> {
                                    let original_hit=original.is_some();
                                    if let Some(file)=original {cache.put(work.request.clone(),file);}
                                    if let Some(file)=cache.get(&work.request) {
                                        if (*allow_download || original_hit) && !send_or_stop(&mut shutdown_rx,publish(&proxy,work.request.clone(),Ok(file.clone()))).await {break;}
                                        if !enqueue_poster_file(work.request.clone(),file,&mut poster_queue,&poster_running)
                                            && !send_or_stop(&mut shutdown_rx,publish_poster(&proxy,work.request,Ok(None))).await {break;}
                                    } else if *allow_download {enqueue_original(work.request,&mut queue,&running);}
                                    else if !send_or_stop(&mut shutdown_rx,publish_poster(&proxy,work.request,Ok(None))).await {break;}
                                },
                                _=>if !send_or_stop(&mut shutdown_rx,publish_poster(&proxy,work.request,result)).await {break;},
                            }
                        }
                    },
                }
            }
            cancel.send_replace(true);
            while jobs.join_next().await.is_some() {}
            while poster_jobs.join_next().await.is_some() {}
        });
        Self { tx, task: Some(task), shutdown: Some(shutdown_tx) }
    }
    pub async fn shutdown(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
    #[cfg(test)]
    pub fn request(
        &self,
        room: String,
        event: String,
        video: VideoAttachment,
    ) -> Result<(), String> {
        self.request_target(legacy_target(room, event), video)
    }
    pub fn request_target(&self, target: Target, video: VideoAttachment) -> Result<(), String> {
        self.enqueue(Command::Video(Request { target, video }))
    }
    #[cfg(test)]
    pub fn request_poster(
        &self,
        room: String,
        event: String,
        video: VideoAttachment,
        allow_download: bool,
    ) -> Result<(), String> {
        self.request_poster_target(legacy_target(room, event), video, allow_download)
    }
    pub fn request_poster_target(
        &self,
        target: Target,
        video: VideoAttachment,
        allow_download: bool,
    ) -> Result<(), String> {
        let allow_download =
            allow_download && video.size.is_some_and(|size| size > 0 && size <= 32 * 1024 * 1024);
        self.enqueue(Command::Poster(Request { target, video }, allow_download))
    }
    fn enqueue(&self, command: Command) -> Result<(), String> {
        self.tx.try_send(command).map_err(|error| {
            match error {
                mpsc::error::TrySendError::Full(_) => {
                    "Too many videos are loading. Try again.".into()
                },
                mpsc::error::TrySendError::Closed(_) => {
                    "Video loading stopped. Reconnect to try again.".into()
                },
            }
        })
    }
}

#[cfg(test)]
fn legacy_target(room: String, event: String) -> Target {
    Target {
        view: super::model::ViewKey { room, thread: None },
        event,
        item: None,
        owner: 0,
    }
}
async fn publish_poster(
    proxy: &Publisher,
    request: Request,
    result: super::video_poster::Poster,
) -> bool {
    deliver(proxy, BackendEvent::VideoPosterLoaded {
        target: request.target,
        video: request.video,
        result,
    })
    .await
}
async fn publish(proxy: &Publisher, request: Request, result: Loaded) -> bool {
    deliver(proxy, BackendEvent::VideoLoaded {
        target: request.target,
        video: request.video,
        result,
    })
    .await
}

#[cfg(test)]
mod tests {
    use std::io::{Cursor, Read};

    use super::*;

    fn descriptor() -> VideoAttachment {
        VideoAttachment {
            source: MediaSource::Plain("mxc://example.org/plain".into()),
            filename: "clip.mp4".into(),
            caption_revision: [0; 32],
            thumbnail: None,
            width: Some(1600),
            height: Some(900),
            duration_ms: Some(2000),
            size: None,
            mime: Some("video/mp4".into()),
        }
    }

    fn request(index: usize) -> Request {
        Request {
            target: legacy_target("!room:example.org".into(), format!("${index}")),
            video: descriptor(),
        }
    }

    #[test]
    fn video_metadata_uses_the_original_source_and_keeps_thumbnail_metadata_separate() {
        let event = MessageEvent::Original(Box::new(serde_json::from_value(serde_json::json!({
            "type":"m.room.message", "room_id":"!room:example.org", "event_id":"$video",
            "sender":"@user:example.org", "origin_server_ts":1700000000000u64,
            "content":{"msgtype":"m.video", "body":"A caption", "filename":"clip.mov", "url":"mxc://example.org/original",
                "info":{"w":1600,"h":900,"duration":2345,"size":2000,"mimetype":"video/quicktime",
                    "thumbnail_url":"mxc://example.org/poster", "thumbnail_info":{"w":160,"h":90,"size":120,"mimetype":"image/jpeg"}}}
        })).unwrap()), Default::default());
        let video = attachment(&event).unwrap();
        assert_eq!(video.filename, "clip.mov");
        assert_eq!(
            (video.width, video.height, video.duration_ms, video.size),
            (Some(1600), Some(900), Some(2345), Some(2000))
        );
        assert!(
            matches!(video.source, MediaSource::Plain(ref uri) if uri.as_str()=="mxc://example.org/original")
        );
        let poster = video.thumbnail.unwrap();
        assert!(
            matches!(poster.source, MediaSource::Plain(ref uri) if uri.as_str()=="mxc://example.org/poster")
        );
        assert_eq!((poster.width, poster.height, poster.size), (Some(160), Some(90), Some(120)));
        assert!(super::super::media::attachment(&event).is_none());
        assert!(super::super::media::original_attachment(&event).is_none());
    }

    #[test]
    fn gallery_video_resolution_preserves_original_item_ordinal() {
        let event = MessageEvent::Original(Box::new(serde_json::from_value(serde_json::json!({
            "type":"m.room.message", "room_id":"!room:example.org", "event_id":"$gallery",
            "sender":"@user:example.org", "origin_server_ts":1700000000000u64,
            "content":{"msgtype":"dm.filament.gallery", "body":"Mixed gallery", "itemtypes":[
                {"itemtype":"m.video","body":"first.mp4","url":"mxc://example.org/first"},
                {"itemtype":"m.file","body":"notes.txt","url":"mxc://example.org/notes"},
                {"itemtype":"m.video","body":"second.mov","url":"mxc://example.org/second"}
            ]}
        })).unwrap()), Default::default());
        assert!(current(&event, None).is_none());
        assert_eq!(current(&event, Some(0)).unwrap().filename, "first.mp4");
        assert!(current(&event, Some(1)).is_none());
        let second = current(&event, Some(2)).unwrap();
        assert_eq!(second.filename, "second.mov");
        assert!(
            matches!(second.source, MediaSource::Plain(ref uri) if uri.as_str()=="mxc://example.org/second")
        );
        assert!(current(&event, Some(3)).is_none());
    }

    #[test]
    fn caption_only_edits_invalidate_the_complete_typed_video_descriptor() {
        let original = serde_json::json!({
            "body":"Original caption", "filename":"clip.mp4", "url":"mxc://example.org/clip",
            "format":"org.matrix.custom.html", "formatted_body":"<b>Original caption</b>"
        });
        let descriptor = |value| {
            from_content(
                &serde_json::from_value::<
                    matrix_sdk::ruma::events::room::message::VideoMessageEventContent,
                >(value)
                .unwrap(),
            )
        };
        let first = descriptor(original.clone());
        let mut body_edit = original.clone();
        body_edit["body"] = format!("{}changed tail", "a".repeat(20_000)).into();
        assert_ne!(first, descriptor(body_edit.clone()));
        let long_caption = descriptor(body_edit.clone());
        body_edit["body"] = format!("{}different tail", "a".repeat(20_000)).into();
        assert_ne!(long_caption, descriptor(body_edit));
        let mut formatted_edit = original.clone();
        formatted_edit["formatted_body"] = "<i>Original caption</i>".into();
        assert_ne!(first, descriptor(formatted_edit));
        let mut filename_edit = original;
        filename_edit["filename"] = "renamed.mp4".into();
        assert_ne!(first, descriptor(filename_edit));
    }

    #[test]
    fn cache_and_queues_do_not_merge_distinct_gallery_views_or_owners() {
        let mut first = request(0);
        first.target.item = Some(0);
        first.target.owner = 1;
        let file = VideoFile::from_bytes(vec![1], "clip.mp4").unwrap();
        let mut cache = Cache::default();
        cache.put(first.clone(), file.clone());
        assert!(Arc::ptr_eq(&cache.get(&first).unwrap(), &file));

        let mut variants = Vec::new();
        let mut second_item = first.clone();
        second_item.target.item = Some(2);
        variants.push(second_item);
        let mut second_view = first.clone();
        second_view.target.view.thread = Some("$thread".into());
        variants.push(second_view);
        let mut second_owner = first.clone();
        second_owner.target.owner = 2;
        variants.push(second_owner);

        let mut queue = VecDeque::new();
        enqueue_original(first.clone(), &mut queue, &[]);
        enqueue_original(first.clone(), &mut queue, &[]);
        assert_eq!(queue.len(), 1);
        let mut poster_queue = VecDeque::new();
        assert!(enqueue_poster_file(first.clone(), file.clone(), &mut poster_queue, &[]));
        for variant in variants {
            assert!(cache.get(&variant).is_none());
            enqueue_original(variant.clone(), &mut queue, &[]);
            let work = PosterWork {
                request: variant,
                kind: PosterKind::Build(file.clone()),
            };
            assert!(!poster_queue[0].same(&work));
        }
        assert_eq!(queue.len(), 4);
    }

    #[tokio::test]
    async fn video_and_poster_completions_preserve_the_full_gallery_target() {
        use super::super::publish::{EventSink, PublishError};
        struct Sink(Arc<std::sync::Mutex<Vec<BackendEvent>>>);
        impl EventSink for Sink {
            fn try_send(&self, event: BackendEvent) -> Result<(), PublishError> {
                self.0.lock().unwrap().push(event);
                Ok(())
            }
            fn bell(&self) -> Result<(), PublishError> {
                unreachable!("video completion does not ring a bell")
            }
        }
        let events = Arc::new(std::sync::Mutex::new(Vec::new()));
        let publisher = Publisher::new(Sink(events.clone()));
        let mut request = request(0);
        request.target.view.thread = Some("$thread".into());
        request.target.item = Some(2);
        request.target.owner = 42;
        let expected = request.target.clone();
        assert!(publish(&publisher, request.clone(), Err("Synthetic failure".into())).await);
        assert!(publish_poster(&publisher, request, Ok(None)).await);
        let events = events.lock().unwrap();
        assert!(
            matches!(&events[0], BackendEvent::VideoLoaded { target, .. } if target == &expected)
        );
        assert!(
            matches!(&events[1], BackendEvent::VideoPosterLoaded { target, .. } if target == &expected)
        );
    }

    #[test]
    fn byte_limits_and_filename_suffixes_are_checked_without_allocating_large_files() {
        assert!(validate_length(0).is_err());
        assert!(validate_length(MAX_FILE_BYTES).is_ok());
        assert!(validate_length(MAX_FILE_BYTES + 1).is_err());
        assert_eq!(suffix("../../bad.app", None), ".video");
        assert_eq!(suffix("clip.MOV", None), ".mov");
        assert_eq!(suffix("caption", Some("video/mp4")), ".mp4");
        assert!(VideoFile::from_bytes(Vec::new(), "clip.mp4").is_err());
    }

    #[test]
    fn private_files_are_regular_owner_only_and_deleted_after_the_final_player_lease() {
        let file = VideoFile::from_bytes(b"fixture-video".to_vec(), "clip.mov").unwrap();
        let path = file.path().to_owned();
        assert!(path.is_file());
        assert_eq!(std::fs::read(&path).unwrap(), b"fixture-video");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&path).unwrap().permissions().mode() & 0o777, 0o600);
        }
        let player = file.clone();
        drop(file);
        assert!(path.exists());
        drop(player);
        assert!(!path.exists());
    }

    #[test]
    fn prepared_files_bind_the_complete_source_and_caption_descriptor() {
        let attachment = descriptor();
        let file = VideoFile::from_attachment_bytes(vec![1], &attachment).unwrap();
        assert!(file.matches_attachment(&attachment));
        let mut changed = attachment.clone();
        changed.source = MediaSource::Plain("mxc://example.org/other".into());
        assert!(!file.matches_attachment(&changed));
        changed = attachment.clone();
        changed.caption_revision[0] ^= 1;
        assert!(!file.matches_attachment(&changed));
        let unbound = VideoFile::from_bytes(vec![1], "clip.mp4").unwrap();
        assert!(!unbound.matches_attachment(&attachment));
    }

    #[test]
    fn cache_evicts_files_but_preserves_an_active_player_until_it_releases_the_file() {
        let mut cache = Cache::default();
        let first = VideoFile::from_bytes(vec![1], "clip.mp4").unwrap();
        let path = first.path().to_owned();
        cache.put(request(0), first.clone());
        for index in 1..=MAX_CACHE_FILES {
            cache.put(request(index), VideoFile::from_bytes(vec![2], "clip.mp4").unwrap());
        }
        assert_eq!(cache.entries.len(), MAX_CACHE_FILES);
        assert_eq!(cache.bytes, MAX_CACHE_FILES);
        assert!(cache.get(&request(0)).is_none());
        assert!(path.exists());
        drop(first);
        assert!(!path.exists());
        // Exercise the byte cap independently of the file-count cap without a256MiB allocation.
        let mut accounted = Cache::default();
        for index in 0..3 {
            let mut file = VideoFile::from_bytes(vec![0], "clip.mp4").unwrap();
            Arc::get_mut(&mut file).unwrap().size = MAX_FILE_BYTES;
            accounted.put(request(index), file);
        }
        assert_eq!(accounted.entries.len(), 2);
        assert_eq!(accounted.bytes, MAX_CACHE_BYTES);
    }

    #[tokio::test]
    async fn sdk_authentication_decryption_integrity_cache_and_service_cleanup() {
        use matrix_sdk::SessionMeta;
        use matrix_sdk::authentication::SessionTokens;
        use matrix_sdk::authentication::matrix::MatrixSession;
        use matrix_sdk::ruma::api::MatrixVersion;
        use matrix_sdk::ruma::events::room::EncryptedFile;
        use matrix_sdk_crypto::AttachmentEncryptor;
        use opentui::testing::TestApp;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let original = b"synthetic-video-fixture".to_vec();
        let mut input = Cursor::new(original.clone());
        let mut encryptor = AttachmentEncryptor::new(&mut input);
        let mut encrypted = Vec::new();
        encryptor.read_to_end(&mut encrypted).unwrap();
        let encryption = encryptor.finish();
        let encrypted_file = EncryptedFile::new(
            "mxc://example.org/encrypted".into(),
            encryption.encryption_info,
            encryption.hashes,
        );
        let mut corrupt = encrypted.clone();
        corrupt[0] ^= 1;
        let bodies = Arc::new(std::collections::HashMap::from([
            ("plain", original.clone()),
            ("encrypted", encrypted),
            ("corrupt", corrupt),
            ("empty", Vec::new()),
        ]));
        let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
        let captured = requests.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        struct Abort(JoinHandle<()>);
        impl Drop for Abort {
            fn drop(&mut self) {
                self.0.abort();
            }
        }
        let _server = Abort(tokio::spawn(async move {
            let mut jobs = JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let Ok((mut socket,_))=accepted else {return};
                        let bodies=bodies.clone(); let captured=captured.clone();
                        jobs.spawn(async move {
                            let mut bytes=Vec::new(); let mut chunk=[0;4096];
                            while !bytes.windows(4).any(|part|part==b"\r\n\r\n") {
                                let size=socket.read(&mut chunk).await.unwrap_or(0);
                                if size==0 || bytes.len()>65536 {return;}
                                bytes.extend_from_slice(&chunk[..size]);
                            }
                            let header=String::from_utf8_lossy(&bytes);
                            let path=header.lines().next().unwrap_or("").split_whitespace().nth(1).unwrap_or("");
                            let name=path.split('?').next().unwrap_or(path).rsplit('/').next().unwrap_or("");
                            let body=if let Some(body)=bodies.get(name) {
                                captured.lock().unwrap().push((path.to_owned(),header.to_ascii_lowercase().contains("authorization: bearer video-fixture-token")));
                                body.clone()
                            } else {b"{}".to_vec()};
                            let reply=format!("HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",body.len());
                            let _=socket.write_all(reply.as_bytes()).await; let _=socket.write_all(&body).await;
                        });
                    },
                    _=jobs.join_next(), if !jobs.is_empty()=>{},
                }
            }
        }));
        let client = Client::builder()
            .homeserver_url(url)
            .server_versions([MatrixVersion::V1_11])
            .build()
            .await
            .unwrap();
        client
            .restore_session(MatrixSession {
                meta: SessionMeta {
                    user_id: "@fixture:example.org".try_into().unwrap(),
                    device_id: "VIDEOFIXTURE".into(),
                },
                tokens: SessionTokens {
                    access_token: "video-fixture-token".into(),
                    refresh_token: None,
                },
            })
            .await
            .unwrap();
        let plain = fetch(client.clone(), descriptor(), None).await.unwrap();
        assert!(plain.matches_attachment(&descriptor()));
        assert_eq!(std::fs::read(plain.path()).unwrap(), original);
        let mut encrypted = descriptor();
        encrypted.source = MediaSource::Encrypted(Box::new(encrypted_file.clone()));
        assert_eq!(encrypted, encrypted.clone());
        let debug = format!("{encrypted:?}");
        assert!(
            !debug.contains("\"key\"") && !debug.contains("sha256") && !debug.contains("mxc://")
        );
        let decrypted = fetch(client.clone(), encrypted.clone(), None).await.unwrap();
        assert!(decrypted.matches_attachment(&encrypted));
        assert_eq!(std::fs::read(decrypted.path()).unwrap(), original);
        let mut bad = encrypted_file;
        bad.url = "mxc://example.org/corrupt".into();
        encrypted.source = MediaSource::Encrypted(Box::new(bad));
        assert!(fetch(client.clone(), encrypted, None).await.is_err());
        let mut empty = descriptor();
        empty.source = MediaSource::Plain("mxc://example.org/empty".into());
        assert!(fetch(client.clone(), empty, None).await.is_err());
        let count = requests.lock().unwrap().len();
        let mut oversized = descriptor();
        oversized.size = Some(MAX_FILE_BYTES as u64 + 1);
        assert!(fetch(client.clone(), oversized, None).await.is_err());
        assert_eq!(requests.lock().unwrap().len(), count, "metadata must prevent the request");

        let app = TestApp::new(20, 3);
        let outcomes = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = outcomes.clone();
        app.on_message(move |_, event: &BackendEvent| {
            if let BackendEvent::VideoLoaded { result, .. } = event {
                seen.lock().unwrap().push(result.clone());
            }
        });
        let mut service = Service::start(client, app.proxy().into());
        for total in 1..=2 {
            service
                .request("!room:example.org".into(), "$fixture".into(), descriptor())
                .unwrap();
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    app.advance(Duration::ZERO);
                    if outcomes.lock().unwrap().len() >= total {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
            })
            .await
            .unwrap();
        }
        assert_eq!(
            requests.lock().unwrap().len(),
            count + 1,
            "reopening a cached video must not download again"
        );
        assert!(
            requests
                .lock()
                .unwrap()
                .iter()
                .all(|(path, auth)| path.contains("/_matrix/client/v1/media/download/") && *auth)
        );
        let first = outcomes.lock().unwrap()[0].as_ref().unwrap().clone();
        let second = outcomes.lock().unwrap()[1].as_ref().unwrap().clone();
        assert!(Arc::ptr_eq(&first, &second));
        let path = first.path().to_owned();
        drop(first);
        drop(second);
        outcomes.lock().unwrap().clear();
        for _ in 0..opentui::app::PROXY_CAPACITY {
            app.proxy().post(|_| {}).unwrap();
        }
        service
            .request("!room:example.org".into(), "$fixture".into(), descriptor())
            .unwrap();
        tokio::time::sleep(Duration::from_millis(25)).await;
        tokio::time::timeout(Duration::from_secs(1), service.shutdown())
            .await
            .expect("shutdown must interrupt a cached-result delivery blocked by a full UI queue");
        assert!(
            !path.exists(),
            "shutdown must acknowledge only after its cached private files are released"
        );
    }

    #[tokio::test]
    async fn shutdown_cancels_an_unfinished_authenticated_download_without_waiting_for_its_timeout()
    {
        use matrix_sdk::authentication::matrix::MatrixSession;
        use matrix_sdk::ruma::api::MatrixVersion;
        use matrix_sdk::{SessionMeta, SessionTokens};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let started = Arc::new(tokio::sync::Notify::new());
        let received = started.clone();
        let server = tokio::spawn(async move {
            let mut jobs = JoinSet::new();
            loop {
                tokio::select! {
                    accepted=listener.accept()=> {
                        let Ok((mut socket,_))=accepted else {return};
                        let started=received.clone();
                        jobs.spawn(async move {
                            let mut buffer=[0;8192];
                            let size=socket.read(&mut buffer).await.unwrap_or(0);
                            let request=String::from_utf8_lossy(&buffer[..size]);
                            if request.contains("/media/download/") {
                                started.notify_one();
                                std::future::pending::<()>().await;
                            } else {
                                let _=socket.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{}").await;
                            }
                        });
                    },
                    _=jobs.join_next(), if !jobs.is_empty()=>{},
                }
            }
        });
        let client = Client::builder()
            .homeserver_url(url)
            .server_versions([MatrixVersion::V1_11])
            .build()
            .await
            .unwrap();
        client
            .restore_session(MatrixSession {
                meta: SessionMeta {
                    user_id: "@fixture:example.org".try_into().unwrap(),
                    device_id: "VIDEOCANCEL".into(),
                },
                tokens: SessionTokens {
                    access_token: "fixture-token".into(),
                    refresh_token: None,
                },
            })
            .await
            .unwrap();
        let app = opentui::testing::TestApp::new(20, 3);
        let mut service = Service::start(client, app.proxy().into());
        service
            .request("!room:example.org".into(), "$cancel".into(), descriptor())
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), started.notified())
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(1), service.shutdown())
            .await
            .expect("network cancellation must not wait for the120-second download timeout");
        server.abort();
        let _ = server.await;
    }
}
