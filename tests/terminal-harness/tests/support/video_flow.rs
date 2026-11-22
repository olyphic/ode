//! Shared synthetic video fixtures; neither video scenario imports the other scenario.
use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use ode_terminal_harness::matrix::{MatrixFixture, MatrixOptions, Media, Room};
use ode_terminal_harness::{Fixture, ImageProtocol, SpawnOptions, Terminal};
use serde_json::{Value, json};

pub const USER: &str = "@alice:example.invalid";
pub const ORIGINAL_ID: &str = "video-original";
pub const THUMBNAIL_ID: &str = "video-thumbnail";
pub const MOV: &[u8] =
    include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/fixtures/video-smoke.mov"));
pub const MP4: &[u8] =
    include_bytes!(concat!(env!("CARGO_MANIFEST_DIR"), "/../../scripts/fixtures/video-smoke.mp4"));

pub fn thumbnail() -> Result<Vec<u8>> {
    let image = image::RgbaImage::from_fn(32, 16, |_, y| {
        image::Rgba(if y < 8 {
            [240, 40, 20, 255]
        } else {
            [20, 100, 240, 255]
        })
    });
    let mut bytes = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image).write_to(&mut bytes, image::ImageFormat::Png)?;
    Ok(bytes.into_inner())
}

pub fn content(
    filename: &str,
    data: &[u8],
    with_thumbnail: bool,
    declared_size: Option<usize>,
) -> Result<Value> {
    let mime = if filename.ends_with(".mov") {
        "video/quicktime"
    } else {
        "video/mp4"
    };
    let mut info = json!({"w":64,"h":32,"duration":8000,"size":declared_size.unwrap_or(data.len()),"mimetype":mime});
    if with_thumbnail {
        info["thumbnail_url"] = format!("mxc://example.invalid/{THUMBNAIL_ID}").into();
        info["thumbnail_info"] =
            json!({"w":32,"h":16,"mimetype":"image/png","size":thumbnail()?.len()});
    }
    Ok(
        json!({"msgtype":"m.video","body":filename,"url":format!("mxc://example.invalid/{ORIGINAL_ID}"),"info":info}),
    )
}

pub fn options(
    filename: &str,
    data: &[u8],
    with_thumbnail: bool,
    declared_size: Option<usize>,
) -> Result<MatrixOptions> {
    Ok(MatrixOptions {
        extra_messages: vec![content(filename, data, with_thumbnail, declared_size)?],
        media: BTreeMap::from([
            (ORIGINAL_ID.into(), Media {
                content_type: if filename.ends_with(".mov") {
                    "video/quicktime"
                } else {
                    "video/mp4"
                }
                .into(),
                bytes: data.into(),
            }),
            (THUMBNAIL_ID.into(), Media {
                content_type: "image/png".into(),
                bytes: thumbnail()?,
            }),
        ]),
        ..Default::default()
    })
}

/// Give the persistent-poster scenario an actual second joined room.
pub fn add_detour(options: &mut MatrixOptions) {
    let room = |name: &str, prefix: &str, contents: Vec<Value>| {
        let event = |kind: &str, content: Value, key: Option<&str>, index: usize| {
            let mut value = json!({"type":kind,"content":content,"sender":USER,"event_id":format!("${prefix}-{index}"),"origin_server_ts":1_700_000_000_000u64});
            if let Some(key) = key {
                value["state_key"] = key.into();
            }
            value
        };
        Room {
            state: vec![
                event("m.room.create", json!({"creator":USER,"room_version":"10"}), Some(""), 0),
                event("m.room.name", json!({"name":name}), Some(""), 1),
                event(
                    "m.room.member",
                    json!({"membership":"join","displayname":"Alice"}),
                    Some(USER),
                    2,
                ),
            ],
            timeline: contents
                .into_iter()
                .enumerate()
                .map(|(index, content)| event("m.room.message", content, None, index + 3))
                .collect(),
            ..Default::default()
        }
    };
    let mut contents = vec![json!({"msgtype":"m.text","body":"Local conversation for alice"})];
    contents.extend(options.extra_messages.iter().cloned());
    options
        .rooms
        .insert("!alice:example.invalid".into(), room("Mock Alice", "video-lobby", contents));
    options.rooms.insert(
        "!poster-detour:example.invalid".into(),
        room("Poster detour", "video-detour", vec![
            json!({"msgtype":"m.text","body":"Detour conversation without video"}),
        ]),
    );
}

pub fn encoder_marker(fixture: &Fixture) -> PathBuf {
    fixture.root().join("encoder-failure-invoked")
}

