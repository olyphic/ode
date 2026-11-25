//! Intentional fallback cards and capability-aware details through actual Matrix ingress.
//! All payloads and accounts are synthetic; no raw extension data should become a UI dump.
use std::collections::BTreeMap;
use std::time::Duration;

use anyhow::Result;
use ode_terminal_harness::matrix::{MatrixFixture, MatrixOptions, Room};
use ode_terminal_harness::{Fixture, Terminal};
use serde_json::{Value, json};

#[path = "support/account_flow.rs"]
pub mod account_flow;

const ROOM: &str = "!fallbacks:example.invalid";
const ALICE: &str = "@alice:example.invalid";
const BOB: &str = "@bob:example.invalid";
const WAIT: Duration = Duration::from_secs(35);
const DRAFT: &str = "Retain this unsent fallback draft";
const PRIVATE: &str = "FALLBACK_EXTENSION_PRIVATE_MARKER";
const UNKNOWN_BODY: &str = "Unknown extension body ALPHA";
const READABLE: &str = "Readable custom BRAVO";
const UNSUPPORTED: &str = "Unsupported message";
const INVALID: &str = "Message could not be read";
const UNSUPPORTED_EXPLANATION: &str = "This message uses a format ode cannot display yet.";
const INVALID_EXPLANATION: &str = "The message data could not be read.";

fn raw(kind: &str, id: &str, timestamp: u64, content: Value) -> Value {
    json!({"type":kind,"event_id":id,"sender":BOB,
        "origin_server_ts":1_700_000_000_000u64+timestamp,"content":content})
}

fn text(id: &str, timestamp: u64, body: &str) -> Value {
    raw("m.room.message", id, timestamp, json!({"msgtype":"m.text","body":body}))
}

fn custom(id: &str, timestamp: u64, body: &str) -> Value {
    raw(
        "m.room.message",
        id,
        timestamp,
        json!({
            "msgtype":"com.example.ode.custom","body":body,"com.example.private":PRIVATE
        }),
    )
}

fn invalid_image(id: &str, timestamp: u64) -> Value {
    raw(
        "m.room.message",
        id,
        timestamp,
        json!({
            "msgtype":"m.image","body":"Malformed image GAMMA",
            "info":{"mimetype":"image/png"},"com.example.private":PRIVATE
        }),
    )
}

fn invalid_gallery(id: &str, timestamp: u64) -> Value {
    raw(
        "m.room.message",
        id,
        timestamp,
        json!({
            "msgtype":"dm.filament.gallery","body":"Malformed gallery DELTA",
            "itemtypes":[{"itemtype":"m.image","body":"broken.png"}],
            "com.example.private":PRIVATE
        }),
    )
}

