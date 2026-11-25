//! Native video playback, generated posters and explicit unsupported-video fallback.
use std::collections::BTreeSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Duration;

use anyhow::Result;
use ode_terminal_harness::kitty::{EventKind, Image};
use ode_terminal_harness::matrix::MatrixFixture;
use ode_terminal_harness::{Fixture, Terminal};

#[path = "support/account_flow.rs"]
pub mod account_flow;
#[path = "support/video_flow.rs"]
pub mod video_flow;

const MEDIA_WAIT: Duration = Duration::from_secs(30);

fn frame_dimensions(image: &Image) -> bool {
    matches!(image.width, 63 | 64) && image.height == 32
}

/// Require actual decoded testsrc pixels: opaque, nonuniform, and all three color primaries.
fn frame_pixels(image: &Image) -> bool {
    if !frame_dimensions(image) || image.rgba.len() != (image.width * image.height * 4) as usize {
        return false;
    }
    let pixels: Vec<_> = image.rgba.chunks_exact(4).collect();
    pixels.iter().all(|pixel| pixel[3] == 255) &&
        pixels.iter().copied().collect::<BTreeSet<_>>().len() > 16 &&
        (0..3).all(|primary| {
            pixels.iter().any(|pixel| {
                pixel[primary] > 150 &&
                    (0..3)
                        .filter(|channel| *channel != primary)
                        .all(|channel| pixel[channel] < 110)
            })
        })
}

fn native_pixels(terminal: &Terminal) -> bool {
    terminal.kitty().is_some_and(|kitty| {
        kitty.placements().values().any(|placement| {
            kitty
                .images()
                .get(&placement.image_id)
                .is_some_and(|image| matches!(image.format, 24 | 32) && frame_pixels(image))
        })
    })
}

fn png_poster(terminal: &Terminal) -> bool {
    terminal.kitty().is_some_and(|kitty| {
        kitty.placements().values().any(|placement| {
            kitty.images().get(&placement.image_id).is_some_and(|image| {
                image.format == 100 && image.png.is_some() && frame_pixels(image)
            })
        })
    })
}

fn matrix_thumbnail(terminal: &Terminal) -> bool {
    terminal.kitty().is_some_and(|kitty| {
        kitty.placements().values().any(|placement| {
            kitty.images().get(&placement.image_id).is_some_and(|image| {
                image.dimensions() == (32, 16) &&
                    image.pixel(0, 0) == Some([240, 40, 20, 255]) &&
                    image.pixel(31, 15) == Some([20, 100, 240, 255])
            })
        })
    })
}

fn native_signature(terminal: &Terminal) -> Vec<u64> {
    let mut hashes: Vec<_> = terminal
        .kitty()
        .unwrap()
        .placements()
        .values()
        .filter_map(|placement| {
            let image = terminal.kitty()?.images().get(&placement.image_id)?;
            if !matches!(image.format, 24 | 32) || !frame_pixels(image) {
                return None;
            }
            let mut hash = DefaultHasher::new();
            image.rgba.hash(&mut hash);
            Some(hash.finish())
        })
        .collect();
    hashes.sort_unstable();
    hashes
}

fn frame_uploads(terminal: &Terminal) -> u64 {
    terminal
        .kitty()
        .unwrap()
        .events()
        .iter()
        .filter(|event| matches!(event.kind, EventKind::Upload { width: 63 | 64, height: 32, .. }))
        .count() as u64
}

fn active_ids(terminal: &Terminal) -> BTreeSet<u32> {
    terminal
        .kitty()
        .unwrap()
        .placements()
        .values()
        .map(|placement| placement.image_id)
        .collect()
}

fn deleted_since(terminal: &Terminal, sequence: u64, ids: &BTreeSet<u32>) -> bool {
    let deleted: BTreeSet<_> = terminal
        .kitty()
        .unwrap()
        .events()
        .iter()
        .filter(|event| event.sequence > sequence)
        .filter_map(|event| {
            match event.kind {
                EventKind::Delete { image_id: Some(image_id), .. } => Some(image_id),
                _ => None,
            }
        })
        .collect();
    ids.is_subset(&deleted)
}