pub fn launch(
    fixture: &Fixture,
    name: &str,
    restore: bool,
    fail_encoder: bool,
) -> Result<Terminal> {
    let command_path = if fail_encoder {
        let directory = fixture.root().join("encoder-bin");
        std::fs::create_dir_all(&directory)?;
        let name = if cfg!(windows) {
            "ffmpeg.exe"
        } else {
            "ffmpeg"
        };
        std::fs::copy(env!("CARGO_BIN_EXE_ode-encoder-fail"), directory.join(name))?;
        Some(directory)
    } else {
        None
    };
    let mut terminal = Terminal::spawn_with_options(
        fixture,
        name,
        if restore { &[] } else { &["--login"] },
        120,
        44,
        SpawnOptions {
            image_protocol: ImageProtocol::Kitty,
            graphics: Some(true),
            unknown_pixel_size: true,
            command_path,
            virtual_audio: true,
            ..Default::default()
        },
    )?;
    terminal.set_session_timeout(Duration::from_secs(180));
    Ok(terminal)
}

const MAX_TEMP_ENTRIES: usize = 256;
const VIDEO_SUFFIXES: &[&str] = &[
    "mp4", "mov", "m4v", "webm", "mkv", "avi", "ogv", "mpeg", "video",
];

fn media_root_name() -> String {
    #[cfg(unix)]
    {
        format!("ode-media-v1-{}", unsafe { libc::geteuid() })
    }
    #[cfg(not(unix))]
    {
        "ode-media-v1".into()
    }
}
fn lower_hex(name: &str, length: usize) -> bool {
    name.len() == length &&
        name.bytes()
            .all(|byte| byte.is_ascii_digit() || matches!(byte, b'a'..=b'f'))
}
fn temp_entries(path: &Path) -> Result<Vec<std::fs::DirEntry>> {
    let entries = std::fs::read_dir(path)?
        .take(MAX_TEMP_ENTRIES + 1)
        .collect::<std::io::Result<Vec<_>>>()?;
    anyhow::ensure!(
        entries.len() <= MAX_TEMP_ENTRIES,
        "private media traversal exceeded its fixed entry bound"
    );
    Ok(entries)
}
fn private_metadata(path: &Path, directory: bool) -> Result<()> {
    let metadata = std::fs::symlink_metadata(path)?;
    anyhow::ensure!(
        !metadata.file_type().is_symlink() &&
            if directory {
                metadata.is_dir()
            } else {
                metadata.is_file()
            },
        "private media entries must be regular non-symlink files/directories"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        anyhow::ensure!(
            metadata.uid() == unsafe { libc::geteuid() } &&
                metadata.permissions().mode() & 0o777 == if directory { 0o700 } else { 0o600 },
            "private media ownership/permissions are not restricted to the current user"
        );
    }
    Ok(())
}
fn payload_name(name: &str) -> bool {
    let Some(tail) = name.strip_prefix("video-") else {
        return false;
    };
    let Some((nonce, extension)) = tail.split_once('.') else {
        return false;
    };
    !nonce.is_empty() &&
        nonce.len() <= 32 &&
        nonce.bytes().all(|byte| byte.is_ascii_alphanumeric()) &&
        VIDEO_SUFFIXES.contains(&extension)
}

/// Inspect only the fixture's known media layout. Control files do not count as plaintext payloads.
/// Old flat inputs remain visible to shutdown leak detection, but cannot satisfy the leased-layout assertion.
pub fn private_files(fixture: &Fixture) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in temp_entries(&fixture.root().join("tmp"))? {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if name.starts_with("ode-video-") {
            private_metadata(&entry.path(), false)?;
            files.push(entry.path());
            continue;
        }
        if name != media_root_name() {
            continue;
        }
        private_metadata(&entry.path(), true)?;
        for account in temp_entries(&entry.path())? {
            let account_name = account.file_name();
            let account_name = account_name.to_string_lossy();
            anyhow::ensure!(
                lower_hex(&account_name, 64),
                "unexpected account namespace in private media root"
            );
            private_metadata(&account.path(), true)?;
            for workspace in temp_entries(&account.path())? {
                let workspace_name = workspace.file_name();
                let workspace_name = workspace_name.to_string_lossy();
                if workspace_name == ".cleanup.lock" {
                    private_metadata(&workspace.path(), false)?;
                    continue;
                }
                anyhow::ensure!(
                    workspace_name
                        .strip_prefix("run-")
                        .is_some_and(|nonce| lower_hex(nonce, 32)),
                    "unexpected private media workspace name"
                );
                private_metadata(&workspace.path(), true)?;
                let marker = workspace.path().join("owner.json");
                private_metadata(&marker, false)?;
                private_metadata(&workspace.path().join(".lease"), false)?;
                let mut bytes = Vec::new();
                std::fs::File::open(marker)?.take(1025).read_to_end(&mut bytes)?;
                anyhow::ensure!(
                    bytes.len() <= 1024,
                    "media owner marker exceeded its fixed size bound"
                );
                let owner: Value = serde_json::from_slice(&bytes)?;
                anyhow::ensure!(
                    owner.as_object().is_some_and(|object| object.len() == 4) &&
                        owner["format"] == "ode-media-temp-v1" &&
                        owner["account"].as_str() == Some(account_name.as_ref()) &&
                        owner["workspace"].as_str() == Some(workspace_name.as_ref()) &&
                        owner["process"].as_u64().is_some_and(|pid| u32::try_from(pid).is_ok()),
                    "private media owner marker must match its account/workspace"
                );
                let entries = temp_entries(&workspace.path())?;
                anyhow::ensure!(
                    entries.len() <= 4,
                    "unexpected entries in private media workspace"
                );
                for payload in entries {
                    let name = payload.file_name();
                    let name = name.to_string_lossy();
                    private_metadata(&payload.path(), false)?;
                    if name == "owner.json" || name == ".lease" {
                        continue;
                    }
                    anyhow::ensure!(
                        payload_name(&name),
                        "unexpected payload name in private media workspace"
                    );
                    files.push(payload.path());
                }
            }
        }
    }
    Ok(files)
}

