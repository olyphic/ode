//! Received-event S6 surface parity. All rooms, identities, URLs and media are synthetic.
//! A source fixture is not runtime evidence: the coordinator runs these against one fresh app.
use std::collections::BTreeMap;
use std::time::Duration;

use anyhow::Result;
use ode_terminal_harness::matrix::Media;
use ode_terminal_harness::{Fixture, Terminal};
use serde_json::json;

#[path = "support/account_flow.rs"]
pub mod account_flow;
#[path = "support/message_surfaces.rs"]
mod surfaces;
use surfaces::*;

const TARGET: &str = "$surface-target";
const BODY: &str = "Received surface anchor ALPHA";

#[test]
#[ignore = "prebuilt ode; received anchored Message/Readers/Reactions, keyboard parents/filter/Escape, resize and draft"]
fn received_message_readers_reactions_navigation_preserves_anchor_and_draft() -> Result<()> {
    let fixture = Fixture::new()?;
    let server = server(
        vec![
            text("$surface-neighbor", 1000, "Earlier neighbor must not retarget inspection"),
            text(TARGET, 2000, BODY),
            reaction("$surface-like", TARGET, BOB, "👍", 3000),
            reaction("$surface-party", TARGET, CAROL, "🎉", 4000),
        ],
        receipts(TARGET, &[BOB, CAROL]),
        BTreeMap::new(),
    )?;
    let mut terminal = launch(&fixture, &server, "message-surfaces-navigation", BODY)?;
    inspect_latest(&mut terminal)?;
    wait_context(&mut terminal, BODY)?;
    terminal.require(close_count(terminal.screen()) == 1, "Message must have one Close control")?;
    activate(&mut terminal, "Readers")?;
    wait_context(&mut terminal, "Readers")?;
    filter(&mut terminal, "Filter readers…", BOB)?;
    wait_filtered_member(&mut terminal, BOB)?;
    wait_context_without(&mut terminal, CAROL)?;
    // A filter is literal input; Escape clears it, then leaves it before slash can refocus it.
    terminal.send(b"\x1b")?;
    wait_context(&mut terminal, CAROL)?;
    terminal.pump(Duration::from_millis(100))?;
    terminal.send(b"\x1b")?;
    terminal.pump(Duration::from_millis(100))?;
    terminal.send(b"/")?;
    terminal.paste(CAROL)?;
    wait_filtered_member(&mut terminal, CAROL)?;
    wait_context_without(&mut terminal, BOB)?;
    terminal.send(b"\x1c")?;
    terminal.wait("hiding context removes the full reader surface", |screen| {
        context_text(screen).is_empty() && !screen.contents().contains("Filter readers…")
    })?;
    terminal.send(b"\x1c")?;
    wait_context(&mut terminal, CAROL)?;
    wait_context_without(&mut terminal, BOB)?;
    terminal.resize(76, 24)?;
    wait_context(&mut terminal, CAROL)?;
    terminal.require(
        close_count(terminal.screen()) == 1,
        "narrow Readers must have one Close control",
    )?;
    terminal.resize(140, 60)?;
    wait_context(&mut terminal, CAROL)?;
    terminal.send(b"\x0c")?; // Ctrl+L: focus the retained page.
    terminal.send(b"\x1b")?;
    terminal.pump(Duration::from_millis(100))?;
    terminal.send(b"\x1b")?;
    terminal.pump(Duration::from_millis(100))?;
    terminal.send(b"b")?;
    wait_context(&mut terminal, BODY)?;
    wait_context(&mut terminal, "More details")?;
    activate(&mut terminal, "Reactions")?;
    wait_context(&mut terminal, "Reactions")?;
    wait_context(&mut terminal, BOB)?;
    wait_context(&mut terminal, CAROL)?;
    activate(&mut terminal, "Back · b")?;
    wait_context(&mut terminal, BODY)?;
    // Selection changes do not silently replace the explicitly inspected message.
    terminal.focus_messages()?;
    terminal.send(b"k")?;
    wait_context(&mut terminal, BODY)?;
    wait_context_without(&mut terminal, "Earlier neighbor must not retarget inspection")?;
    server.queue_room_timeline(
        ROOM,
        vec![edit(
            "$surface-edit",
            TARGET,
            5000,
            "Updated surface anchor BRAVO",
        )],
        false,
    )?;
    wait_context(&mut terminal, "Updated surface anchor BRAVO")?;
    wait_context(&mut terminal, "Edited")?;
    // Redacting the active replacement removes its edited flag; the target remains anchored.
    server.queue_room_timeline(
        ROOM,
        vec![redaction("$surface-edit-redaction", "$surface-edit", 6000)],
        false,
    )?;
    wait_context(&mut terminal, BODY)?;
    wait_context_without(&mut terminal, "Edited")?;
    terminal.send(b"\x0c")?;
    activate(&mut terminal, "Close")?;
    account_flow::wait_draft(&mut terminal, DRAFT)?;
    // Open reactions directly from the timeline: its parent is Members, not the prior inspector.
    terminal.focus_messages()?;
    terminal.send(b"Ga")?;
    wait_context(&mut terminal, "Reactions")?;
    activate(&mut terminal, "Back · b")?;
    wait_context(&mut terminal, "Members")?;
    finish(&mut terminal, &server)
}

