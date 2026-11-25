//! Real-app permission changes and expired-session recovery against disposable accounts.
use std::collections::BTreeMap;
use std::fs;
use std::time::Duration;

use anyhow::Result;
use ode_terminal_harness::matrix::{MatrixFixture, MatrixOptions, Room};
use ode_terminal_harness::{Fixture, Terminal};
use serde_json::{Value, json};

#[path = "support/account_flow.rs"]
mod account_flow;
use account_flow::Credentials;

const ALICE: &str = "@alice:example.invalid";
const BOB: &str = "@bob:example.invalid";
const BULLETINS: &str = "!bulletins:example.invalid";
const CHAT: &str = "!chat:example.invalid";
const WAIT: Duration = Duration::from_secs(30);

fn state(kind: &str, key: &str, content: Value, version: &str) -> Value {
    json!({"type":kind,"state_key":key,"sender":BOB,
        "event_id":format!("${version}-{kind}-{key}"),
        "origin_server_ts":1_700_000_000_000u64,"content":content})
}

fn room(name: &str, writable: bool) -> Room {
    let version = if writable { "write" } else { "read" };
    Room {
        state: vec![
            state("m.room.create", "", json!({"creator":BOB,"room_version":"10"}), version),
            state("m.room.name", "", json!({"name":name}), version),
            state(
                "m.room.member",
                ALICE,
                json!({"membership":"join","displayname":"Alice"}),
                version,
            ),
            state("m.room.member", BOB, json!({"membership":"join","displayname":"Bob"}), version),
            state(
                "m.room.power_levels",
                "",
                json!({"users":{ALICE:0,BOB:100},
                "events_default":100,"events":{"m.room.message":if writable {0} else {100},
                "m.reaction":0},"state_default":50}),
                version,
            ),
        ],
        timeline: vec![json!({"type":"m.room.message","sender":BOB,
            "event_id":format!("$initial-{name}"),"origin_server_ts":1_700_000_000_001u64,
            "content":{"msgtype":"m.text","body":"Local conversation for alice"}})],
        ephemeral: vec![],
    }
}

fn command(terminal: &mut Terminal, query: &str) -> Result<()> {
    terminal.send(b"\x1b[112;6u")?;
    terminal.wait_text("Command palette")?;
    terminal.paste(query)?;
    terminal.send(b"\r")?;
    terminal.wait_for(WAIT, "the chosen command closes the palette", |screen| {
        !screen.contents().contains("Command palette")
    })
}

fn open_room(terminal: &mut Terminal, name: &str) -> Result<()> {
    terminal.send(b"\x10")?;
    terminal.wait_text("Rooms ·")?;
    terminal.paste(name)?;
    terminal.send(b"\r")?;
    terminal.wait_for(WAIT, "the room picker opens the requested conversation", |screen| {
        let text = screen.contents();
        !text.contains("Rooms ·") && text.lines().next().is_some_and(|line| line.contains(name))
    })
}

fn readonly(text: &str) -> bool {
    // A preserved draft may itself contain "read-only". Observe the actual composer title.
    text.lines().any(|line| line.contains("Message · read only"))
}

#[test]
#[ignore = "prebuilt ode; disposable Matrix accounts and live room power-level changes"]
fn readonly_room_blocks_send_attach_and_typing_then_live_grant_preserves_the_draft() -> Result<()> {
    let fixture = Fixture::new()?;
    let server = MatrixFixture::start(MatrixOptions {
        echo_sent_messages: true,
        rooms: BTreeMap::from([
            (BULLETINS.into(), room("Bulletins", false)),
            (CHAT.into(), room("Chat", true)),
        ]),
        ..Default::default()
    })?;
    let credentials = Credentials::new(ALICE, "alice");
    let mut terminal = Terminal::spawn(&fixture, "readonly-room", &["--login"], 120, 48)?;
    terminal.set_session_timeout(Duration::from_secs(180));
    account_flow::sign_in(&mut terminal, &server, &credentials)?;
    open_room(&mut terminal, "Bulletins")?;
    terminal
        .wait_for(WAIT, "read-only composer is explained", |screen| readonly(&screen.contents()))?;
    terminal.focus_composer()?;
    terminal.paste("Preserve this read-only draft")?;
    terminal.wait_text("Preserve this read-only draft")?;
    terminal.send(b"\r\x0f")?;
    terminal.pump(Duration::from_millis(400))?;
    terminal.require(
        !terminal.text().contains("Attach a file"),
        "read-only shortcut opened upload review",
    )?;
    terminal.require(
        server.snapshot().message_sends.is_empty() && server.snapshot().uploads.is_empty(),
        "read-only composer reached send or upload endpoints",
    )?;
    terminal.require(
        !server
            .snapshot()
            .requests
            .iter()
            .any(|request| request.path.contains("/typing/")),
        "read-only composer sent a typing request",
    )?;

    open_room(&mut terminal, "Chat")?;
    terminal.focus_composer()?;
    terminal.paste("Writable control message")?;
    terminal.send(b"\r")?;
    terminal.wait_for(WAIT, "writable room is not blocked by stale permission", |_| {
        server
            .snapshot()
            .message_contents
            .iter()
            .any(|event| event.content["body"] == "Writable control message")
    })?;
    open_room(&mut terminal, "Bulletins")?;
    terminal.wait_text("Preserve this read-only draft")?;
    server.set_room_state(BULLETINS, room("Bulletins", true).state)?;
    terminal.wait_for(WAIT, "live power-level change restores the composer", |screen| {
        !readonly(&screen.contents())
    })?;
    terminal.focus_composer()?;
    terminal.send(b"\r")?;
    terminal.wait_for(WAIT, "the preserved draft sends after the permission grant", |_| {
        server
            .snapshot()
            .message_contents
            .iter()
            .any(|event| event.content["body"] == "Preserve this read-only draft")
    })?;
    terminal
        .require(server.snapshot().message_contents.len() == 2, "a blocked draft was sent twice")?;
    terminal.quit_cleanly()
}