fn position(terminal: &Terminal) -> Option<u64> {
    let text = terminal.text();
    let words: Vec<_> = text.split_whitespace().collect();
    words.windows(3).find_map(|words| {
        if words[1] != "/" {
            return None;
        }
        let clock = |value: &str| {
            let (minutes, seconds) = value.split_once(':')?;
            if seconds.len() != 2 {
                return None;
            }
            Some(minutes.parse::<u64>().ok()? * 60 + seconds.parse::<u64>().ok()?)
        };
        clock(words[2])?;
        clock(words[0])
    })
}

fn wait_advancement(terminal: &mut Terminal) -> Result<()> {
    terminal.wait_state("player displays real decoded native video pixels", native_pixels)?;
    let before = native_signature(terminal);
    terminal.wait_state_for(
        MEDIA_WAIT,
        "native video advances to different decoded RGBA pixels",
        |terminal| {
            let after = native_signature(terminal);
            !after.is_empty() && after != before
        },
    )
}

fn sign_in(terminal: &mut Terminal, server: &MatrixFixture) -> Result<account_flow::Credentials> {
    let credentials = account_flow::Credentials::new(video_flow::USER, "alice");
    account_flow::sign_in(terminal, server, &credentials)?;
    Ok(credentials)
}

fn draft(terminal: &mut Terminal, value: &str) -> Result<()> {
    terminal.focus_composer()?;
    terminal.paste(value)?;
    account_flow::wait_draft(terminal, value)
}

fn play_from_actions(terminal: &mut Terminal, filename: &str) -> Result<()> {
    terminal.click(filename)?;
    terminal.wait_text("More")?;
    terminal.click("More")?;
    terminal.wait_text("Message actions")?;
    terminal.wait_text("Play video")?;
    terminal.click("Play video")
}

fn close_viewer(terminal: &mut Terminal, draft: &str) -> Result<()> {
    terminal.send(b"\x1b")?;
    terminal.wait("Escape closes the player before following keyboard input", |screen| {
        !screen.contents().contains("Open externally")
    })?;
    account_flow::wait_draft(terminal, draft)
}

