//! Received reply presentation and explicit context navigation in the compiled application.
//!
//! These are synthetic Matrix messages, not a user's profile or homeserver. Sending a reply
//! is deliberately not the proof: a received relation must expose the actual target content.
use std::collections::BTreeMap;
use std::fs::OpenOptions;
use std::io::Write;
use std::time::Duration;

use anyhow::Result;
use ode_terminal_harness::matrix::{MatrixFixture, MatrixOptions, Room};
use ode_terminal_harness::{Fixture, Terminal};
use serde_json::{Value, json};

#[path = "support/account_flow.rs"]
pub mod account_flow;

const ROOM: &str = "!message-context:example.invalid";
const ALICE: &str = "@alice:example.invalid";
const BOB: &str = "@bob:example.invalid";
const WAIT: Duration = Duration::from_secs(35);
const ORIGINAL: &str = "Original received ALPHA";
const REPLY: &str = "Received answer BRAVO";
const DRAFT: &str = "Keep this unsent context draft";
const REVISED_DRAFT: &str = "Keep this unsent context draft updated after jump";
const BACK: &str = "Back to reply";

fn event(id: &str, timestamp: u64, body: &str) -> Value {
    json!({"type":"m.room.message","event_id":id,"sender":BOB,
        "origin_server_ts":1_700_000_000_000u64+timestamp,
        "content":{"msgtype":"m.text","body":body}})
}

fn reply(id: &str, target: &str, timestamp: u64, body: &str) -> Value {
    // The fallback intentionally disagrees with the real original. Passing the test requires
    // resolving the target event, rather than echoing the embedded quote supplied by the sender.
    let mut value = event(id, timestamp, body);
    value["content"] = json!({"msgtype":"m.text",
        "body":format!("> <{BOB}> Untrusted fallback must not become original context\n\n{body}"),
        "m.relates_to":{"m.in_reply_to":{"event_id":target}}});
    value
}

fn server(timeline: Vec<Value>) -> Result<MatrixFixture> {
    let state = |kind: &str, key: &str, content: Value| {
        json!({"type":kind,"state_key":key,"event_id":format!("$context-{kind}-{key}"),
            "sender":ALICE,"origin_server_ts":1_700_000_000_000u64,"content":content})
    };
    let server = MatrixFixture::start(MatrixOptions {
        rooms: BTreeMap::from([(ROOM.into(), Room {
            state: vec![
                state("m.room.create", "", json!({"creator":ALICE,"room_version":"10"})),
                state("m.room.name", "", json!({"name":"Message context laboratory"})),
                state("m.room.member", ALICE, json!({"membership":"join","displayname":"Alice"})),
                state("m.room.member", BOB, json!({"membership":"join","displayname":"Bob"})),
            ],
            timeline,
            ephemeral: vec![],
        })]),
        ..Default::default()
    })?;
    server.set_incremental_sync(true);
    Ok(server)
}

fn launch(fixture: &Fixture, server: &MatrixFixture, label: &str) -> Result<Terminal> {
    let mut terminal = Terminal::spawn(fixture, label, &["--login"], 120, 44)?;
    terminal.set_session_timeout(Duration::from_secs(180));
    let credentials = account_flow::Credentials::new(ALICE, "alice");
    account_flow::prepare_sign_in(&mut terminal, server, &credentials)?;
    account_flow::wait_text(&mut terminal, server, &credentials, REPLY)?;
    terminal.focus_composer()?; // Explicit composer focus retains ordinary letters and an unsent draft.
    terminal.paste(DRAFT)?;
    account_flow::wait_draft(&mut terminal, DRAFT)?;
    Ok(terminal)
}

fn wait_without(terminal: &mut Terminal, absent: &str, explanation: &str) -> Result<()> {
    terminal.wait_for(WAIT, explanation, |screen| !screen.contents().contains(absent))
}

fn inspect_reply(terminal: &mut Terminal) -> Result<()> {
    terminal.focus_messages()?; // Ctrl+K: latest received message.
    terminal.send(b"i")?;
    terminal.wait_text_for(WAIT, "Jump to original")
}

