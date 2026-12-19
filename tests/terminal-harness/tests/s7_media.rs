//! Received S7 interactions through the compiled app, real fixture HTTP and native PTY.
//! Audio payloads here are deliberately corrupt: codec/output acceptance belongs to VM captures.
use std::collections::BTreeMap;
use std::time::Duration;

use anyhow::{Result, bail};
use ode_terminal_harness::matrix::Media;
use ode_terminal_harness::{Fixture, Terminal};
use serde_json::json;

#[path = "support/account_flow.rs"]
pub mod account_flow;
#[path = "support/message_surfaces.rs"]
#[allow(dead_code)] // Shared S6 fixtures expose additional operations used by their own cases.
mod surfaces;
use surfaces::*;

fn focus_action(terminal: &mut Terminal, label: &str) -> Result<()> {
    for _ in 0..100 {
        terminal.pump(Duration::from_millis(35))?;
        if terminal.text().contains(&format!("› {label}")) {
            return Ok(());
        }
        terminal.send(b"\t")?;
    }
    bail!("Declared S7 inspector action is not keyboard reachable: {label}")
}

#[test]
#[ignore = "prebuilt ode; received location OSC52 copy, invalid/unsupported live edits, wide/narrow and unsent draft"]
fn received_locations_copy_canonical_values_and_reject_invalid_edits() -> Result<()> {
    const ID: &str = "$s7-location";
    let fixture = Fixture::new()?;
    let server = server(
        vec![event(
            ID,
            1000,
            json!({
                "msgtype":"m.location","body":"Received S7 location ALPHA",
                "geo_uri":"geo:12.500,8.500,3.0;u=4.00"
            }),
        )],
        vec![],
        BTreeMap::new(),
    )?;
    let mut terminal =
        launch(&fixture, &server, "s7-received-location", "Received S7 location ALPHA")?;
    inspect_latest(&mut terminal)?;
    wait_context(&mut terminal, "Copy coordinates")?;
    wait_context(&mut terminal, "Open in OpenStreetMap")?;
    let checkpoint = terminal.output_checkpoint();
    activate(&mut terminal, "Copy coordinates")?;
    terminal
        .wait_state("received location copies validated canonical coordinates to OSC52", |t| {
            t.clipboard_matches_since("12.5, 8.5, 3", checkpoint)
        })?;
    terminal.resize(76, 26)?;
    // The control can be below the viewport; Tab must scroll it into view.
    let checkpoint = terminal.output_checkpoint();
    activate(&mut terminal, "Copy geo URI")?;
    terminal.wait_state("narrow received location copies canonical geo URI to OSC52", |t| {
        t.clipboard_matches_since("geo:12.5,8.5,3;u=4", checkpoint)
    })?;
    terminal.resize(140, 60)?;
    for (offset, uri, marker) in [
        (2000, "geo:91,0", "invalid coordinates"),
        (3000, "geo:12,8;crs=other", "unsupported coordinate"),
    ] {
        let content =
            json!({"msgtype":"m.location","body":"Received S7 location edited","geo_uri":uri});
        server.queue_room_timeline(
            ROOM,
            vec![event(
                &format!("$s7-location-edit-{offset}"),
                offset,
                json!({
                    "msgtype":"m.location","body":"* Received S7 location edited","geo_uri":uri,
                    "m.new_content":content,"m.relates_to":{"rel_type":"m.replace","event_id":ID}
                }),
            )],
            false,
        )?;
        terminal.wait_for(WAIT, "accepted location edit exposes its actual status", |screen| {
            context_text(screen)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .contains(marker)
        })?;
        terminal.require(
            !context_text(terminal.screen()).contains("Copy coordinates") &&
                !context_text(terminal.screen()).contains("Copy geo URI") &&
                !context_text(terminal.screen()).contains("Open in OpenStreetMap"),
            "invalid/unsupported received location retained actionable coordinate controls",
        )?;
    }
    terminal.require(
        server.snapshot().media_requests.values().all(Vec::is_empty),
        "rendering/copying a static location fetched Matrix media",
    )?;
    // Do not invoke the browser from a local PTY test; the real-VM matrix owns destination proof.
    terminal.resize(140, 60)?;
    activate(&mut terminal, "Close")?;
    finish(&mut terminal, &server)
}

