//! Native observation boundaries and outgoing privacy across room navigation.
use std::collections::BTreeMap;
use std::fs;
use std::time::{Duration, Instant};

use anyhow::Result;
use ode_terminal_harness::matrix::{MatrixFixture, MatrixOptions, Room};
use ode_terminal_harness::{Fixture, Terminal};
use percent_encoding::percent_decode_str;
use serde_json::{Value, json};

#[path = "support/account_flow.rs"]
pub mod account_flow;

const ALICE: &str = "@alice:example.invalid";
const BOB: &str = "@bob:example.invalid";
const ALPHA: &str = "!receipt-alpha:example.invalid";
const BETA: &str = "!receipt-beta:example.invalid";
const WAIT: Duration = Duration::from_secs(20);

fn message(id: &str, sender: &str, body: &str, timestamp: u64) -> Value {
    json!({"type":"m.room.message","event_id":id,"sender":sender,
        "origin_server_ts":timestamp,"content":{"msgtype":"m.text","body":body}})
}

fn room(name: &str, id: &str, body: &str) -> Room {
    Room {
        state: vec![
            json!({"type":"m.room.create","state_key":"","event_id":format!("$create-{id}"),
                "sender":BOB,"origin_server_ts":1,"content":{"creator":BOB,"room_version":"10"}}),
            json!({"type":"m.room.name","state_key":"","event_id":format!("$name-{id}"),
                "sender":BOB,"origin_server_ts":2,"content":{"name":name}}),
            json!({"type":"m.room.member","state_key":ALICE,"event_id":format!("$alice-{id}"),
                "sender":ALICE,"origin_server_ts":3,"content":{"membership":"join","displayname":"Alice"}}),
            json!({"type":"m.room.member","state_key":BOB,"event_id":format!("$bob-{id}"),
                "sender":BOB,"origin_server_ts":4,"content":{"membership":"join","displayname":"Bob"}}),
        ],
        timeline: vec![message(id, BOB, body, 10)],
        ephemeral: vec![],
    }
}

fn receipts(server: &MatrixFixture) -> Vec<String> {
    server
        .snapshot()
        .receipt_posts
        .into_iter()
        .filter(|request| request.path.contains("/receipt/"))
        .map(|request| percent_decode_str(&request.path).decode_utf8_lossy().into_owned())
        .collect()
}

fn has_receipt(server: &MatrixFixture, room: &str, event: &str, public: bool) -> bool {
    let kind = if public { "m.read" } else { "m.read.private" };
    let expected = format!("/rooms/{room}/receipt/{kind}/{event}");
    receipts(server).iter().any(|path| path.ends_with(&expected))
}

fn wait_server(
    terminal: &mut Terminal,
    description: &str,
    mut condition: impl FnMut() -> bool,
) -> Result<()> {
    let deadline = Instant::now() + WAIT;
    while !condition() {
        terminal.pump(Duration::from_millis(30))?;
        if Instant::now() >= deadline || terminal.process_exited()? {
            return terminal.require(false, description);
        }
    }
    Ok(())
}

