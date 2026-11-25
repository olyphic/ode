//! Real joined Spaces, shared avatar sources, clipping and per-profile cache restoration.
use std::time::Duration;

use anyhow::{Context, Result};
use ode_terminal_harness::kitty::Placement;
use ode_terminal_harness::matrix::{MatrixFixture, Room};
use ode_terminal_harness::{Fixture, ImageProtocol, SpawnOptions, Terminal};
use serde_json::json;
use vt100::Screen;

#[path = "support/account_flow.rs"]
pub mod account_flow;
#[path = "support/receipt_flow.rs"]
pub mod receipt_flow;

use account_flow::{Credentials, wait_draft};
use receipt_flow::{ALICE, ANCHORS, BOB, BOB_AVATAR, BOB_MEDIA, CAROL, CAROL_AVATAR, CAROL_MEDIA};

const WAIT: Duration = Duration::from_secs(20);
const DRAFT: &str = "Keep Space avatar draft";

fn room(
    id: &str,
    name: &str,
    body: &str,
    space: bool,
    avatar: Option<&str>,
    children: &[String],
) -> Room {
    let event = |kind, content, key: Option<&str>| {
        receipt_flow::event(
            kind,
            content,
            &format!(
                "${}-{}-{}",
                id.trim_start_matches('!').split(':').next().unwrap_or("space"),
                kind,
                key.unwrap_or("").replace(':', "-")
            ),
            key,
        )
    };
    let mut creation = json!({"creator":ALICE,"room_version":"10"});
    if space {
        creation["type"] = "m.space".into();
    }
    let mut state = vec![
        event("m.room.create", creation, Some("")),
        event("m.room.name", json!({"name":name}), Some("")),
        event(
            "m.room.member",
            json!({"membership":"join","displayname":"Alice Account"}),
            Some(ALICE),
        ),
    ];
    if let Some(avatar) = avatar {
        state.push(event("m.room.avatar", json!({"url":avatar}), Some("")));
    }
    for child in children {
        state.push(event("m.space.child", json!({"via":["example.invalid"]}), Some(child)));
    }
    Room {
        state,
        timeline: vec![event(
            "m.room.message",
            json!({"msgtype":"m.text","body":body}),
            None,
        )],
        ..Default::default()
    }
}

fn server() -> Result<MatrixFixture> {
    let mut options = receipt_flow::options(true)?;
    let lobby = options.rooms.get_mut(receipt_flow::ROOM).context("Missing receipt room")?;
    for state in &mut lobby.state {
        if state["type"] == "m.room.name" {
            state["content"]["name"] = "00 Lobby".into();
        }
    }
    let gallery: Vec<String> = (0..40)
        .map(|index| format!("!gallery-{index:02}:example.invalid"))
        .collect();
    for (id, name, body, avatar, children) in [
        ("!atlas:example.invalid", "Atlas", "Atlas space description", Some(BOB_AVATAR), vec![
            receipt_flow::ROOM.into(),
            "!atlas-child:example.invalid".into(),
        ]),
        (
            "!broken:example.invalid",
            "Broken",
            "Broken space description",
            Some(CAROL_AVATAR),
            vec![],
        ),
        ("!cedar:example.invalid", "Cedar", "Cedar space description", None, vec![]),
        (
            "!gallery:example.invalid",
            "Gallery",
            "Gallery space description",
            None,
            gallery.clone(),
        ),
        (
            "!zenith:example.invalid",
            "Zenith",
            "Zenith space description",
            Some(BOB_AVATAR),
            vec![],
        ),
    ] {
        options
            .rooms
            .insert(id.into(), room(id, name, body, true, avatar, &children));
    }
    options.rooms.insert(
        "!fixture-root:example.invalid".into(),
        room(
            "!fixture-root:example.invalid",
            "Fixture root",
            "Fixture navigation root",
            true,
            None,
            &[
                "!atlas:example.invalid".into(),
                "!broken:example.invalid".into(),
                "!cedar:example.invalid".into(),
                "!gallery:example.invalid".into(),
                "!zenith:example.invalid".into(),
            ],
        ),
    );
    options.rooms.insert(
        "!atlas-child:example.invalid".into(),
        room(
            "!atlas-child:example.invalid",
            "Atlas chat",
            "Atlas child conversation",
            false,
            None,
            &[],
        ),
    );
    for (index, id) in gallery.iter().enumerate() {
        options.rooms.insert(
            id.clone(),
            room(
                id,
                &format!("Gallery {index:02}"),
                &format!("Gallery child conversation {index:02}"),
                false,
                None,
                &[],
            ),
        );
    }
    let server = MatrixFixture::start(options)?;
    receipt_flow::set_public(&server, &[(BOB, 2), (CAROL, 0)])?;
    Ok(server)
}

