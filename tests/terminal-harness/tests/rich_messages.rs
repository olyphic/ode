//! Received Matrix HTML and spoiler disclosure through the real SDK and terminal.
//! Synthetic data only; these cases never open an external link or send a message.
use std::collections::BTreeMap;
use std::time::Duration;

use anyhow::{Context, Result};
use ode_terminal_harness::matrix::{MatrixFixture, MatrixOptions, Room};
use ode_terminal_harness::{Fixture, SpawnOptions, Terminal};
use serde_json::{Value, json};

#[path = "support/account_flow.rs"]
pub mod account_flow;

const ALICE: &str = "@alice:example.invalid";
const BOB: &str = "@bob:example.invalid";
const ROOM: &str = "!rich:example.invalid";
const DRAFT: &str = "Keep this unsent rich message draft";
const WAIT: Duration = Duration::from_secs(35);
const HREF: &str = "https://destination.example.invalid/actual";
const SECRET_HREF: &str = "https://spoiler.example.invalid/secret";
const SECRET: &str = "SPOILER_SECRET_ALPHA";

fn event(id: &str, body: &str, html: Option<&str>) -> Value {
    let mut content = json!({"msgtype":"m.text","body":body});
    if let Some(html) = html {
        content["format"] = "org.matrix.custom.html".into();
        content["formatted_body"] = html.into();
    }
    json!({"type":"m.room.message","event_id":id,"sender":BOB,
        "origin_server_ts":1_700_000_000_000u64,"content":content})
}

fn server(events: Vec<Value>) -> Result<MatrixFixture> {
    let state = |kind: &str, key: &str, content: Value| {
        json!({"type":kind,"state_key":key,"event_id":format!("$rich-{kind}-{key}"),
            "sender":ALICE,"origin_server_ts":1_700_000_000_000u64,"content":content})
    };
    let server = MatrixFixture::start(MatrixOptions {
        rooms: BTreeMap::from([(ROOM.into(), Room {
            state: vec![
                state("m.room.create", "", json!({"creator":ALICE,"room_version":"10"})),
                state("m.room.name", "", json!({"name":"Rich laboratory"})),
                state("m.room.member", ALICE, json!({"membership":"join","displayname":"Alice"})),
                state("m.room.member", BOB, json!({"membership":"join","displayname":"Bob"})),
            ],
            timeline: events,
            ephemeral: vec![],
        })]),
        ..Default::default()
    })?;
    server.set_incremental_sync(true);
    Ok(server)
}

fn launch(fixture: &Fixture, server: &MatrixFixture, name: &str, marker: &str) -> Result<Terminal> {
    let mut terminal =
        Terminal::spawn_with_options(fixture, name, &["--login"], 140, 60, SpawnOptions {
            hyperlinks: true,
            ..Default::default()
        })?;
    terminal.set_session_timeout(Duration::from_secs(180));
    let credentials = account_flow::Credentials::new(ALICE, "alice");
    account_flow::prepare_sign_in(&mut terminal, server, &credentials)?;
    account_flow::wait_text(&mut terminal, server, &credentials, marker)?;
    terminal.focus_composer()?;
    terminal.paste(DRAFT)?;
    account_flow::wait_draft(&mut terminal, DRAFT)?;
    Ok(terminal)
}

fn finish(terminal: &mut Terminal, server: &MatrixFixture) -> Result<()> {
    account_flow::wait_draft(terminal, DRAFT)?;
    terminal.require(
        server.snapshot().message_contents.is_empty(),
        "rich disclosure must never send the draft",
    )?;
    terminal.quit_cleanly()
}

fn copy(terminal: &mut Terminal, expected: &str) -> Result<()> {
    let checkpoint = terminal.output_checkpoint();
    terminal.focus_messages()?;
    terminal.send(b"y")?;
    terminal.wait_state(
        "Copy emits the current visible projection, not a historical clipboard value",
        |terminal| terminal.clipboard_matches_since(expected, checkpoint),
    )
}

fn inspect_latest(terminal: &mut Terminal) -> Result<()> {
    terminal.focus_messages()?;
    terminal.send(b"i")?;
    terminal.wait_text("More details")?;
    terminal.wait_text("Reveal spoilers")
}