#[test]
#[ignore = "prebuilt ode; full mixed gallery metadata, beyond-inline keyboard actions, stale chooser rejection and draft"]
fn received_mixed_gallery_details_include_every_item_and_reject_changed_targets() -> Result<()> {
    let fixture = Fixture::new()?;
    let gallery = event(
        TARGET,
        1000,
        json!({"msgtype":"dm.filament.gallery","body":"Received mixed gallery DELTA","itemtypes":[
            {"itemtype":"m.image","body":"first.png","url":"mxc://example.invalid/surface-image-one","info":{"mimetype":"image/png","size":1234,"w":24,"h":12}},
            {"itemtype":"m.file","body":"notes.txt","url":"mxc://example.invalid/surface-file","info":{"mimetype":"text/plain","size":42}},
            {"itemtype":"m.audio","body":"voice.ogg","url":"mxc://example.invalid/surface-audio","info":{"mimetype":"audio/ogg","size":256,"duration":4500}},
            {"itemtype":"m.video","body":"clip.mp4","url":"mxc://example.invalid/surface-video","info":{"mimetype":"video/mp4","size":512,"w":48,"h":24,"duration":12000}},
            {"itemtype":"org.example.unsupported","body":"UNTRUSTED_GALLERY_BODY_SHOULD_STAY_PRIVATE"},
            {"itemtype":"m.image","body":"sixth.png","url":"mxc://example.invalid/surface-image-six","info":{"mimetype":"image/png","size":4321,"w":24,"h":12}}
        ]}),
    );
    let server = server(
        vec![gallery],
        vec![],
        BTreeMap::from([
            ("surface-image-one".into(), Media {
                content_type: "image/png".into(),
                bytes: png([240, 40, 20, 255])?,
            }),
            ("surface-image-six".into(), Media {
                content_type: "image/png".into(),
                bytes: png([20, 100, 240, 255])?,
            }),
        ]),
    )?;
    let mut terminal =
        launch(&fixture, &server, "message-surfaces-gallery", "Received mixed gallery DELTA")?;
    inspect_latest(&mut terminal)?;
    wait_context(&mut terminal, "Attachments (6)")?;
    for (index, kind) in ["Image", "File", "Audio", "Video", "Other", "Image"].iter().enumerate() {
        wait_context(&mut terminal, &format!("Attachment {} · {kind}", index + 1))?;
    }
    for metadata in [
        "Type: text/plain",
        "Size: 42 bytes",
        "Dimensions: 48 × 24",
        "Duration: 12000 ms",
    ] {
        wait_context(&mut terminal, metadata)?;
    }
    terminal.require(
        !terminal.text().contains("UNTRUSTED_GALLERY_BODY_SHOULD_STAY_PRIVATE"),
        "unsupported gallery metadata exposed an arbitrary raw body",
    )?;
    terminal.resize(76, 20)?;
    wait_context(&mut terminal, "Attachments (6)")?;
    // Tab must scroll the compact surface far enough to reach the image beyond inline item four.
    activate(&mut terminal, "View image 6")?;
    terminal.wait_text("Esc close")?;
    terminal.wait_state(
        "the sixth attachment requests its own source, never the first item's source",
        |_| {
            server
                .snapshot()
                .media_requests
                .get("surface-image-six")
                .is_some_and(|requests| !requests.is_empty())
        },
    )?;
    terminal.send(b"\x1b")?;
    // Restoring the compact inspector can cover the composer's frame header; inspect
    // the preserved draft after returning to a wide layout where that frame is visible.
    terminal.resize(140, 60)?;
    account_flow::wait_draft(&mut terminal, DRAFT)?;
    terminal.focus_messages()?;
    palette(&mut terminal, "View image")?;
    terminal.wait_text("Gallery images")?;
    let requests_before = server.snapshot().media_requests;
    server.queue_room_timeline(
        ROOM,
        vec![redaction("$surface-gallery-redact", TARGET, 2000)],
        false,
    )?;
    // Visible reconciliation, rather than merely observing HTTP delivery, proves the
    // application processed the changed parent before a subsequent activation.
    terminal.wait_for(
        WAIT,
        "the current chooser is invalidated when its parent is removed",
        |screen| !screen.contents().contains("Gallery images"),
    )?;
    terminal.send(b"\r")?;
    terminal.pump(Duration::from_millis(200))?;
    terminal.require(
        !terminal.text().contains("Esc close"),
        "a removed gallery chooser reopened a cached stale viewer",
    )?;
    terminal.require(
        server.snapshot().media_requests == requests_before,
        "a removed gallery chooser fetched stale media",
    )?;
    terminal.send(b"\x1b")?;
    terminal.focus_messages()?;
    terminal.send(b"i")?;
    terminal.wait_for(
        WAIT,
        "redaction removes every old attachment from the anchored inspector",
        |screen| {
            let text = context_text(screen);
            !text.is_empty() && !text.contains("Attachment 6") && !text.contains("sixth.png")
        },
    )?;
    finish(&mut terminal, &server)
}

