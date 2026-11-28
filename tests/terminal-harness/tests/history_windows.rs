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

fn start_older(terminal: &mut Terminal, previous_start: Option<usize>) -> Result<()> {
    let before = previous_start.or_else(|| visible_indices(terminal.screen()).first().copied());
    command(terminal, "Load earlier messages")?;
    let until = Instant::now() + WAIT;
    loop {
        terminal.require(
            !terminal.text().contains("Could not load history"),
            "the real SDK history request failed",
        )?;
        if before.is_some_and(|start| {
            visible_indices(terminal.screen())
                .first()
                .is_some_and(|first| *first < start)
        }) {
            return Ok(());
        }
        terminal.require(Instant::now() < until, "Older must paint earlier history")?;
        terminal.send(b"\x1b[5~")?;
        terminal.pump(Duration::from_millis(50))?;
    }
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
    command(&mut terminal, "Load earlier messages")?;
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
    let mut first = visible_indices(terminal.screen()).first().copied();
    for _ in 0..2 {
        start_older(&mut terminal, first)?;
        first = visible_indices(terminal.screen()).first().copied();
    }
    terminal.require(
        server
            .snapshot()
            .history_ids_served
            .get(A)
            .is_some_and(|ids| ids.len() > 100),
        "historical navigation retrieves a substantial older corridor",
    )?;
    let previous_last = visible_indices(terminal.screen()).last().copied();
    command(&mut terminal, "Show newer messages")?;
    let until = Instant::now() + WAIT;
    while visible_indices(terminal.screen()).last().copied() <= previous_last {
        terminal.require(Instant::now() < until, "Newer must advance toward the live tail")?;
        terminal.send(b"\x1b[6~")?;
        terminal.pump(Duration::from_millis(50))?;
    }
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

fn first_visible_marker(screen: &vt100::Screen) -> Option<(usize, usize)> {
    screen.contents().lines().enumerate().find_map(|(row, line)| {
        let (_, tail) = line.split_once("Window A ")?;
        let digits: String = tail.chars().take_while(char::is_ascii_digit).collect();
        Some((digits.parse().ok()?, row))
    })
}

fn history_wheel(terminal: &mut Terminal, older: bool) -> Result<()> {
    let button = if older { 64 } else { 65 };
    let strokes = format!("\x1b[<{button};90;15M").repeat(12);
    terminal.send(strokes.as_bytes())
}

#[test]
#[ignore = "prebuilt ode; automatic bidirectional scrolling across bounded SDK windows"]
fn infinite_history_scroll_preserves_anchor_draft_and_live_handoff() -> Result<()> {
    let fixture = Fixture::new()?;
    writeln!(
        OpenOptions::new().append(true).open(fixture.config())?,
        "\n[settings.history]\nwindow_events = 256\ncached_rooms = 2"
    )?;
    let server = MatrixFixture::start(MatrixOptions {
        rooms: BTreeMap::from([(A.into(), room('A', 499..500))]),
        ..Default::default()
    })?;
    server.set_incremental_sync(true);
    server.set_room_history(A, (0..499).rev().map(|index| event('A', index)).collect())?;
    let mut terminal = Terminal::spawn(&fixture, "infinite-history", &["--login"], 120, 44)?;
    terminal.set_session_timeout(Duration::from_secs(150));
    let credentials = account_flow::Credentials::new(ALICE, "alice");
    account_flow::prepare_sign_in(&mut terminal, &server, &credentials)?;
    account_flow::wait_text(&mut terminal, &server, &credentials, "Window A 0499")?;
    terminal.focus_composer()?;
    terminal.paste(DRAFT)?;
    account_flow::wait_draft(&mut terminal, DRAFT)?;

    let mut seen: BTreeSet<_> = visible_indices(terminal.screen()).into_iter().collect();
    let gate = Gate::closed();
    server.set_history_gate(Some(gate.clone()));
    let requests = server.snapshot().history_requests_started;
    let until = Instant::now() + Duration::from_secs(15);
    while server.snapshot().history_requests_started == requests {
        terminal.require(
            Instant::now() < until,
            "scrolling near the top automatically requests history",
        )?;
        history_wheel(&mut terminal, true)?;
        terminal.pump(Duration::from_millis(50))?;
        seen.extend(visible_indices(terminal.screen()));
    }
    let until = Instant::now() + Duration::from_secs(8);
    while !terminal.text().contains("Loading earlier messages") {
        terminal.require(
            Instant::now() < until,
            "the held request exposes its loading control at the top",
        )?;
        history_wheel(&mut terminal, true)?;
        terminal.pump(Duration::from_millis(30))?;
        seen.extend(visible_indices(terminal.screen()));
    }
    terminal.wait("the historical viewport has a stable painted anchor", |screen| {
        first_visible_marker(screen).is_some()
    })?;
    let anchor = first_visible_marker(terminal.screen()).unwrap();
    let completed = server.snapshot().history_requests_completed;
    gate.release();
    server.set_history_gate(None);
    observed(&mut terminal, "the scroll-triggered history response completes", || {
        server.snapshot().history_requests_completed > completed
    })?;
    terminal.wait(
        "history prepend retains the same message at the same terminal row",
        |screen| {
            !screen.contents().contains("Loading earlier messages") &&
                screen
                    .contents()
                    .lines()
                    .nth(anchor.1)
                    .is_some_and(|line| line.contains(&format!("Window A {:04}", anchor.0)))
        },
    )?;

    let until = Instant::now() + Duration::from_secs(45);
    while !visible_indices(terminal.screen()).contains(&0) {
        let visible = visible_indices(terminal.screen());
        terminal.require(
            visible.windows(2).all(|pair| pair[0] < pair[1]),
            "automatic older windows preserve server order without duplicates",
        )?;
        seen.extend(visible);
        terminal.require(
            Instant::now() < until,
            "continuous upward scrolling reaches the oldest event",
        )?;
        history_wheel(&mut terminal, true)?;
        terminal.pump(Duration::from_millis(60))?;
    }
    seen.extend(visible_indices(terminal.screen()));
    terminal.require(
        (0..500).all(|index| seen.contains(&index)),
        &format!(
            "upward scrolling visits every historical event without window jumps (saw {} of 500)",
            seen.len()
        ),
    )?;
    terminal.require(
        seen.len() > WINDOW,
        "infinite scrolling traverses more events than the retained memory window",
    )?;
    server.queue_room_timeline(A, (500..860).map(|index| event('A', index)).collect(), false)?;
    terminal.pump(Duration::from_millis(100))?;
    terminal.require(
        visible_indices(terminal.screen()).contains(&0),
        "a new live event does not pull historical reading to the tail",
    )?;
    let until = Instant::now() + Duration::from_secs(45);
    let mut forward_seen = BTreeSet::new();
    while !visible_indices(terminal.screen()).contains(&859) {
        let visible = visible_indices(terminal.screen());
        terminal.require(
            visible.windows(2).all(|pair| pair[0] < pair[1]),
            "automatic newer windows preserve server order without duplicates",
        )?;
        forward_seen.extend(visible);
        terminal.require(
            Instant::now() < until,
            "continuous downward scrolling rejoins the live tail",
        )?;
        history_wheel(&mut terminal, false)?;
        terminal.pump(Duration::from_millis(60))?;
    }
    forward_seen.extend(visible_indices(terminal.screen()));
    terminal.require(
        (500..860).all(|index| forward_seen.contains(&index)),
        &format!(
            "automatic live handoff visits every burst event (saw {}, first missing {:?})",
            forward_seen.range(500..860).count(),
            (500..860)
                .filter(|index| !forward_seen.contains(index))
                .take(16)
                .collect::<Vec<_>>()
        ),
    )?;
    // A final attempt at the actual bottom attaches the live observer. Future
    // sync messages should follow naturally without an explicit Latest command.
    let until = Instant::now() + Duration::from_secs(15);
    while terminal.text().contains("Jump to latest") {
        terminal.require(
            Instant::now() < until,
            "the actual live bottom is installed before following future sync",
        )?;
        history_wheel(&mut terminal, false)?;
        terminal.pump(Duration::from_millis(60))?;
    }
    server.queue_room_timeline(A, vec![event('A', 860)], false)?;
    terminal.wait_text_for(Duration::from_secs(15), "Window A 0860")?;
    account_flow::wait_draft(&mut terminal, DRAFT)?;
    terminal.require(
        server.snapshot().message_sends.is_empty(),
        "automatic history traversal never sends the draft",
    )?;
    terminal.quit_cleanly()
}
