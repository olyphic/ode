//! Authenticated, bounded audio preparation and one owned native decoder/output process.
use std::collections::VecDeque;
use std::fmt;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use futures::future::BoxFuture;
use matrix_sdk::Client;
use matrix_sdk::media::{MediaFormat, MediaRequestParameters};
use matrix_sdk::ruma::events::room::MediaSource;
use matrix_sdk::ruma::events::room::message::{AudioMessageEventContent, MessageType};
use sha2::{Digest, Sha256};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinHandle;

use super::audio_process;
use super::model::{BackendEvent, ViewKey};
use super::publish::Publisher;
use super::video::temp::{Scope, Workspace};
use crate::message::MessageEvent;

pub const MAX_FILE_BYTES: usize = 32 * 1024 * 1024;
pub const MAX_CACHE_BYTES: usize = 64 * 1024 * 1024;
pub const MAX_CACHE_FILES: usize = 2;
pub(super) const MAX_POSITION_MS: u64 = 30 * 60 * 1000;
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);
static PREPARE: OnceLock<Arc<tokio::sync::Semaphore>> = OnceLock::new();

pub(super) fn preparation_gate() -> Arc<tokio::sync::Semaphore> {
    PREPARE.get_or_init(|| Arc::new(tokio::sync::Semaphore::new(1))).clone()
}

#[cfg(any(target_os = "macos", test))]
fn supported_macos_version(version: &str) -> bool {
    let mut parts = version.trim().split('.');
    let Some(major) = parts.next().and_then(|part| part.parse::<u32>().ok()) else {
        return false;
    };
    let Some(minor) = parts.next().and_then(|part| part.parse::<u32>().ok()) else {
        return false;
    };
    major > 14 || (major == 14 && minor >= 2)
}

#[cfg(target_os = "macos")]
fn platform_available() -> bool {
    static AVAILABLE: OnceLock<bool> = OnceLock::new();
    *AVAILABLE.get_or_init(|| {
        use std::ffi::{c_char, c_int, c_void};
        unsafe extern "C" {
            fn sysctlbyname(
                name: *const c_char,
                old: *mut c_void,
                size: *mut usize,
                new: *mut c_void,
                new_size: usize,
            ) -> c_int;
        }
        let mut bytes = [0u8; 128];
        let mut size = bytes.len();
        // A bounded local kernel read avoids invoking a command or loading the
        // newer native helper on systems below its supported runtime floor.
        let result = unsafe {
            sysctlbyname(
                c"kern.osproductversion".as_ptr(),
                bytes.as_mut_ptr().cast(),
                &mut size,
                std::ptr::null_mut(),
                0,
            )
        };
        result == 0 &&
            size <= bytes.len() &&
            std::str::from_utf8(&bytes[..size])
                .is_ok_and(|version| supported_macos_version(version.trim_end_matches('\0')))
    })
}

#[cfg(not(target_os = "macos"))]
fn platform_available() -> bool {
    true
}

pub(crate) use super::audio_process::VideoDevicePermit;
pub(crate) fn claim_video_device() -> Result<VideoDevicePermit, String> {
    audio_process::claim_video_device()
}

#[derive(Clone)]
pub struct AudioAttachment {
    pub source: MediaSource,
    pub filename: String,
    pub caption: Option<String>,
    pub caption_revision: [u8; 32],
    pub mime: Option<String>,
    pub size: Option<u64>,
    pub duration_ms: Option<u64>,
    pub voice: bool,
    pub waveform: Vec<u8>,
}

impl fmt::Debug for AudioAttachment {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AudioAttachment")
            .field("source", &"[Matrix media source]")
            .field("size", &self.size)
            .field("duration_ms", &self.duration_ms)
            .field("voice", &self.voice)
            .field("waveform_bins", &self.waveform.len())
            .finish_non_exhaustive()
    }
}
impl PartialEq for AudioAttachment {
    fn eq(&self, other: &Self) -> bool {
        self.filename == other.filename &&
            self.caption == other.caption &&
            self.caption_revision == other.caption_revision &&
            self.mime == other.mime &&
            self.size == other.size &&
            self.duration_ms == other.duration_ms &&
            self.voice == other.voice &&
            self.waveform == other.waveform &&
            match (serde_json::to_value(&self.source), serde_json::to_value(&other.source)) {
                (Ok(a), Ok(b)) => a == b,
                _ => false,
            }
    }
}
impl Eq for AudioAttachment {}

