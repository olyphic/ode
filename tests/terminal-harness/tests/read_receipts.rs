//! Public receipt positions, contextual readers, and actual native avatar graphics.
use std::collections::BTreeSet;
use std::time::Duration;

use anyhow::{Context, Result};
use ode_terminal_harness::kitty::EventKind;
use ode_terminal_harness::matrix::MatrixFixture;
use ode_terminal_harness::{Fixture, ImageProtocol, SpawnOptions, Terminal};
use vt100::Screen;

#[path = "support/account_flow.rs"]
pub mod account_flow;
#[path = "support/receipt_flow.rs"]
pub mod receipt_flow;

const RECEIPT_WAIT: Duration = Duration::from_secs(20);

#[derive(Clone, Copy)]
struct Bounds {
    left: u16,
    right: u16,
    top: u16,
    bottom: u16,
}

fn row_text(screen: &Screen, row: u16, left: u16, right: u16) -> String {
    (left..right)
        .filter_map(|column| screen.cell(row, column))
        .map(|cell| cell.contents())
        .collect()
}

fn cell_is(screen: &Screen, row: u16, column: u16, glyph: &str) -> bool {
    screen.cell(row, column).is_some_and(|cell| cell.contents() == glyph)
}

fn chat_bounds(screen: &Screen) -> (u16, u16) {
    let (_, columns) = screen.size();
    let columns = columns.get();
    let left = (0..columns)
        .find(|column| cell_is(screen, 1, *column, "╮"))
        .map_or(0, |column| column + 1);
    let right = (columns / 2..columns)
        .find(|column| cell_is(screen, 1, *column, "╭"))
        .unwrap_or(columns);
    (left, right)
}

fn chat_text(screen: &Screen) -> String {
    let (rows, _) = screen.size();
    let (left, right) = chat_bounds(screen);
    (1..rows.get() - 1)
        .map(|row| row_text(screen, row, left, right))
        .collect::<Vec<_>>()
        .join("\n")
}

/// Associate each exact visible marker with the message immediately preceding it.
fn markers_at(screen: &Screen, expected: &[(usize, &str)]) -> bool {
    let (rows, _) = screen.size();
    let (left, right) = chat_bounds(screen);
    let rows: Vec<_> = (1..rows.get() - 1)
        .map(|row| (row, row_text(screen, row, left, right)))
        .collect();
    let positions: Option<Vec<_>> = receipt_flow::ANCHORS
        .iter()
        .map(|anchor| rows.iter().find(|(_, text)| text.contains(anchor)).map(|(row, _)| *row))
        .collect();
    let Some(positions) = positions else {
        return false;
    };
    let mut actual = Vec::new();
    for (row, text) in rows {
        let Some((_, tail)) = text.split_once('✓') else {
            continue;
        };
        let labels: Vec<_> = tail
            .split_whitespace()
            .take_while(|word| {
                (word.starts_with('+') &&
                    word.len() > 1 &&
                    word[1..].bytes().all(|byte| byte.is_ascii_digit())) ||
                    (!word.is_empty() &&
                        word.len() <= 2 &&
                        word.bytes().all(|byte| byte.is_ascii_uppercase()))
            })
            .collect();
        if labels.is_empty() {
            continue;
        }
        let Some(index) = positions.iter().rposition(|position| *position < row) else {
            return false;
        };
        actual.push((index, format!("✓ {}", labels.join(" "))));
    }
    actual ==
        expected
            .iter()
            .map(|(index, label)| (*index, (*label).to_owned()))
            .collect::<Vec<_>>()
}

fn locate(screen: &Screen, label: &str) -> Option<(u16, u16)> {
    let (rows, columns) = screen.size();
    (0..rows.get()).find_map(|row| {
        (0..columns.get())
            .find(|column| row_text(screen, row, *column, columns.get()).starts_with(label))
            .map(|column| (column, row))
    })
}

fn reader_bounds(screen: &Screen) -> Option<Bounds> {
    // Locate the page, then read its complete enclosing cell-bounded frame. The shared
    // Context header and filter sit ABOVE the Readers body title and must stay in scope.
    let (x, y) = locate(screen, "Readers")?;
    let (rows, columns) = screen.size();
    for top in (0..y).rev() {
        let Some(left) = (0..=x).rev().find(|column| cell_is(screen, top, *column, "╭")) else {
            continue;
        };
        let Some(right) = (x..columns.get()).find(|column| cell_is(screen, top, *column, "╮"))
        else {
            continue;
        };
        if let Some(bottom) = (y + 1..rows.get())
            .find(|row| cell_is(screen, *row, left, "╰") && cell_is(screen, *row, right, "╯"))
        {
            return Some(Bounds { left, right, top, bottom });
        }
    }
    None
}