fn close_context(terminal: &mut Terminal) -> Result<()> {
    // The panel can remain anchored while chat owns focus. Close the intended surface,
    // rather than treating Escape from a timeline control as a global panel dismissal.
    if terminal.screen().size().1.get() >= 100 {
        terminal.send(b"\x0c")?;
    }
    terminal.send(b"\x1b")?;
    terminal.pump(Duration::from_millis(100))?; // Finish a standalone Escape before the next key.
    terminal.wait("the context surface closes before refocusing messages", |screen| {
        let text = screen.contents();
        !text.contains("More details") && !text.contains("Loaded messages only")
    })
}

fn context_lines(screen: &vt100::Screen) -> Vec<String> {
    let (rows, columns) = screen.size();
    for row in 0..rows.get() {
        let borders: Vec<u16> = (0..columns.get())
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
            if !header.trim().starts_with("Context ") {
                continue;
            }
            return (row..rows.get())
                .take_while(|row| {
                    [pair[0], pair[1]].into_iter().all(|column| {
                        screen.cell(*row, column).is_some_and(|cell| cell.contents() == "│")
                    })
                })
                .map(|row| line(row).trim().to_owned())
                .collect();
        }
    }
    Vec::new()
}

/// Duplicate timeline/panel action labels can occupy the same row. Find the actual
/// Context frame in terminal cells and click only inside that anchored surface.
fn click_context_action(terminal: &mut Terminal, label: &str) -> Result<()> {
    terminal.wait_text_for(WAIT, label)?;
    let screen = terminal.screen();
    let (rows, columns) = screen.size();
    let mut position = None;
    'frame: for row in 0..rows.get() {
        let borders: Vec<_> = (0..columns.get())
            .filter(|column| screen.cell(row, *column).is_some_and(|cell| cell.contents() == "│"))
            .collect();
        for pair in borders.windows(2) {
            let row_text = |row, left| {
                (left..pair[1])
                    .filter_map(|column| screen.cell(row, column))
                    .map(|cell| cell.contents())
                    .collect::<String>()
            };
            if !row_text(row, pair[0] + 1).trim().starts_with("Context ") {
                continue;
            }
            for body_row in row..rows.get() {
                if !pair.iter().all(|column| {
                    screen.cell(body_row, *column).is_some_and(|cell| cell.contents() == "│")
                }) {
                    break;
                }
                for column in pair[0] + 1..pair[1] {
                    if row_text(body_row, column).starts_with(label) {
                        position = Some((column, body_row));
                        break 'frame;
                    }
                }
            }
        }
    }
    let (column, row) = position.context("The declared rich action is not visible in Context")?;
    terminal.click_at(column, row)
}

fn copy_inspected_event_id(terminal: &mut Terminal, event: &str) -> Result<()> {
    // Technical metadata gained rows in S6. Tab must expose the real identity action
    // inside the compact scroll surface; a clipped text match is not a keyboard proof.
    for _ in 0..100 {
        terminal.pump(Duration::from_millis(35))?;
        if terminal.text().contains("› Copy event ID") {
            let checkpoint = terminal.output_checkpoint();
            terminal.send(b"\r")?;
            return terminal.wait_state(
                "fresh inspector Copy emits the exact current event identity",
                |terminal| terminal.clipboard_matches_since(event, checkpoint),
            );
        }
        terminal.send(b"\t")?;
    }
    anyhow::bail!("The current inspector's event identity was not keyboard reachable")
}

fn has_style(terminal: &Terminal, label: &str, attribute: fn(&vt100::Cell) -> bool) -> bool {
    terminal.locate_last(label).is_some_and(|(column, row)| {
        (0..label.len() as u16)
            .filter(|offset| !label.as_bytes()[usize::from(*offset)].is_ascii_whitespace())
            .all(|offset| terminal.screen().cell(row, column + offset).is_some_and(attribute))
    })
}

fn style_diagnostics(terminal: &Terminal, label: &str) -> Option<Vec<(bool, bool, bool)>> {
    terminal.locate_last(label).map(|(column, row)| {
        (0..label.len() as u16)
            .map(|offset| {
                terminal
                    .screen()
                    .cell(row, column + offset)
                    .map(|cell| (cell.bold(), cell.italic(), cell.underline()))
                    .unwrap_or_default()
            })
            .collect()
    })
}

