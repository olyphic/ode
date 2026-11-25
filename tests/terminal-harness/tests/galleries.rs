//! A gallery is one Matrix event with independently addressed, cached native image items.
use std::collections::BTreeMap;
use std::io::Cursor;
use std::time::Duration;

use anyhow::Result;
use ode_terminal_harness::matrix::{MatrixFixture, MatrixOptions, Media};
use ode_terminal_harness::{Fixture, ImageProtocol, SpawnOptions, Terminal};
use serde_json::json;

#[path = "support/account_flow.rs"]
mod account_flow;
const RED: [u8; 4] = [240, 40, 20, 255];
const BLUE: [u8; 4] = [20, 100, 240, 255];
fn png(color: [u8; 4]) -> Result<Vec<u8>> {
    let mut bytes = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(32, 16, image::Rgba(color)))
        .write_to(&mut bytes, image::ImageFormat::Png)?;
    Ok(bytes.into_inner())
}
fn colors(terminal: &Terminal) -> Vec<[u8; 4]> {
    terminal
        .kitty()
        .map(|kitty| {
            kitty
                .placements()
                .values()
                .filter_map(|placement| {
                    let image = kitty.images().get(&placement.image_id)?;
                    let first = image.pixel(0, 0)?;
                    image.rgba.chunks_exact(4).all(|pixel| pixel == first).then_some(first)
                })
                .collect()
        })
        .unwrap_or_default()
}
fn both(terminal: &Terminal) -> bool {
    let colors = colors(terminal);
    colors.contains(&RED) && colors.contains(&BLUE)
}
fn start(fixture: &Fixture, name: &str, args: &[&str]) -> Result<Terminal> {
    let mut terminal = Terminal::spawn_with_options(fixture, name, args, 120, 44, SpawnOptions {
        image_protocol: ImageProtocol::Kitty,
        ..Default::default()
    })?;
    terminal.set_session_timeout(Duration::from_secs(120));
    Ok(terminal)
}
#[test]
#[ignore = "prebuilt ode; synthetic MSC4274 gallery, native Kitty pixels and offline persistent cache"]
fn gallery_items_keep_distinct_pixels_keyboard_viewers_parent_actions_and_offline_cache()
-> Result<()> {
    let fixture = Fixture::new()?;
    let server = MatrixFixture::start(MatrixOptions {
        extra_messages: vec![
            json!({"msgtype":"dm.filament.gallery","body":"","itemtypes":[
                {"itemtype":"m.image","body":"red.png","url":"mxc://example.invalid/gallery-red","info":{"w":32,"h":16,"mimetype":"image/png"}},
                {"itemtype":"m.image","body":"blue.png","url":"mxc://example.invalid/gallery-blue","info":{"w":32,"h":16,"mimetype":"image/png"}}
            ]}),
        ],
        media: BTreeMap::from([
            ("gallery-red".into(), Media { content_type: "image/png".into(), bytes: png(RED)? }),
            ("gallery-blue".into(), Media {
                content_type: "image/png".into(),
                bytes: png(BLUE)?,
            }),
        ]),
        ..Default::default()
    })?;
    let credentials = account_flow::Credentials::new("@gallery:example.invalid", "gallery");
    let mut terminal = start(&fixture, "gallery-initial", &["--login"])?;
    account_flow::sign_in(&mut terminal, &server, &credentials)?;
    terminal.wait_text("[Gallery: 2 items]")?;
    terminal.wait_state("both ordered gallery items have distinct actual native pixels", both)?;
    terminal.focus_composer()?;
    terminal.paste("Keep gallery inspection draft")?;
    account_flow::wait_draft(&mut terminal, "Keep gallery inspection draft")?;
    terminal.focus_messages()?; // Ctrl+K: focus messages.
    terminal.send(b"\x1b[112;6u")?; // Ctrl+Shift+P: command palette.
    terminal.wait_text("Command palette")?;
    terminal.paste("View image")?;
    terminal.wait_text("View image")?;
    terminal.send(b"\r")?;
    terminal.wait_text("Gallery images")?;
    terminal.wait_state("gallery chooser removes both inline placements", |t| {
        t.kitty().unwrap().placements().is_empty()
    })?;
    terminal.send(b"\x1b[B\r")?;
    terminal.wait_text("Esc close")?;
    terminal.wait_state(
        "keyboard-selected second gallery original is blue with no red inline image behind it",
        |t| {
            let colors = colors(t);
            !colors.is_empty() && colors.iter().all(|color| *color == BLUE)
        },
    )?;
    terminal.send(b"\x1b")?;
    account_flow::wait_draft(&mut terminal, "Keep gallery inspection draft")?;
    terminal.wait_state("closing gallery viewer restores both cached item placements", both)?;
    terminal.require(
        server.snapshot().message_sends.is_empty(),
        "gallery selection submitted the draft",
    )?;
    let media_before = server.snapshot().media_requests;
    let logins_before = server.snapshot().logins;
    terminal.quit_cleanly()?;
    server.set_media_downloads_unavailable(true);
    let mut terminal = start(&fixture, "gallery-offline", &["--profile", "gallery"])?;
    account_flow::wait_connected(&mut terminal, &server, &credentials)?;
    terminal.wait_state("fresh process restores both gallery previews from persistent source cache without media HTTP",both)?;
    terminal.pump(Duration::from_millis(300))?;
    terminal.require(
        server.snapshot().media_requests == media_before &&
            server.snapshot().logins == logins_before,
        "gallery cache restore downloaded media again or signed in anew",
    )?;
    // The media chooser never substitutes an ordinal for the Matrix event being replied to.
    terminal.focus_messages()?;
    terminal.send(b"r")?;
    terminal.focus_composer()?;
    terminal.paste("Synthetic gallery reply")?;
    terminal.send(b"\r")?;
    terminal.wait_state("reply targets the one gallery parent Matrix event", |_| {
        server.snapshot().message_contents.iter().any(|sent| {
            sent.content["m.relates_to"]["m.in_reply_to"]["event_id"] == "$gallery-extra-0"
        })
    })?;
    terminal.quit_cleanly()
}