#[test]
#[ignore = "prebuilt ode; received quote, inspector, keyboard/pointer follow-back, current draft and narrow dialog"]
fn received_reply_inspection_follow_back_and_resize_preserve_current_draft() -> Result<()> {
    let fixture = Fixture::new()?;
    let server = server(vec![
        event("$message-original", 1000, ORIGINAL),
        reply("$message-reply", "$message-original", 2000, REPLY),
    ])?;
    let mut terminal = launch(&fixture, &server, "message-context-loaded")?;
    terminal.wait_text_for(WAIT, "↳ Bob: Original received ALPHA")?;
    terminal.require(
        !terminal.text().contains("Untrusted fallback"),
        "the received reply must show the real original, never its embedded fallback",
    )?;

    inspect_reply(&mut terminal)?;
    terminal.require(
        terminal.text().contains(REPLY) && terminal.text().contains(ORIGINAL),
        "message inspection must retain the received message and its actual original",
    )?;
    terminal.resize(76, 32)?;
    terminal.wait_text_for(WAIT, "Jump to original")?;
    terminal.wait_text_for(WAIT, "Close")?;
    terminal.send(b"\x1b")?;
    wait_without(&mut terminal, "Jump to original", "Escape closes only the narrow inspector")?;
    account_flow::wait_draft(&mut terminal, DRAFT)?;
    terminal.resize(120, 44)?;

    terminal.focus_messages()?;
    terminal.send(b"o")?;
    terminal.wait_text_for(WAIT, BACK)?;
    terminal.wait_text_for(WAIT, ORIGINAL)?;
    // Editing after the jump proves Back preserves the current draft, not an old snapshot.
    terminal.focus_composer()?;
    terminal.paste(" updated after jump")?;
    account_flow::wait_draft(&mut terminal, REVISED_DRAFT)?;
    terminal.focus_messages()?;
    terminal.send(b"b")?;
    wait_without(&mut terminal, BACK, "Back unwinds the reference jump")?;
    terminal.wait_text_for(WAIT, "↳ Bob: Original received ALPHA")?;
    account_flow::wait_draft(&mut terminal, REVISED_DRAFT)?;

    // Pointer activation is a real quote control, independent of message selection/menu keys.
    terminal.click("↳ Bob: Original received ALPHA")?;
    terminal.wait_text_for(WAIT, BACK)?;
    terminal.send(b"b")?;
    wait_without(&mut terminal, BACK, "pointer-followed original has the same Back behavior")?;
    account_flow::wait_draft(&mut terminal, REVISED_DRAFT)?;

    // Redacting the target must invalidate both the visible quote and an already open inspector.
    inspect_reply(&mut terminal)?;
    server.queue_room_timeline(
        ROOM,
        vec![json!({
            "type":"m.room.redaction","event_id":"$message-original-redaction","sender":BOB,
            "origin_server_ts":1_700_000_003_000u64,"redacts":"$message-original","content":{}
        })],
        false,
    )?;
    terminal.wait_for(
        WAIT,
        "redaction removes original content from timeline, quote and inspector",
        |screen| {
            let text = screen.contents();
            !text.contains(ORIGINAL) && text.contains(REPLY)
        },
    )?;
    terminal.send(b"\x1b")?;
    account_flow::wait_draft(&mut terminal, REVISED_DRAFT)?;
    terminal.require(
        server.snapshot().message_contents.is_empty(),
        "inspection and reference navigation must never send the unsent draft",
    )?;
    terminal.quit_cleanly()
}

#[test]
#[ignore = "prebuilt ode; explicit fetched original preview, context jump and return through real SDK endpoints"]
fn unloaded_reply_original_is_fetched_only_on_explicit_inspection_then_followed() -> Result<()> {
    let fixture = Fixture::new()?;
    writeln!(
        OpenOptions::new().append(true).open(fixture.config())?,
        "\n[settings.history]\nwindow_events = 256\ncached_rooms = 2"
    )?;
    let fetched = "Original fetched CHARLIE";
    let server = server(vec![reply("$message-reply", "$message-fetched", 2000, REPLY)])?;
    // Keep the target beyond startup's ordinary backward page. It remains available to the
    // exact-event/context endpoints, but was never supplied in the initial sync response.
    let mut history: Vec<_> = (1..=511)
        .rev()
        .map(|index| {
            event(
                &format!("$context-filler-{index}"),
                index,
                &format!("Historical filler {index:04}"),
            )
        })
        .collect();
    history.push(event("$message-fetched", 0, fetched));
    server.set_room_history(ROOM, history)?;
    let mut terminal = launch(&fixture, &server, "message-context-fetched")?;
    terminal.require(
        !terminal.text().contains(fetched),
        "the original was not in the initial visible timeline",
    )?;
    terminal.require(
        !server
            .snapshot()
            .requests
            .iter()
            .any(|request| request.path.contains("/event/")),
        "merely displaying a received reply must not fetch its original over HTTP",
    )?;

    terminal.focus_messages()?;
    terminal.send(b"i")?;
    terminal.wait_text_for(WAIT, fetched)?;
    terminal.wait_text_for(WAIT, "Jump to original")?;
    terminal.require(
        server.snapshot().requests.iter().any(|request| request.path.contains("/event/") && request.status == 200),
        "explicit Inspect must resolve the unloaded original through the real SDK exact-event request",
    )?;
    terminal.require(
        !terminal.text().contains(BACK),
        "preview-only inspection must not navigate or create a return-history entry",
    )?;
    server.queue_room_timeline(
        ROOM,
        vec![event(
            "$message-unrelated",
            3000,
            "Unrelated context update DELTA",
        )],
        false,
    )?;
    terminal.wait_for(
        WAIT,
        "unrelated sync updates must not erase the explicitly fetched original",
        |screen| {
            let text = screen.contents();
            text.contains("Unrelated context update DELTA") &&
                text.contains(fetched) &&
                text.contains("Jump to original")
        },
    )?;
    terminal.send(b"\x1b")?;
    wait_without(&mut terminal, "Jump to original", "inspector closes before message navigation")?;
    account_flow::wait_draft(&mut terminal, DRAFT)?;
    let contexts_before = server.snapshot().context_requests_started;
    // The unrelated message is now latest. Select the actual source, not an arbitrary tail.
    terminal.click(REPLY)?;
    terminal.send(b"o")?;
    terminal.wait_text_for(WAIT, BACK)?;
    terminal.wait_text_for(WAIT, fetched)?;
    terminal.require(
        server.snapshot().context_requests_started > contexts_before,
        "following an unloaded-history target must install fetched SDK event context",
    )?;
    terminal.send(b"b")?;
    wait_without(&mut terminal, BACK, "Back returns from fetched context to the source reply")?;
    terminal.wait_text_for(WAIT, REPLY)?;
    account_flow::wait_draft(&mut terminal, DRAFT)?;
    // The source-focused corridor is over five hundred events away from the original. Reopen
    // inspection while that original is off-window, then redact its cached SDK event.
    terminal.click(REPLY)?;
    terminal.send(b"i")?;
    terminal.wait_text_for(WAIT, "Jump to original")?;
    terminal.wait_text_for(WAIT, fetched)?;
    server.queue_room_timeline(
        ROOM,
        vec![json!({
            "type":"m.room.redaction","event_id":"$fetched-original-redaction","sender":BOB,
            "origin_server_ts":1_700_000_004_000u64,"redacts":"$message-fetched","content":{}
        })],
        false,
    )?;
    terminal.wait_for(
        WAIT,
        "redaction erases a fetched off-window original from the open inspector",
        |screen| {
            let text = screen.contents();
            !text.contains(fetched) && text.contains("Message removed") && text.contains(REPLY)
        },
    )?;
    terminal.send(b"\x1b")?;
    wait_without(&mut terminal, "In reply to", "the redacted-original inspector closes normally")?;
    account_flow::wait_draft(&mut terminal, DRAFT)?;
    terminal.require(
        server.snapshot().message_contents.is_empty(),
        "explicit preview/focus fetches do not send draft text",
    )?;
    terminal.quit_cleanly()
}

