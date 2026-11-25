//! Outgoing video thumbnails through the production attachment modal and SDK upload queue.
use std::fs;
use std::time::Duration;

use anyhow::{Context, Result};
use ode_terminal_harness::matrix::{MatrixFixture, MatrixOptions, MatrixSnapshot};
use ode_terminal_harness::{Fixture, Terminal};

#[path = "support/account_flow.rs"]
pub mod account_flow;
#[path = "support/video_flow.rs"]
pub mod video_flow;

const FILENAME: &str = "outbound-clip.mov";
const DRAFT: &str = "Keep outgoing video draft";

fn base_mime(mime: &str) -> &str {
    mime.split(';').next().unwrap_or_default().trim()
}

fn upload_complete(snapshot: &MatrixSnapshot) -> bool {
    snapshot.message_contents.len() == 1 &&
        snapshot.requests.iter().any(|request| {
            request.method == "PUT" &&
                request.path.contains("/send/m.room.message/") &&
                request.status == 200
        })
}

fn uploads_precede_event(snapshot: &MatrixSnapshot, count: usize) -> bool {
    let uploads: Vec<_> = snapshot
        .requests
        .iter()
        .enumerate()
        .filter(|(_, request)| {
            request.method == "POST" &&
                request.path.contains("/media/") &&
                request.path.ends_with("/upload") &&
                request.status == 200 &&
                request.authorized
        })
        .map(|(index, _)| index)
        .collect();
    let event = snapshot.requests.iter().position(|request| {
        request.method == "PUT" &&
            request.path.contains("/send/m.room.message/") &&
            request.status == 200 &&
            request.authorized
    });
    uploads.len() == count && event.is_some_and(|event| uploads.iter().all(|index| *index < event))
}

fn exact_thumbnail_placed(terminal: &Terminal, pixels: &image::RgbaImage) -> bool {
    terminal.kitty().is_some_and(|kitty| {
        kitty.placements().values().any(|placement| {
            kitty.images().get(&placement.image_id).is_some_and(|image| {
                image.dimensions() == pixels.dimensions() &&
                    image.rgba.as_slice() == pixels.as_raw().as_slice()
            })
        })
    })
}

fn uploaded_id(uri: &str) -> Result<&str> {
    uri.strip_prefix("mxc://example.invalid/")
        .context("Outgoing event used a foreign media URI")
}