fn bounded(text: &str) -> String {
    text.chars().take(512).collect()
}

struct HashWriter(Sha256);
impl Write for HashWriter {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.update(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

pub fn from_content(content: &AudioMessageEventContent) -> AudioAttachment {
    let info = content.info.as_deref();
    let mut revision = HashWriter(Sha256::new());
    // Stream escaped strings directly into the digest. Caption-only edits beyond
    // retained display bounds still invalidate the old accepted descriptor.
    serde_json::to_writer(&mut revision, &(&content.body, &content.filename, &content.formatted))
        .expect("typed caption serialization");
    let supplied = content.audio.as_ref();
    let samples: Vec<_> = supplied
        .map(|audio| {
            audio
                .waveform
                .iter()
                .take(4096)
                .map(|value| u64::from(value.get()))
                .collect()
        })
        .unwrap_or_default();
    let width = samples.len().div_ceil(256).max(1);
    let waveform = samples
        .chunks(width)
        .map(|chunk| ((chunk.iter().copied().max().unwrap_or(0).min(1024) * 255) / 1024) as u8)
        .collect();
    AudioAttachment {
        source: content.source.clone(),
        filename: bounded(content.filename()),
        caption: content.caption().map(bounded),
        caption_revision: revision.0.finalize().into(),
        mime: info.and_then(|info| info.mimetype.as_deref()).map(bounded),
        size: info.and_then(|info| info.size).map(u64::from),
        duration_ms: info
            .and_then(|info| info.duration)
            .or_else(|| supplied.map(|a| a.duration))
            .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)),
        voice: content.voice.is_some(),
        waveform,
    }
}

pub fn attachment(event: &MessageEvent) -> Option<AudioAttachment> {
    current(event, None)
}

pub fn current(event: &MessageEvent, item: Option<usize>) -> Option<AudioAttachment> {
    let mut attachment = if let Some(index) = item {
        use matrix_sdk::ruma::events::room::message::GalleryItemType;
        let MessageType::Gallery(content) = event.msgtype()? else {
            return None;
        };
        let GalleryItemType::Audio(content) = content.itemtypes.get(index)? else {
            return None;
        };
        from_content(content)
    } else {
        let MessageType::Audio(content) = event.msgtype()? else {
            return None;
        };
        from_content(content)
    };
    if let MessageEvent::Original(_, edits) = event &&
        let Some((key, _)) = edits.last_key_value()
    {
        let mut revision = HashWriter(Sha256::new());
        revision.0.update(b"ode-audio-accepted-edit-v1\0");
        revision.0.update(attachment.caption_revision);
        write!(&mut revision, "{}", key.id).expect("digest writer");
        attachment.caption_revision = revision.0.finalize().into();
    }
    Some(attachment)
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub view: ViewKey,
    pub event: String,
    pub item: Option<usize>,
    pub owner: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AudioControl {
    Play,
    Pause,
    Seek { position_ms: u64 },
    Mute { muted: bool },
    Stop,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PlaybackState {
    Ready,
    Playing,
    Paused,
    Seeking,
    Buffering,
    Ended,
    Stopping,
    Stopped,
}

#[derive(Clone, Debug)]
pub enum AudioUpdate {
    Loading,
    Ready {
        duration_ms: Option<u64>,
    },
    State {
        state: PlaybackState,
        position_ms: u64,
        duration_ms: Option<u64>,
        muted: bool,
    },
    Progress {
        position_ms: u64,
        consumed_frames: u64,
        buffered_frames: u64,
        underflows: u64,
    },
    Failed(String),
    Stopped,
}

pub type Validator = Arc<dyn Fn(Target, AudioAttachment) -> BoxFuture<'static, bool> + Send + Sync>;

pub struct AudioFile {
    file: tempfile::NamedTempFile,
    workspace: Workspace,
    size: usize,
}
impl fmt::Debug for AudioFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AudioFile")
            .field("size", &self.size)
            .finish_non_exhaustive()
    }
}
impl AudioFile {
    pub fn path(&self) -> &Path {
        self.file.path()
    }
    pub fn len(&self) -> usize {
        self.size
    }
    pub(super) fn lease_path(&self) -> PathBuf {
        self.workspace.lease_path()
    }
    pub(super) fn executable(&self) -> Result<tempfile::TempPath, String> {
        let suffix = if cfg!(windows) {
            ".audio-helper.exe"
        } else {
            ".audio-helper"
        };
        let mut file = self.workspace.file(suffix)?;
        let bytes = crate::audio_helper::BINARY;
        if format!("{:x}", Sha256::digest(bytes)) != crate::audio_helper::SHA256 {
            return Err("The installed audio helper is damaged. Rebuild Ode.".into());
        }
        file.write_all(bytes)
            .and_then(|_| file.flush())
            .map_err(|_| "Could not prepare the private audio helper.".to_owned())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(file.path(), std::fs::Permissions::from_mode(0o700))
                .map_err(|_| "Could not protect the audio helper.".to_owned())?;
        }
        Ok(file.into_temp_path())
    }
}