#[test]
#[ignore = "prebuilt ode; exact-event 404, truthful unavailable reply state and usable current draft"]
fn unavailable_reply_original_preserves_view_and_current_draft_without_navigation() -> Result<()> {
    let fixture = Fixture::new()?;
    let server = server(vec![reply("$message-reply", "$message-absent", 2000, REPLY)])?;
    let mut terminal = launch(&fixture, &server, "message-context-unavailable")?;
    terminal.focus_messages()?;
    terminal.send(b"i")?;
    terminal.wait_state_for(
        WAIT,
        "explicit inspection receives a real 404 and shows an honest unavailable state",
        |terminal| {
            server
                .snapshot()
                .requests
                .iter()
                .any(|request| request.path.contains("/event/") && request.status == 404) &&
                terminal.text().contains("Original message unavailable")
        },
    )?;
    terminal.require(
        !terminal.text().contains(BACK) && terminal.text().contains(REPLY),
        "failed inspection must retain the source view and create no return-history entry",
    )?;
    terminal.send(b"\x1b")?;
    wait_without(
        &mut terminal,
        "In reply to",
        "close the failed inspector before editing the draft",
    )?;
    terminal.focus_composer()?;
    terminal.paste(" after missing original")?;
    let current_draft = format!("{DRAFT} after missing original");
    account_flow::wait_draft(&mut terminal, &current_draft)?;
    let before = server
        .snapshot()
        .requests
        .iter()
        .filter(|request| request.path.contains("/event/") && request.status == 404)
        .count();
    terminal.focus_messages()?;
    terminal.send(b"o")?;
    terminal.wait_state_for(
        WAIT,
        "following an unavailable original completes without navigating",
        |terminal| {
            let requests = server
                .snapshot()
                .requests
                .iter()
                .filter(|request| request.path.contains("/event/") && request.status == 404)
                .count();
            requests > before &&
                terminal.text().lines().any(|line| {
                    line.contains("Original message unavailable") && !line.contains('↳')
                })
        },
    )?;
    terminal.require(
        !terminal.text().contains(BACK) && terminal.text().contains(REPLY),
        "failed follow must not move away or push a Back entry",
    )?;
    terminal.require(
        server.snapshot().context_requests_started == 0,
        "a missing exact-event target must not start a context navigation request",
    )?;
    account_flow::wait_draft(&mut terminal, &current_draft)?;
    terminal.focus_composer()?;
    terminal.paste(" still editable")?;
    account_flow::wait_draft(&mut terminal, &format!("{current_draft} still editable"))?;
    terminal.require(
        server.snapshot().message_contents.is_empty(),
        "unavailable-original failures must not send or clear the draft",
    )?;
    terminal.quit_cleanly()
}