fn row_text(screen: &Screen, row: u16, left: u16, right: u16) -> String {
    (left..right)
        .filter_map(|column| screen.cell(row, column))
        .map(|cell| cell.contents())
        .collect()
}

fn sidebar_bounds(screen: &Screen) -> Option<(u16, u16)> {
    let (rows, columns) = screen.size();
    if rows.get() < 3 || !screen.contents().contains("+ Join a room") {
        return None;
    }
    let left = (0..columns.get())
        .find(|column| screen.cell(1, *column).is_some_and(|cell| cell.contents() == "╭"))?;
    let right = (left + 1..columns.get())
        .find(|column| screen.cell(1, *column).is_some_and(|cell| cell.contents() == "╮"))?;
    Some((left, right))
}
fn sidebar_right(screen: &Screen) -> Option<u16> {
    sidebar_bounds(screen).map(|(_, right)| right)
}
fn select_fixture_scope(terminal: &mut Terminal) -> Result<()> {
    terminal.send(b"\x1b[112;6u")?;
    terminal.wait_text("Command palette")?;
    terminal.paste("Switch space")?;
    terminal.send(b"\r")?;
    terminal.wait_text("Switch Space…")?;
    terminal.paste("Fixture root")?;
    terminal.send(b"\r")?;
    terminal.wait_for(WAIT, "fixture Space contains nested Atlas, Cedar and Gallery", |screen| {
        sidebar_name(screen, "Atlas").is_some() &&
            sidebar_name(screen, "Cedar").is_some() &&
            sidebar_name(screen, "Gallery").is_some()
    })
}

fn sidebar_text(screen: &Screen) -> String {
    let Some((left, right)) = sidebar_bounds(screen) else {
        return String::new();
    };
    (1..screen.size().0.get() - 1)
        .map(|row| row_text(screen, row, left + 1, right))
        .collect::<Vec<_>>()
        .join("\n")
}

fn sidebar_name(screen: &Screen, name: &str) -> Option<(u16, u16)> {
    let (left, right) = sidebar_bounds(screen)?;
    for row in 1..screen.size().0.get() - 1 {
        for column in left + 1..right {
            if row_text(screen, row, column, right).trim_end() == name {
                return Some((column, row));
            }
        }
    }
    None
}

fn click_sidebar(terminal: &mut Terminal, name: &str) -> Result<()> {
    terminal.wait_for(WAIT, "the exact Space/sidebar label is visible", |screen| {
        sidebar_name(screen, name).is_some()
    })?;
    let (column, row) = sidebar_name(terminal.screen(), name).context("Missing sidebar name")?;
    terminal.click_at(column + 1, row)
}

fn click_disclosure(terminal: &mut Terminal, name: &str) -> Result<()> {
    let (column, row) = sidebar_name(terminal.screen(), name).context("Missing visible Space")?;
    let control = (1..column)
        .rev()
        .find(|x| {
            terminal
                .screen()
                .cell(row, *x)
                .is_some_and(|cell| matches!(cell.contents(), "+" | "−"))
        })
        .context("Space has no disclosure control")?;
    terminal.click_at(control, row)
}