fn find(terminal: &mut Terminal, query: &str, matched: bool) -> Result<()> {
    terminal.send(b"\x06")?;
    terminal.wait_text("Loaded messages only")?;
    terminal.send(b"\x15")?; // Finder intentionally retains its previous query; replace it.
    terminal.paste(query)?;
    terminal.wait_for(WAIT, "loaded search respects current spoiler disclosure", |screen| {
        let lines = context_lines(screen);
        let text = lines.join(" ").split_whitespace().collect::<Vec<_>>().join(" ");
        if !lines.iter().any(|line| line == query) {
            return false;
        }
        if matched {
            text.contains("Context preview") &&
                text.contains(&format!("Visible lead {SECRET}")) &&
                !text.contains("No loaded messages match.")
        } else {
            text.contains("No loaded messages match.")
        }
    })?;
    close_context(terminal)
}

#[test]
#[ignore = "prebuilt ode; actual received HTML, literal source, OSC8 destinations and genuine reply fallback"]
fn received_rich_styles_links_and_reply_fallback_preserve_literal_messages() -> Result<()> {
    let fixture = Fixture::new()?;
    let literal = "*literal Markdown* <b>literal HTML</b>";
    let mut reply = event(
        "$rich-reply",
        "> <@bob:example.invalid> fallback\n\nReply visible CHARLIE",
        Some(
            "<mx-reply><blockquote>FALLBACK_DUPLICATE_PRIVATE</blockquote></mx-reply><p>Reply visible CHARLIE</p>",
        ),
    );
    reply["content"]["m.relates_to"] = json!({"m.in_reply_to":{"event_id":"$rich-original"}});
    let server = server(vec![
        event("$rich-literal", literal, None),
        event(
            "$rich-styles",
            "PLAIN_SOURCE_MUST_NOT_RENDER",
            Some(
                "<p><strong>Bold ALPHA</strong> <em>Italic BRAVO</em> <u>Underline</u> <del>Strike</del></p><pre><code>let x = 1;</code></pre><ul><li>List item</li></ul><blockquote>Quote Unicode café 雪</blockquote>",
            ),
        ),
        event(
            "$rich-links",
            "PLAIN_LINK_FALLBACK",
            Some(
                "<p><a href=\"https://destination.example.invalid/actual\">https://label.example.invalid/decoy</a> <a href=\"javascript:alert(1)\">https://blocked-label.example.invalid/</a></p>",
            ),
        ),
        event("$rich-original", "Original reference ALPHA", None),
        reply,
    ])?;
    let mut terminal = launch(&fixture, &server, "received-rich", "Reply visible CHARLIE")?;
    for marker in [
        literal,
        "Bold ALPHA",
        "Italic BRAVO",
        "let x = 1;",
        "List item",
        "Quote Unicode café 雪",
    ] {
        terminal.wait_text(marker)?;
    }
    let style_result = terminal.wait_state(
        "received HTML paints native bold, italic and underline cell attributes",
        |terminal| {
            has_style(terminal, "Bold ALPHA", vt100::Cell::bold) &&
                has_style(terminal, "Italic BRAVO", vt100::Cell::italic) &&
                has_style(terminal, "Underline", vt100::Cell::underline)
        },
    );
    if let Err(error) = style_result {
        let diagnostics = ["Bold ALPHA", "Italic BRAVO", "Underline"]
            .map(|label| (label, style_diagnostics(&terminal, label)));
        return Err(error.context(format!(
            "synthetic label cell (bold, italic, underline) flags: {diagnostics:?}"
        )));
    }
    terminal
        .wait_state("the terminal links the actual safe destination", |terminal| {
            terminal.osc8_matches(HREF)
        })
        .with_context(|| {
            format!("Synthetic hyperlink observation: {:?}", terminal.hyperlink_observation(HREF))
        })?;
    terminal.require(
        !terminal.osc8_matches("https://label.example.invalid/decoy") &&
            !terminal.osc8_matches("https://blocked-label.example.invalid/") &&
            !terminal.osc8_matches("javascript:alert(1)") &&
            !terminal.text().contains("PLAIN_SOURCE_MUST_NOT_RENDER") &&
            !terminal.text().contains("FALLBACK_DUPLICATE_PRIVATE"),
        "labels, rejected anchors, plain fallback and protocol reply HTML must not leak into display/link destinations",
    )?;
    terminal.focus_messages()?;
    terminal.send(b"i")?;
    terminal.wait_text("More details")?;
    terminal.click("More details")?;
    terminal.wait_text("$rich-reply")?;
    close_context(&mut terminal)?;
    finish(&mut terminal, &server)
}