fn server(timeline: Vec<Value>) -> Result<MatrixFixture> {
    let state = |kind: &str, key: &str, content: Value| {
        json!({"type":kind,"state_key":key,"event_id":format!("$fallback-state-{kind}-{key}"),
            "sender":ALICE,"origin_server_ts":1_700_000_000_000u64,"content":content})
    };
    let server = MatrixFixture::start(MatrixOptions {
        rooms: BTreeMap::from([(ROOM.into(), Room {
            state: vec![
                state("m.room.create", "", json!({"creator":ALICE,"room_version":"10"})),
                state("m.room.name", "", json!({"name":"Fallback laboratory"})),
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

fn launch(fixture: &Fixture, server: &MatrixFixture, name: &str, anchor: &str) -> Result<Terminal> {
    let mut terminal = Terminal::spawn(fixture, name, &["--login"], 120, 48)?;
    terminal.set_session_timeout(Duration::from_secs(180));
    let credentials = account_flow::Credentials::new(ALICE, "alice");
    account_flow::prepare_sign_in(&mut terminal, server, &credentials)?;
    account_flow::wait_text(&mut terminal, server, &credentials, anchor)?;
    terminal.focus_composer()?;
    terminal.paste(DRAFT)?;
    account_flow::wait_draft(&mut terminal, DRAFT)?;
    Ok(terminal)
}

fn require_no_payload_dump(terminal: &mut Terminal) -> Result<()> {
    let text = terminal.text();
    terminal.require(
        !text.contains(PRIVATE) &&
            !text.contains("com.example.private") &&
            !text.contains("\"msgtype\":") &&
            !text.contains("\"itemtypes\":") &&
            !text.contains("\"event_id\":"),
        "fallback presentation must not dump raw JSON or private extension fields",
    )
}

fn close_inspector(terminal: &mut Terminal) -> Result<()> {
    terminal.send(b"\x1b")?;
    terminal.wait("Escape closes the fallback inspector before subsequent keys", |screen| {
        !screen.contents().contains("More details")
    })
}

// Read only the bordered inspector, excluding adjacent timeline/composer text.
// Both the wide Context panel and the narrow Message dialog wrap explanations.
fn inspector_text(screen: &vt100::Screen) -> String {
    let rows: Vec<Vec<char>> =
        screen.contents().lines().map(|line| line.chars().collect()).collect();
    for (row, cells) in rows.iter().enumerate() {
        let borders: Vec<usize> = cells
            .iter()
            .enumerate()
            .filter_map(|(column, ch)| (*ch == '│').then_some(column))
            .collect();
        for pair in borders.windows(2) {
            let header: String = cells[pair[0] + 1..pair[1]].iter().collect();
            let header = header.trim();
            if header != "Message" &&
                !header.starts_with("Message ") &&
                !header.starts_with("Context ")
            {
                continue;
            }
            let mut lines = Vec::new();
            for cells in &rows[row..] {
                if cells.get(pair[0]) != Some(&'│') || cells.get(pair[1]) != Some(&'│') {
                    break;
                }
                lines.push(cells[pair[0] + 1..pair[1]].iter().collect::<String>());
            }
            return lines.join(" ").split_whitespace().collect::<Vec<_>>().join(" ");
        }
    }
    String::new()
}

fn wait_inspector(terminal: &mut Terminal, expected: &str) -> Result<()> {
    terminal.wait_for(
        WAIT,
        "the inspector shows the expected text across wrapped lines",
        |screen| inspector_text(screen).contains(expected),
    )
}

#[test]
#[ignore = "prebuilt ode; unsupported and invalid Matrix events remain visible without protocol spam"]
fn mixed_fallback_content_is_visible_while_controls_and_relations_stay_quiet() -> Result<()> {
    let fixture = Fixture::new()?;
    let mut edit = text("$fallback-edit", 900, "* Supported anchor UPDATED");
    edit["content"] = json!({"msgtype":"m.text","body":"* Supported anchor UPDATED",
        "m.new_content":{"msgtype":"m.text","body":"Supported anchor UPDATED"},
        "m.relates_to":{"rel_type":"m.replace","event_id":"$fallback-anchor"}});
    let server = server(vec![
        text("$fallback-anchor", 100, "Supported anchor original"),
        raw(
            "com.example.ode.note",
            "$fallback-top",
            200,
            json!({"body":UNKNOWN_BODY,"com.example.private":PRIVATE}),
        ),
        custom("$fallback-empty", 300, ""),
        custom("$fallback-readable", 400, READABLE),
        invalid_image("$fallback-image", 500),
        invalid_gallery("$fallback-gallery", 600),
        raw(
            "m.call.candidates",
            "$fallback-call",
            700,
            json!({
                "call_id":"synthetic-call","version":0,"candidates":[],"body":"HIDDEN_CALL_CONTROL"
            }),
        ),
        raw(
            "m.key.verification.cancel",
            "$fallback-verification",
            800,
            json!({
                "code":"m.user","reason":"HIDDEN_VERIFICATION_CONTROL",
                "m.relates_to":{"rel_type":"m.reference","event_id":"$no-verification"}
            }),
        ),
        edit,
        raw(
            "m.reaction",
            "$fallback-reaction",
            1000,
            json!({
                "m.relates_to":{"rel_type":"m.annotation","event_id":"$fallback-anchor","key":"👍"}
            }),
        ),
        text("$fallback-tail", 1100, "Fallback batch READY"),
    ])?;
    let mut terminal = launch(&fixture, &server, "fallback-mixed", "Fallback batch READY")?;
    terminal.wait_for(
        WAIT,
        "known missing media fields produce invalid cards, not disappearances",
        |screen| {
            let text = screen.contents();
            text.matches(INVALID).count() >= 2 &&
                text.matches(UNSUPPORTED).count() >= 3 &&
                text.contains(READABLE) &&
                text.contains("Supported anchor UPDATED") &&
                text.contains('👍')
        },
    )?;
    let text = terminal.text();
    terminal.require(
        !text.contains("HIDDEN_CALL_CONTROL") &&
            !text.contains("HIDDEN_VERIFICATION_CONTROL") &&
            !text.contains("m.call.candidates") &&
            !text.contains("m.key.verification.cancel") &&
            !text.contains("* Supported anchor") &&
            !text.contains("Supported anchor original") &&
            !text.contains(UNKNOWN_BODY),
        "control signalling stays hidden, edits/reactions aggregate and unknown schemas do not supply trusted bodies",
    )?;
    require_no_payload_dump(&mut terminal)?;
    account_flow::wait_draft(&mut terminal, DRAFT)?;
    terminal.require(
        server.snapshot().media_requests.is_empty(),
        "malformed media fallback cards must not start authenticated media downloads",
    )?;
    terminal.require(
        server.snapshot().message_contents.is_empty(),
        "received fallback handling must not send a message",
    )?;
    terminal.quit_cleanly()
}

#[test]
#[ignore = "prebuilt ode; fallback details, narrow inspector, honest capabilities and live redaction"]
fn fallback_inspection_capabilities_and_redaction_preserve_a_narrow_unsent_draft() -> Result<()> {
    let fixture = Fixture::new()?;
    let server = server(vec![
        text("$fallback-before", 100, "Before fallback inspection"),
        custom("$fallback-readable", 200, READABLE),
        invalid_image("$fallback-invalid-image", 300),
        text("$fallback-after", 400, "After fallback inspection"),
    ])?;
    let mut terminal = launch(&fixture, &server, "fallback-details", "After fallback inspection")?;
    terminal.focus_messages()?;
    terminal.send(b"k")?; // Latest supported tail, then the invalid image immediately above it.
    terminal.send(b"i")?;
    wait_inspector(&mut terminal, INVALID_EXPLANATION)?;
    terminal.require(
        !terminal.text().contains("m.image"),
        "technical type must stay behind More details",
    )?;
    require_no_payload_dump(&mut terminal)?;
    terminal.click("More details")?;
    wait_inspector(&mut terminal, "$fallback-invalid-image")?;
    wait_inspector(&mut terminal, "m.image")?;
    terminal.resize(76, 32)?;
    wait_inspector(&mut terminal, INVALID_EXPLANATION)?;
    require_no_payload_dump(&mut terminal)?;
    close_inspector(&mut terminal)?;
    account_flow::wait_draft(&mut terminal, DRAFT)?;
    terminal.resize(120, 48)?;

    // The named Focus messages action starts at the latest tail; explicitly reselect the invalid image above it.
    terminal.focus_messages()?;
    terminal.send(b"k\r")?;
    terminal.wait_text_for(WAIT, "Message actions")?;
    let menu = terminal.text();
    terminal.require(
        ![
            "Reply",
            "React",
            "Thread",
            "Edit",
            "Download",
            "View image",
            "Play video",
        ]
        .iter()
        .any(|label| {
            menu.lines().any(|line| {
                line.trim_matches(|c: char| c.is_whitespace() || matches!(c, '│' | '┃' | '›' | '▶'))
                    .eq(*label)
            })
        }),
        "invalid media must not advertise unsupported content actions",
    )?;
    terminal.send(b"\x1b")?;
    terminal.wait("fallback action menu closes before selecting a different event", |screen| {
        !screen.contents().contains("Message actions")
    })?;
    // Refocusing starts at the latest tail again: invalid image, then readable custom.
    terminal.focus_messages()?;
    terminal.send(b"kki")?;
    wait_inspector(&mut terminal, UNSUPPORTED_EXPLANATION)?;
    wait_inspector(&mut terminal, READABLE)?;
    terminal.click("More details")?;
    wait_inspector(&mut terminal, "$fallback-readable")?;
    require_no_payload_dump(&mut terminal)?;
    let mut redaction = raw("m.room.redaction", "$fallback-redaction", 500, json!({}));
    redaction["redacts"] = "$fallback-readable".into();
    server.queue_room_timeline(ROOM, vec![redaction], false)?;
    terminal.wait_for(
        WAIT,
        "redaction scrubs the fallback body and notice from an already open inspector",
        |screen| {
            let text = screen.contents();
            let inspector = inspector_text(screen);
            !text.contains(READABLE) &&
                !inspector.is_empty() &&
                !inspector.contains(READABLE) &&
                !inspector.contains(UNSUPPORTED_EXPLANATION) &&
                !inspector.contains(UNSUPPORTED) &&
                !text.contains(UNSUPPORTED) &&
                text.contains("[Redacted]") &&
                inspector.contains("[Redacted]")
        },
    )?;
    require_no_payload_dump(&mut terminal)?;
    close_inspector(&mut terminal)?;
    account_flow::wait_draft(&mut terminal, DRAFT)?;
    terminal.require(
        server.snapshot().message_contents.is_empty(),
        "fallback inspection and redaction must preserve the unsent draft",
    )?;
    terminal.quit_cleanly()
}

#[test]
#[ignore = "prebuilt ode; malformed outer envelopes do not invent timeline identities or block later valid events"]
fn malformed_outer_envelopes_preserve_valid_neighbors_without_phantom_messages() -> Result<()> {
    let fixture = Fixture::new()?;
    let mut missing_id = text("$discarded-placeholder", 200, "UNTRUSTED_MISSING_ID_BODY");
    missing_id.as_object_mut().unwrap().remove("event_id");
    let mut invalid_sender = text("$fallback-bad-sender", 300, "UNTRUSTED_BAD_SENDER_BODY");
    invalid_sender["sender"] = 17.into();
    let mut invalid_timestamp = text("$fallback-bad-time", 400, "UNTRUSTED_BAD_TIMESTAMP_BODY");
    invalid_timestamp["origin_server_ts"] = "not-a-timestamp".into();
    let server = server(vec![
        text("$envelope-before", 100, "Valid envelope before"),
        missing_id,
        invalid_sender,
        invalid_timestamp,
        text("$envelope-after", 500, "Valid envelope after"),
    ])?;
    let mut terminal = launch(&fixture, &server, "fallback-envelope", "Valid envelope after")?;
    terminal.require(
        ![
            "UNTRUSTED_MISSING_ID_BODY",
            "UNTRUSTED_BAD_SENDER_BODY",
            "UNTRUSTED_BAD_TIMESTAMP_BODY",
        ]
        .iter()
        .any(|body| terminal.text().contains(body)),
        "untrusted outer envelopes must not become invented sender/body cards",
    )?;
    terminal.focus_messages()?;
    terminal.send(b"ki")?;
    terminal.wait_text_for(WAIT, "More details")?;
    terminal.click("More details")?;
    terminal.wait_text_for(WAIT, "$envelope-before")?;
    terminal.require(
        !terminal.text().contains("$fallback-bad-sender") &&
            !terminal.text().contains("$fallback-bad-time"),
        "message navigation must skip envelopes without trustworthy identity",
    )?;
    require_no_payload_dump(&mut terminal)?;
    close_inspector(&mut terminal)?;
    account_flow::wait_draft(&mut terminal, DRAFT)?;
    terminal.require(
        server.snapshot().message_contents.is_empty(),
        "malformed input must not submit the retained draft",
    )?;
    terminal.quit_cleanly()
}