fn fallback_labels(screen: &Screen) -> bool {
    [("Broken", "B"), ("Cedar", "C")].into_iter().all(|(name, initial)| {
        sidebar_name(screen, name).is_some_and(|(column, row)| {
            row_text(screen, row, sidebar_bounds(screen).unwrap().0 + 1, column).contains(initial)
        })
    })
}

fn avatar(terminal: &Terminal, image_id: u32) -> bool {
    terminal.kitty().is_some_and(|kitty| {
        kitty.images().get(&image_id).is_some_and(|image| {
            let (width, height) = image.dimensions();
            let diameter = width.min(height);
            image.png.is_some() &&
                width <= 512 &&
                height <= 512 &&
                image.pixel(0, 0).is_some_and(|pixel| pixel[3] == 0) &&
                image.pixel(width - 1, height - 1).is_some_and(|pixel| pixel[3] == 0) &&
                image.pixel(width / 2, height / 2 - diameter / 4) ==
                    Some(receipt_flow::AVATAR_RED) &&
                image.pixel(width / 2, height / 2 + diameter / 4) ==
                    Some(receipt_flow::AVATAR_BLUE)
        })
    })
}

fn side_placements(terminal: &Terminal) -> Vec<&Placement> {
    let (left, right) = sidebar_bounds(terminal.screen()).unwrap_or((0, 0));
    terminal
        .kitty()
        .into_iter()
        .flat_map(|kitty| kitty.placements().values())
        .filter(|placement| placement.column > left && placement.column < right)
        .collect()
}

fn rail_placements(terminal: &Terminal) -> Vec<&Placement> {
    let left = sidebar_bounds(terminal.screen()).map(|(left, _)| left).unwrap_or(0);
    terminal
        .kitty()
        .into_iter()
        .flat_map(|kitty| kitty.placements().values())
        .filter(|placement| placement.column < left)
        .collect()
}
fn rail_avatar(terminal: &Terminal) -> bool {
    rail_placements(terminal).iter().any(|placement| {
        placement.geometry.columns == 4 &&
            (2..=3).contains(&placement.geometry.rows) &&
            avatar(terminal, placement.image_id)
    })
}
fn rail_initials(screen: &Screen) -> bool {
    let Some((left, _)) = sidebar_bounds(screen) else {
        return false;
    };
    if left == 0 {
        return false;
    }
    let text = (1..screen.size().0.get() - 1)
        .map(|row| row_text(screen, row, 0, left))
        .collect::<Vec<_>>()
        .join("\n");
    ["A", "B", "C"].iter().all(|initial| text.contains(initial))
}

fn avatar_on_row(terminal: &Terminal, name: &str) -> bool {
    sidebar_name(terminal.screen(), name).is_some_and(|(column, row)| {
        side_placements(terminal).iter().any(|placement| {
            placement.row == row &&
                placement.column < column &&
                placement.geometry.columns == 2 &&
                placement.geometry.rows == 1 &&
                avatar(terminal, placement.image_id)
        })
    })
}

fn clipped(terminal: &Terminal, previous_right: u16) -> bool {
    let screen = terminal.screen();
    let Some((left, right)) = sidebar_bounds(screen) else {
        return terminal.kitty().is_none_or(|kitty| {
            kitty
                .placements()
                .values()
                .all(|placement| placement.column >= previous_right)
        });
    };
    let Some((_, top)) = terminal.locate_last("Search rooms…") else {
        return false;
    };
    let Some((_, bottom)) = terminal.locate_last("+ Join a room") else {
        return false;
    };
    let rail_clipped = rail_placements(terminal).iter().all(|placement| {
        u32::from(placement.column) + placement.geometry.columns <= u32::from(left) &&
            placement.row >= 1 &&
            u32::from(placement.row) + placement.geometry.rows < u32::from(screen.size().0.get())
    });
    rail_clipped &&
        side_placements(terminal).iter().all(|placement| {
            placement.column > left &&
                u32::from(placement.column) + placement.geometry.columns <= u32::from(right) &&
                placement.row >= top + 2 &&
                u32::from(placement.row) + placement.geometry.rows <=
                    u32::from(bottom.saturating_sub(1))
        })
}