fn playback(data: &[u8], filename: &str, thumbnail: bool) -> Result<()> {
    video_flow::require_ffmpeg()?;
    let fixture = Fixture::new()?;
    let server = MatrixFixture::start(video_flow::options(filename, data, thumbnail, None)?)?;
    let mut terminal = video_flow::launch(&fixture, filename, false, false)?;
    let _credentials = sign_in(&mut terminal, &server)?;
    terminal.wait_text(filename)?;
    let inline: fn(&Terminal) -> bool = if thumbnail {
        matrix_thumbnail
    } else {
        png_poster
    };
    terminal.wait_state_for(
        MEDIA_WAIT,
        "inline video displays actual supplied thumbnail or generated first-frame pixels",
        inline,
    )?;
    terminal.require(video_flow::original_requests(&server) == if thumbnail { vec![] } else { vec![true] }, "Matrix thumbnail must avoid the original; a no-thumbnail MOV downloads exactly once through authentication")?;
    terminal.pump(Duration::from_millis(300))?;
    let poster_uploads = frame_uploads(&terminal);
    let poster_pixels = native_signature(&terminal);
    terminal.pump(Duration::from_millis(800))?;
    terminal.require(
        frame_uploads(&terminal) == poster_uploads && native_signature(&terminal) == poster_pixels,
        "inline video must remain paused before explicit playback",
    )?;
    let unsent = "Keep video inspection draft";
    draft(&mut terminal, unsent)?;
    let ids = active_ids(&terminal);
    terminal.require(
        !ids.is_empty(),
        "modal suppression must start with a real video poster placement",
    )?;
    let before_palette = terminal.kitty().unwrap().event_sequence();
    terminal.send(b"\x1b[112;6u")?;
    terminal.wait_text("Command palette")?;
    terminal.wait_state("palette explicitly deletes every inline video placement", |terminal| {
        terminal.kitty().unwrap().placements().is_empty() &&
            deleted_since(terminal, before_palette, &ids)
    })?;
    terminal.send(b"\x1b")?;
    terminal.wait("Escape closes the palette", |screen| {
        !screen.contents().contains("Command palette")
    })?;
    terminal.wait_state("closing the palette restores actual inline video pixels", inline)?;
    account_flow::wait_draft(&mut terminal, unsent)?;
    play_from_actions(&mut terminal, filename)?;
    terminal.wait_text("Open externally")?;
    wait_advancement(&mut terminal)?;
    terminal.require(
        !thumbnail || !matrix_thumbnail(&terminal),
        "inline Matrix thumbnail must not float over the video viewer",
    )?;
    video_flow::require_private_files(&mut terminal, &fixture)?;
    terminal.send(b" ")?;
    terminal.pump(Duration::from_millis(300))?;
    let paused_uploads = frame_uploads(&terminal);
    let paused_pixels = native_signature(&terminal);
    let paused_at = position(&terminal);
    terminal.require(
        paused_at.is_some() && !paused_pixels.is_empty(),
        "paused player must retain a real frame and elapsed/duration clock",
    )?;
    terminal.pump(Duration::from_millis(800))?;
    terminal.require(
        frame_uploads(&terminal) == paused_uploads &&
            native_signature(&terminal) == paused_pixels &&
            position(&terminal) == paused_at,
        "Space must pause both native frames and playback time",
    )?;
    let paused_at = paused_at.unwrap();
    terminal.send(b"\x1b[C")?;
    terminal.wait_state("Right seeks at least five seconds forward while paused", |terminal| {
        position(terminal).is_some_and(|time| time >= (paused_at + 5).min(8))
    })?;
    let sought_at = position(&terminal).unwrap();
    terminal.send(b"\x1b[D")?;
    terminal.wait_state("Left seeks five seconds backward while paused", |terminal| {
        position(terminal).is_some_and(|time| time <= sought_at.saturating_sub(5))
    })?;
    terminal.send(b"\x1b[C")?;
    terminal.wait_state("second forward seek moves away from the beginning", |terminal| {
        position(terminal).is_some_and(|time| time >= 5)
    })?;
    terminal.send(b"0")?;
    terminal.wait_state("zero restarts the clip at elapsed zero", |terminal| {
        position(terminal) == Some(0)
    })?;
    let muted = terminal.text().contains(" · muted");
    terminal.send(b"m")?;
    terminal.wait("mute changes its actual player state indicator", |screen| {
        screen.contents().contains(" · muted") != muted
    })?;
    terminal.send(b" ")?;
    wait_advancement(&mut terminal)?;
    close_viewer(&mut terminal, unsent)?;
    terminal.wait_state("closing the player restores its real inline poster", inline)?;
    terminal.require(
        video_flow::original_requests(&server) == vec![true] &&
            server.snapshot().message_sends.is_empty(),
        "playback controls must neither redownload the original nor submit the draft",
    )?;
    video_flow::quit(&mut terminal, &fixture)
}

#[test]
#[ignore = "prebuilt ode; H264/AAC MP4, authenticated Matrix thumbnail and actual native playback"]
fn mp4_matrix_thumbnail_and_native_playback_controls_preserve_the_draft() -> Result<()> {
    playback(video_flow::MP4, "fixture-video.mp4", true)
}

#[test]
#[ignore = "prebuilt ode; H264/AAC MOV generated poster and actual native playback"]
fn mov_generated_poster_and_native_playback_controls_preserve_the_draft() -> Result<()> {
    playback(video_flow::MOV, "fixture-video.mov", false)
}

fn pick_room(terminal: &mut Terminal, label: &str) -> Result<()> {
    // Home/Recent intentionally omits unvisited rooms. Search the joined-room
    // inventory instead of requiring the destination to occupy a sidebar row.
    terminal.send(b"\x10")?;
    terminal.wait_text("Rooms ·")?;
    terminal.paste(label)?;
    terminal.wait_text(label)?;
    terminal.send(b"\r")?;
    terminal.wait("room selection closes the picker before subsequent input", |screen| {
        let text = screen.contents();
        !text.contains("Rooms ·") && !text.contains("All rooms")
    })
}

