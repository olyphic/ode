//! Real normalized PNGs rendered by native Blocks, including a fresh offline cache reopen.
use std::collections::BTreeSet;
use std::time::Duration;

use anyhow::Result;
use ode_terminal_harness::{Fixture, ImageProtocol, SpawnOptions, Terminal};
use vt100::{Color, Screen};

#[path = "support/account_flow.rs"]
pub mod account_flow;
#[path = "support/image_flow.rs"]
pub mod image_flow;

const IMAGE_WAIT: Duration = Duration::from_secs(20);

fn fixture_color(color: Color) -> bool {
    [
        image_flow::RED,
        image_flow::BLUE,
        image_flow::ORIGINAL_RED,
        image_flow::ORIGINAL_BLUE,
    ]
    .into_iter()
    .any(|rgba| color == Color::Rgb(rgba[0], rgba[1], rgba[2]))
}

/// Inspect actual currently painted cell attributes, never old transcript color escapes.
fn picture_cells(screen: &Screen) -> Vec<(u16, u16, Color, Color)> {
    let (rows, columns) = screen.size();
    let mut pixels = Vec::new();
    for row in 0..rows.get() {
        for column in 0..columns.get() {
            let Some(cell) = screen.cell(row, column) else {
                continue;
            };
            if cell.contents().chars().any(|glyph| matches!(glyph, '▀' | '▄' | '█')) &&
                (fixture_color(cell.fgcolor()) || fixture_color(cell.bgcolor()))
            {
                pixels.push((column, row, cell.fgcolor(), cell.bgcolor()));
            }
        }
    }
    pixels
}

fn contains_colors(screen: &Screen, colors: [[u8; 4]; 2]) -> bool {
    let pixels = picture_cells(screen);
    colors.into_iter().all(|rgba| {
        let expected = Color::Rgb(rgba[0], rgba[1], rgba[2]);
        pixels.iter().any(|(_, _, foreground, background)| {
            *foreground == expected || *background == expected
        })
    })
}

fn painted_rows(screen: &Screen) -> usize {
    picture_cells(screen)
        .iter()
        .map(|(_, row, _, _)| *row)
        .collect::<BTreeSet<_>>()
        .len()
}

fn thumbnail_ready(screen: &Screen) -> bool {
    let text = screen.contents();
    text.contains(image_flow::BODY) &&
        contains_colors(screen, [image_flow::RED, image_flow::BLUE]) &&
        !text.contains("Loading image") &&
        !text.contains("Retry image") &&
        !text.contains("Image preview unavailable")
}

fn original_ready(screen: &Screen, thumbnail_rows: usize) -> bool {
    let text = screen.contents();
    text.contains("Esc close") &&
        !text.contains("Loading original image") &&
        contains_colors(screen, [image_flow::ORIGINAL_RED, image_flow::ORIGINAL_BLUE]) &&
        painted_rows(screen) > 12 &&
        painted_rows(screen) > thumbnail_rows
}

fn launch(fixture: &Fixture, name: &str, restore: bool) -> Result<Terminal> {
    let mut terminal = Terminal::spawn_with_options(
        fixture,
        name,
        if restore { &[] } else { &["--login"] },
        120,
        44,
        SpawnOptions {
            image_protocol: ImageProtocol::Blocks,
            ..Default::default()
        },
    )?;
    terminal.set_session_timeout(Duration::from_secs(180));
    Ok(terminal)
}

fn click_picture(terminal: &mut Terminal) -> Result<()> {
    terminal.wait_for(IMAGE_WAIT, "an actual fixture-colored picture is clickable", |screen| {
        contains_colors(screen, [image_flow::RED, image_flow::BLUE])
    })?;
    let pixels = picture_cells(terminal.screen());
    terminal
        .require(!pixels.is_empty(), "the current picture contains real fixture-colored blocks")?;
    let (column, row, _, _) = pixels[pixels.len() / 2];
    terminal.click_at(column, row)
}

fn write_draft(terminal: &mut Terminal, draft: &str) -> Result<()> {
    terminal.focus_composer()?;
    terminal.paste(draft)?;
    account_flow::wait_draft(terminal, draft)
}

fn close_viewer(terminal: &mut Terminal, draft: &str) -> Result<()> {
    terminal.send(b"\x1b")?;
    terminal.wait_for(
        IMAGE_WAIT,
        "Escape removes the original viewer and restores its inline picture",
        |screen| !screen.contents().contains("Esc close") && thumbnail_ready(screen),
    )?;
    account_flow::wait_draft(terminal, draft)
}