fn read_avatar(terminal: &Terminal) -> bool {
    let Some(right) = sidebar_right(terminal.screen()) else {
        return false;
    };
    terminal.kitty().is_some_and(|kitty| {
        kitty
            .placements()
            .values()
            .any(|placement| placement.column >= right && avatar(terminal, placement.image_id))
    })
}

fn counts(server: &MatrixFixture) -> (usize, usize) {
    let requests = server.snapshot().avatar_requests;
    (
        requests.iter().filter(|request| request.id == BOB_MEDIA).count(),
        requests.iter().filter(|request| request.id == CAROL_MEDIA).count(),
    )
}

fn authorized_thumbnails(terminal: &mut Terminal, server: &MatrixFixture) -> Result<()> {
    let valid = server.snapshot().avatar_requests.iter().all(|request| {
        request.authorized &&
            request.route == "thumbnail" &&
            request.width == Some(64) &&
            request.height == Some(64) &&
            request.method.as_deref() == Some("crop") &&
            ((request.id == BOB_MEDIA && request.status == 200) ||
                (request.id == CAROL_MEDIA && request.status == 404))
    });
    terminal.require(valid, "Space/read avatars must use authenticated 64x64 cropped thumbnails with expected success/fallback responses")
}

fn launch(fixture: &Fixture, graphics: bool, restore: bool) -> Result<Terminal> {
    let mut terminal = Terminal::spawn_with_options(
        fixture,
        if graphics {
            "spaces-kitty"
        } else {
            "spaces-text"
        },
        if restore { &[] } else { &["--login"] },
        120,
        44,
        SpawnOptions {
            graphics: Some(graphics),
            unknown_pixel_size: graphics,
            image_protocol: if graphics {
                ImageProtocol::Kitty
            } else {
                ImageProtocol::Blocks
            },
            ..Default::default()
        },
    )?;
    terminal.set_session_timeout(Duration::from_secs(180));
    Ok(terminal)
}

fn navigate(terminal: &mut Terminal) -> Result<()> {
    for closed in [true, false, true, false] {
        if closed {
            click_sidebar(terminal, "Atlas")?;
        } else {
            click_disclosure(terminal, "Atlas")?;
        }
        terminal.wait_for(
            WAIT,
            "one Space row/disclosure activation toggles exactly once",
            |screen| sidebar_name(screen, "Atlas chat").is_none() == closed,
        )?;
        terminal.wait_text(ANCHORS[2])?;
        wait_draft(terminal, DRAFT)?;
    }
    click_sidebar(terminal, "Atlas chat")?;
    terminal.wait_text("Atlas child conversation")?;
    click_sidebar(terminal, "00 Lobby")?;
    terminal.wait_text(ANCHORS[2])?;
    wait_draft(terminal, DRAFT)
}