fn click_png(terminal: &mut Terminal) -> Result<()> {
    terminal.wait_state("a generated PNG poster is visibly placed before clicking", png_poster)?;
    let placement = terminal
        .kitty()
        .unwrap()
        .placements()
        .values()
        .find(|placement| {
            terminal
                .kitty()
                .unwrap()
                .images()
                .get(&placement.image_id)
                .is_some_and(|image| image.format == 100 && frame_pixels(image))
        })
        .unwrap()
        .clone();
    terminal.require(
        placement.geometry.rows > 0 && placement.geometry.columns > 0,
        "poster must occupy a nonempty clickable terminal rectangle",
    )?;
    terminal.click_at(
        placement.column + (placement.geometry.columns / 2) as u16,
        placement.row + (placement.geometry.rows / 2) as u16,
    )
}

#[test]
#[ignore = "prebuilt ode plus ffmpeg; generated PNG persistence, room detour and saved-session restart"]
fn fifteen_mib_generated_poster_persists_and_supports_pointer_and_enter_playback() -> Result<()> {
    video_flow::require_ffmpeg()?;
    let fixture = Fixture::new()?;
    let filename = "persistent-poster.mov";
    let mut options =
        video_flow::options(filename, video_flow::MOV, false, Some(15 * 1024 * 1024))?;
    video_flow::add_detour(&mut options);
    let server = MatrixFixture::start(options)?;
    let mut terminal = video_flow::launch(&fixture, "persistent-video-poster", false, false)?;
    let credentials = sign_in(&mut terminal, &server)?;
    terminal.wait_state_for(
        MEDIA_WAIT,
        "declared 15 MiB video shows actual generated PNG pixels before Play",
        png_poster,
    )?;
    terminal.pump(Duration::from_millis(300))?;
    let uploaded = frame_uploads(&terminal);
    terminal.pump(Duration::from_millis(800))?;
    terminal.require(
        frame_uploads(&terminal) == uploaded &&
            video_flow::original_requests(&server) == vec![true],
        "generated 15 MiB poster must not autoplay or duplicate its authenticated original download",
    )?;
    let unsent = "Keep persistent poster draft";
    draft(&mut terminal, unsent)?;
    pick_room(&mut terminal, "Poster detour")?;
    terminal.wait_text("Detour conversation without video")?;
    terminal.wait_state("room change removes every old video placement", |terminal| {
        terminal
            .kitty()
            .unwrap()
            .placements()
            .values()
            .all(|placement| placement.column < 6)
    })?;
    pick_room(&mut terminal, "Mock Alice")?;
    terminal.wait_text(filename)?;
    terminal
        .wait_state("returning to the room restores actual generated PNG pixels", png_poster)?;
    account_flow::wait_draft(&mut terminal, unsent)?;
    terminal.require(
        video_flow::original_requests(&server) == vec![true],
        "room return must reuse the cached poster without another original download",
    )?;
    video_flow::quit(&mut terminal, &fixture)?;
    drop(terminal);
    let media_before = server.snapshot().media_requests;
    let logins = server.snapshot().logins;
    server.set_media_downloads_unavailable(true);
    let mut terminal =
        video_flow::launch(&fixture, "persistent-video-poster-restart", true, false)?;
    account_flow::wait_connected(&mut terminal, &server, &credentials)?;
    terminal.wait_state_for(
        MEDIA_WAIT,
        "fresh process restores real PNG poster while media endpoint is unavailable",
        png_poster,
    )?;
    terminal.pump(Duration::from_millis(500))?;
    terminal.require(
        server.snapshot().media_requests == media_before &&
            server.snapshot().logins == logins &&
            video_flow::private_files(&fixture)?.is_empty(),
        "poster-only restart must not request media, log in again, or create a playback tempfile",
    )?;
    server.set_media_downloads_unavailable(false);
    let unsent = "Cached poster playback draft";
    draft(&mut terminal, unsent)?;
    click_png(&mut terminal)?;
    terminal.wait_text("Open externally")?;
    wait_advancement(&mut terminal)?;
    close_viewer(&mut terminal, unsent)?;
    terminal.wait_state("closing pointer playback restores cached PNG pixels", png_poster)?;
    terminal.send(b"\r")?;
    terminal.wait_text("Open externally")?;
    wait_advancement(&mut terminal)?;
    close_viewer(&mut terminal, unsent)?;
    terminal.wait_state("closing Enter playback restores cached PNG pixels", png_poster)?;
    terminal.require(video_flow::original_requests(&server) == vec![true,true] && server.snapshot().message_sends.is_empty(), "pointer and focused Enter must share exactly one new authenticated original request and preserve the draft")?;
    video_flow::quit(&mut terminal, &fixture)
}

