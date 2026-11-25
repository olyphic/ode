//! Real-app timeline ordering and reconciliation through controlled Matrix sync responses.
use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use anyhow::Result;
use ode_terminal_harness::matrix::{Gate, MatrixFixture, MatrixOptions, Room};
use ode_terminal_harness::{Fixture, Terminal};
use serde_json::{Value, json};

#[path = "support/account_flow.rs"]
pub mod account_flow;

const ROOM: &str = "!alice:example.invalid";
const ALICE: &str = "@alice:example.invalid";
const BOB: &str = "@bob:example.invalid";
const WAIT: Duration = Duration::from_secs(35);

fn event(id: &str, timestamp: u64, body: &str) -> Value {
    json!({"type":"m.room.message","event_id":id,"sender":BOB,
        "origin_server_ts":1_700_000_000_000u64+timestamp,
        "content":{"msgtype":"m.text","body":body}})
}

fn server(timeline: Vec<Value>) -> Result<MatrixFixture> {
    let state_event = |kind: &str, key: &str, id: &str, content: Value| {
        json!({"type":kind,"state_key":key,"event_id":id,"sender":ALICE,
            "origin_server_ts":1_700_000_000_000u64,"content":content})
    };
    let state = vec![
        state_event(
            "m.room.create",
            "",
            "$timeline-create",
            json!({"creator":ALICE,"room_version":"10"}),
        ),
        state_event("m.room.name", "", "$timeline-name", json!({"name":"Timeline laboratory"})),
        state_event(
            "m.room.member",
            ALICE,
            "$timeline-alice",
            json!({"membership":"join","displayname":"Alice"}),
        ),
        state_event(
            "m.room.member",
            BOB,
            "$timeline-bob",
            json!({"membership":"join","displayname":"Bob"}),
        ),
    ];
    let server = MatrixFixture::start(MatrixOptions {
        rooms: BTreeMap::from([(ROOM.into(), Room { state, timeline, ephemeral: vec![] })]),
        ..Default::default()
    })?;
    server.set_incremental_sync(true);
    Ok(server)
}

fn launch(
    fixture: &Fixture,
    server: &MatrixFixture,
    label: &str,
    anchor: &str,
) -> Result<Terminal> {
    let mut terminal = Terminal::spawn(fixture, label, &["--login"], 120, 48)?;
    terminal.set_session_timeout(Duration::from_secs(180));
    let credentials = account_flow::Credentials::new(ALICE, "alice");
    account_flow::prepare_sign_in(&mut terminal, server, &credentials)?;
    account_flow::wait_text(&mut terminal, server, &credentials, anchor)?;
    Ok(terminal)
}

fn ordered_once(text: &str, markers: &[&str]) -> bool {
    let mut previous = None;
    markers.iter().all(|marker| {
        let mut matches = text.match_indices(marker);
        let Some((position, _)) = matches.next() else {
            return false;
        };
        if matches.next().is_some() || previous.is_some_and(|before| before >= position) {
            return false;
        }
        previous = Some(position);
        true
    })
}

fn wait_order(terminal: &mut Terminal, markers: &[&str]) -> Result<()> {
    terminal.wait_for(
        WAIT,
        "each timeline event appears once in authoritative server order",
        |screen| ordered_once(&screen.contents(), markers),
    )
}

fn wait_observed(
    terminal: &mut Terminal,
    description: &str,
    predicate: impl Fn() -> bool,
) -> Result<()> {
    let deadline = Instant::now() + WAIT;
    while !predicate() {
        terminal.pump(Duration::from_millis(30))?;
        if Instant::now() >= deadline || terminal.process_exited()? {
            return terminal.require(false, description);
        }
    }
    Ok(())
}

#[test]
#[ignore = "prebuilt ode; real Matrix cache clock skew, incremental edits and redactions"]
fn timeline_preserves_server_order_and_reconciles_edits_redactions() -> Result<()> {
    let fixture = Fixture::new()?;
    let server = server(vec![
        event("$timeline-a", 3000, "Order anchor ALPHA"),
        event("$timeline-b", 1000, "Order anchor BRAVO"),
        event("$timeline-c", 2000, "Order anchor CHARLIE"),
    ])?;
    let mut terminal = launch(&fixture, &server, "timeline-order", "Order anchor CHARLIE")?;
    wait_order(&mut terminal, &[
        "Order anchor ALPHA",
        "Order anchor BRAVO",
        "Order anchor CHARLIE",
    ])?;

    let mut edit = event("$timeline-edit", 500, "* Order anchor BRAVO revised");
    edit["content"] = json!({"msgtype":"m.text","body":"* Order anchor BRAVO revised",
        "m.new_content":{"msgtype":"m.text","body":"Order anchor BRAVO revised"},
        "m.relates_to":{"rel_type":"m.replace","event_id":"$timeline-b"}});
    server.queue_room_timeline(
        ROOM,
        vec![edit, event("$timeline-d", 250, "Order anchor DELTA")],
        false,
    )?;
    terminal.wait_for(
        WAIT,
        "a skewed edit replaces its target without adding a message",
        |screen| {
            let text = screen.contents();
            ordered_once(&text, &[
                "Order anchor ALPHA",
                "Order anchor BRAVO revised",
                "Order anchor CHARLIE",
                "Order anchor DELTA",
            ]) && !text.contains("* Order anchor")
        },
    )?;
    server.queue_room_timeline(
        ROOM,
        vec![
            json!({"type":"m.room.redaction","event_id":"$timeline-redact",
        "sender":BOB,"origin_server_ts":1_700_000_000_100u64,"redacts":"$timeline-b","content":{}}),
        ],
        false,
    )?;
    terminal.wait_for(
        WAIT,
        "a redaction removes the edited body while neighboring events retain order",
        |screen| {
            let text = screen.contents();
            !text.contains("Order anchor BRAVO") &&
                ordered_once(&text, &[
                    "Order anchor ALPHA",
                    "Order anchor CHARLIE",
                    "Order anchor DELTA",
                ])
        },
    )?;
    terminal.require(
        server.snapshot().timeline_updates_served == 2,
        "both controlled incremental batches reached the SDK",
    )?;
    terminal.quit_cleanly()
}