fn bounded_text(screen: &Screen, bounds: Bounds) -> String {
    (bounds.top..=bounds.bottom)
        .map(|row| row_text(screen, row, bounds.left, bounds.right + 1))
        .collect::<Vec<_>>()
        .join("\n")
}

fn reader_text(screen: &Screen) -> Option<String> {
    reader_bounds(screen).map(|bounds| bounded_text(screen, bounds))
}

fn readers_are(screen: &Screen, users: &[&str]) -> bool {
    let Some(text) = reader_text(screen) else {
        return false;
    };
    receipt_flow::MEMBERS.iter().all(|(user, name)| {
        if users.contains(user) {
            text.contains(user) && text.contains(name)
        } else {
            !text.contains(user)
        }
    })
}

fn members_text(screen: &Screen) -> String {
    let (rows, columns) = screen.size();
    let Some(left) = (columns.get() / 2..columns.get())
        .rev()
        .find(|column| cell_is(screen, 1, *column, "╭"))
    else {
        return String::new();
    };
    (1..rows.get() - 1)
        .map(|row| row_text(screen, row, left, columns.get()))
        .collect::<Vec<_>>()
        .join("\n")
}

fn launch(
    fixture: &Fixture,
    name: &str,
    restore: bool,
    graphics: bool,
    unknown_pixel_size: bool,
) -> Result<Terminal> {
    let mut terminal = Terminal::spawn_with_options(
        fixture,
        name,
        if restore { &[] } else { &["--login"] },
        120,
        44,
        SpawnOptions {
            image_protocol: if graphics {
                ImageProtocol::Kitty
            } else {
                ImageProtocol::Blocks
            },
            graphics: Some(graphics),
            unknown_pixel_size,
            ..Default::default()
        },
    )?;
    terminal.set_session_timeout(Duration::from_secs(180));
    Ok(terminal)
}

fn wait_markers(terminal: &mut Terminal, expected: &[(usize, &str)]) -> Result<()> {
    terminal.wait_for(
        RECEIPT_WAIT,
        "public markers occupy only their exact message positions",
        |screen| markers_at(screen, expected),
    )
}

fn wait_readers(terminal: &mut Terminal, users: &[&str]) -> Result<()> {
    terminal.wait_for(
        RECEIPT_WAIT,
        &format!("the bounded reader surface contains exactly the expected public names and Matrix IDs: {}", users.join(", ")),
        |screen| readers_are(screen, users),
    )
}

fn filter_readers(terminal: &mut Terminal, value: &str, previous: &str) -> Result<()> {
    let mut keys = b"\x1b[F".to_vec();
    keys.extend(std::iter::repeat_n(0x7f, previous.len()));
    terminal.send(&keys)?;
    if !value.is_empty() {
        terminal.paste(value)?;
    }
    Ok(())
}

fn open_readers_from_keyboard(terminal: &mut Terminal, navigation: &[u8]) -> Result<()> {
    terminal.focus_messages()?;
    terminal.pump(Duration::from_millis(100))?;
    terminal.wait(
        "The named action focuses a real message card before reader shortcuts",
        |screen| {
            let text = chat_text(screen);
            text.contains("Reply") && text.contains("React") && text.contains("More")
        },
    )?;
    if !navigation.is_empty() {
        terminal.send(navigation)?;
        terminal.pump(Duration::from_millis(100))?;
    }
    terminal.send(b"v")
}

