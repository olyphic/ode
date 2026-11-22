//! Shared synthetic video fixtures; neither video scenario imports the other scenario.
use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::PathBuf;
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

pub fn private_files(fixture: &Fixture) -> Result<Vec<PathBuf>> {
    std::fs::read_dir(fixture.root().join("tmp"))?
        .filter_map(|entry| {
            match entry {
                Ok(entry) if entry.file_name().to_string_lossy().starts_with("ode-video-") => {
                    Some(Ok(entry.path()))
                },
                Ok(_) => None,
                Err(error) => Some(Err(error.into())),
            }
        })
        .collect()
}

pub fn require_private_files(terminal: &mut Terminal, fixture: &Fixture) -> Result<()> {
    let files = private_files(fixture)?;
    terminal
        .require(!files.is_empty(), "authenticated playback must own a private temporary file")?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for file in files {
            terminal.require(
                std::fs::metadata(file)?.permissions().mode() & 0o077 == 0,
                "playback files must exclude group and other-user access",
            )?;
        }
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
