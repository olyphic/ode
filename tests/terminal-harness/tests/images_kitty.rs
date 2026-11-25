//! Full Kitty image lifecycle against the production client and authenticated local media.
use std::collections::BTreeSet;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::time::Duration;

use anyhow::{Context, Result};
use ode_terminal_harness::kitty::EventKind;
use ode_terminal_harness::{Fixture, ImageProtocol, SpawnOptions, Terminal};

#[path = "support/account_flow.rs"]
mod account_flow;
#[path = "support/image_flow.rs"]
mod image_flow;

fn has_pixels(terminal: &Terminal, dimensions: (u32, u32)) -> bool {
    terminal.kitty().is_some_and(|kitty| {
        kitty
            .placements()
            .values()
            .filter(|placement| placement.column >= 6)
            .any(|placement| {
                kitty.images().get(&placement.image_id).is_some_and(|image| {
                    image.dimensions() == dimensions &&
                        image.pixel(0, 0) == Some(image_flow::RED) &&
                        image.pixel(dimensions.0 - 1, dimensions.1 - 1) == Some(image_flow::BLUE)
                })
            })
    })
}

fn only_pixels(terminal: &Terminal, dimensions: (u32, u32)) -> bool {
    has_pixels(terminal, dimensions) &&
        terminal.kitty().is_some_and(|kitty| {
            // The rail has its own local icon images. Only conversation placements belong
            // to this authenticated media lifecycle; modal cleanup below still checks all IDs.
            kitty
                .placements()
                .values()
                .filter(|placement| placement.column >= 6)
                .all(|placement| {
                    kitty
                        .images()
                        .get(&placement.image_id)
                        .is_some_and(|image| image.dimensions() == dimensions)
                })
        })
}

fn only_original_pixels(terminal: &Terminal) -> bool {
    terminal.kitty().is_some_and(|kitty| {
        !kitty.placements().is_empty() &&
            kitty.placements().values().all(|placement| {
                kitty.images().get(&placement.image_id).is_some_and(|image| {
                    // The pinned renderer sends a fit copy above 4x the canvas area. This palette
                    // exists ONLY in the original, so an upscaled thumbnail cannot pass.
                    image.width > image_flow::THUMBNAIL.0 &&
                        image.width <= image_flow::ORIGINAL.0 &&
                        image.height > image_flow::THUMBNAIL.1 &&
                        image.height <= image_flow::ORIGINAL.1 &&
                        image.rgba.chunks_exact(4).any(|pixel| {
                            pixel == image_flow::ORIGINAL_RED || pixel == image_flow::ORIGINAL_BLUE
                        })
                })
            })
    })
}

fn original_fit_pixels(terminal: &Terminal) -> bool {
    only_original_pixels(terminal) &&
        terminal.kitty().is_some_and(|kitty| {
            kitty.placements().values().all(|placement| {
                let image = &kitty.images()[&placement.image_id];
                image.rgba.chunks_exact(4).any(|pixel| pixel == image_flow::ORIGINAL_RED) &&
                    image.rgba.chunks_exact(4).any(|pixel| pixel == image_flow::ORIGINAL_BLUE)
            })
        })
}

type VisualSignature = Vec<([u32; 4], (u32, u32), u64)>;