fn close_readers(
    terminal: &mut Terminal,
    active_filter: Option<&str>,
    unfiltered_users: &[&str],
) -> Result<()> {
    // Call sites state whether they are editing a filter. A body-focused caller uses None;
    // it must not assume an extra Escape before the actual surface-close action.
    let unfiltered_visible = |screen: &Screen| {
        if screen.size().1.get() >= 100 {
            return readers_are(screen, unfiltered_users);
        }
        // A compact dialog can show only part of its scrollable results. Still reject any
        // visible unexpected/private participant, and require a known public participant.
        let Some(text) = reader_text(screen) else {
            return false;
        };
        receipt_flow::MEMBERS
            .iter()
            .all(|(user, _)| unfiltered_users.contains(user) || !text.contains(user)) &&
            unfiltered_users.iter().any(|user| text.contains(user))
    };
    // Let each standalone Escape cross the terminal's ambiguity timeout before sending
    // another key; otherwise ESC + slash/ESC can become an Alt chord. Then assert each phase.
    if let Some(query) = active_filter {
        if !query.is_empty() {
            terminal.send(b"\x1b")?;
            terminal.pump(Duration::from_millis(100))?;
            terminal.wait("first Escape clears the query without closing Readers", |screen| {
                unfiltered_visible(screen) && screen.contents().contains("Filter readers…")
            })?;
        }
        terminal.send(b"\x1b")?;
        terminal.pump(Duration::from_millis(100))?;
        terminal.wait("Escape leaves an empty filter in the reader results", |screen| {
            unfiltered_visible(screen) && screen.contents().contains("Filter readers…")
        })?;
        if terminal.screen().size().1.get() >= 100 {
            // Prove focus left the editable filter without relying on a persistent shortcut hint:
            // from results slash focuses the empty filter; inside the filter it would become a query.
            terminal.send(b"/")?;
            terminal.pump(Duration::from_millis(100))?;
            terminal.wait(
                "slash from results refocuses the empty filter without filtering readers",
                |screen| {
                    unfiltered_visible(screen) && screen.contents().contains("Filter readers…")
                },
            )?;
            terminal.send(b"\x1b")?;
            terminal.pump(Duration::from_millis(100))?;
        }
    }
    terminal.send(b"\x1b")?;
    terminal.pump(Duration::from_millis(100))?;
    terminal
        .wait("Escape from results closes the reader context before subsequent input", |screen| {
            reader_bounds(screen).is_none() && !screen.contents().contains("Filter readers…")
        })
}

fn copy_room_id(terminal: &mut Terminal, draft: &str) -> Result<()> {
    terminal.require(
        !members_text(terminal.screen()).contains(receipt_flow::ROOM),
        "Members must not paint the raw opaque room ID",
    )?;
    terminal.focus_composer()?;
    terminal.send(b"\x0c")?;
    terminal.wait("Members remains available after focusing its controls", |screen| {
        receipt_flow::MEMBERS
            .iter()
            .all(|(user, _)| members_text(screen).contains(user))
    })?;
    terminal.send(b"jk\x1b[6~\x1b[5~\x1b[H")?;
    terminal.pump(Duration::from_millis(100))?;
    terminal.send(b"\x1b[104;5u")?; // Ctrl+H, distinct from Backspace.
    terminal.pump(Duration::from_millis(100))?;
    terminal.send(b"!")?;
    account_flow::wait_draft(terminal, &format!("{draft}!"))?;
    terminal.send(b"\x7f")?;
    account_flow::wait_draft(terminal, draft)?;
    terminal.send(b"\x0c")?;
    terminal.wait("Members remains available after focusing its controls", |screen| {
        receipt_flow::MEMBERS
            .iter()
            .all(|(user, _)| members_text(screen).contains(user))
    })?;
    for _ in 0..96 {
        if members_text(terminal.screen()).contains("› Copy room ID") {
            break;
        }
        terminal.send(b"\t")?;
        terminal.pump(Duration::from_millis(30))?;
    }
    terminal.require(
        members_text(terminal.screen()).contains("› Copy room ID"),
        "Tab must visibly focus Copy room ID inside Members",
    )?;
    terminal.send(b"\r")?;
    terminal
        .wait_state("keyboard Copy room ID emits the complete exact OSC52 payload", |terminal| {
            terminal.clipboard_matches(receipt_flow::ROOM)
        })?;
    account_flow::wait_draft(terminal, draft)
}