#[test]
#[ignore = "prebuilt ode; spoiler Copy/search, explicit Reveal/Hide, revision reset and redaction"]
fn spoiler_disclosure_copy_search_and_revision_changes_preserve_the_draft() -> Result<()> {
    let fixture = Fixture::new()?;
    let html =
        format!("Visible lead <span data-mx-spoiler><a href=\"{SECRET_HREF}\">{SECRET}</a></span>");
    let server = server(vec![event(
        "$rich-spoiler",
        "UNTRUSTED_PLAIN_SECRET",
        Some(&html),
    )])?;
    let mut terminal = launch(&fixture, &server, "received-spoiler", "[Spoiler]")?;
    terminal.require(
        !terminal.text().contains(SECRET) && !terminal.osc8_matches(SECRET_HREF),
        "concealed spoiler text and href must not be painted",
    )?;
    copy(&mut terminal, "Visible lead [Spoiler]")?;
    find(&mut terminal, SECRET, false)?;
    inspect_latest(&mut terminal)?;
    click_context_action(&mut terminal, "Reveal spoilers")?;
    terminal.wait_text(SECRET)?;
    terminal.wait_text("Hide spoilers")?;
    server.queue_room_timeline(
        ROOM,
        vec![json!({"type":"m.reaction","event_id":"$rich-reaction",
        "sender":ALICE,"origin_server_ts":1_700_000_000_500u64,"content":{
            "m.relates_to":{"rel_type":"m.annotation","event_id":"$rich-spoiler","key":"👍"}
        }})],
        false,
    )?;
    terminal.wait_text("👍")?;
    terminal.require(
        terminal.text().contains(SECRET) && terminal.text().contains("Hide spoilers"),
        "a reaction-only update must preserve the current reveal grant",
    )?;
    close_context(&mut terminal)?;
    copy(&mut terminal, &format!("Visible lead {SECRET}"))?;
    find(&mut terminal, SECRET, true)?;
    terminal.focus_messages()?;
    terminal.send(b"i")?;
    terminal.wait_text("More details")?;
    terminal.wait_text("Hide spoilers")?;
    let hidden_checkpoint = terminal.output_checkpoint();
    click_context_action(&mut terminal, "Hide spoilers")?;
    terminal.wait_text("Reveal spoilers")?;
    terminal.require(
        !terminal.text().contains(SECRET),
        "Hide must scrub active inspector and timeline",
    )?;
    close_context(&mut terminal)?;
    copy(&mut terminal, "Visible lead [Spoiler]")?;
    find(&mut terminal, SECRET, false)?;
    terminal.require(
        !terminal.osc8_matches_since(SECRET_HREF, hidden_checkpoint),
        "Hide must not re-emit the concealed OSC8 destination",
    )?;
    inspect_latest(&mut terminal)?;
    click_context_action(&mut terminal, "Reveal spoilers")?;
    terminal.wait_text(SECRET)?;
    let changed_html = html.replace(SECRET_HREF, "https://spoiler.example.invalid/revised");
    let mut edit = event("$rich-href-edit", "* UNTRUSTED_PLAIN_SECRET", None);
    edit["content"]["m.new_content"] =
        event("$unused", "UNTRUSTED_PLAIN_SECRET", Some(&changed_html))["content"].clone();
    edit["content"]["m.relates_to"] = json!({"rel_type":"m.replace","event_id":"$rich-spoiler"});
    server.queue_room_timeline(ROOM, vec![edit], false)?;
    terminal.wait_for(
        WAIT,
        "href-only revision resets the existing disclosure grant",
        |screen| {
            let text = screen.contents();
            text.contains("Reveal spoilers") && !text.contains(SECRET)
        },
    )?;
    close_context(&mut terminal)?;
    copy(&mut terminal, "Visible lead [Spoiler]")?;
    inspect_latest(&mut terminal)?;
    let mut redaction = json!({"type":"m.room.redaction","event_id":"$rich-redaction","sender":BOB,
        "origin_server_ts":1_700_000_001_000u64,"redacts":"$rich-spoiler","content":{}});
    redaction["redacts"] = "$rich-spoiler".into();
    server.queue_room_timeline(ROOM, vec![redaction], false)?;
    terminal.wait_for(WAIT, "redaction clears rich text and disclosure controls", |screen| {
        let text = screen.contents();
        text.contains("[Redacted]") &&
            !text.contains(SECRET) &&
            !text.contains("Reveal spoilers") &&
            !text.contains("Hide spoilers")
    })?;
    close_context(&mut terminal)?;
    finish(&mut terminal, &server)
}