#[test]
#[ignore = "prebuilt ode; six-item received gallery keyboard Play/Expand, authenticated exact source, parent Reply and draft"]
fn received_gallery_sixth_audio_keyboard_actions_keep_parent_and_draft() -> Result<()> {
    const ID: &str = "$s7-gallery-parent";
    const EARLIER: &str = "s7-earlier-audio";
    const SIXTH: &str = "s7-sixth-audio";
    for width in [140, 76] {
        let fixture = Fixture::new()?;
        // Corrupt input must fail decoder probing before any audio output device is opened.
        let invalid = b"not an audio container - synthetic S7 fixture".to_vec();
        let server = server(
            vec![event(
                ID,
                1000,
                json!({
                    "msgtype":"dm.filament.gallery","body":"Received S7 mixed gallery BRAVO","itemtypes":[
                        {"itemtype":"m.image","body":"one.png","url":"mxc://example.invalid/s7-image","info":{"mimetype":"image/png","w":24,"h":12}},
                        {"itemtype":"m.file","body":"two.txt","url":"mxc://example.invalid/s7-file","info":{"mimetype":"text/plain","size":4}},
                        {"itemtype":"m.audio","body":"third.wav","url":format!("mxc://example.invalid/{EARLIER}"),"info":{"mimetype":"audio/wav","size":invalid.len(),"duration":1000}},
                        {"itemtype":"m.video","body":"four.mp4","url":"mxc://example.invalid/s7-video","info":{"mimetype":"video/mp4","w":32,"h":16,"size":32}},
                        {"itemtype":"org.example.unsupported","body":"S7_UNKNOWN_BODY_MUST_NOT_RENDER"},
                        {"itemtype":"m.audio","body":"sixth.wav","url":format!("mxc://example.invalid/{SIXTH}"),"info":{"mimetype":"audio/wav","size":invalid.len(),"duration":4000}}
                    ]}
                ),
            )],
            vec![],
            BTreeMap::from([
                ("s7-image".into(), Media {
                    content_type: "image/png".into(),
                    bytes: png([20, 100, 240, 255])?,
                }),
                (EARLIER.into(), Media {
                    content_type: "audio/wav".into(),
                    bytes: invalid.clone(),
                }),
                (SIXTH.into(), Media { content_type: "audio/wav".into(), bytes: invalid }),
            ]),
        )?;
        let mut terminal = launch(
            &fixture,
            &server,
            &format!("s7-received-gallery-{width}"),
            "Received S7 mixed gallery BRAVO",
        )?;
        terminal.resize(width, 26)?;
        terminal.focus_messages()?;
        terminal.send(b"i")?;
        wait_context(&mut terminal, "Attachments (6)")?;
        terminal.require(
            !terminal.text().contains("S7_UNKNOWN_BODY_MUST_NOT_RENDER"),
            "unknown received gallery item exposed its arbitrary body",
        )?;
        terminal.require(
            server.snapshot().media_requests[EARLIER].is_empty() &&
                server.snapshot().media_requests[SIXTH].is_empty(),
            "receiving/inspecting gallery audio fetched it without Play",
        )?;
        // The unique Save control anchors the real ordered registry. Two reverse Tabs
        // reach that item's compact Play, rather than another identical Play label.
        focus_action(&mut terminal, "Save attachment 6")?;
        terminal.send(b"\x1b[Z\x1b[Z\r")?;
        terminal
            .wait_state("sixth gallery audio downloads its own authenticated source", |_| {
                server.snapshot().media_requests[SIXTH].as_slice() == [true]
            })?;
        terminal.require(
            server.snapshot().media_requests[EARLIER].is_empty(),
            "sixth audio action silently selected the earlier same-kind item",
        )?;
        terminal.wait_text_for(WAIT, "Retry")?;
        let requests = server.snapshot().media_requests;
        focus_action(&mut terminal, "Save attachment 6")?;
        terminal.send(b"\x1b[Z\r")?; // Expand is immediately before Save in this item's registry.
        terminal.wait_text_for(WAIT, "Collapse")?;
        terminal.require(
            server.snapshot().media_requests == requests,
            "Expand performed another media download",
        )?;
        terminal.send(b"\x1b")?;
        // Return retains the selected item's scroll position, so the top-level
        // Attachments heading need not still be inside the viewport.
        terminal.wait_text_for(WAIT, "sixth.wav")?;
        terminal.resize(140, 60)?;
        activate(&mut terminal, "Close")?;
        account_flow::wait_draft(&mut terminal, DRAFT)?;
        terminal.require(
            server.snapshot().message_contents.is_empty(),
            "gallery keyboard inspection sent the canary draft",
        )?;
        // Only after the preservation checks, deliberately send a synthetic Reply.
        terminal.focus_messages()?;
        terminal.send(b"r")?;
        terminal.focus_composer()?;
        terminal.paste(" Intentional S7 parent reply")?;
        terminal.send(b"\r")?;
        terminal.wait_state(
            "gallery Reply targets the real Matrix parent, never an ordinal",
            |_| {
                server
                    .snapshot()
                    .message_contents
                    .iter()
                    .any(|sent| sent.content["m.relates_to"]["m.in_reply_to"]["event_id"] == ID)
            },
        )?;
        terminal.quit_cleanly()?;
    }
    Ok(())
}