#[test]
#[ignore = "prebuilt ode; unsigned bundle-only versus loaded remote child counts, overlap/restart and stable root identity"]
fn received_thread_bundles_and_loaded_children_keep_truthful_counts() -> Result<()> {
    let fixture = Fixture::new()?;
    let mut root = text(TARGET, 1000, "Thread summary root ECHO");
    root["unsigned"] = json!({"m.relations":{"m.thread":{"count":37,
        "latest_event":thread("$bundle-latest-not-delivered", TARGET, 2000, "Bundle latest is not a loaded child"),
        "current_user_participated":false}}});
    let server = server(vec![root], vec![], BTreeMap::new())?;
    let mut terminal =
        launch(&fixture, &server, "message-surfaces-thread-count", "Thread summary root ECHO")?;
    inspect_latest(&mut terminal)?;
    wait_context(&mut terminal, "Thread summary root ECHO")?;
    terminal.require(
        !terminal.text().contains("37 replies") && !terminal.text().contains("37 loaded replies"),
        "a bundle-only summary invented a retained loaded total",
    )?;
    let one = thread("$surface-thread-one", TARGET, 3000, "Remote child one");
    let two = thread("$surface-thread-two", TARGET, 4000, "Remote child two");
    server.queue_room_timeline(ROOM, vec![one.clone()], false)?;
    terminal.wait_text_for(WAIT, "1 loaded replies")?;
    server.queue_room_timeline(ROOM, vec![one, two.clone()], false)?;
    terminal.wait_text_for(WAIT, "2 loaded replies")?;
    wait_context(&mut terminal, "Thread summary root ECHO")?;
    server.queue_room_timeline(ROOM, vec![two], false)?;
    // An unrelated main-timeline event proves the duplicate batch has been projected; its
    // presence does not imply thread membership and must not increase the root count.
    server.queue_room_timeline(
        ROOM,
        vec![text(
            "$surface-thread-fence",
            5000,
            "Thread projection fence FOXTROT",
        )],
        false,
    )?;
    terminal.wait_text_for(WAIT, "Thread projection fence FOXTROT")?;
    terminal.require(
        terminal.text().contains("2 loaded replies"),
        "overlapping relation delivery inflated loaded child count",
    )?;
    wait_context(&mut terminal, "Thread summary root ECHO")?;
    account_flow::wait_draft(&mut terminal, DRAFT)?;
    terminal.quit_cleanly()?;
    // Deliberately reset the fixture to a full bundle-only sync. App timeline persistence
    // is not this case's contract: a fresh window must report only its retained children.
    server.set_incremental_sync(false);
    let credentials = account_flow::Credentials::new(ALICE, "alice");
    let mut terminal = Terminal::spawn(
        &fixture,
        "message-surfaces-thread-restart",
        &["--profile", "alice"],
        140,
        60,
    )?;
    terminal.set_session_timeout(Duration::from_secs(120));
    account_flow::wait_text(&mut terminal, &server, &credentials, "Thread summary root ECHO")?;
    terminal.require(
        !terminal.text().contains("37 replies") && !terminal.text().contains("37 loaded replies"),
        "restart promoted a bundle hint into a loaded total",
    )?;
    // Drafts are session-only. This fresh process gets a fresh canary; the previous
    // process already proved its own draft survived every relation/count update.
    terminal.focus_composer()?;
    terminal.paste(DRAFT)?;
    account_flow::wait_draft(&mut terminal, DRAFT)?;
    terminal.require(
        server.snapshot().message_contents.is_empty(),
        "thread details submitted the draft",
    )?;
    terminal.quit_cleanly()
}