fn suffix(audio: &AudioAttachment) -> &'static str {
    match Path::new(&audio.filename)
        .extension()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
        .as_str()
    {
        "ogg" => ".ogg",
        "opus" => ".opus",
        "wav" => ".wav",
        "mp3" => ".mp3",
        _ => ".audio",
    }
}

fn prepare(scope: Scope, bytes: Vec<u8>, suffix: &'static str) -> Result<Arc<AudioFile>, String> {
    if bytes.is_empty() || bytes.len() > MAX_FILE_BYTES {
        return Err(
            "This audio is empty or exceeds the 32 MiB playback limit. Save it instead.".into()
        );
    }
    let workspace = scope.prepare()?;
    let mut file = workspace.file(suffix)?;
    file.write_all(&bytes)
        .and_then(|_| file.flush())
        .map_err(|_| "Could not prepare private audio input.".to_owned())?;
    Ok(Arc::new(AudioFile { file, workspace, size: bytes.len() }))
}

async fn fetch(
    client: &Client,
    audio: &AudioAttachment,
    epoch: &mut watch::Receiver<u64>,
) -> Result<Arc<AudioFile>, String> {
    let permit = tokio::select! {
        biased;
        _ = epoch.changed() => return Err("Audio loading stopped.".into()),
        permit = preparation_gate().acquire_owned() => permit.map_err(|_| "Audio preparation stopped.".to_owned())?,
    };
    if audio.size.is_some_and(|size| size > MAX_FILE_BYTES as u64) {
        return Err("This audio exceeds the 32 MiB playback limit. Save it instead.".into());
    }
    let source = MediaRequestParameters {
        source: audio.source.clone(),
        format: MediaFormat::File,
    };
    let media = client.media();
    let bytes = tokio::select! {
        biased;
        _ = epoch.changed() => return Err("Audio loading stopped.".into()),
        bytes = tokio::time::timeout(DOWNLOAD_TIMEOUT, media.get_media_content(&source, false)) => {
            bytes.map_err(|_| "Audio download timed out.".to_owned())?
                .map_err(|_| "Could not download or decrypt this audio. Retry or save the attachment.".to_owned())?
        }
    };
    let scope = Scope::for_client(client)?;
    let suffix = suffix(audio);
    let work = tokio::task::spawn_blocking(move || {
        let _permit = permit;
        prepare(scope, bytes, suffix)
    });
    tokio::select! {
        biased;
        _ = epoch.changed() => Err("Audio loading stopped.".into()),
        result = work => result.map_err(|_| "Could not prepare audio input.".to_owned())?,
    }
}