pub fn require_private_files(terminal: &mut Terminal, fixture: &Fixture) -> Result<()> {
    let files = private_files(fixture)?;
    terminal
        .require(!files.is_empty(), "authenticated playback must own a private temporary file")?;
    for file in files {
        terminal.require(
            file.parent()
                .and_then(Path::file_name)
                .and_then(|name| name.to_str())
                .is_some_and(|name| {
                    name.strip_prefix("run-").is_some_and(|nonce| lower_hex(nonce, 32))
                }),
            "authenticated playback must use its owned account-scoped workspace",
        )?;
        private_metadata(&file, false)?;
    }
    Ok(())
}

pub fn quit(terminal: &mut Terminal, fixture: &Fixture) -> Result<()> {
    terminal.quit_cleanly()?;
    anyhow::ensure!(
        private_files(fixture)?.is_empty(),
        "normal shutdown left private video playback files"
    );
    Ok(())
}

pub fn original_requests(server: &MatrixFixture) -> Vec<bool> {
    server
        .snapshot()
        .media_requests
        .get(ORIGINAL_ID)
        .cloned()
        .unwrap_or_default()
}

pub fn require_ffmpeg() -> Result<()> {
    let status = std::process::Command::new("ffmpeg")
        .arg("-version")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .context("Video thumbnail coverage requires ffmpeg in PATH")?;
    anyhow::ensure!(status.success(), "Video thumbnail coverage requires a working ffmpeg");
    Ok(())
}

#[cfg(test)]
mod private_file_tests {
    use super::*;

    fn directory(path: &Path) {
        std::fs::create_dir(path).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o700)).unwrap();
        }
    }
    fn write(path: &Path, bytes: &[u8]) {
        std::fs::write(path, bytes).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
    }
    fn workspace(fixture: &Fixture) -> PathBuf {
        let root = fixture.root().join("tmp").join(media_root_name());
        directory(&root);
        let account_name = "a".repeat(64);
        let account = root.join(&account_name);
        directory(&account);
        write(&account.join(".cleanup.lock"), b"");
        let name = format!("run-{}", "b".repeat(32));
        let workspace = account.join(&name);
        directory(&workspace);
        write(&workspace.join(".lease"), b"");
        write(
            &workspace.join("owner.json"),
            &serde_json::to_vec(&json!({
                "format":"ode-media-temp-v1", "account":account_name,
                "workspace":name, "process":123
            }))
            .unwrap(),
        );
        workspace
    }

    #[test]
    fn leased_layout_counts_payloads_but_not_controls_and_keeps_legacy_leaks_visible() {
        let fixture = Fixture::new().unwrap();
        let workspace = workspace(&fixture);
        assert!(private_files(&fixture).unwrap().is_empty());
        let input = workspace.join("video-fixture.mov");
        write(&input, b"actual decoded media");
        assert_eq!(private_files(&fixture).unwrap(), vec![input.clone()]);
        let legacy = fixture.root().join("tmp/ode-video-old.mov");
        write(&legacy, b"old flat input must not evade shutdown checking");
        assert_eq!(private_files(&fixture).unwrap().len(), 2);
        std::fs::remove_file(input).unwrap();
        std::fs::remove_file(legacy).unwrap();
        assert!(private_files(&fixture).unwrap().is_empty());
    }

    #[test]
    fn malformed_or_mismatched_markers_do_not_justify_a_private_payload_observation() {
        let fixture = Fixture::new().unwrap();
        let workspace = workspace(&fixture);
        let input = workspace.join("video-fixture.mp4");
        write(&input, b"preserve fixture content");
        write(&workspace.join("owner.json"), br#"{"format":"foreign"}"#);
        assert!(private_files(&fixture).is_err());
        assert_eq!(std::fs::read(input).unwrap(), b"preserve fixture content");
    }

    #[cfg(unix)]
    #[test]
    fn payload_symlinks_are_rejected_without_following_or_touching_their_target() {
        use std::os::unix::fs::symlink;
        let fixture = Fixture::new().unwrap();
        let workspace = workspace(&fixture);
        let target = fixture.root().join("user-owned-source.mp4");
        write(&target, b"user owned input");
        symlink(&target, workspace.join("video-link.mp4")).unwrap();
        assert!(private_files(&fixture).is_err());
        assert_eq!(std::fs::read(target).unwrap(), b"user owned input");
    }
}