#[test]
#[ignore = "prebuilt ode; joined Matrix Spaces, real circular avatars, clipping and saved-profile restart"]
fn kitty_space_avatars_share_sources_clip_through_navigation_and_survive_restart() -> Result<()> {
    let fixture = Fixture::new()?;
    let server = server()?;
    let credentials = Credentials::new(ALICE, "alice");
    let mut terminal = launch(&fixture, true, false)?;
    receipt_flow::sign_in(&mut terminal, &server, &credentials)?;
    select_fixture_scope(&mut terminal)?;
    terminal.wait_for(WAIT, "joined scoped Spaces and children appear", |screen| {
        sidebar_name(screen, "Atlas chat").is_some() && sidebar_name(screen, "Cedar").is_some()
    })?;
    let right = sidebar_right(terminal.screen()).context("Missing sidebar")?;
    terminal.focus_composer()?;
    terminal.paste(DRAFT)?;
    wait_draft(&mut terminal, DRAFT)?;
    terminal.wait_state_for(
        WAIT,
        "a circular Space avatar aligns with its name/disclosure and shared read marker",
        |terminal| {
            avatar_on_row(terminal, "Atlas") &&
                rail_avatar(terminal) &&
                read_avatar(terminal) &&
                clipped(terminal, right) &&
                fallback_labels(terminal.screen())
        },
    )?;
    terminal
        .wait_state("both shared avatar sources complete once", |_| counts(&server) == (1, 1))?;
    authorized_thumbnails(&mut terminal, &server)?;
    navigate(&mut terminal)?;
    terminal.wait_state("navigation restores the visible Space avatar", |terminal| {
        avatar_on_row(terminal, "Atlas") && clipped(terminal, right)
    })?;

    terminal.focus_composer()?;
    terminal.send(b"\x00\x1b[F")?;
    terminal.wait_state(
        "End scrolls forty children and reveals a newly clipped Space avatar",
        |terminal| {
            sidebar_name(terminal.screen(), "Zenith").is_some() &&
                !sidebar_text(terminal.screen()).contains("Atlas chat") &&
                avatar_on_row(terminal, "Zenith") &&
                clipped(terminal, right)
        },
    )?;
    terminal.send(b"\x1b[H")?;
    terminal.wait_state("Home restores top Space rows and their avatar", |terminal| {
        sidebar_name(terminal.screen(), "Atlas chat").is_some() &&
            avatar_on_row(terminal, "Atlas") &&
            clipped(terminal, right)
    })?;
    terminal.send(b"/")?;
    terminal.paste("Cedar")?;
    terminal.wait_for(WAIT, "filter narrows Space rows", |screen| {
        sidebar_name(screen, "Cedar").is_some() && !sidebar_text(screen).contains("Atlas")
    })?;
    terminal.wait_state("filter removes hidden Space graphics", |terminal| {
        side_placements(terminal).is_empty() && rail_avatar(terminal)
    })?;
    terminal.send(b"\x1b")?;
    terminal.wait_for(WAIT, "Escape restores filtered Space rows", |screen| {
        sidebar_name(screen, "Atlas chat").is_some()
    })?;
    terminal.resize(76, 28)?;
    terminal.wait_state("compact resize clips every sidebar avatar", |terminal| {
        clipped(terminal, right)
    })?;
    terminal.resize(120, 44)?;
    terminal.wait_for(WAIT, "Gallery is visible after expansion", |screen| {
        sidebar_name(screen, "Gallery").is_some()
    })?;
    click_sidebar(&mut terminal, "Gallery")?;
    terminal.wait_state(
        "collapsed Gallery reveals both real shared-source Space placements",
        |terminal| {
            sidebar_name(terminal.screen(), "Gallery 00").is_none() &&
                avatar_on_row(terminal, "Atlas") &&
                avatar_on_row(terminal, "Zenith") &&
                side_placements(terminal).len() >= 2 &&
                clipped(terminal, right)
        },
    )?;
    terminal.send(b"\x02")?;
    terminal.wait_state(
        "hiding the sidebar removes both scoped and rail graphics",
        |terminal| {
            sidebar_right(terminal.screen()).is_none() &&
                terminal.kitty().is_some_and(|kitty| {
                    kitty.placements().values().all(|placement| placement.column >= right)
                })
        },
    )?;
    terminal.send(b"\x02")?;
    terminal.wait_state(
        "showing sidebar restores separate cached rail and nested placements",
        |terminal| {
            avatar_on_row(terminal, "Atlas") &&
                avatar_on_row(terminal, "Zenith") &&
                rail_avatar(terminal) &&
                side_placements(terminal).len() >= 2 &&
                clipped(terminal, right)
        },
    )?;
    let deletion = terminal.kitty().unwrap().stats().deletions;
    terminal.send(b"\x1b[112;6u")?;
    terminal.wait_text("Command palette")?;
    terminal.wait_state(
        "cell modal explicitly removes Space and reader placements",
        |terminal| {
            terminal.kitty().is_some_and(|kitty| {
                kitty.placements().is_empty() && kitty.stats().deletions > deletion
            })
        },
    )?;
    terminal.send(b"\x1b")?;
    terminal.wait_state("closing modal restores cached Space and reader avatars", |terminal| {
        !terminal.text().contains("Command palette") &&
            avatar_on_row(terminal, "Atlas") &&
            rail_avatar(terminal) &&
            read_avatar(terminal)
    })?;
    terminal.send(b"\x1b[112;6u")?;
    terminal.wait_text("Command palette")?;
    terminal.paste("Switch space")?;
    terminal.send(b"\r")?;
    terminal.wait_text("Switch Space…")?;
    terminal.wait_state(
        "Space picker retains rail icons and avatars outside its bounds",
        |terminal| {
            rail_avatar(terminal) &&
                rail_placements(terminal).len() >= 4 &&
                side_placements(terminal).is_empty() &&
                !read_avatar(terminal)
        },
    )?;
    terminal.send(b"\x1b")?;
    wait_draft(&mut terminal, DRAFT)?;
    terminal.require(
        counts(&server) == (1, 1),
        "scroll/filter/resize/collapse/modal redundantly fetched shared avatar sources",
    )?;
    authorized_thumbnails(&mut terminal, &server)?;
    terminal.require(
        server.snapshot().message_sends.is_empty(),
        "Space avatar navigation submitted the unsent draft",
    )?;
    terminal.quit_cleanly()?;
    drop(terminal);

    server.set_media_available(BOB_MEDIA, false)?;
    receipt_flow::stop_receipts(&server)?;
    let logins = server.snapshot().logins;
    let mut terminal = launch(&fixture, true, true)?;
    receipt_flow::restore(&mut terminal, &server, &credentials)?;
    terminal.wait_state_for(
        WAIT,
        "session-default Home rail and restored reader share the offline cached source",
        |terminal| rail_avatar(terminal) && read_avatar(terminal),
    )?;
    select_fixture_scope(&mut terminal)?;
    terminal.wait_state_for(
        WAIT,
        "saved public receipts and sidebar share a persisted avatar while HTTP is unavailable",
        |terminal| {
            avatar_on_row(terminal, "Atlas") &&
                rail_avatar(terminal) &&
                read_avatar(terminal) &&
                clipped(terminal, right)
        },
    )?;
    terminal.pump(Duration::from_millis(500))?;
    let (bob, carol) = counts(&server);
    terminal.require(
        bob == 1 &&
            carol <= 2 &&
            server.snapshot().logins == logins &&
            server.snapshot().logouts.is_empty() &&
            server.snapshot().message_sends.is_empty(),
        "restart redownloaded Bob, repeatedly retried failed Carol, relogged in, or sent a message",
    )?;
    authorized_thumbnails(&mut terminal, &server)?;
    terminal.quit_cleanly()
}