#[derive(Clone)]
pub(super) struct Request {
    pub(super) target: Target,
    pub(super) audio: AudioAttachment,
    pub(super) sequence: u64,
    pub(super) start_position_ms: u64,
}
pub(super) enum Command {
    Request(Request),
    Control(Target, AudioControl),
}
#[derive(Default)]
struct Admission {
    sequence: u64,
    owner: Option<u64>,
    retired_through: u64,
}

/// Synchronous bounded admission; all SDK and process work belongs to its actor.
pub struct AudioService {
    commands: Option<mpsc::Sender<Command>>,
    admission: Mutex<Admission>,
    epoch: watch::Sender<u64>,
    task: Option<JoinHandle<()>>,
    shutting_down: Arc<AtomicBool>,
}

impl AudioService {
    pub fn start(client: Client, publisher: Publisher, validate: Validator) -> Self {
        let (sender, receiver) = mpsc::channel(4);
        let (epoch, changed) = watch::channel(0);
        let shutting_down = Arc::new(AtomicBool::new(false));
        let task = tokio::spawn(run(
            client,
            publisher,
            validate,
            receiver,
            changed,
            shutting_down.clone(),
        ));
        Self {
            commands: Some(sender),
            admission: Mutex::new(Admission::default()),
            epoch,
            task: Some(task),
            shutting_down,
        }
    }
    #[cfg(test)]
    pub fn request(&self, target: Target, audio: AudioAttachment) -> Result<(), String> {
        self.request_at(target, audio, 0)
    }
    pub fn request_at(
        &self,
        target: Target,
        audio: AudioAttachment,
        start_position_ms: u64,
    ) -> Result<(), String> {
        let permit = self
            .commands
            .as_ref()
            .ok_or("Audio is shutting down.")?
            .try_reserve()
            .map_err(|_| "Audio is busy. Try again.".to_owned())?;
        let mut state = self.admission.lock().map_err(|_| "Audio admission failed.".to_owned())?;
        if target.owner <= state.retired_through {
            return Err("This audio request has already been stopped.".into());
        }
        state.sequence = state.sequence.wrapping_add(1);
        state.owner = Some(target.owner);
        self.epoch.send_replace(state.sequence);
        permit.send(Command::Request(Request {
            target,
            audio,
            sequence: state.sequence,
            start_position_ms: start_position_ms.min(MAX_POSITION_MS),
        }));
        Ok(())
    }
    pub fn control(&self, target: Target, control: AudioControl) -> Result<(), String> {
        if control == AudioControl::Stop {
            self.stop(target.owner);
            return Ok(());
        }
        self.commands
            .as_ref()
            .ok_or("Audio is shutting down.")?
            .try_send(Command::Control(target, control))
            .map_err(|_| "Audio controls are busy. Try again.".into())
    }
    pub fn stop(&self, owner: u64) {
        if let Ok(mut state) = self.admission.lock() {
            state.retired_through = state.retired_through.max(owner);
            if state.owner.is_some_and(|owner| owner <= state.retired_through) {
                state.sequence = state.sequence.wrapping_add(1);
                state.owner = None;
                self.epoch.send_replace(state.sequence);
            }
        }
    }
    pub fn retire(&self) {
        if let Ok(mut state) = self.admission.lock() {
            if let Some(owner) = state.owner {
                state.retired_through = state.retired_through.max(owner);
            }
            state.sequence = state.sequence.wrapping_add(1);
            state.owner = None;
            self.epoch.send_replace(state.sequence);
        }
    }
    pub async fn shutdown(mut self) {
        self.shutting_down.store(true, Ordering::Release);
        self.retire();
        self.commands.take();
        if let Some(task) = self.task.take() {
            let _ = task.await;
        }
    }
}
impl Drop for AudioService {
    fn drop(&mut self) {
        self.shutting_down.store(true, Ordering::Release);
        self.retire();
        self.commands.take(); /* actor retains leases until actual reap */
    }
}