#[test]
#[ignore = "prebuilt ode; disconnected sync, limited gaps and overlapping backward pagination"]
fn timeline_reconnects_and_paginates_overlapping_limited_history() -> Result<()> {
    let fixture = Fixture::new()?;
    let alpha = event("$gap-a", 9000, "Gap anchor ALPHA");
    let bravo = event("$gap-b", 7000, "Gap anchor BRAVO");
    let server = server(vec![alpha.clone(), bravo.clone()])?;
    let mut terminal = launch(&fixture, &server, "timeline-gap", "Gap anchor BRAVO")?;
    wait_order(&mut terminal, &["Gap anchor ALPHA", "Gap anchor BRAVO"])?;
    server.set_sync_unavailable(true);
    wait_observed(
        &mut terminal,
        "an actual incremental sync request failed during the controlled outage",
        || {
            server
                .snapshot()
                .requests
                .iter()
                .any(|request| request.path.ends_with("/sync") && request.status == 503)
        },
    )?;
    let charlie = event("$gap-c", 6000, "Gap anchor CHARLIE");
    let delta = event("$gap-d", 5000, "Gap anchor DELTA");
    // Newest-first page overlaps the limited sync response and the previously loaded prefix.
    server.set_room_history(ROOM, vec![charlie.clone(), bravo, alpha])?;
    server.queue_room_timeline(ROOM, vec![charlie, delta], true)?;
    terminal.require(
        server.snapshot().timeline_updates_served == 0,
        "outage must not consume the queued reconnect batch",
    )?;
    server.set_sync_unavailable(false);
    terminal.wait_text_for(WAIT, "Gap anchor DELTA")?;
    terminal.focus_messages()?; // Ctrl+K focuses messages; PageUp scrolls to the history control.
    terminal.wait("messages have keyboard focus and expose their selected actions", |screen| {
        let text = screen.contents();
        text.contains("? Help") &&
            text.lines().any(|line| {
                line.contains("Reply") && line.contains("React") && line.contains("More")
            })
    })?;
    terminal.wait_text("Load earlier messages")?;
    terminal.click("Load earlier messages")?;
    wait_observed(
        &mut terminal,
        "the explicit history control retrieves overlapping events",
        || server.snapshot().history_events_served >= 3,
    )?;
    let deadline = Instant::now() + WAIT;
    loop {
        if ordered_once(&terminal.text(), &[
            "Gap anchor ALPHA",
            "Gap anchor BRAVO",
            "Gap anchor CHARLIE",
            "Gap anchor DELTA",
        ]) && server.snapshot().history_events_served >= 3
        {
            break;
        }
        terminal.send(b"\x1b[5~")?;
        terminal.pump(Duration::from_millis(100))?;
        if Instant::now() >= deadline {
            return terminal.require(
                false,
                "overlapping gap pagination must restore every event once in server order",
            );
        }
    }
    terminal.require(
        server.snapshot().timeline_updates_served == 1,
        "reconnect must consume the queued limited batch exactly once",
    )?;
    terminal.quit_cleanly()
}

#[test]
#[ignore = "prebuilt ode; pending local echo, successful send and skewed transaction reconciliation"]
fn timeline_reconciles_local_echo_once_in_server_order() -> Result<()> {
    let fixture = Fixture::new()?;
    let server = server(vec![event("$echo-anchor", 9000, "Echo anchor before sending")])?;
    let mut terminal = launch(&fixture, &server, "timeline-echo", "Echo anchor before sending")?;
    let gate = Gate::closed();
    server.set_message_gate(Some(gate.clone()));
    terminal.focus_composer()?; // Explicit composer focus.
    terminal.paste("Echo pending transaction")?;
    terminal.send(b"\r")?;
    wait_observed(
        &mut terminal,
        "the message HTTP request began while its response remained held",
        || !server.snapshot().message_requests.is_empty(),
    )?;
    wait_order(&mut terminal, &["Echo anchor before sending", "Echo pending transaction"])?;
    gate.release();
    wait_observed(&mut terminal, "the held send completed", || {
        !server.snapshot().message_contents.is_empty()
    })?;
    let sent = server.snapshot().message_contents[0].clone();
    server.queue_room_timeline(
        ROOM,
        vec![
            json!({"type":"m.room.message","event_id":sent.event_id,
        "sender":ALICE,"origin_server_ts":1_700_000_000_001u64,"content":sent.content,
        "unsigned":{"transaction_id":sent.transaction_id}}),
            event("$echo-successor", 0, "Echo successor after sending"),
        ],
        false,
    )?;
    wait_order(&mut terminal, &[
        "Echo anchor before sending",
        "Echo pending transaction",
        "Echo successor after sending",
    ])?;
    terminal.require(
        server.snapshot().message_sends == [true],
        "reconciliation must not send another copy",
    )?;
    terminal.quit_cleanly()
}
