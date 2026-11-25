//! Exercise the graphics inspector against actual native output, not just synthetic APCs.
use std::collections::BTreeMap;
use std::io::Cursor;
use std::time::Duration;

use anyhow::Result;
use ode_terminal_harness::kitty::EventKind;
use ode_terminal_harness::matrix::{MatrixFixture, MatrixOptions, Media};
use ode_terminal_harness::{Fixture, ImageProtocol, SpawnOptions, Terminal};
use serde_json::json;

#[path = "support/account_flow.rs"]
mod account_flow;
use account_flow::Credentials;

fn painted_image(terminal: &Terminal) -> bool {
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

#[test]
#[ignore = "prebuilt ode; synthetic localhost image, native Kitty output, no real account"]
fn native_kitty_pixels_and_modal_cleanup_are_observed_without_refetching() -> Result<()> {
    let fixture = Fixture::new()?;
    let image = image::RgbaImage::from_fn(32, 16, |_, y| {
        image::Rgba(if y < 8 {
            [240, 40, 20, 255]
        } else {
            [20, 100, 240, 255]
        })
    });
    let mut bytes = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image).write_to(&mut bytes, image::ImageFormat::Png)?;
    let bytes = bytes.into_inner();
    let server = MatrixFixture::start(MatrixOptions {
        media: BTreeMap::from([("graphics-png".into(), Media {
            content_type: "image/png".into(),
            bytes: bytes.clone(),
        })]),
        extra_messages: vec![json!({
            "msgtype":"m.image", "body":"graphics.png",
            "url":"mxc://example.invalid/graphics-png",
            "info":{"mimetype":"image/png","w":32,"h":16,"size":bytes.len()}
        })],
        ..Default::default()
    })?;
    let credentials = Credentials::new("@graphics:example.invalid", "graphics");
    let mut terminal = Terminal::spawn_with_options(
        &fixture,
        "native-kitty-observation",
        &["--login"],
        120,
        44,
        SpawnOptions {
            image_protocol: ImageProtocol::Kitty,
            ..Default::default()
        },
    )?;
    terminal.set_session_timeout(Duration::from_secs(90));
    account_flow::sign_in(&mut terminal, &server, &credentials)?;
    terminal.wait_state_for(
        Duration::from_secs(30),
        "real native image pixels become placed",
        |terminal| painted_image(terminal) || terminal.text().contains("Retry image"),
    )?;
    terminal.require(
        painted_image(&terminal),
        &format!(
            "native fixture image unavailable; recent media responses: {:?}; recent requests: {:?}",
            server
                .snapshot()
                .media_transactions
                .iter()
                .rev()
                .take(8)
                .collect::<Vec<_>>(),
            server.snapshot().requests.iter().rev().take(8).collect::<Vec<_>>()
        ),
    )?;
    terminal.require(
        server.snapshot().media_requests["graphics-png"] == [true],
        "native image did not use one authenticated localhost media request",
    )?;
    terminal.focus_composer()?;
    terminal.paste("Graphics observer unsent draft")?;
    account_flow::wait_draft(&mut terminal, "Graphics observer unsent draft")?;
    let previous = terminal.kitty().unwrap().stats();
    terminal.send(b"\x1b[112;6u")?;
    terminal.wait_text("Command palette")?;
    terminal.wait_state("a cell dialog explicitly deletes native image placements", |terminal| {
        terminal.kitty().is_some_and(|kitty| {
            kitty.placements().is_empty() && kitty.stats().deletions > previous.deletions &&
                kitty.events().iter().any(|event| matches!(event.kind, EventKind::Delete { placements, .. } if placements > 0))
        })
    })?;
    terminal.send(b"\x1b")?;
    account_flow::wait_draft(&mut terminal, "Graphics observer unsent draft")?;
    terminal
        .wait_state("cached native image pixels return after the dialog closes", painted_image)?;
    terminal.require(
        server.snapshot().media_requests["graphics-png"] == [true] &&
            server.snapshot().message_contents.is_empty(),
        "graphics cleanup refetched media or submitted the composer draft",
    )?;
    terminal.quit_cleanly()
}