fn run_upload(with_thumbnail: bool) -> Result<()> {
    if with_thumbnail {
        video_flow::require_ffmpeg()?;
    }
    let fixture = Fixture::new()?;
    let server =
        MatrixFixture::start(MatrixOptions { echo_sent_messages: true, ..Default::default() })?;
    let path = fixture.root().join(FILENAME);
    fs::write(&path, video_flow::MOV)?;
    let credentials = account_flow::Credentials::new(video_flow::USER, "alice");
    let mut terminal = video_flow::launch(
        &fixture,
        if with_thumbnail {
            "video-upload-thumbnail"
        } else {
            "video-upload-encoder-fallback"
        },
        false,
        !with_thumbnail,
    )?;
    account_flow::sign_in(&mut terminal, &server, &credentials)?;
    terminal.focus_composer()?;
    terminal.paste(DRAFT)?;
    account_flow::wait_draft(&mut terminal, DRAFT)?;

    // Exercise the same public review/confirmation path used for a local user's attachment.
    terminal.send(b"\x0f")?;
    terminal.wait_text("Attach a file")?;
    terminal.paste(&path.to_string_lossy())?;
    terminal.wait_text("video/quicktime")?;
    terminal.require(
        terminal.text().contains(FILENAME),
        "Attachment review lost the selected filename",
    )?;
    terminal.send(b"\r")?;
    terminal.wait_state_for(
        Duration::from_secs(45),
        "native confirmation uploads and sends one video",
        |_| upload_complete(&server.snapshot()),
    )?;
    let snapshot = server.snapshot();
    let message = &snapshot.message_contents[0];
    let content = &message.content;
    let info = content.get("info").context("Outgoing video omitted attachment metadata")?;
    terminal.require(
        content["msgtype"] == "m.video" &&
            content["body"] == FILENAME &&
            info["size"].as_u64() == Some(video_flow::MOV.len() as u64) &&
            info["mimetype"] == "video/quicktime" &&
            message.sender == video_flow::USER,
        "Outgoing video changed its type, filename, original byte size, MIME or sender",
    )?;
    let video_uri = content["url"].as_str().context("Outgoing video omitted its media URL")?;
    let video_id = uploaded_id(video_uri)?;
    let original = server.uploaded_media(video_uri)?;
    terminal.require(
        original.bytes == video_flow::MOV && base_mime(&original.content_type) == "video/quicktime",
        "Uploaded MOV bytes or Content-Type differ from the selected file",
    )?;
    terminal.require(
        snapshot.uploads.iter().all(|upload| upload.authorized && !upload.rejected) &&
            snapshot.message_sends == [true] &&
            snapshot.message_requests.len() == 1 &&
            snapshot.message_requests[0].authorized,
        "Video/thumbnail media or message requests bypassed authentication or duplicated a send",
    )?;

    let expected_uploads = if with_thumbnail { 2 } else { 1 };
    if with_thumbnail {
        let thumbnail_uri = info["thumbnail_url"]
            .as_str()
            .context("Outgoing video omitted thumbnail_url")?;
        let thumbnail_id = uploaded_id(thumbnail_uri)?;
        let thumbnail = server.uploaded_media(thumbnail_uri)?;
        terminal.require(
            video_id != thumbnail_id && snapshot.uploads.len() == 2,
            "Thumbnail flow did not upload two distinct media objects",
        )?;
        terminal.require(
            base_mime(&thumbnail.content_type) == "image/png" &&
                thumbnail.bytes.starts_with(b"\x89PNG\r\n\x1a\n"),
            "Uploaded thumbnail is not a real PNG with the correct Content-Type",
        )?;
        let pixels =
            image::load_from_memory_with_format(&thumbnail.bytes, image::ImageFormat::Png)?
                .into_rgba8();
        let metadata = &info["thumbnail_info"];
        terminal.require(
            pixels.dimensions() == (64,32) && metadata["w"].as_u64() == Some(64) &&
                metadata["h"].as_u64() == Some(32) &&
                metadata["size"].as_u64() == Some(thumbnail.bytes.len() as u64) &&
                metadata["mimetype"] == "image/png",
            "Decoded PNG size/dimensions or thumbnail metadata changed the tiny original's geometry",
        )?;
        terminal.require(
            pixels.pixels().any(|pixel| pixel.0[3] > 0) &&
                pixels.pixels().any(|pixel| pixel.0 != pixels.get_pixel(0, 0).0),
            "Generated thumbnail has no visible or nonuniform decoded pixels",
        )?;
        terminal
            .wait_state("own video displays the exact uploaded thumbnail pixels", |terminal| {
                exact_thumbnail_placed(terminal, &pixels)
            })?;
        terminal.pump(Duration::from_millis(800))?;
        terminal.require(
            server.snapshot().media_requests[video_id].is_empty(),
            "Provided Matrix thumbnail caused an automatic original-video download",
        )?;
        terminal.require(
            !info.as_object().is_some_and(|info| info.contains_key("thumbnail_file")),
            "Unencrypted local fixture unexpectedly substituted encrypted thumbnail metadata",
        )?;
    } else {
        terminal.require(
            video_flow::encoder_marker(&fixture).is_file(),
            "The failing optional ffmpeg command was never invoked",
        )?;
        terminal.require(
            snapshot.uploads.len() == 1 &&
                ["thumbnail_url", "thumbnail_file", "thumbnail_info"]
                    .iter()
                    .all(|key| info.get(*key).is_none()),
            "Optional encoder failure did not preserve a clean video-only event",
        )?;
        terminal.pump(Duration::from_millis(800))?;
    }
    let final_snapshot = server.snapshot();
    terminal.require(
        final_snapshot.uploads.len() == expected_uploads && final_snapshot.message_contents.len() == 1 &&
            final_snapshot.message_requests.len() == 1 && final_snapshot.message_sends == [true] &&
            uploads_precede_event(&final_snapshot,expected_uploads),
        "Video preparation duplicated media/events or referenced an upload before its successful response",
    )?;
    account_flow::wait_draft(&mut terminal, DRAFT)?;
    terminal.require(
        !terminal.text().contains("Attach a file"),
        "Successful attachment kept its review modal open",
    )?;
    video_flow::quit(&mut terminal, &fixture)
}

#[test]
#[ignore = "prebuilt ode plus real ffmpeg; isolated localhost upload, native Kitty, no external player"]
fn video_attachment_uploads_real_thumbnail_metadata_and_paints_its_exact_pixels() -> Result<()> {
    run_upload(true)
}

#[test]
#[ignore = "prebuilt ode; interpreter-free failing encoder, isolated localhost upload and native TUI"]
fn optional_video_encoder_failure_preserves_one_clean_video_only_send() -> Result<()> {
    run_upload(false)
}