#[test]
#[ignore = "prebuilt ode; text-only joined Spaces retain initials, drafts and terminal state without avatar HTTP"]
fn text_space_rows_keep_initials_and_drafts_without_loading_avatar_media() -> Result<()> {
    let fixture = Fixture::new()?;
    let server = server()?;
    let credentials = Credentials::new(ALICE, "alice");
    let mut terminal = launch(&fixture, false, false)?;
    receipt_flow::sign_in(&mut terminal, &server, &credentials)?;
    select_fixture_scope(&mut terminal)?;
    terminal.wait_for(WAIT, "text Space initials and children remain visible", |screen| {
        fallback_labels(screen) &&
            rail_initials(screen) &&
            sidebar_name(screen, "Atlas chat").is_some()
    })?;
    terminal.focus_composer()?;
    terminal.paste(DRAFT)?;
    wait_draft(&mut terminal, DRAFT)?;
    terminal.require(
        server.snapshot().avatar_requests.is_empty(),
        "text-only Space rows fetched avatar media",
    )?;
    navigate(&mut terminal)?;
    terminal.pump(Duration::from_millis(500))?;
    terminal.require(
        server.snapshot().avatar_requests.is_empty() && server.snapshot().message_sends.is_empty(),
        "text-only Space interactions downloaded avatars or sent the draft",
    )?;
    terminal.quit_cleanly()
}
