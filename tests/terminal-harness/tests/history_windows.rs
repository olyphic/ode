//! Real-app bounded history windows, clock skew, and navigation during an admitted history request.
use std::collections::{BTreeMap, BTreeSet};
use std::fs::OpenOptions;
use std::io::Write;
use std::time::{Duration, Instant};

use anyhow::Result;
use ode_terminal_harness::matrix::{Gate, MatrixFixture, MatrixOptions, Room};
use ode_terminal_harness::{Fixture, Terminal};
use serde_json::{Value, json};

#[path = "support/account_flow.rs"]
pub mod account_flow;

const ALICE: &str = "@alice:example.invalid";
const BOB: &str = "@bob:example.invalid";
const A: &str = "!history-a:example.invalid";
const B: &str = "!history-b:example.invalid";
const C: &str = "!history-c:example.invalid";
const DRAFT: &str = "Keep this historical navigation draft";
const WAIT: Duration = Duration::from_secs(6);
const WINDOW: usize = 256;

fn event(room: char, index: usize) -> Value {
    // Deliberately reverse timestamps. Server response order, not these clocks, owns the timeline.
    json!({"type":"m.room.message","event_id":format!("$window-{room}-{index}"),
        "sender":BOB,"origin_server_ts":1_700_000_000_000u64-index as u64*1000,
        "content":{"msgtype":"m.text","body":format!("Window {room} {index:04}")}})
}

fn room(label: char, range: std::ops::Range<usize>) -> Room {
    let state = |kind: &str, key: &str, content: Value| {
        json!({"type":kind,"state_key":key,
        "event_id":format!("$window-{label}-{kind}-{key}"),"sender":ALICE,
        "origin_server_ts":1_700_000_000_000u64,"content":content})
    };
    Room {
        state: vec![
            state("m.room.create", "", json!({"creator":ALICE,"room_version":"10"})),
            state("m.room.name", "", json!({"name":format!("History {label}")})),
            state("m.room.member", ALICE, json!({"membership":"join","displayname":"Alice"})),
            state("m.room.member", BOB, json!({"membership":"join","displayname":"Bob"})),
        ],
        timeline: range.map(|index| event(label, index)).collect(),
        ephemeral: vec![],
    }
}

fn command(terminal: &mut Terminal, name: &str) -> Result<()> {
    terminal.send(b"\x1b[112;6u")?;
    terminal.wait_text("Command palette")?;
    terminal.paste(name)?;
    terminal.send(b"\r")?;
    terminal.wait("the chosen keyboard command closes the palette", |screen| {
        !screen.contents().contains("Command palette")
    })
}

fn open_room(terminal: &mut Terminal, label: char, marker: &str) -> Result<()> {
    terminal.send(b"\x10")?; // Ctrl+P opens the dedicated room picker.
    terminal.wait_text("Rooms ·")?;
    terminal.paste(&format!("History {label}"))?;
    terminal.send(b"\r")?;
    terminal.wait("choosing a room closes the picker", |screen| {
        !screen.contents().contains("Rooms ·")
    })?;
    terminal.wait_text_for(WAIT, marker)
}

fn top(terminal: &mut Terminal, label: &str) -> Result<()> {
    terminal.focus_composer()?; // PageUp belongs to the conversation, not a rescued room-list focus.
    // Drive actual conversation page actions; Home belongs to text/list editors.
    for _ in 0..64 {
        if terminal.text().contains(label) {
            return Ok(());
        }
        terminal.send(b"\x1b[5~")?;
        terminal.pump(Duration::from_millis(50))?;
    }
    terminal.require(false, "the bounded timeline's history controls must be reachable")
}

fn visible_indices(screen: &vt100::Screen) -> Vec<usize> {
    screen
        .contents()
        .lines()
        .filter_map(|line| {
            let (_, tail) = line.split_once("Window A ")?;
            let digits: String = tail.chars().take_while(char::is_ascii_digit).collect();
            digits.parse().ok()
        })
        .collect()
}

fn scan_window(terminal: &mut Terminal) -> Result<BTreeSet<usize>> {
    top(terminal, "Load earlier messages")?;
    let mut found = BTreeSet::new();
    let mut previous = Vec::new();
    for _ in 0..80 {
        let visible = visible_indices(terminal.screen());
        terminal.require(
            visible.windows(2).all(|pair| pair[0] < pair[1]),
            "visible history must preserve authoritative order despite reverse timestamps",
        )?;
        found.extend(visible.iter().copied());
        terminal.require(
            found.len() <= WINDOW,
            "a projected history window exceeded its configured bound",
        )?;
        if !visible.is_empty() && visible == previous {
            return Ok(found);
        }
        previous = visible;
        terminal.send(b"\x1b[6~")?;
        terminal.pump(Duration::from_millis(50))?;
    }
    terminal.require(false, "bounded historical scanning must reach its end")?;
    Ok(found)
}