#[test]
#[ignore = "prebuilt ode; bounded received HTML, media filename/caption semantics and inert inline images"]
fn bounded_html_and_media_captions_do_not_leak_or_fetch_inline_images() -> Result<()> {
    let fixture = Fixture::new()?;
    let private = "BOUND_PRIVATE_FALLBACK";
    let oversized = format!("<p>{}</p>", "x".repeat(65_536));
    let dense = format!("{}BOUND_DENSE_PRIVATE", "<br>".repeat(4_097));
    let deep = format!("{}BOUND_DEEP_PRIVATE{}", "<div>".repeat(70), "</div>".repeat(70));
    let mut file =
        event("$rich-caption", "CAPTION_PLAIN_LEAK", Some("<b>Visible file caption</b>"));
    file["content"]["msgtype"] = "m.file".into();
    file["content"]["filename"] = "report.txt".into();
    file["content"]["url"] = "mxc://example.invalid/report".into();
    let mut no_caption =
        event("$rich-no-caption", "literal-file.txt", Some("<b>NOT_A_CAPTION_PRIVATE</b>"));
    no_caption["content"]["msgtype"] = "m.file".into();
    no_caption["content"]["url"] = "mxc://example.invalid/literal-file".into();
    let mut same_name =
        event("$rich-same-name", "same-name.txt", Some("<b>SAME_NAME_NOT_CAPTION_PRIVATE</b>"));
    same_name["content"]["msgtype"] = "m.file".into();
    same_name["content"]["filename"] = "same-name.txt".into();
    same_name["content"]["url"] = "mxc://example.invalid/same-name".into();
    let server = server(vec![
        event("$rich-oversized", private, Some(&oversized)),
        event("$rich-dense", private, Some(&dense)),
        event("$rich-deep", private, Some(&deep)),
        event(
            "$rich-inline-image",
            "INLINE_PLAIN_FALLBACK",
            Some(
                "Before inline image <img src=\"mxc://example.invalid/inline-private-image\" alt=\"INLINE_ALT_PRIVATE\"> After inline image",
            ),
        ),
        file,
        no_caption,
        same_name,
        event("$rich-bound-tail", "Rich budget READY", None),
    ])?;
    let mut terminal = launch(&fixture, &server, "received-rich-bounds", "Rich budget READY")?;
    terminal.wait_for(
        WAIT,
        "over-budget received content becomes controlled fallback cards",
        |screen| screen.contents().matches("[Formatted message]").count() >= 3,
    )?;
    for marker in [
        "Visible file caption",
        "report.txt",
        "literal-file.txt",
        "same-name.txt",
        "Before inline image",
        "After inline image",
    ] {
        terminal.wait_text(marker)?;
    }
    terminal.require(
        ![
            private,
            "BOUND_DENSE_PRIVATE",
            "BOUND_DEEP_PRIVATE",
            "CAPTION_PLAIN_LEAK",
            "NOT_A_CAPTION_PRIVATE",
            "SAME_NAME_NOT_CAPTION_PRIVATE",
            "INLINE_PLAIN_FALLBACK",
        ]
        .iter()
        .any(|marker| terminal.text().contains(marker)),
        "bounded HTML and filename-only media must not expose untrusted plain/HTML fallbacks",
    )?;
    terminal.pump(Duration::from_millis(400))?;
    terminal.require(
        !server.snapshot().requests.iter().any(|request| request.path.contains("inline-private-image")),
        "received HTML img tags must not request inline media, even if the endpoint would return 404",
    )?;
    terminal.resize(76, 32)?;
    terminal.focus_messages()?;
    terminal.send(b"i")?;
    terminal.wait_text("More details")?;
    terminal.click("More details")?;
    copy_inspected_event_id(&mut terminal, "$rich-bound-tail")?;
    close_context(&mut terminal)?;
    finish(&mut terminal, &server)
}
