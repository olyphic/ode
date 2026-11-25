//! Synthetic S6 events and cell-scoped context controls; no user profiles or external services.
use std::collections::BTreeMap;
use std::io::Cursor;
use std::time::Duration;

use anyhow::{Result, bail};
use ode_terminal_harness::matrix::{MatrixFixture, MatrixOptions, Media, Room};
use ode_terminal_harness::{Fixture, Terminal};
use serde_json::{Value, json};

use crate::account_flow;

pub const ALICE: &str = "@alice:example.invalid";
pub const BOB: &str = "@bob:example.invalid";
pub const CAROL: &str = "@carol:example.invalid";
pub const DAVE: &str = "@dave:example.invalid";
pub const ROOM: &str = "!surfaces:example.invalid";
pub const DRAFT: &str = "Keep this unsent surfaces draft";
pub const WAIT: Duration = Duration::from_secs(35);
pub const EPOCH: u64 = 1_700_000_000_000;

pub fn event(id: &str, timestamp: u64, content: Value) -> Value {
    json!({"type":"m.room.message","event_id":id,"sender":BOB,
        "origin_server_ts":EPOCH+timestamp,"content":content})
}

pub fn text(id: &str, timestamp: u64, body: &str) -> Value {
    event(id, timestamp, json!({"msgtype":"m.text","body":body}))
}

pub fn reaction(id: &str, target: &str, user: &str, key: &str, timestamp: u64) -> Value {
    json!({"type":"m.reaction","event_id":id,"sender":user,
        "origin_server_ts":EPOCH+timestamp,
        "content":{"m.relates_to":{"rel_type":"m.annotation","event_id":target,"key":key}}})
}

pub fn redaction(id: &str, target: &str, timestamp: u64) -> Value {
    json!({"type":"m.room.redaction","event_id":id,"sender":BOB,
        "origin_server_ts":EPOCH+timestamp,"redacts":target,"content":{}})
}

pub fn edit(id: &str, target: &str, timestamp: u64, body: &str) -> Value {
    event(
        id,
        timestamp,
        json!({"msgtype":"m.text","body":format!("* {body}"),
        "m.new_content":{"msgtype":"m.text","body":body},
        "m.relates_to":{"rel_type":"m.replace","event_id":target}}),
    )
}

pub fn thread(id: &str, root: &str, timestamp: u64, body: &str) -> Value {
    event(
        id,
        timestamp,
        json!({"msgtype":"m.text","body":body,
        "m.relates_to":{"rel_type":"m.thread","event_id":root,"is_falling_back":true,
            "m.in_reply_to":{"event_id":root}}}),
    )
}

pub fn receipts(target: &str, users: &[&str]) -> Vec<Value> {
    let mut content = json!({});
    for (offset, user) in users.iter().enumerate() {
        content[target]["m.read"][*user] =
            json!({"ts":EPOCH+10_000+offset as u64,"thread_id":"main"});
    }
    vec![json!({"type":"m.receipt","content":content})]
}

pub fn server(
    events: Vec<Value>,
    ephemeral: Vec<Value>,
    media: BTreeMap<String, Media>,
) -> Result<MatrixFixture> {
    let state = |kind: &str, key: &str, content: Value| {
        json!({"type":kind,"state_key":key,"event_id":format!("$surfaces-{kind}-{key}"),
            "sender":ALICE,"origin_server_ts":EPOCH,"content":content})
    };
    let server = MatrixFixture::start(MatrixOptions {
        rooms: BTreeMap::from([(ROOM.into(), Room {
            state: vec![
                state("m.room.create", "", json!({"creator":ALICE,"room_version":"10"})),
                state("m.room.name", "", json!({"name":"Message surfaces laboratory"})),
                state("m.room.member", ALICE, json!({"membership":"join","displayname":"Alice"})),
                state("m.room.member", BOB, json!({"membership":"join","displayname":"Same Name"})),
                state(
                    "m.room.member",
                    CAROL,
                    json!({"membership":"join","displayname":"Same Name"}),
                ),
                state("m.room.member", DAVE, json!({"membership":"join","displayname":"Dave"})),
            ],
            timeline: events,
            ephemeral,
        })]),
        media,
        ..Default::default()
    })?;
    server.set_incremental_sync(true);
    Ok(server)
}

pub fn launch(
    fixture: &Fixture,
    server: &MatrixFixture,
    name: &str,
    marker: &str,
) -> Result<Terminal> {
    let mut terminal = Terminal::spawn(fixture, name, &["--login"], 140, 60)?;
    terminal.set_session_timeout(Duration::from_secs(210));
    let credentials = account_flow::Credentials::new(ALICE, "alice");
    account_flow::prepare_sign_in(&mut terminal, server, &credentials)?;
    account_flow::wait_text(&mut terminal, server, &credentials, marker)?;
    terminal.focus_composer()?;
    terminal.paste(DRAFT)?;
    account_flow::wait_draft(&mut terminal, DRAFT)?;
    Ok(terminal)
}