#[test]
#[ignore = "prebuilt ode; controlled final auth failure and real same-profile password sign-in"]
fn expired_session_requires_fresh_signin_preserves_keys_and_restores_the_unsent_draft() -> Result<()>
{
    let fixture = Fixture::new()?;
    let server = MatrixFixture::start(MatrixOptions::default())?;
    let credentials = Credentials::new(ALICE, "alice");
    let mut terminal = Terminal::spawn(&fixture, "expired-session", &["--login"], 120, 48)?;
    terminal.set_session_timeout(Duration::from_secs(180));
    account_flow::sign_in(&mut terminal, &server, &credentials)?;
    terminal.focus_composer()?;
    terminal.paste("Preserve the expired-session draft")?;
    account_flow::wait_draft(&mut terminal, "Preserve the expired-session draft")?;
    let vault = fs::read(fixture.profile("alice").join("vault.json"))?;
    let device = fs::read(fixture.profile("alice").join("device.json"))?;
    server.set_sync_unauthorized(true);
    terminal.wait_text_for(WAIT, "Session expired")?;
    let failures = server
        .snapshot()
        .requests
        .iter()
        .filter(|request| request.path.ends_with("/sync") && request.status == 401)
        .count();
    terminal.send(b"\r\x0f")?;
    terminal.pump(Duration::from_millis(500))?;
    terminal.require(
        server.snapshot().message_sends.is_empty() && server.snapshot().uploads.is_empty(),
        "expired composer reached send/upload endpoints",
    )?;
    terminal.require(
        !terminal.text().contains("Attach a file"),
        "expired account opened attachment review",
    )?;
    terminal.require(
        server
            .snapshot()
            .requests
            .iter()
            .filter(|request| request.path.ends_with("/sync") && request.status == 401)
            .count() ==
            failures,
        "final authentication failure kept retrying sync",
    )?;
    server.set_sync_unauthorized(false);
    command(&mut terminal, "Sign in again")?;
    terminal.wait_text_for(WAIT, "Password")?;
    terminal.focus_field("Password")?;
    terminal.paste(&credentials.password)?;
    terminal.assert_masked()?;
    terminal.click("Sign in")?;
    account_flow::wait_connected(&mut terminal, &server, &credentials)?;
    account_flow::wait_draft(&mut terminal, "Preserve the expired-session draft")?;
    terminal.require(
        server.snapshot().logins.get(ALICE).copied() == Some(2),
        "sign in again reused the expired connection or restored old tokens",
    )?;
    terminal.require(
        fs::read(fixture.profile("alice").join("vault.json"))? == vault,
        "reauthentication replaced the account vault",
    )?;
    terminal.require(
        fs::read(fixture.profile("alice").join("device.json"))? == device,
        "reauthentication replaced saved device identity",
    )?;
    terminal.require(
        fixture.profile("alice").join("sqlite/matrix-sdk-crypto.sqlite3").is_file(),
        "reauthentication removed existing crypto history",
    )?;
    terminal.require(
        server.snapshot().logouts.is_empty(),
        "reauthentication revoked the saved device",
    )?;
    terminal.require(
        server.snapshot().message_sends.is_empty(),
        "reauthentication sent the unsent draft",
    )?;
    terminal.quit_cleanly()
}