#[test]
#[ignore = "prebuilt ode; synthetic public/private receipts, native contextual panels and persisted SDK state"]
fn public_receipts_live_filters_context_keyboard_and_restart_preserve_privacy_and_draft()
-> Result<()> {
    let fixture = Fixture::new()?;
    let server = receipt_flow::start(true)?;
    let credentials = account_flow::Credentials::new(receipt_flow::ALICE, "alice");
    let mut terminal = launch(&fixture, "public-receipts", false, false, false)?;
    receipt_flow::sign_in(&mut terminal, &server, &credentials)?;
    wait_markers(&mut terminal, &[(0, "✓ +4")])?;
    terminal.focus_composer()?;
    terminal.paste("Keep receipt draft")?;
    terminal.send(b"v")?;
    let draft = "Keep receipt draftv";
    account_flow::wait_draft(&mut terminal, draft)?;
    terminal.require(
        reader_bounds(terminal.screen()).is_none(),
        "composer v must remain literal text",
    )?;
    terminal.pump(Duration::from_millis(800))?;
    let own_reads = server.snapshot().receipt_posts.len();
    terminal.click("✓ +4")?;
    let all = [
        receipt_flow::BOB,
        receipt_flow::CAROL,
        receipt_flow::DAVE,
        receipt_flow::ERIN,
    ];
    wait_readers(&mut terminal, &all)?;
    terminal.require(
        reader_bounds(terminal.screen()).is_some_and(|bounds| bounds.left >= 60),
        "wide Readers must occupy the right context panel",
    )?;
    filter_readers(&mut terminal, "Bob", "")?;
    wait_readers(&mut terminal, &[receipt_flow::BOB])?;
    terminal.send(b"\x1c")?;
    terminal.wait("context toggle hides the complete Readers surface", |screen| {
        members_text(screen).is_empty()
    })?;
    terminal.pump(Duration::from_millis(200))?;
    terminal.send(b"\x1c")?;
    wait_readers(&mut terminal, &[receipt_flow::BOB])?;
    terminal.send(b"\x0c")?;
    filter_readers(&mut terminal, "", "Bob")?;
    wait_readers(&mut terminal, &all)?;
    terminal.send(b"\x1b[112;6u")?;
    terminal.wait_text("Command palette")?;
    terminal.paste("Show members")?;
    terminal.wait_text("Show members")?;
    terminal.send(b"\r")?;
    terminal.wait("Members replaces Readers with actual room membership", |screen| {
        receipt_flow::MEMBERS
            .iter()
            .all(|(user, _)| members_text(screen).contains(user))
    })?;
    copy_room_id(&mut terminal, draft)?;
    open_readers_from_keyboard(&mut terminal, b"kk")?;
    wait_readers(&mut terminal, &all)?;
    close_readers(&mut terminal, Some(""), &all)?;
    account_flow::wait_draft(&mut terminal, draft)?;
    terminal.pump(Duration::from_millis(300))?;
    terminal.require(
        server.snapshot().receipt_posts.len() == own_reads,
        "reader/filter/Members/clipboard controls must not post another own receipt",
    )?;

    receipt_flow::set_public(&server, &[
        (receipt_flow::BOB, 2),
        (receipt_flow::CAROL, 0),
        (receipt_flow::DAVE, 0),
        (receipt_flow::ERIN, 0),
    ])?;
    wait_markers(&mut terminal, &[(0, "✓ CC DD EE"), (2, "✓ BB")])?;
    terminal.pump(Duration::from_millis(300))?;
    let own_reads = server.snapshot().receipt_posts.len();
    open_readers_from_keyboard(&mut terminal, b"kk")?;
    wait_readers(&mut terminal, &all)?;
    terminal.require(reader_text(terminal.screen()).is_some_and(|text| {
        matches!((text.find("Here"), text.find("Carol Chen"), text.find("Further ahead"), text.find("Bob Baker")), (Some(here), Some(carol), Some(ahead), Some(bob)) if here < carol && carol < ahead && ahead < bob)
    }), "Readers must distinguish exact Here markers from Further ahead cumulative readers")?;
    filter_readers(&mut terminal, "@bob:", "")?;
    wait_readers(&mut terminal, &[receipt_flow::BOB])?;
    receipt_flow::set_public(&server, &[
        (receipt_flow::BOB, 2),
        (receipt_flow::CAROL, 2),
        (receipt_flow::DAVE, 0),
        (receipt_flow::ERIN, 0),
    ])?;
    // Require the new live positions while the filter remains active, rather than a fixed delay.
    wait_markers(&mut terminal, &[(0, "✓ DD EE"), (2, "✓ BB CC")])?;
    wait_readers(&mut terminal, &[receipt_flow::BOB])?;
    filter_readers(&mut terminal, "", "@bob:")?;
    terminal.wait_for(
        RECEIPT_WAIT,
        "open Readers updates its cumulative groups without losing the target",
        |screen| {
            readers_are(screen, &all) &&
                reader_text(screen).is_some_and(|text| text.contains("Further ahead · 2"))
        },
    )?;
    close_readers(&mut terminal, Some(""), &all)?;
    account_flow::wait_draft(&mut terminal, draft)?;
    open_readers_from_keyboard(&mut terminal, b"")?;
    wait_readers(&mut terminal, &[receipt_flow::BOB, receipt_flow::CAROL])?;
    close_readers(&mut terminal, Some(""), &[receipt_flow::BOB, receipt_flow::CAROL])?;
    account_flow::wait_draft(&mut terminal, draft)?;
    terminal.pump(Duration::from_millis(300))?;
    terminal.require(
        server.snapshot().receipt_posts.len() == own_reads &&
            server.snapshot().message_sends.is_empty(),
        "live receipt inspection must neither post receipts nor send messages",
    )?;

    terminal.resize(80, 36)?;
    open_readers_from_keyboard(&mut terminal, b"")?;
    terminal.wait_for(
        RECEIPT_WAIT,
        "narrow Readers uses a bounded central fallback",
        |screen| {
            reader_bounds(screen).is_some_and(|bounds| bounds.left < 40 && bounds.top > 1) &&
                reader_text(screen).is_some_and(|text| {
                    text.contains("Here · 2") && text.contains(receipt_flow::BOB)
                })
        },
    )?;
    filter_readers(&mut terminal, "Carol", "")?;
    wait_readers(&mut terminal, &[receipt_flow::CAROL])?;
    close_readers(&mut terminal, Some("Carol"), &[receipt_flow::BOB, receipt_flow::CAROL])?;
    account_flow::wait_draft(&mut terminal, draft)?;
    terminal.resize(120, 44)?;
    terminal.quit_cleanly()?;
    drop(terminal);

    receipt_flow::stop_receipts(&server)?;
    let logins = server.snapshot().logins;
    let mut terminal = launch(&fixture, "public-receipts-restart", true, false, false)?;
    receipt_flow::restore(&mut terminal, &server, &credentials)?;
    wait_markers(&mut terminal, &[(0, "✓ DD EE"), (2, "✓ BB CC")])?;
    open_readers_from_keyboard(&mut terminal, b"")?;
    wait_readers(&mut terminal, &[receipt_flow::BOB, receipt_flow::CAROL])?;
    close_readers(&mut terminal, Some(""), &[receipt_flow::BOB, receipt_flow::CAROL])?;
    terminal.require(
        server.snapshot().logins == logins &&
            server.snapshot().message_sends.is_empty() &&
            server.snapshot().avatar_requests.is_empty(),
        "stored receipts must restore without relogin, sends, or text-terminal avatar requests",
    )?;
    terminal.quit_cleanly()
}