#[test]
#[ignore = "prebuilt ode; synthetic localhost images, actual Blocks RGB, persisted per-profile cache"]
fn blocks_retry_original_controls_and_offline_cache_survive_a_fresh_process() -> Result<()> {
    let fixture = Fixture::new()?;
    let server = image_flow::start(true)?;
    let credentials = account_flow::Credentials::new("@alice:example.invalid", "alice");
    let mut terminal = launch(&fixture, "blocks-images-first-process", false)?;
    account_flow::sign_in(&mut terminal, &server, &credentials)?;
    terminal.wait_text_for(IMAGE_WAIT, image_flow::BODY)?;
    terminal.wait_text_for(IMAGE_WAIT, "Retry image")?;
    terminal.require(
        image_flow::counts(&server) == (vec![true], vec![]),
        "a corrupt thumbnail must have exactly one authenticated download and a retry action",
    )?;

    terminal.click("Retry image")?;
    terminal.wait_for(
        IMAGE_WAIT,
        "Retry paints both exact fixture RGB colors in real native block cells",
        thumbnail_ready,
    )?;
    terminal.require(
        image_flow::counts(&server) == (vec![true, true], vec![]),
        "Retry must download the thumbnail exactly once more without requesting the original",
    )?;
    let thumbnail_rows = painted_rows(terminal.screen());
    terminal.require(thumbnail_rows > 0, "the thumbnail must actually occupy painted rows")?;
    write_draft(&mut terminal, "Unsent image inspection draft")?;
    click_picture(&mut terminal)?;
    terminal.wait_for(
        IMAGE_WAIT,
        "clicking the picture paints the distinct original larger than the thumbnail",
        |screen| original_ready(screen, thumbnail_rows),
    )?;
    terminal.require(
        image_flow::counts(&server) == (vec![true, true], vec![true]),
        "the expanded image must fetch its distinct authenticated original exactly once",
    )?;

    // Enhanced Ctrl+= is a different binding from ordinary zoom. The following
    // ordinary + must zoom once, rather than accepting both modifier variants.
    terminal.send(b"\x1b[61;5u+")?;
    terminal.wait_text("2× fit")?;
    // Keyboard zoom starts at the upper crop. Let its resized content settle before panning;
    // artificial Up/PageUp overscroll at the start can accumulate an unpainted negative target.
    terminal.pump(Duration::from_millis(100))?;
    terminal.require(
        terminal.text().contains("2× fit") && !terminal.text().contains("4× fit"),
        "modified zoom must not invoke the unmodified image action",
    )?;
    let before_pan = picture_cells(terminal.screen());
    terminal.require(!before_pan.is_empty(), "zoom must retain actual original pixels")?;
    terminal.send(b"\x1b[C\x1b[B\x1b[6~")?;
    terminal.wait_for(
        IMAGE_WAIT,
        "keyboard pan changes the original's actual visible pixel crop",
        |screen| {
            screen.contents().contains("2× fit") &&
                !picture_cells(screen).is_empty() &&
                picture_cells(screen) != before_pan
        },
    )?;
    terminal.send(b"0")?;
    terminal.wait_for(
        IMAGE_WAIT,
        "zero restores the original's fitted two-color pixels",
        |screen| !screen.contents().contains("2× fit") && original_ready(screen, thumbnail_rows),
    )?;
    close_viewer(&mut terminal, "Unsent image inspection draft")?;
    terminal.require(
        image_flow::counts(&server) == (vec![true, true], vec![true]),
        "zoom/pan/fit/close must not redownload the original",
    )?;
    terminal.require(
        server.snapshot().message_sends.is_empty(),
        "image inspection must not submit the composer draft",
    )?;
    terminal.quit_cleanly()?;
    drop(terminal);

    let media_before = image_flow::counts(&server);
    let login_before = server.snapshot().logins;
    // This also prevents a network fallback from accidentally making a cache miss look successful.
    server.set_media_downloads_unavailable(true);
    let mut terminal = launch(&fixture, "blocks-images-offline-restart", true)?;
    account_flow::wait_connected(&mut terminal, &server, &credentials)?;
    terminal.wait_for(
        IMAGE_WAIT,
        "a new process paints its cached thumbnail with both exact RGB colors",
        thumbnail_ready,
    )?;
    terminal.require(
        fixture.profile("alice").join("session.json").is_file() &&
            server.snapshot().logouts.is_empty(),
        "ordinary process restart must retain the saved account session",
    )?;
    terminal.require(image_flow::counts(&server) == media_before && server.snapshot().logins == login_before, "fresh-process thumbnail rendering must use the disk cache without media GET or password login")?;
    write_draft(&mut terminal, "Cached original inspection draft")?;
    let cached_thumbnail_rows = painted_rows(terminal.screen());
    click_picture(&mut terminal)?;
    terminal.wait_for(
        IMAGE_WAIT,
        "the cached original paints larger than its thumbnail while media HTTP is unavailable",
        |screen| original_ready(screen, cached_thumbnail_rows),
    )?;
    // Enhanced Shift+plus and legacy + share the explicit zoom action.
    terminal.send(b"\x1b[43;2u")?;
    terminal.wait_text("2× fit")?;
    close_viewer(&mut terminal, "Cached original inspection draft")?;
    terminal.pump(Duration::from_millis(500))?;
    terminal.require(
        image_flow::counts(&server) == media_before &&
            server.snapshot().logins == login_before &&
            server.snapshot().logouts.is_empty() &&
            server.snapshot().message_sends.is_empty(),
        "cached original zoom/close must not download, sign in, log out, or submit the draft",
    )?;
    terminal.quit_cleanly()
}