async fn notify(
    publisher: &Publisher,
    request: &Request,
    update: AudioUpdate,
    shutdown: &AtomicBool,
    epoch: &watch::Receiver<u64>,
) -> bool {
    let critical = matches!(&update, AudioUpdate::Stopped);
    let event = BackendEvent::Audio {
        target: request.target.clone(),
        audio: request.audio.clone(),
        update,
    };
    loop {
        if shutdown.load(Ordering::Acquire) || (!critical && *epoch.borrow() != request.sequence) {
            return false;
        }
        match publisher.send(event.clone()) {
            Ok(()) => return true,
            Err(super::publish::PublishError::Closed) => return false,
            Err(super::publish::PublishError::Full) => {
                tokio::time::sleep(Duration::from_millis(20)).await
            },
        }
    }
}

async fn validate_request(
    validate: &Validator,
    request: &Request,
    epoch: &mut watch::Receiver<u64>,
) -> bool {
    if request.sequence != *epoch.borrow() {
        return false;
    }
    tokio::select! {
        biased;
        _ = epoch.changed() => false,
        result = tokio::time::timeout(Duration::from_millis(500), validate(request.target.clone(), request.audio.clone())) => result.unwrap_or(false),
    }
}

async fn run(
    client: Client,
    publisher: Publisher,
    validate: Validator,
    mut commands: mpsc::Receiver<Command>,
    mut epoch: watch::Receiver<u64>,
    shutting_down: Arc<AtomicBool>,
) {
    let mut cache: VecDeque<(AudioAttachment, Arc<AudioFile>)> = VecDeque::new();
    let mut pending = None;
    loop {
        let command = if let Some(command) = pending.take() {
            command
        } else {
            let Some(command) = commands.recv().await else {
                break;
            };
            command
        };
        let Command::Request(request) = command else {
            continue;
        };
        if request.sequence != *epoch.borrow_and_update() {
            notify(&publisher, &request, AudioUpdate::Stopped, &shutting_down, &epoch).await;
            continue;
        }
        if !validate_request(&validate, &request, &mut epoch).await {
            notify(&publisher, &request, AudioUpdate::Stopped, &shutting_down, &epoch).await;
            continue;
        }
        if !platform_available() {
            notify(&publisher, &request, AudioUpdate::Failed("In-app audio requires macOS 14.2 or later. Save the attachment or open it externally.".into()), &shutting_down, &epoch).await;
            notify(&publisher, &request, AudioUpdate::Stopped, &shutting_down, &epoch).await;
            continue;
        }
        if !notify(&publisher, &request, AudioUpdate::Loading, &shutting_down, &epoch).await {
            if request.sequence != *epoch.borrow() && !shutting_down.load(Ordering::Acquire) {
                notify(&publisher, &request, AudioUpdate::Stopped, &shutting_down, &epoch).await;
                continue;
            }
            return;
        }
        let file = if let Some(index) = cache.iter().position(|(audio, _)| audio == &request.audio)
        {
            let entry = cache.remove(index).unwrap();
            let file = entry.1.clone();
            cache.push_back(entry);
            Ok(file)
        } else {
            while cache.len() >= MAX_CACHE_FILES {
                cache.pop_front();
            }
            fetch(&client, &request.audio, &mut epoch).await
        };
        if request.sequence != *epoch.borrow_and_update() {
            notify(&publisher, &request, AudioUpdate::Stopped, &shutting_down, &epoch).await;
            continue;
        }
        let file = match file {
            Ok(file) => file,
            Err(error) => {
                notify(&publisher, &request, AudioUpdate::Failed(error), &shutting_down, &epoch)
                    .await;
                notify(&publisher, &request, AudioUpdate::Stopped, &shutting_down, &epoch).await;
                continue;
            },
        };
        if !validate_request(&validate, &request, &mut epoch).await {
            notify(&publisher, &request, AudioUpdate::Stopped, &shutting_down, &epoch).await;
            continue;
        }
        if !cache.iter().any(|(audio, _)| audio == &request.audio) {
            cache.push_back((request.audio.clone(), file.clone()));
            while cache.len() > MAX_CACHE_FILES ||
                cache.iter().map(|(_, file)| file.len()).sum::<usize>() > MAX_CACHE_BYTES
            {
                cache.pop_front();
            }
        }
        let (retired, next, error) = audio_process::play(
            file,
            request.clone(),
            publisher.clone(),
            validate.clone(),
            &mut commands,
            &mut epoch,
        )
        .await;
        if let Some(error) = error {
            notify(&publisher, &request, AudioUpdate::Failed(error), &shutting_down, &epoch).await;
        }
        if !retired {
            break;
        }
        pending = next;
        if !notify(&publisher, &request, AudioUpdate::Stopped, &shutting_down, &epoch).await {
            return;
        }
    }
}