fn avatar_ids(terminal: &Terminal) -> BTreeSet<u32> {
    terminal
        .kitty()
        .into_iter()
        .flat_map(|kitty| kitty.placements().values())
        .filter_map(|placement| {
            let image = terminal.kitty()?.images().get(&placement.image_id)?;
            (image.dimensions() == (64, 64)).then_some(image.id)
        })
        .collect()
}

fn real_rgba_avatar(terminal: &Terminal) -> bool {
    terminal.kitty().is_some_and(|kitty| {
        kitty
            .placements()
            .values()
            .filter(|placement| placement.column >= 6)
            .any(|placement| {
                kitty.images().get(&placement.image_id).is_some_and(|image| {
                    image.dimensions() == (64, 64) &&
                        image.format == 100 &&
                        image.png.as_ref().is_some_and(|png| {
                            png.starts_with(b"\x89PNG\r\n\x1a\n") && png.get(25) == Some(&6)
                        }) &&
                        image.pixel(0, 0).is_some_and(|rgba| rgba[3] == 0) &&
                        image.pixel(32, 16) == Some(receipt_flow::AVATAR_RED) &&
                        image.pixel(32, 48) == Some(receipt_flow::AVATAR_BLUE)
                })
            })
    })
}

fn exact_avatar_requests(server: &MatrixFixture) -> bool {
    let requests = server.snapshot().avatar_requests;
    requests.len() == 2 &&
        requests
            .iter()
            .filter(|request| request.id == receipt_flow::BOB_MEDIA)
            .count() ==
            1 &&
        requests
            .iter()
            .filter(|request| request.id == receipt_flow::CAROL_MEDIA)
            .count() ==
            1 &&
        requests.iter().all(|request| {
            request.authorized &&
                request.route == "thumbnail" &&
                request.width == Some(64) &&
                request.height == Some(64) &&
                request.method.as_deref() == Some("crop") &&
                ((request.id == receipt_flow::BOB_MEDIA && request.status == 200) ||
                    (request.id == receipt_flow::CAROL_MEDIA && request.status == 404))
        })
}