pub fn finish(terminal: &mut Terminal, server: &MatrixFixture) -> Result<()> {
    account_flow::wait_draft(terminal, DRAFT)?;
    terminal.require(
        server.snapshot().message_contents.is_empty(),
        "surface navigation sent the unsent draft",
    )?;
    terminal.quit_cleanly()
}

pub fn inspect_latest(terminal: &mut Terminal) -> Result<()> {
    terminal.focus_messages()?;
    terminal.send(b"i")?;
    terminal.wait_text_for(WAIT, "More details")
}

/// Read actual terminal cells. UTF-8 character positions do not match columns after emoji.
pub fn context_lines(screen: &vt100::Screen) -> Vec<String> {
    let (rows, columns) = screen.size();
    for row in 0..rows.get() {
        let borders: Vec<_> = (0..columns.get())
            .filter(|column| screen.cell(row, *column).is_some_and(|cell| cell.contents() == "│"))
            .collect();
        for pair in borders.windows(2) {
            let line = |row| {
                (pair[0] + 1..pair[1])
                    .filter_map(|column| screen.cell(row, column))
                    .map(|cell| cell.contents())
                    .collect::<String>()
            };
            let header = line(row);
            let header = header.trim();
            if !(header.starts_with("Context") ||
                ["Message", "Readers", "Reactions"]
                    .iter()
                    .any(|title| header == *title || header.starts_with(&format!("{title} · "))))
            {
                continue;
            }
            return (row..rows.get())
                .take_while(|row| {
                    pair.iter().all(|column| {
                        screen.cell(*row, *column).is_some_and(|cell| cell.contents() == "│")
                    })
                })
                .map(|row| line(row).trim().to_owned())
                .collect();
        }
    }
    Vec::new()
}

pub fn context_text(screen: &vt100::Screen) -> String {
    context_lines(screen).join("\n")
}

pub fn wait_context(terminal: &mut Terminal, expected: &str) -> Result<()> {
    terminal.wait_for(
        WAIT,
        "the current context surface contains the expected synthetic value",
        |screen| context_text(screen).contains(expected),
    )
}

pub fn wait_context_without(terminal: &mut Terminal, absent: &str) -> Result<()> {
    terminal.wait_for(
        WAIT,
        "the current context surface removes a stale synthetic value",
        |screen| {
            let text = context_text(screen);
            !text.is_empty() && !text.contains(absent)
        },
    )
}

pub fn wait_filtered_member(terminal: &mut Terminal, user: &str) -> Result<()> {
    terminal.wait_for(
        WAIT,
        "both the literal query and matching Matrix participant identity are visible",
        |screen| context_text(screen).matches(user).count() >= 2,
    )
}

pub fn filter(terminal: &mut Terminal, placeholder: &str, query: &str) -> Result<()> {
    terminal.wait_text_for(WAIT, placeholder)?;
    let Some((column, row)) = terminal.locate_last(placeholder) else {
        bail!("The declared participant filter is not visible")
    };
    terminal.click_at(column, row)?;
    terminal.paste(query)
}

pub fn close_count(screen: &vt100::Screen) -> usize {
    context_lines(screen)
        .iter()
        .map(|line| line.matches("Close").count())
        .sum()
}

/// Shared actions expose their focus with a visible prefix. No theme RGB is assumed.
pub fn activate(terminal: &mut Terminal, label: &str) -> Result<()> {
    let focused = format!("› {label}");
    for _ in 0..100 {
        terminal.pump(Duration::from_millis(35))?;
        if terminal.text().contains(&focused) {
            terminal.send(b"\r")?;
            return Ok(());
        }
        terminal.send(b"\t")?;
    }
    bail!("The declared context action was not keyboard reachable")
}

pub fn palette(terminal: &mut Terminal, query: &str) -> Result<()> {
    terminal.send(b"\x1b[112;6u")?;
    terminal.wait_text("Command palette")?;
    terminal.paste(query)?;
    terminal.wait_text(query)?;
    terminal.send(b"\r")
}

pub fn png(color: [u8; 4]) -> Result<Vec<u8>> {
    let mut output = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(image::RgbaImage::from_pixel(24, 12, image::Rgba(color)))
        .write_to(&mut output, image::ImageFormat::Png)?;
    Ok(output.into_inner())
}