pub(super) fn event(
    publisher: &Publisher,
    target: &Target,
    audio: &AudioAttachment,
    update: AudioUpdate,
) {
    // Never stall device retirement on a congested UI mailbox. Progress is coalescible.
    let _ = publisher.send(BackendEvent::Audio {
        target: target.clone(),
        audio: audio.clone(),
        update,
    });
}

pub(super) fn command_for_process(command: Command, target: &Target) -> Option<AudioControl> {
    match command {
        Command::Control(other, control) if &other == target => Some(control),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use matrix_sdk::ruma::api::MatrixVersion;

    use super::super::publish::{EventSink, PublishError};
    use super::*;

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
    fn descriptor() -> AudioAttachment {
        from_content(&serde_json::from_value(serde_json::json!({
            "body":"PRIVATE.ogg", "url":"mxc://example.org/PRIVATE", "info":{"mimetype":"audio/ogg","duration":1200,"size":4}
        })).unwrap())
    }
    fn target(owner: u64) -> Target {
        Target {
            view: ViewKey { room: "!r:example.org".into(), thread: None },
            event: "$e".into(),
            item: None,
            owner,
        }
    }
    fn admission_service() -> (AudioService, mpsc::Receiver<Command>) {
        let (sender, receiver) = mpsc::channel(4);
        let (epoch, _) = watch::channel(0);
        (
            AudioService {
                commands: Some(sender),
                admission: Mutex::new(Admission::default()),
                epoch,
                task: None,
                shutting_down: Arc::new(AtomicBool::new(false)),
            },
            receiver,
        )
    }

    #[test]
    fn macos_runtime_floor_accepts_newer_releases_and_rejects_unknown_versions() {
        for version in ["14.2", "14.2.1", "14.10", "15.0", "26.1"] {
            assert!(supported_macos_version(version), "{version}");
        }
        for version in ["13.7.2", "14.0", "14.1.9", "", "unknown", "14", "14.beta"] {
            assert!(!supported_macos_version(version), "{version}");
        }
    }

    #[test]
    fn typed_descriptor_bounds_waveform_and_hashes_caption_beyond_display_bound() {
        let mut value = serde_json::json!({
            "body":format!("{}a", "x".repeat(600)), "filename":"PRIVATE.ogg", "url":"mxc://example.org/PRIVATE",
            "info":{"duration":1200}, "org.matrix.msc3245.voice":{},
            "org.matrix.msc1767.audio":{"duration":9000,"waveform":vec![512;8000]}
        });
        let content: AudioMessageEventContent = serde_json::from_value(value.clone()).unwrap();
        let first = from_content(&content);
        assert!(first.voice);
        assert_eq!(first.duration_ms, Some(1200));
        assert!(first.waveform.len() <= 256);
        assert!(!format!("{first:?}").contains("PRIVATE"));
        value["body"] = format!("{}b", "x".repeat(600)).into();
        let second = from_content(&serde_json::from_value(value).unwrap());
        assert_eq!(first.caption, second.caption);
        assert_ne!(first, second);
    }

    #[test]
    fn coalesced_stop_frontier_cancels_queued_owners_but_late_stop_preserves_newer() {
        let (service, _commands) = admission_service();
        service.request(target(1), descriptor()).unwrap();
        service.stop(3);
        assert!(service.request(target(2), descriptor()).is_err());
        service.request(target(4), descriptor()).unwrap();
        let epoch = *service.epoch.borrow();
        service.stop(1);
        assert_eq!(*service.epoch.borrow(), epoch);
        assert_eq!(service.admission.lock().unwrap().owner, Some(4));
    }

    #[test]
    fn full_command_queue_does_not_lose_stop_or_replace_current_owner() {
        let (service, _commands) = admission_service();
        for owner in 1..=4 {
            service.request(target(owner), descriptor()).unwrap();
        }
        let epoch = *service.epoch.borrow();
        assert!(service.request(target(5), descriptor()).is_err());
        assert_eq!(*service.epoch.borrow(), epoch);
        service.stop(4);
        assert_ne!(*service.epoch.borrow(), epoch);
        assert_eq!(service.admission.lock().unwrap().owner, None);
    }

    #[test]
    fn resume_request_keeps_exact_target_and_descriptor_and_bounds_position() {
        let (service, mut commands) = admission_service();
        let expected = descriptor();
        service.request_at(target(1), expected.clone(), u64::MAX).unwrap();
        let Command::Request(request) = commands.try_recv().unwrap() else {
            panic!("request expected")
        };
        assert_eq!(request.target, target(1));
        assert_eq!(request.audio, expected);
        assert_eq!(request.start_position_ms, MAX_POSITION_MS);
        service.stop(1);
        assert!(service.request_at(target(1), descriptor(), 100).is_err());
    }

    #[test]
    fn accepted_edit_beyond_bounded_waveform_invalidates_the_descriptor() {
        let edited = |id: &str, last_amplitude: u16| {
            let mut waveform = vec![0u16; 4097];
            waveform[4096] = last_amplitude;
            let content = serde_json::json!({"msgtype":"m.audio", "body":"voice.ogg",
                "url":"mxc://example.org/voice", "org.matrix.msc1767.audio":{"duration":1000,"waveform":waveform}});
            let mut event = MessageEvent::Original(
                Box::new(
                    serde_json::from_value(serde_json::json!({
                        "type":"m.room.message", "room_id":"!room:example.org", "event_id":"$voice",
                        "sender":"@user:example.org", "origin_server_ts":1700000000000u64,
                        "content":content
                    }))
                    .unwrap(),
                ),
                Default::default(),
            );
            if let MessageEvent::Original(original, edits) = &mut event {
                edits.insert(
                    crate::message::MessageKey {
                        order: 0,
                        ts: original.origin_server_ts.into(),
                        id: crate::message::MessageId::Origin(id.try_into().unwrap()),
                    },
                    serde_json::from_value(content).unwrap(),
                );
            }
            event
        };
        let first = edited("$edit1", 1);
        let second = edited("$edit2", 2);
        let unbound = |event: &MessageEvent| {
            let MessageType::Audio(content) = event.msgtype().unwrap() else {
                panic!("audio expected")
            };
            from_content(content)
        };
        assert_eq!(unbound(&first), unbound(&second), "bounded waveform does not scan sample 4097");
        assert_ne!(
            attachment(&first),
            attachment(&second),
            "accepted edit identity retires remembered audio"
        );
    }

    #[tokio::test]
    async fn full_ui_mailbox_loading_is_cancelable_and_stopped_ack_is_retained() {
        let (sender, mut receiver) = mpsc::channel(1);
        let publisher = Publisher::new(Sink(sender));
        publisher.send(BackendEvent::Notice("full".into())).unwrap();
        let (epoch, changed) = watch::channel(1);
        let request = Request {
            target: target(1),
            audio: descriptor(),
            sequence: 1,
            start_position_ms: 0,
        };
        let shutdown = Arc::new(AtomicBool::new(false));
        let task = tokio::spawn({
            let publisher = publisher.clone();
            let request = request.clone();
            let shutdown = shutdown.clone();
            let changed = changed.clone();
            async move { notify(&publisher, &request, AudioUpdate::Loading, &shutdown, &changed).await }
        });
        tokio::task::yield_now().await;
        epoch.send_replace(2);
        assert!(!tokio::time::timeout(Duration::from_secs(1), task).await.unwrap().unwrap());
        let stopped = tokio::spawn(async move {
            notify(&publisher, &request, AudioUpdate::Stopped, &shutdown, &changed).await
        });
        tokio::task::yield_now().await;
        assert!(!stopped.is_finished());
        receiver.recv().await.unwrap();
        assert!(
            tokio::time::timeout(Duration::from_secs(1), stopped)
                .await
                .unwrap()
                .unwrap()
        );
        assert!(matches!(
            receiver.recv().await,
            Some(BackendEvent::Audio { update: AudioUpdate::Stopped, .. })
        ));
    }

    #[tokio::test]
    async fn reversed_queued_completions_after_stop_never_fetch_or_play_and_ack_each_owner() {
        let client = Client::builder()
            .homeserver_url("http://127.0.0.1:9")
            .server_versions([MatrixVersion::V1_11])
            .build()
            .await
            .unwrap();
        let (sender, mut receiver) = mpsc::channel(4);
        let service = AudioService::start(
            client,
            Publisher::new(Sink(sender)),
            Arc::new(|_, _| Box::pin(async { false })),
        );
        service.request(target(1), descriptor()).unwrap();
        service.request(target(2), descriptor()).unwrap();
        service.stop(2);
        for owner in 1..=2 {
            let event = tokio::time::timeout(Duration::from_secs(1), receiver.recv())
                .await
                .unwrap()
                .unwrap();
            assert!(
                matches!(event,BackendEvent::Audio{target,update:AudioUpdate::Stopped,..} if target.owner == owner)
            );
        }
        assert!(receiver.try_recv().is_err());
        service.shutdown().await;
    }

    #[tokio::test]
    async fn late_old_validation_cannot_admit_after_a_newer_owner_completes() {
        let old_release = Arc::new(tokio::sync::Notify::new());
        let old_entered = Arc::new(tokio::sync::Notify::new());
        let validate: Validator = Arc::new({
            let old_release = old_release.clone();
            let old_entered = old_entered.clone();
            move |target, _| {
                let old_release = old_release.clone();
                let old_entered = old_entered.clone();
                Box::pin(async move {
                    if target.owner == 1 {
                        old_entered.notify_one();
                        old_release.notified().await;
                    }
                    true
                })
            }
        });
        let (epoch, mut old_epoch) = watch::channel(1);
        let old = Request {
            target: target(1),
            audio: descriptor(),
            sequence: 1,
            start_position_ms: 0,
        };
        let task = tokio::spawn({
            let validate = validate.clone();
            async move { validate_request(&validate, &old, &mut old_epoch).await }
        });
        old_entered.notified().await;
        epoch.send_replace(2);
        let mut new_epoch = epoch.subscribe();
        let new = Request {
            target: target(2),
            audio: descriptor(),
            sequence: 2,
            start_position_ms: 0,
        };
        assert!(validate_request(&validate, &new, &mut new_epoch).await);
        old_release.notify_one();
        assert!(!task.await.unwrap());
    }

    #[test]
    fn private_input_and_verified_executable_share_a_live_lease() {
        let file = prepare(Scope::isolated().unwrap(), vec![1, 2, 3], ".ogg").unwrap();
        let directory = file.path().parent().unwrap().to_owned();
        let lease = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(file.lease_path())
            .unwrap();
        assert!(lease.try_lock().is_err());
        let executable = file.executable().unwrap();
        assert_eq!(
            format!("{:x}", Sha256::digest(std::fs::read(&executable).unwrap())),
            crate::audio_helper::SHA256
        );
        drop(executable);
        drop(lease);
        drop(file);
        assert!(!directory.exists());
    }
}