#[test]
#[ignore = "prebuilt ode; real authenticated 64x64 RGBA Kitty avatars and offline persisted cache"]
fn receipt_avatars_mix_fallbacks_hide_for_modals_and_restore_from_offline_disk_cache() -> Result<()>
{
    let fixture = Fixture::new()?;
    let server = receipt_flow::start(true)?;
    let credentials = account_flow::Credentials::new(receipt_flow::ALICE, "alice");
    // Match the former Python emulator: Kitty support without an advertised pixel size.
    // Native keeps the normalized 64x64 PNG instead of sending a 16x16 fit copy.
    let mut terminal = launch(&fixture, "receipt-avatars", false, true, true)?;
    receipt_flow::sign_in(&mut terminal, &server, &credentials)?;
    wait_markers(&mut terminal, &[(0, "✓ +4")])?;
    terminal.pump(Duration::from_millis(500))?;
    terminal.require(
        server.snapshot().avatar_requests.is_empty(),
        &format!(
            "count-only large groups must not download avatars; synthetic requests={:?}",
            server.snapshot().avatar_requests
        ),
    )?;
    terminal.require(
        terminal.kitty().unwrap().placements().values().all(|placement| placement.column < 6),
        &format!(
            "count-only large groups must not place receipt graphics outside the local navigation rail; placements={:?}; images={:?}",
            terminal.kitty().unwrap().placements(),
            terminal
                .kitty()
                .unwrap()
                .images()
                .values()
                .map(|image| (image.id, image.dimensions(), image.format))
                .collect::<Vec<_>>()
        ),
    )?;
    terminal.focus_composer()?;
    let draft = "Keep graphic avatar draft";
    terminal.paste(draft)?;
    account_flow::wait_draft(&mut terminal, draft)?;
    receipt_flow::set_public(&server, &[
        (receipt_flow::BOB, 2),
        (receipt_flow::CAROL, 2),
        (receipt_flow::DAVE, 0),
        (receipt_flow::ERIN, 0),
    ])?;
    terminal.wait_state_for(
        Duration::from_secs(30),
        "small group paints an actual normalized circular RGBA avatar",
        real_rgba_avatar,
    ).with_context(|| {
        let kitty = terminal.kitty().unwrap();
        let images: Vec<_> = kitty.images().values().take(8).map(|image| {
            (image.id, image.dimensions(), image.format, image.png.as_ref().map(|png| (png.len(), png.get(25).copied())), image.pixel(0, 0), image.pixel(image.width / 2, image.height / 4), image.pixel(image.width / 2, image.height * 3 / 4))
        }).collect();
        format!("Avatar metadata: images={images:?}; placements={:?}; synthetic avatar requests={:?}", kitty.placements(), server.snapshot().avatar_requests)
    })?;
    terminal.wait_state(
        "failed avatar request retains initials beside missing-avatar readers",
        |terminal| {
            server
                .snapshot()
                .avatar_requests
                .iter()
                .any(|request| request.id == receipt_flow::CAROL_MEDIA) &&
                ["CC", "DD", "EE"]
                    .iter()
                    .all(|initial| chat_text(terminal.screen()).contains(initial))
        },
    )?;
    terminal.require(
        exact_avatar_requests(&server),
        "avatar loads must be exactly one authenticated thumbnail per URI, including failure",
    )?;
    let ids = avatar_ids(&terminal);
    terminal.require(
        !ids.is_empty(),
        "modal suppression starts from a real visible avatar placement",
    )?;
    let sequence = terminal.kitty().unwrap().event_sequence();
    terminal.send(b"\x1b[112;6u")?;
    terminal.wait_text("Command palette")?;
    terminal.wait_state(
        "palette explicitly deletes all existing avatar placements",
        |terminal| {
            let kitty = terminal.kitty().unwrap();
            let deleted: BTreeSet<_> = kitty
                .events()
                .iter()
                .filter(|event| event.sequence > sequence)
                .filter_map(|event| {
                    match event.kind {
                        EventKind::Delete { image_id: Some(id), .. } => Some(id),
                        _ => None,
                    }
                })
                .collect();
            kitty.placements().is_empty() && ids.is_subset(&deleted)
        },
    )?;
    terminal.send(b"\x1b")?;
    terminal.wait("Escape closes palette before restoring chat graphics", |screen| {
        !screen.contents().contains("Command palette")
    })?;
    terminal.wait_state(
        "cached actual avatar graphics return after the modal closes",
        real_rgba_avatar,
    )?;
    terminal.require(
        server.snapshot().avatar_requests.len() == 2,
        "modal close must not refetch avatar data",
    )?;
    account_flow::wait_draft(&mut terminal, draft)?;
    terminal.quit_cleanly()?;
    drop(terminal);

    receipt_flow::stop_receipts(&server)?;
    server.set_media_downloads_unavailable(true);
    let logins = server.snapshot().logins;
    let mut terminal = launch(&fixture, "receipt-avatars-offline-restart", true, true, true)?;
    receipt_flow::restore(&mut terminal, &server, &credentials)?;
    terminal.wait_state_for(Duration::from_secs(30), "fresh process restores the normalized avatar from its disk cache while HTTP is unavailable", real_rgba_avatar)?;
    terminal.pump(Duration::from_millis(800))?;
    let requests = server.snapshot().avatar_requests;
    terminal.require(requests.iter().filter(|request| request.id == receipt_flow::BOB_MEDIA).count() == 1 && requests.iter().filter(|request| request.id == receipt_flow::CAROL_MEDIA).count() <= 2 && requests.iter().all(|request| request.authorized && request.route == "thumbnail") && server.snapshot().logins == logins && server.snapshot().message_sends.is_empty(), "offline avatar restart must not refetch successful Bob, loop failed Carol, relogin, or send messages")?;
    terminal.quit_cleanly()
}