fn visual_signature(terminal: &Terminal) -> VisualSignature {
    let kitty = terminal.kitty().unwrap();
    let mut signature: Vec<_> = kitty
        .placements()
        .values()
        .map(|placement| {
            let geometry = &placement.geometry;
            let image = &kitty.images()[&placement.image_id];
            let mut hash = DefaultHasher::new();
            image.rgba.hash(&mut hash);
            (
                [
                    geometry.source_x,
                    geometry.source_y,
                    geometry.source_width,
                    geometry.source_height,
                ],
                image.dimensions(),
                hash.finish(),
            )
        })
        .collect();
    signature.sort_unstable();
    signature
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

fn explicitly_deleted(terminal: &Terminal, since: u64, ids: &BTreeSet<u32>) -> bool {
    let deleted: BTreeSet<u32> = terminal
        .kitty()
        .unwrap()
        .events()
        .iter()
        .filter(|event| event.sequence > since)
        .filter_map(|event| {
            match event.kind {
                EventKind::Delete { image_id: Some(id), .. } => Some(id),
                _ => None,
            }
        })
        .collect();
    ids.is_subset(&deleted)
}

fn no_thumbnail_upload_since(terminal: &Terminal, since: u64) -> bool {
    !terminal.kitty().unwrap().events().iter().any(|event| {
        event.sequence > since &&
            matches!(event.kind,
            EventKind::Upload {width, height, ..} if (width,height) == image_flow::THUMBNAIL)
    })
}

/// Coordinates are zero-based here; raw SGR uses one-based terminal cell coordinates.
fn mouse(terminal: &mut Terminal, button: u16, column: u16, row: u16, release: bool) -> Result<()> {
    terminal.send(
        format!("\x1b[<{button};{};{}{}", column + 1, row + 1, if release { 'm' } else { 'M' })
            .as_bytes(),
    )
}

#[test]
#[ignore = "prebuilt ode; synthetic localhost media, actual native Kitty pixels and mouse input"]
fn kitty_image_retry_original_pan_modal_cleanup_and_cached_restore() -> Result<()> {
    let fixture = Fixture::new()?;
    let server = image_flow::start(true)?;
    let credentials = account_flow::Credentials::new("@kitty:example.invalid", "kitty");
    let mut terminal = Terminal::spawn_with_options(
        &fixture,
        "images-kitty",
        &["--login"],
        120,
        44,
        SpawnOptions {
            image_protocol: ImageProtocol::Kitty,
            ..Default::default()
        },
    )?;
    terminal.set_session_timeout(Duration::from_secs(120));
    account_flow::sign_in(&mut terminal, &server, &credentials)?;

    // 1. A corrupt authenticated response is retryable and never becomes a false pixel/cache hit.
    terminal.wait_text("Retry image")?;
    terminal.require(
        image_flow::counts(&server) == (vec![true], vec![]),
        "Initial corrupt thumbnail request was not authenticated and isolated",
    )?;
    terminal.require(
        terminal
            .kitty()
            .unwrap()
            .placements()
            .values()
            .all(|placement| placement.column < 6),
        "Corrupt PNG became a native conversation placement",
    )?;
    terminal.click("Retry image")?;
    terminal.wait_state("retry places real thumbnail pixels", |t| {
        only_pixels(t, image_flow::THUMBNAIL)
    })?;
    terminal.require(
        image_flow::counts(&server) == (vec![true, true], vec![]),
        "Thumbnail retry did not make exactly two authenticated requests",
    )?;

    terminal.focus_composer()?; // Explicit composer focus; no network send.
    terminal.paste("Keep Kitty inspection draft")?;
    account_flow::wait_draft(&mut terminal, "Keep Kitty inspection draft")?;
    let ids = active_ids(&terminal);
    let before_palette = terminal.kitty().unwrap().event_sequence();

    // 2. A cell modal explicitly deletes the prior image IDs, rather than painting over graphics.
    terminal.send(b"\x1b[112;6u")?;
    terminal.wait_text("Command palette")?;
    terminal.wait_state("palette deletes every inline image ID", |t| {
        t.kitty().unwrap().placements().is_empty() && explicitly_deleted(t, before_palette, &ids)
    })?;
    // 3. Closing the overlay restores actual cached pixels without another HTTP request.
    terminal.send(b"\x1b")?;
    account_flow::wait_draft(&mut terminal, "Keep Kitty inspection draft")?;
    terminal.wait_state("inline thumbnail returns after palette closes", |t| {
        only_pixels(t, image_flow::THUMBNAIL)
    })?;

    // 4. Selected-message View image fetches ORIGINAL pixels and replaces all inline placements,
    // even when OpenTUI reuses the same image ID for the new drawable.
    let ids = active_ids(&terminal);
    terminal
        .require(!ids.is_empty(), "Viewer cleanup must start with an actual inline placement")?;
    let before_message_actions = terminal.kitty().unwrap().event_sequence();
    terminal.click(image_flow::BODY)?;
    terminal.click("More")?;
    terminal.wait_text("Message actions")?;
    terminal.wait_text("View image")?;
    let before_viewer = terminal.kitty().unwrap().event_sequence();
    terminal.click("View image")?;
    terminal.wait_text("Esc close")?;
    terminal
        .wait_state("viewer places both original-only pixel colors", original_fit_pixels)
        .with_context(|| {
            let kitty = terminal.kitty().unwrap();
            format!(
                "Viewer graphics metadata: images={:?}; placements={:?}",
                kitty.images(),
                kitty.placements()
            )
        })?;
    terminal.require(
        explicitly_deleted(&terminal, before_message_actions, &ids),
        &format!("Viewer did not explicitly delete prior inline IDs {ids:?}; recent graphics events={:?}", terminal.kitty().unwrap().events().iter().rev().take(20).collect::<Vec<_>>()),
    )?;
    terminal.require(
        image_flow::counts(&server) == (vec![true, true], vec![true]),
        "Original did not use exactly one authenticated download",
    )?;
    let viewer_start = before_viewer;

    // 5. Actual SGR wheel/drag changes native crop. Releasing over Close cancels the drag,
    // without activating Close; motion after release must not keep panning.
    let (center_x, center_y) = (60, 22);
    mouse(&mut terminal, 64, center_x, center_y, false)?;
    terminal.wait_text("2× fit")?;
    terminal.wait_state("zoom retains original image pixels", only_original_pixels)?;
    terminal.pump(Duration::from_millis(150))?;
    let before_drag = visual_signature(&terminal);
    mouse(&mut terminal, 0, center_x, center_y, false)?;
    mouse(&mut terminal, 32, center_x - 12, center_y - 7, false)?;
    terminal.wait_state("raw drag changes original crop or decoded pixels", |t| {
        only_original_pixels(t) && visual_signature(t) != before_drag
    })?;
    let (close_x, close_y) =
        terminal.locate_last("Close").context("Viewer Close control is absent")?;
    mouse(&mut terminal, 32, close_x, close_y, false)?;
    mouse(&mut terminal, 0, close_x, close_y, true)?;
    terminal.pump(Duration::from_millis(200))?;
    terminal.require(
        terminal.text().contains("Esc close") && only_original_pixels(&terminal),
        "Drag release over Close activated it or lost the original",
    )?;
    let released = visual_signature(&terminal);
    mouse(&mut terminal, 32, center_x - 15, center_y - 10, false)?;
    terminal.pump(Duration::from_millis(200))?;
    terminal.require(
        visual_signature(&terminal) == released,
        "Motion after mouse release continued panning",
    )?;
    mouse(&mut terminal, 65, center_x, center_y, false)?;
    terminal.wait_state("wheel down restores fit", |t| {
        !t.text().contains("2× fit") && original_fit_pixels(t)
    })?;

    // 6. Keyboard zoom/pan/fit and resize must never restore or retransmit the inline image.
    for keys in [b"+".as_slice(), b"\x1b[C\x1b[B\x1b[6~", b"0"] {
        terminal.send(keys)?;
        terminal.pump(Duration::from_millis(200))?;
        // A fit/crop transition deletes the old upload before emitting a multi-megabyte raw
        // replacement. Observe completed native pixels, rather than sampling a 200ms deadline.
        terminal.wait_state(
            &format!("Keyboard input {keys:?} restores original-only pixels"),
            only_original_pixels,
        )?;
        terminal.require(
            no_thumbnail_upload_since(&terminal, viewer_start),
            &format!("Keyboard input {keys:?} found an inline thumbnail upload behind the viewer; recent events={:?}", terminal.kitty().unwrap().events().iter().rev().take(30).collect::<Vec<_>>()),
        )?;
    }
    terminal.resize(100, 38)?;
    terminal.wait_state(
        "viewer original survives resize without inline graphics",
        original_fit_pixels,
    )?;
    terminal.require(
        no_thumbnail_upload_since(&terminal, viewer_start),
        "Resize retransmitted an inline thumbnail behind the viewer",
    )?;

    // 7. Closing removes the original, restores only the thumbnail, and never refetches either.
    terminal.send(b"\x1b")?;
    account_flow::wait_draft(&mut terminal, "Keep Kitty inspection draft")?;
    terminal.wait_state("closing the viewer restores only inline cached pixels", |t| {
        only_pixels(t, image_flow::THUMBNAIL)
    })?;
    terminal.require(
        image_flow::counts(&server) == (vec![true, true], vec![true]) &&
            server.snapshot().message_contents.is_empty(),
        "Image cleanup redownloaded media or submitted the draft",
    )?;
    // 8. Production terminal mode, child status, and registered credential masking are checked.
    terminal.quit_cleanly()
}