#[test]
#[ignore = "prebuilt ode; deliberately failed optional encoder must retain native first frame"]
fn failed_optional_encoder_retains_a_paused_native_video_poster() -> Result<()> {
    let fixture = Fixture::new()?;
    let server = MatrixFixture::start(video_flow::options(
        "native-fallback.mov",
        video_flow::MOV,
        false,
        Some(15 * 1024 * 1024),
    )?)?;
    let mut terminal = video_flow::launch(&fixture, "native-video-encoder-failure", false, true)?;
    let _credentials = sign_in(&mut terminal, &server)?;
    terminal.wait_state_for(
        MEDIA_WAIT,
        "failed encoder was actually invoked and native first-frame pixels remain visible",
        |terminal| video_flow::encoder_marker(&fixture).is_file() && native_pixels(terminal),
    )?;
    terminal.pump(Duration::from_millis(300))?;
    let uploads = frame_uploads(&terminal);
    let pixels = native_signature(&terminal);
    terminal.pump(Duration::from_millis(800))?;
    terminal.require(
        !pixels.is_empty() &&
            native_signature(&terminal) == pixels &&
            frame_uploads(&terminal) == uploads &&
            video_flow::original_requests(&server) == vec![true],
        "encoder failure fallback must stay paused and use one authenticated download",
    )?;
    video_flow::require_private_files(&mut terminal, &fixture)?;
    terminal.require(
        server.snapshot().message_sends.is_empty(),
        "native fallback must not send a Matrix message",
    )?;
    video_flow::quit(&mut terminal, &fixture)
}

#[test]
#[ignore = "prebuilt ode; unsupported synthetic video keeps explicit external fallback without launching it"]
fn unsupported_video_offers_external_fallback_without_activating_it() -> Result<()> {
    let fixture = Fixture::new()?;
    let filename = "unsupported-video.mp4";
    let server = MatrixFixture::start(video_flow::options(
        filename,
        b"synthetic unsupported video bytes",
        false,
        None,
    )?)?;
    let mut terminal = video_flow::launch(&fixture, "unsupported-video", false, false)?;
    let _credentials = sign_in(&mut terminal, &server)?;
    terminal.wait_text(filename)?;
    play_from_actions(&mut terminal, filename)?;
    terminal.wait_text_for(MEDIA_WAIT, "This video can’t play here.")?;
    terminal.wait_text("Open externally")?;
    terminal.pump(Duration::from_millis(300))?;
    terminal.require(video_flow::original_requests(&server) == vec![true] && terminal.kitty().unwrap().placements().is_empty(), "unsupported clip must use one authenticated original request and never become false video pixels")?;
    video_flow::require_private_files(&mut terminal, &fixture)?;
    terminal.send(b"\x1b")?;
    terminal.wait("Escape closes unsupported-video fallback", |screen| {
        screen.contents().contains(filename) && !screen.contents().contains("Open externally")
    })?;
    terminal.require(
        server.snapshot().message_sends.is_empty(),
        "unsupported fallback must not send a message",
    )?;
    video_flow::quit(&mut terminal, &fixture)
}
