//! Optional first-frame extraction and persistent PNGs in the account's SDK image cache.
//! Video originals remain private session files; synthetic cache MXCs are never downloaded.
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use image::{ImageFormat, ImageReader};
use matrix_sdk::Client;
use matrix_sdk::media::{MediaFormat, MediaRequestParameters};
use matrix_sdk::ruma::events::room::MediaSource;
use sha2::{Digest, Sha256};
use tokio::io::AsyncReadExt;
use tokio::sync::watch;
use zeroize::Zeroizing;

use super::image_cache;
use super::video::{VideoAttachment, VideoFile};

const VERSION: &str = "ode-video-first-frame-v1";
const MAX_PNG_BYTES: usize = 4 * 1024 * 1024;
const EXTRACT_TIMEOUT: Duration = Duration::from_secs(10);
pub(super) type Poster = Result<Option<Arc<Vec<u8>>>, String>;

fn key(client: &Client, video: &VideoAttachment) -> Option<MediaRequestParameters> {
    scoped_key(client.user_id()?.as_str(), client.homeserver().as_str(), video)
}

fn scoped_key(
    user: &str,
    homeserver: &str,
    video: &VideoAttachment,
) -> Option<MediaRequestParameters> {
    let mut material = Zeroizing::new(Vec::new());
    let thumbnail = video
        .thumbnail
        .as_ref()
        .map(|image| (&image.source, image.width, image.height, image.mime.as_deref(), image.size));
    serde_json::to_writer(
        &mut *material,
        &(
            VERSION,
            user,
            homeserver,
            &video.source,
            &video.filename,
            video.width,
            video.height,
            video.duration_ms,
            video.size,
            video.mime.as_deref(),
            thumbnail,
        ),
    )
    .ok()?;
    let digest = Sha256::digest(&*material);
    Some(MediaRequestParameters {
        source: MediaSource::Plain(
            format!("mxc://ode-video-poster-cache.invalid/v1_{digest:x}").into(),
        ),
        format: MediaFormat::File,
    })
}

fn valid_png(bytes: &[u8]) -> bool {
    if bytes.is_empty() || bytes.len() > MAX_PNG_BYTES {
        return false;
    }
    let Ok(reader) = ImageReader::new(std::io::Cursor::new(bytes)).with_guessed_format() else {
        return false;
    };
    if reader.format() != Some(ImageFormat::Png) {
        return false;
    }
    let Ok((width, height)) = reader.into_dimensions() else {
        return false;
    };
    if width == 0 || height == 0 || width > 960 || height > 720 {
        return false;
    }
    let mut reader = ImageReader::with_format(std::io::Cursor::new(bytes), ImageFormat::Png);
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(960);
    limits.max_image_height = Some(720);
    limits.max_alloc = Some(64 * 1024 * 1024);
    reader.limits(limits);
    reader.decode().is_ok()
}

pub(super) async fn cached(client: &Client, video: &VideoAttachment) -> Option<Arc<Vec<u8>>> {
    let request = key(client, video)?;
    let bytes = image_cache::read(client, &request).await?;
    let checked = tokio::task::spawn_blocking(move || valid_png(&bytes).then_some(bytes))
        .await
        .ok()?;
    if let Some(bytes) = checked {
        Some(Arc::new(bytes))
    } else {
        image_cache::remove(client, &request).await;
        None
    }
}

fn executable(path: &Path) -> bool {
    if !path.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        path.metadata().is_ok_and(|meta| meta.permissions().mode() & 0o111 != 0)
    }
    #[cfg(not(unix))]
    true
}

fn ffmpeg() -> Option<PathBuf> {
    let name = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    if let Some(paths) = std::env::var_os("PATH") {
        for directory in std::env::split_paths(&paths) {
            let path = directory.join(name);
            if executable(&path) {
                return Some(path);
            }
        }
    }
    [
        "/run/current-system/sw/bin/ffmpeg",
        "/opt/homebrew/bin/ffmpeg",
        "/usr/local/bin/ffmpeg",
        "/usr/bin/ffmpeg",
    ]
    .into_iter()
    .map(PathBuf::from)
    .find(|path| executable(path))
}

#[cfg(test)]
pub(super) fn extractor_available() -> bool {
    ffmpeg().is_some()
}