#[test]
#[ignore = "prebuilt ode; received emoji/custom-key participants, exact Matrix-ID filtering and live relation redaction"]
fn received_reaction_participants_follow_live_changes_and_identity() -> Result<()> {
    let fixture = Fixture::new()?;
    let server = server(
        vec![
            text(TARGET, 1000, BODY),
            reaction("$surface-bob-like", TARGET, BOB, "👍", 2000),
            reaction("$surface-carol-like", TARGET, CAROL, "👍", 3000),
            reaction(
                "$surface-dave-custom",
                TARGET,
                DAVE,
                "mxc://example.invalid/custom-reaction",
                4000,
            ),
        ],
        vec![],
        BTreeMap::new(),
    )?;
    let mut terminal = launch(&fixture, &server, "message-surfaces-reactions", BODY)?;
    inspect_latest(&mut terminal)?;
    activate(&mut terminal, "Reactions")?;
    wait_context(&mut terminal, BOB)?;
    wait_context(&mut terminal, CAROL)?;
    wait_context(&mut terminal, DAVE)?;
    filter(&mut terminal, "Filter reactions…", CAROL)?;
    wait_filtered_member(&mut terminal, CAROL)?;
    wait_context_without(&mut terminal, BOB)?;
    wait_context_without(&mut terminal, DAVE)?;
    terminal.resize(76, 22)?;
    wait_context(&mut terminal, CAROL)?;
    terminal.require(
        close_count(terminal.screen()) == 1,
        "narrow Reactions has duplicate Close controls",
    )?;
    server.queue_room_timeline(
        ROOM,
        vec![redaction(
            "$surface-carol-unreact",
            "$surface-carol-like",
            5000,
        )],
        false,
    )?;
    terminal.wait_for(
        WAIT,
        "redaction removes the participant while preserving its literal filter query",
        |screen| {
            let text = context_text(screen);
            text.contains("Reactions") && text.matches(CAROL).count() == 1
        },
    )?;
    terminal.send(b"\x1b")?;
    wait_context(&mut terminal, BOB)?;
    wait_context(&mut terminal, DAVE)?;
    terminal.pump(Duration::from_millis(100))?;
    terminal.send(b"\x1b")?;
    terminal.pump(Duration::from_millis(100))?;
    terminal.send(b"b")?;
    wait_context(&mut terminal, BODY)?;
    terminal.resize(140, 60)?;
    wait_context(&mut terminal, BODY)?;
    terminal.require(
        !server
            .snapshot()
            .requests
            .iter()
            .any(|request| request.path.contains("custom-reaction")),
        "textual custom-image reaction identity automatically fetched media",
    )?;
    terminal.require(
        !server.snapshot().requests.iter().any(|request| {
            request.method == "PUT" &&
                (request.path.contains("/send/m.reaction/") || request.path.contains("/redact/"))
        }),
        "participant inspection toggled an own reaction",
    )?;
    finish(&mut terminal, &server)
}
