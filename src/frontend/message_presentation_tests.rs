//! Grouping, literal Matrix content, and native links in the production timeline.
use chrono::NaiveDateTime;
use opentui::testing::TestApp;

use super::*;

fn message(id: &str, sender: &str, user: &str, time: &str, body: &str) -> MessageItem {
    MessageItem {
        id: Some(id.into()),
        sender: sender.into(),
        sender_id: user.into(),
        time: time.into(),
        body: body.into(),
        timestamp_ms: NaiveDateTime::parse_from_str(time, "%Y-%m-%d %H:%M")
            .ok()
            .map(|date| date.and_utc().timestamp_millis()),
        groupable: true,
        ..Default::default()
    }
}

fn setup(
    messages: Vec<MessageItem>,
    hyperlinks: bool,
) -> (TestApp, ClientUi, tokio::sync::mpsc::UnboundedReceiver<Intent>) {
    let app = if hyperlinks {
        TestApp::with_hyperlinks(110, 40)
    } else {
        TestApp::with_options(110, 40, appearance::options())
    };
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = ClientUi::build(&app, "@you:example.org", Some(tx.into()), false);
    ui.receive(
        &app,
        BackendEvent::Snapshot(Snapshot {
            rooms: vec![RoomItem {
                id: "!room:example.org".into(),
                name: "General".into(),
                ..Default::default()
            }],
            ..Default::default()
        }),
    );
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.view = ui.model.borrow().view.clone();
    snapshot.messages = messages;
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    app.render();
    (app, ui, rx)
}

#[test]
fn consecutive_known_messages_share_one_sender_header_and_compact_dated_metadata() {
    let (app, ui, _rx) = setup(
        vec![
            message("$one", "Alice Sender", "@alice:example.org", "2026-11-18 09:40", "First body"),
            message(
                "$two",
                "Alice Sender",
                "@alice:example.org",
                "2026-11-18 09:42",
                "Second body",
            ),
            message(
                "$three",
                "Bob Sender",
                "@bob:example.org",
                "2026-11-18 09:43",
                "Another sender",
            ),
        ],
        false,
    );
    let frame = app.render().text();
    assert_eq!(frame.matches("Alice Sender").count(), 1);
    assert_eq!(frame.matches("Bob Sender").count(), 1);
    assert_eq!(frame.matches("Nov 18, 2026").count(), 1);
    assert!(frame.contains("09:40") && frame.contains("09:42") && frame.contains("09:43"));
    assert!(!frame.contains("2026-11-18 09:40"));
    assert!(frame.contains("First body") && frame.contains("Second body"));
    assert_eq!(
        ui.timeline
            .children()
            .iter()
            .filter(|widget| widget.is_focusable())
            .count(),
        3,
        "every message keeps its own focusable card"
    );
}

#[test]
fn filtering_out_intervening_context_does_not_merge_sender_headers() {
    let (app, ui, _rx) = setup(
        vec![
            message(
                "$one",
                "Alice Sender",
                "@alice:example.org",
                "2026-11-18 09:40",
                "match first",
            ),
            message(
                "$two",
                "Bob Sender",
                "@bob:example.org",
                "2026-11-18 09:41",
                "hidden conversation",
            ),
            message(
                "$three",
                "Alice Sender",
                "@alice:example.org",
                "2026-11-18 09:42",
                "match last",
            ),
        ],
        false,
    );
    ui.search.set_value("match");
    ui.render_timeline(&app);
    let frame = app.render().text();
    assert_eq!(frame.matches("Alice Sender").count(), 2);
    assert!(!frame.contains("hidden conversation"));
    assert!(!frame.contains("Bob Sender"));
}

#[test]
fn matrix_plain_text_stays_literal_and_wrapped_web_addresses_keep_full_native_targets() {
    let url = "https://example.org/a/long/path/that/wraps/across/the/conversation/with?complete=query&another=value";
    let body = format!("**literal stars**\n# literal heading\n<b>literal HTML</b>\n{url}");
    let (app, _ui, _rx) = setup(
        vec![message(
            "$literal",
            "Alice Sender",
            "@alice:example.org",
            "2026-11-18 09:40",
            &body,
        )],
        true,
    );
    let frame = app.render();
    let text = frame.text();
    assert!(text.contains("**literal stars**"));
    assert!(text.contains("# literal heading"));
    assert!(text.contains("<b>literal HTML</b>"));
    let mut rows = std::collections::HashSet::new();
    for y in 0..frame.height {
        for x in 0..frame.width {
            if let Some(link) = app.session().link_id(x as i32, y as i32).unwrap() &&
                app.session().context().link_url(link).unwrap() == url
            {
                rows.insert(y);
            }
        }
    }
    assert!(
        rows.len() >= 2,
        "each wrapped line must retain the complete URL rather than a text fragment"
    );
}