pub(super) async fn stop(cancellation: &mut watch::Receiver<bool>) {
    if !*cancellation.borrow_and_update() {
        let _ = cancellation.changed().await;
    }
}

async fn extract(
    binary: &Path,
    file: &VideoFile,
    mut cancellation: watch::Receiver<bool>,
) -> Poster {
    if *cancellation.borrow() {
        return Ok(None);
    }
    let mut command = tokio::process::Command::new(binary);
    command
        .args([
            "-nostdin",
            "-hide_banner",
            "-loglevel",
            "error",
            "-max_alloc",
            "67108864",
            "-protocol_whitelist",
            "file,pipe",
            "-threads",
            "1",
            "-i",
        ])
        .arg(file.path())
        .args([
            "-map",
            "0:v:0",
            "-frames:v",
            "1",
            "-an",
            "-sn",
            "-dn",
            "-vf",
            "scale=w='min(iw,960)':h='min(ih,720)':force_original_aspect_ratio=decrease",
            "-threads",
            "1",
            "-f",
            "image2pipe",
            "-vcodec",
            "png",
            "pipe:1",
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let mut child = match command.spawn() {
        Ok(child) => child,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(_) => return Err("Could not generate a video thumbnail. Use Play instead.".into()),
    };
    let Some(output) = child.stdout.take() else {
        return Ok(None);
    };
    let outcome = {
        let operation = async {
            let mut bytes = Vec::new();
            output
                .take(MAX_PNG_BYTES as u64 + 1)
                .read_to_end(&mut bytes)
                .await
                .map_err(|_| "Could not read the video thumbnail.".to_owned())?;
            if bytes.len() > MAX_PNG_BYTES {
                return Err("Video thumbnail is too large.".to_owned());
            }
            let status = child
                .wait()
                .await
                .map_err(|_| "Could not generate the video thumbnail.".to_owned())?;
            if !status.success() {
                return Ok(None);
            }
            Ok(Some(bytes))
        };
        tokio::select! {
            biased;
            _ = stop(&mut cancellation) => Ok(None),
            outcome = tokio::time::timeout(EXTRACT_TIMEOUT, operation) => outcome.unwrap_or_else(|_|Err("Video thumbnail generation timed out. Use Play instead.".into())),
        }
    };
    if child.id().is_some() {
        let _ = child.kill().await;
        let _ = child.wait().await;
    }
    let Some(bytes) = outcome? else {
        return Ok(None);
    };
    tokio::task::spawn_blocking(move || {
        if valid_png(&bytes) {
            Ok(Some(Arc::new(bytes)))
        } else {
            Err("This video thumbnail could not be decoded. Use Play instead.".into())
        }
    })
    .await
    .map_err(|_| "Could not prepare the video thumbnail.".to_owned())?
}

pub(super) async fn generate(
    client: Client,
    video: VideoAttachment,
    file: Arc<VideoFile>,
    mut cancellation: watch::Receiver<bool>,
) -> Poster {
    let hit = tokio::select! {
        biased;
        _ = stop(&mut cancellation) => return Ok(None),
        hit = cached(&client,&video) => hit,
    };
    if hit.is_some() {
        return Ok(hit);
    }
    let Some(binary) = ffmpeg() else {
        return Ok(None);
    };
    let result = extract(&binary, &file, cancellation).await?;
    if let (Some(png), Some(request)) = (&result, key(&client, &video)) {
        image_cache::write(&client, &request, png).await;
    }
    Ok(result)
}

/// Optional upload metadata: failure to prepare a thumbnail never prevents sending the video.
pub(super) async fn upload_thumbnail(
    client: &Client,
    bytes: &[u8],
    filename: &str,
    mime: &mime::Mime,
    maximum: Option<u64>,
    preparation: Arc<tokio::sync::SemaphorePermit<'static>>,
) -> Option<matrix_sdk::attachment::Thumbnail> {
    let binary = ffmpeg();
    upload_thumbnail_guarded(
        binary.as_deref(),
        bytes,
        filename,
        mime,
        maximum,
        Some(preparation),
        super::video::TempScope::for_client(client).ok(),
    )
    .await
}

#[cfg(test)]
async fn upload_thumbnail_with(
    binary: Option<&Path>,
    bytes: &[u8],
    filename: &str,
    mime: &mime::Mime,
    maximum: Option<u64>,
) -> Option<matrix_sdk::attachment::Thumbnail> {
    upload_thumbnail_guarded(
        binary,
        bytes,
        filename,
        mime,
        maximum,
        None,
        super::video::TempScope::isolated().ok(),
    )
    .await
}

async fn upload_thumbnail_guarded(
    binary: Option<&Path>,
    bytes: &[u8],
    filename: &str,
    mime: &mime::Mime,
    maximum: Option<u64>,
    preparation: Option<Arc<tokio::sync::SemaphorePermit<'static>>>,
    scope: Option<super::video::TempScope>,
) -> Option<matrix_sdk::attachment::Thumbnail> {
    if mime.type_() != mime::VIDEO || bytes.is_empty() || bytes.len() > super::video::MAX_FILE_BYTES
    {
        return None;
    }
    let binary = binary?;
    let scope = scope?;
    let extension = super::video::suffix(filename, Some(mime.as_ref()));
    let bytes = bytes.to_vec();
    let file = tokio::task::spawn_blocking(move || {
        // Cancelling the async upload cannot free its preparation slot while this owned copy is
        // still being written. The temporary file cleans itself up if its result is unclaimed.
        let _preparation = preparation;
        super::video::private_file(scope, bytes, extension)
    })
    .await
    .ok()?
    .ok()?;
    // The sender lives across extraction; dropping this future still kills the owned process and
    // releases its input file. No cache/network lookup is involved when preparing an upload.
    let (_keepalive, cancellation) = watch::channel(false);
    let png = extract(binary, &file, cancellation).await.ok()??;
    super::upload_limits::check(png.len() as u64, maximum).ok()?;
    let (width, height) =
        ImageReader::with_format(std::io::Cursor::new(png.as_slice()), ImageFormat::Png)
            .into_dimensions()
            .ok()?;
    let size = matrix_sdk::ruma::UInt::new(png.len() as u64)?;
    Some(matrix_sdk::attachment::Thumbnail {
        data: Arc::try_unwrap(png).unwrap_or_else(|png| png.as_ref().clone()),
        content_type: mime::IMAGE_PNG,
        width: width.into(),
        height: height.into(),
        size,
    })
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU64, Ordering};

    use matrix_sdk::authentication::matrix::MatrixSession;
    use matrix_sdk::ruma::api::MatrixVersion;
    use matrix_sdk::{SessionMeta, SessionTokens};

    use super::*;

    fn video() -> VideoAttachment {
        VideoAttachment {
            source: MediaSource::Plain("mxc://example.org/clip".into()),
            filename: "fixture.mov".into(),
            caption_revision: [0; 32],
            thumbnail: None,
            width: Some(64),
            height: Some(32),
            duration_ms: Some(8000),
            size: Some(15 * 1024 * 1024),
            mime: Some("video/quicktime".into()),
        }
    }

    fn encrypted() -> MediaSource {
        serde_json::from_value(serde_json::json!({"file": {
            "url":"mxc://example.org/private", "key":{"kty":"oct","key_ops":["encrypt","decrypt"],"alg":"A256CTR","k":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA","ext":true},
            "iv":"AAAAAAAAAAAAAAAAAAAAAA", "hashes":{"sha256":"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}, "v":"v2"
        }})).unwrap()
    }

    fn uri(user: &str, server: &str, video: &VideoAttachment) -> String {
        match scoped_key(user, server, video).unwrap().source {
            MediaSource::Plain(uri) => uri.to_string(),
            _ => unreachable!(),
        }
    }

    #[test]
    fn poster_keys_isolate_accounts_servers_metadata_and_complete_encryption_material() {
        let mut video = video();
        video.source = encrypted();
        let first = uri("@one:example.org", "https://one.example.org/", &video);
        assert!(first.starts_with("mxc://ode-video-poster-cache.invalid/v1_"));
        assert!(!first.contains("AAAAAAAA") && !first.contains("private"));
        assert_ne!(first, uri("@two:example.org", "https://one.example.org/", &video));
        assert_ne!(first, uri("@one:example.org", "https://two.example.org/", &video));
        let mut changed = video.clone();
        changed.width = Some(65);
        assert_ne!(first, uri("@one:example.org", "https://one.example.org/", &changed));
        for field in ["key", "iv", "hash"] {
            let mut wire = serde_json::to_value(&video.source).unwrap();
            match field {
                "key" => {
                    wire["file"]["key"]["k"] = "AQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into()
                },
                "iv" => wire["file"]["iv"] = "AQAAAAAAAAAAAAAAAAAAAA".into(),
                _ => {
                    wire["file"]["hashes"]["sha256"] =
                        "AQAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA".into()
                },
            }
            changed = video.clone();
            changed.source = serde_json::from_value(wire).unwrap();
            assert_ne!(first, uri("@one:example.org", "https://one.example.org/", &changed));
        }
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        let mut output = std::io::Cursor::new(Vec::new());
        image::DynamicImage::new_rgba8(width, height)
            .write_to(&mut output, ImageFormat::Png)
            .unwrap();
        output.into_inner()
    }

    #[test]
    fn only_complete_bounded_pngs_are_cache_hits() {
        assert!(valid_png(&png(64, 32)));
        assert!(valid_png(&png(960, 720)));
        assert!(!valid_png(&png(961, 1)));
        assert!(!valid_png(&png(1, 721)));
        assert!(!valid_png(b"not a png"));
        assert!(!valid_png(&vec![0; MAX_PNG_BYTES + 1]));
        let mut truncated = png(64, 32);
        truncated.truncate(truncated.len() / 2);
        assert!(!valid_png(&truncated));
    }

    async fn sqlite_client(directory: &Path) -> Client {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let client = Client::builder()
            .homeserver_url("http://127.0.0.1:9")
            .server_versions([MatrixVersion::V1_11])
            .cross_process_store_config(
                matrix_sdk::cross_process_lock::CrossProcessLockConfig::MultiProcess {
                    holder_name: format!("poster-fixture-{}", NEXT.fetch_add(1, Ordering::Relaxed)),
                },
            )
            .sqlite_store_with_cache_path(directory.join("state"), directory.join("cache"), None)
            .build()
            .await
            .unwrap();
        client
            .restore_session(MatrixSession {
                meta: SessionMeta {
                    user_id: "@fixture:example.org".try_into().unwrap(),
                    device_id: "POSTERFIXTURE".into(),
                },
                tokens: SessionTokens {
                    access_token: "fixture-token".into(),
                    refresh_token: None,
                },
            })
            .await
            .unwrap();
        client
            .media()
            .set_media_retention_policy(Default::default())
            .await
            .unwrap();
        client
    }

    #[tokio::test]
    async fn an_extracted_poster_survives_offline_sqlite_reopen_without_persisting_the_original() {
        let Some(_binary) = ffmpeg() else { return };
        let directory = tempfile::tempdir().unwrap();
        let client = sqlite_client(directory.path()).await;
        let mut video = video();
        video.source = encrypted();
        let file = VideoFile::from_bytes(
            include_bytes!("../../scripts/fixtures/video-smoke.mov").to_vec(),
            "fixture.mov",
        )
        .unwrap();
        let original = file.path().to_owned();
        let (_cancel, receiver) = watch::channel(false);
        let poster = generate(client.clone(), video.clone(), file.clone(), receiver)
            .await
            .unwrap()
            .expect("installed ffmpeg must extract the fixture's first frame");
        let dimensions = ImageReader::new(std::io::Cursor::new(poster.as_slice()))
            .with_guessed_format()
            .unwrap()
            .into_dimensions()
            .unwrap();
        assert_eq!(dimensions, (64, 32), "tiny videos must not be upscaled");
        assert!(
            client
                .media_store()
                .lock()
                .await
                .unwrap()
                .get_media_content(&MediaRequestParameters {
                    source: video.source.clone(),
                    format: MediaFormat::File
                })
                .await
                .unwrap()
                .is_none()
        );
        drop(file);
        assert!(!original.exists());
        client.media_store().close().await.unwrap();
        drop(client);
        let reopened = sqlite_client(directory.path()).await;
        assert_eq!(cached(&reopened, &video).await.unwrap(), poster);
        let mut edited = video.clone();
        edited.source = MediaSource::Plain("mxc://example.org/private".into());
        assert!(
            cached(&reopened, &edited).await.is_none(),
            "plaintext and encrypted media cannot share poster keys"
        );
        let request = key(&reopened, &video).unwrap();
        image_cache::write(&reopened, &request, b"invalid cache entry").await;
        assert!(cached(&reopened, &video).await.is_none());
        assert!(image_cache::read(&reopened, &request).await.is_none());
        reopened.media_store().close().await.unwrap();
    }

    #[tokio::test]
    async fn a_missing_optional_extractor_is_a_cache_miss_without_environment_mutation() {
        let directory = tempfile::tempdir().unwrap();
        let file = VideoFile::from_bytes(b"fixture".to_vec(), "fixture.mov").unwrap();
        let (_cancel, receiver) = watch::channel(false);
        assert!(
            extract(&directory.path().join("no-ffmpeg"), &file, receiver)
                .await
                .unwrap()
                .is_none()
        );
    }

    async fn service_poster(
        client: Client,
        video: VideoAttachment,
    ) -> (Arc<Vec<u8>>, Vec<PathBuf>) {
        use super::super::model::BackendEvent;
        let app = opentui::testing::TestApp::new(20, 3);
        let poster = Arc::new(std::sync::Mutex::new(None));
        let paths = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = poster.clone();
        let files = paths.clone();
        app.on_message(move |_, event: &BackendEvent| {
            match event {
                BackendEvent::VideoLoaded { result: Ok(file), .. } => {
                    files.lock().unwrap().push(file.path().to_owned())
                },
                BackendEvent::VideoPosterLoaded { result, .. } => {
                    *seen.lock().unwrap() = Some(result.clone())
                },
                _ => {},
            }
        });
        let mut service = super::super::video::Service::start(client, app.proxy().into());
        service
            .request_poster("!room:example.org".into(), "$legacy".into(), video, false)
            .unwrap();
        tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                app.advance(Duration::ZERO);
                if poster.lock().unwrap().is_some() {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        let result = poster
            .lock()
            .unwrap()
            .take()
            .unwrap()
            .unwrap()
            .expect("cached original or poster must yield a PNG without downloading");
        service.shutdown().await;
        let files = paths.lock().unwrap().clone();
        assert!(
            files.iter().all(|path| !path.exists()),
            "session-only playback files must be removed after poster work finishes"
        );
        (result, files)
    }

    #[tokio::test]
    async fn legacy_unknown_size_uploaded_cache_generates_a_poster_without_http_and_reopens_offline()
     {
        let Some(_binary) = ffmpeg() else { return };
        let directory = tempfile::tempdir().unwrap();
        let client = sqlite_client(directory.path()).await;
        let mut video = video();
        video.size = None;
        video.source = encrypted();
        let original = MediaRequestParameters {
            source: video.source.clone(),
            format: MediaFormat::File,
        };
        // This mirrors the SDK's uploaded-media cache: bytes are already decrypted even when the
        // public media descriptor carries an encrypted Matrix source.
        image_cache::write(
            &client,
            &original,
            include_bytes!("../../scripts/fixtures/video-smoke.mov"),
        )
        .await;
        let (first, files) = service_poster(client.clone(), video.clone()).await;
        assert_eq!(
            files.len(),
            1,
            "the existing local upload cache should provide the private input file"
        );
        image_cache::remove(&client, &original).await;
        client.media_store().close().await.unwrap();
        drop(client);
        let reopened = sqlite_client(directory.path()).await;
        let (second, files) = service_poster(reopened.clone(), video).await;
        assert_eq!(first, second);
        assert!(
            files.is_empty(),
            "a reopened PNG hit must not recreate or fetch an original video"
        );
        reopened.media_store().close().await.unwrap();
    }

    #[cfg(unix)]
    fn executable_fixture(directory: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = directory.join("ffmpeg-fixture");
        let shell = std::env::var_os("ODE_TEST_SHELL").unwrap_or_else(|| "/bin/sh".into());
        std::fs::write(&path, format!("#!{}\n{body}\n", Path::new(&shell).display())).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cancellation_kills_and_reaps_the_extractor_before_releasing_its_video_file() {
        let directory = tempfile::tempdir().unwrap();
        let binary =
            executable_fixture(directory.path(), "printf '%s' \"$$\" > \"$0.pid\"\nexec sleep 30");
        let file = VideoFile::from_bytes(b"fixture".to_vec(), "fixture.mov").unwrap();
        let (cancel, receiver) = watch::channel(false);
        let task = tokio::spawn(async move { extract(&binary, &file, receiver).await });
        let pidfile = directory.path().join("ffmpeg-fixture.pid");
        let pid: i32 = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Ok(pid) = std::fs::read_to_string(&pidfile) &&
                    let Ok(pid) = pid.parse()
                {
                    break pid;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        cancel.send_replace(true);
        assert!(
            tokio::time::timeout(Duration::from_secs(2), task)
                .await
                .unwrap()
                .unwrap()
                .unwrap()
                .is_none()
        );
        assert_eq!(
            unsafe { libc::kill(pid, 0) },
            -1,
            "the extractor must already have been reaped"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn excessive_extractor_output_is_bounded_and_terminated() {
        let directory = tempfile::tempdir().unwrap();
        let binary = executable_fixture(directory.path(), "exec head -c 4194305 /dev/zero");
        let file = VideoFile::from_bytes(b"fixture".to_vec(), "fixture.mov").unwrap();
        let (_cancel, receiver) = watch::channel(false);
        assert!(extract(&binary, &file, receiver).await.unwrap_err().contains("too large"));
    }

    #[tokio::test]
    async fn upload_thumbnail_metadata_matches_valid_png_and_optional_failures_are_video_only() {
        let bytes = include_bytes!("../../scripts/fixtures/video-smoke.mov");
        let mime = "video/quicktime".parse().unwrap();
        assert!(
            upload_thumbnail_with(None, bytes, "fixture.mov", &mime, None)
                .await
                .is_none()
        );
        let directory = tempfile::tempdir().unwrap();
        assert!(
            upload_thumbnail_with(
                Some(&directory.path().join("missing-ffmpeg")),
                bytes,
                "fixture.mov",
                &mime,
                None
            )
            .await
            .is_none()
        );
        let Some(binary) = ffmpeg() else { return };
        let thumbnail = upload_thumbnail_with(Some(&binary), bytes, "fixture.mov", &mime, None)
            .await
            .unwrap();
        assert_eq!((u64::from(thumbnail.width), u64::from(thumbnail.height)), (64, 32));
        assert_eq!(thumbnail.content_type, mime::IMAGE_PNG);
        assert_eq!(u64::from(thumbnail.size), thumbnail.data.len() as u64);
        assert!(valid_png(&thumbnail.data));
        assert!(
            upload_thumbnail_with(Some(&binary), bytes, "fixture.mov", &mime, Some(1))
                .await
                .is_none(),
            "a thumbnail exceeding the server limit is optional"
        );
        assert!(
            upload_thumbnail_with(Some(&binary), b"unsupported video", "fixture.mov", &mime, None)
                .await
                .is_none()
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn excessive_optional_upload_thumbnail_output_falls_back_to_video_only() {
        let directory = tempfile::tempdir().unwrap();
        let binary = executable_fixture(directory.path(), "exec head -c 4194305 /dev/zero");
        assert!(
            upload_thumbnail_with(
                Some(&binary),
                b"fixture",
                "fixture.mov",
                &"video/quicktime".parse().unwrap(),
                None
            )
            .await
            .is_none()
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn aborting_upload_preparation_kills_the_child_and_removes_its_private_original() {
        let directory = tempfile::tempdir().unwrap();
        let binary = executable_fixture(
            directory.path(),
            "printf '%s' \"$$\" > \"$0.pid\"\nprevious=''\nfor argument in \"$@\"; do\n  if [ \"$previous\" = '-i' ]; then printf '%s' \"$argument\" > \"$0.input\"; break; fi\n  previous=$argument\ndone\nexec sleep 30",
        );
        let task = tokio::spawn(async move {
            upload_thumbnail_with(
                Some(&binary),
                b"prepared original bytes",
                "fixture.mov",
                &"video/quicktime".parse().unwrap(),
                None,
            )
            .await
        });
        let inputfile = directory.path().join("ffmpeg-fixture.input");
        let input = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if let Ok(path) = std::fs::read_to_string(&inputfile) &&
                    !path.is_empty()
                {
                    break PathBuf::from(path);
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .unwrap();
        let pid: i32 = std::fs::read_to_string(directory.path().join("ffmpeg-fixture.pid"))
            .unwrap()
            .parse()
            .unwrap();
        assert_eq!(std::fs::read(&input).unwrap(), b"prepared original bytes");
        task.abort();
        let _ = task.await;
        assert!(!input.exists());
        tokio::time::timeout(Duration::from_secs(2), async {
            while unsafe { libc::kill(pid, 0) } == 0 {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await
        .expect("dropping the preparation future must kill and reap the extractor");
    }
}