fn start_older(terminal: &mut Terminal, previous_start: Option<usize>) -> Result<()> {
    // Reopening can paint a durable tail and append startup hydration. Reveal and retry
    // if that replaces the control between pointer lookup and native dispatch.
    for _ in 0..3 {
        top(terminal, "Load earlier messages")?;
        terminal.pump(Duration::from_millis(100))?;
        if !terminal.text().contains("Load earlier messages") {
            continue;
        }
        let before = previous_start.or_else(|| visible_indices(terminal.screen()).first().copied());
        terminal.click("Load earlier messages")?;
        terminal.focus_composer()?; // Keep focus on a stable pane while its history control is replaced.
        let until = Instant::now() + WAIT;
        while Instant::now() < until {
            terminal.pump(Duration::from_millis(50))?;
            terminal.require(
                !terminal.text().contains("Could not load history"),
                "the real SDK history request failed",
            )?;
            // Anchoring intentionally keeps the old event in view; top controls may be offscreen.
            let replaced = before.is_some_and(|start| {
                visible_indices(terminal.screen())
                    .first()
                    .is_some_and(|first| *first < start)
            });
            if replaced {
                return Ok(());
            }
            terminal.send(b"\x1b[5~")?;
        }
    }
    terminal.require(false, "Older must paint its requested historical window")
}

fn observed(
    terminal: &mut Terminal,
    description: &str,
    condition: impl Fn() -> bool,
) -> Result<()> {
    let until = Instant::now() + WAIT;
    while !condition() && Instant::now() < until {
        terminal.pump(Duration::from_millis(30))?;
    }
    terminal.require(condition(), description)
}

#[test]
#[ignore = "prebuilt ode; bounded history and held real SDK history requests across room navigation"]
fn bounded_history_windows_preserve_order_drafts_and_other_room_updates() -> Result<()> {
    let started = Instant::now();
    let fixture = Fixture::new()?;
    writeln!(
        OpenOptions::new().append(true).open(fixture.config())?,
        "\n[settings.history]\nwindow_events = 256\ncached_rooms = 2"
    )?;
    // 916 authoritative events across three rooms; a short initial tail keeps the first visible
    // anchor at the durable cache boundary even if startup paginates an extra batch.
    let server = MatrixFixture::start(MatrixOptions {
        rooms: BTreeMap::from([
            (A.into(), room('A', 499..500)),
            (B.into(), room('B', 0..208)),
            (C.into(), room('C', 0..208)),
        ]),
        ..Default::default()
    })?;
    server.set_incremental_sync(true);
    server.set_room_history(A, (0..499).rev().map(|index| event('A', index)).collect())?;
    let mut terminal = Terminal::spawn(&fixture, "bounded-history", &["--login"], 120, 44)?;
    terminal.set_session_timeout(Duration::from_secs(58));
    let credentials = account_flow::Credentials::new(ALICE, "alice");
    account_flow::prepare_sign_in(&mut terminal, &server, &credentials)?;
    account_flow::wait_text(&mut terminal, &server, &credentials, "Window A 0499")?;
    terminal.focus_composer()?;
    terminal.paste(DRAFT)?;
    account_flow::wait_draft(&mut terminal, DRAFT)?;

    let gate = Gate::closed();
    let before_held = server.snapshot();
    server.set_history_gate(Some(gate.clone()));
    top(&mut terminal, "Load earlier messages")?;
    terminal.click("Load earlier messages")?;
    observed(&mut terminal, "an actual history HTTP request starts before navigation", || {
        server.snapshot().history_requests_started > before_held.history_requests_started
    })?;
    open_room(&mut terminal, 'B', "Window B 0207")?;
    let mut live = event('B', 208);
    live["content"]["body"] = "Other room updates while history loading is held".into();
    server.queue_room_timeline(B, vec![live], false)?;
    terminal.wait_text_for(WAIT, "Other room updates while history loading is held")?;
    terminal.require(
        server.snapshot().history_requests_completed == before_held.history_requests_completed,
        "another room must receive its update before the held history response is released",
    )?;
    open_room(&mut terminal, 'C', "Window C 0207")?;
    gate.release();
    server.set_history_gate(None);
    observed(&mut terminal, "the admitted history response eventually settles", || {
        server.snapshot().history_requests_completed > before_held.history_requests_completed
    })?;
    terminal.pump(Duration::from_millis(200))?;
    terminal.require(
        terminal.text().contains("Window C 0207") && !terminal.text().contains("Window A "),
        "a stale historical response must not replace the newly selected room",
    )?;

    open_room(&mut terminal, 'A', "Window A 0499")?;
    account_flow::wait_draft(&mut terminal, DRAFT)?;
    let mut older = BTreeSet::new();
    for _ in 0..3 {
        start_older(&mut terminal, older.first().copied())?;
        older = scan_window(&mut terminal)?;
        if older.len() > 100 && older.last().is_some_and(|last| *last < 499) {
            break;
        }
    }
    terminal.require(
        older.len() > 100 && older.last().is_some_and(|last| *last < 499),
        "Older must reveal a substantial bounded historical window rather than the latest tail",
    )?;
    command(&mut terminal, "Show newer messages")?;
    let until = Instant::now() + WAIT;
    while visible_indices(terminal.screen()).last() <= older.last() {
        terminal
            .require(Instant::now() < until, "Newer must paint events beyond the old window")?;
        terminal.send(b"\x1b[6~")?;
        terminal.pump(Duration::from_millis(50))?;
    }
    let newer = scan_window(&mut terminal)?;
    terminal.require(
        newer.last() > older.last(),
        "Newer must advance the window toward live history",
    )?;
    command(&mut terminal, "Jump to latest messages")?;
    terminal.wait_text_for(WAIT, "Window A 0499")?;
    account_flow::wait_draft(&mut terminal, DRAFT)?;
    terminal.require(
        server.snapshot().message_sends.is_empty(),
        "history navigation must not send the draft",
    )?;
    terminal.require(
        started.elapsed() < Duration::from_secs(60),
        "routine history coverage must remain bounded under 60 seconds",
    )?;
    terminal.quit_cleanly()
}