#[test]
#[ignore = "prebuilt ode; known terminal pixels exercise native avatar fit-copy optimization"]
fn receipt_avatars_with_known_cell_geometry_render_real_downsampled_rgba() -> Result<()> {
    let fixture = Fixture::new()?;
    let server = receipt_flow::start(true)?;
    let credentials = account_flow::Credentials::new(receipt_flow::ALICE, "alice");
    let mut terminal = launch(&fixture, "receipt-avatars-known-pixels", false, true, false)?;
    receipt_flow::sign_in(&mut terminal, &server, &credentials)?;
    wait_markers(&mut terminal, &[(0, "✓ +4")])?;
    terminal.require(
        server.snapshot().avatar_requests.is_empty(),
        "large groups must not request avatars even with known terminal pixels",
    )?;
    terminal.focus_composer()?;
    let draft = "Keep known pixel avatar draft";
    terminal.paste(draft)?;
    account_flow::wait_draft(&mut terminal, draft)?;
    receipt_flow::set_public(&server, &[
        (receipt_flow::BOB, 2),
        (receipt_flow::CAROL, 2),
        (receipt_flow::DAVE, 0),
        (receipt_flow::ERIN, 0),
    ])?;
    terminal.wait_state_for(
        Duration::from_secs(30),
        "known 8x16 cells show a real circular two-color 16x16 RGBA avatar fit copy",
        |terminal| {
            terminal.kitty().is_some_and(|kitty| {
                kitty.placements().values().filter(|placement| placement.column >= 6).any(
                    |placement| {
                        kitty.images().get(&placement.image_id).is_some_and(|image| {
                            image.dimensions() == (16, 16) &&
                                image.format == 32 &&
                                image.pixel(0, 0).is_some_and(|rgba| rgba[3] == 0) &&
                                image.pixel(8, 4) == Some(receipt_flow::AVATAR_RED) &&
                                image.pixel(8, 12) == Some(receipt_flow::AVATAR_BLUE)
                        })
                    },
                )
            })
        },
    )?;
    terminal.wait_state(
        "known-pixel avatar keeps authenticated64 crop requests and missing/failed initials",
        |terminal| {
            exact_avatar_requests(&server) &&
                ["CC", "DD", "EE"]
                    .iter()
                    .all(|initial| chat_text(terminal.screen()).contains(initial))
        },
    )?;
    account_flow::wait_draft(&mut terminal, draft)?;
    terminal.require(
        server.snapshot().message_sends.is_empty(),
        "known-pixel avatar rendering must not send the draft",
    )?;
    terminal.quit_cleanly()
}