#[test]
#[ignore = "requires ODE_TEST_BINARY; isolated native UI and outgoing Matrix receipt observations"]
fn outgoing_reads_preserve_observed_boundaries_privacy_and_drafts_across_room_updates() -> Result<()>
{
    for public in [false, true] {
        let fixture = Fixture::new()?;
        let mut config = fs::read_to_string(fixture.config())?;
        config.push_str(&format!("\n[settings]\nread_receipt_send = {public}\n"));
        fs::write(fixture.config(), config)?;
        let server = MatrixFixture::start(MatrixOptions {
            rooms: BTreeMap::from([
                (ALPHA.into(), room("Receipt Alpha", "$alpha-one", "Alpha observed anchor")),
                (BETA.into(), room("Receipt Beta", "$beta-one", "Beta observed anchor")),
            ]),
            ..Default::default()
        })?;
        server.set_incremental_sync(true);
        let credentials = account_flow::Credentials::new(ALICE, "alice");
        let label = if public {
            "outgoing-public"
        } else {
            "outgoing-private"
        };
        let mut terminal = Terminal::spawn(&fixture, label, &[], 120, 40)?;
        account_flow::prepare_sign_in(&mut terminal, &server, &credentials)?;
        account_flow::wait_text(&mut terminal, &server, &credentials, "Alpha observed anchor")?;
        wait_server(&mut terminal, "the visible Alpha target is receipted", || {
            has_receipt(&server, ALPHA, "$alpha-one", public)
        })?;
        terminal.focus_composer()?; // Explicit composer focus.
        terminal.paste("Keep the Wave 5 receipt draft")?;
        account_flow::wait_draft(&mut terminal, "Keep the Wave 5 receipt draft")?;

        terminal.click("Receipt Beta")?;
        terminal.wait_text("Beta observed anchor")?;
        wait_server(&mut terminal, "the visible Beta target is receipted", || {
            has_receipt(&server, BETA, "$beta-one", public)
        })?;
        let delivered = server.snapshot().timeline_updates_served;
        server.queue_room_timeline(
            ALPHA,
            vec![message(
                "$alpha-unseen",
                BOB,
                "Alpha unseen while Beta is open",
                20,
            )],
            false,
        )?;
        wait_server(&mut terminal, "the hidden Alpha update reaches sync", || {
            server.snapshot().timeline_updates_served > delivered
        })?;
        let sequence = server.snapshot().sequence;
        wait_server(&mut terminal, "several sync turns settle while Beta stays open", || {
            server.snapshot().sequence >= sequence + 3
        })?;
        terminal
            .require(terminal.text().contains("Beta observed anchor"), "Beta remains selected")?;
        terminal.require(
            !terminal.text().contains("Alpha unseen while Beta is open") &&
                !receipts(&server).iter().any(|path| path.ends_with("/$alpha-unseen")),
            "a hidden room update must not be acknowledged by an older observation",
        )?;

        terminal.click("Receipt Alpha")?;
        terminal.wait_text("Alpha unseen while Beta is open")?;
        wait_server(&mut terminal, "Alpha is acknowledged after it becomes visible", || {
            has_receipt(&server, ALPHA, "$alpha-unseen", public)
        })?;
        account_flow::wait_draft(&mut terminal, "Keep the Wave 5 receipt draft")?;
        let count = receipts(&server).len();
        let delivered = server.snapshot().timeline_updates_served;
        server.queue_room_timeline(
            ALPHA,
            vec![message(
                "$alpha-own-tail",
                ALICE,
                "Own tail is local read state only",
                30,
            )],
            false,
        )?;
        terminal.wait_text("Own tail is local read state only")?;
        wait_server(&mut terminal, "the own tail reaches sync", || {
            server.snapshot().timeline_updates_served > delivered
        })?;
        let sequence = server.snapshot().sequence;
        wait_server(&mut terminal, "own-tail duplicates settle", || {
            server.snapshot().sequence >= sequence + 3
        })?;
        terminal.require(
            receipts(&server).len() == count,
            "own-only tail changes must not generate another remote receipt",
        )?;
        terminal.require(
            receipts(&server)
                .iter()
                .all(|path| path.contains("/receipt/m.read.private/") != public),
            "every outgoing receipt respects the configured privacy mode",
        )?;
        terminal.require(
            server
                .snapshot()
                .receipt_posts
                .iter()
                .all(|request| request.authorized && request.status == 200),
            "outgoing receipts complete as authenticated successful HTTP requests",
        )?;
        terminal.require(server.snapshot().message_sends.is_empty(), "the draft was never sent")?;
        account_flow::wait_draft(&mut terminal, "Keep the Wave 5 receipt draft")?;
        terminal.quit_cleanly()?;
    }
    Ok(())
}
