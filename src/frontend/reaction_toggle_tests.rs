//! Existing reaction chips and participant details through actual native widgets.
use opentui::input::{MouseButton, MouseEventKind};
use opentui::native::Capture;
use opentui::testing::TestApp;

use super::*;

const ROOM: &str = "!reactions:example.org";
const EVENT: &str = "$reaction-target";
const DRAFT: &str = "Keep my reaction inspection draft";
const ME: &str = "@you:example.org";

fn view() -> ViewKey {
    ViewKey { room: ROOM.into(), thread: None }
}
fn person(user: &str, name: &str) -> MemberItem {
    MemberItem {
        user_id: user.into(),
        display_name: name.into(),
        ..Default::default()
    }
}
fn message(id: &str) -> MessageItem {
    MessageItem {
        id: Some(id.into()),
        sender: "Alice".into(),
        sender_id: "@alice:example.org".into(),
        body: format!("Message {id}"),
        reactions: vec![("👍".into(), 1), ("❤️".into(), 1)],
        reaction_details: vec![
            ReactionItem {
                emoji: "👍".into(),
                count: 1,
                own: false,
                users: vec![person("@alice:example.org", "Alice")],
            },
            ReactionItem {
                emoji: "❤️".into(),
                count: 1,
                own: false,
                users: vec![person("@bob:example.org", "Bob")],
            },
        ],
        ..Default::default()
    }
}
fn show(ui: &ClientUi, app: &App, messages: Vec<MessageItem>) {
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.view = Some(view());
    snapshot.messages = messages;
    ui.receive(app, BackendEvent::Snapshot(snapshot));
}
fn setup() -> (TestApp, ClientUi, tokio::sync::mpsc::UnboundedReceiver<Intent>) {
    let app = TestApp::with_options(110, 40, appearance::options());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = ClientUi::build(&app, ME, Some(tx.into()), false);
    ui.receive(
        &app,
        BackendEvent::Snapshot(Snapshot {
            rooms: vec![RoomItem {
                id: ROOM.into(),
                name: "Reaction room".into(),
                ..Default::default()
            }],
            member_suggestions: vec![
                person(ME, "You"),
                person("@alice:example.org", "Alice"),
                person("@bob:example.org", "Bob"),
            ],
            ..Default::default()
        }),
    );
    ui.select_view(&app, view());
    show(&ui, &app, vec![message(EVENT)]);
    app.type_text(DRAFT);
    while rx.try_recv().is_ok() {}
    app.render();
    (app, ui, rx)
}
fn find(frame: &Capture, text: &str) -> (u16, u16) {
    for y in 0..frame.height {
        for x in 0..frame.width {
            let mut candidate = String::new();
            for column in x..frame.width {
                candidate.push_str(&frame.cell(column, y).unwrap().symbol);
                if candidate == text {
                    return (x as u16, y as u16);
                }
                if !text.starts_with(&candidate) {
                    break;
                }
            }
        }
    }
    panic!("{text:?} absent from:\n{}", frame.text());
}
fn toggles(
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<Intent>,
) -> Vec<(ViewKey, String, String)> {
    std::iter::from_fn(|| rx.try_recv().ok())
        .filter_map(|intent| {
            match intent {
                Intent::ToggleReaction { view, event, emoji } => Some((view, event, emoji)),
                Intent::Send { .. } => {
                    panic!("reaction controls must not send the conversation draft")
                },
                _ => None,
            }
        })
        .collect()
}
fn expected() -> Vec<(ViewKey, String, String)> {
    vec![(view(), EVENT.into(), "👍".into())]
}
fn ack(ui: &ClientUi, app: &App, result: Result<bool, String>) {
    ui.receive(app, BackendEvent::ReactionToggled {
        view: view(),
        event: EVENT.into(),
        emoji: "👍".into(),
        result,
    });
}
fn detail(ui: &ClientUi, emoji: &str) -> ReactionItem {
    ui.model
        .borrow()
        .snapshot
        .messages
        .iter()
        .find(|item| item.id.as_deref() == Some(EVENT))
        .unwrap()
        .reaction_details
        .iter()
        .find(|item| item.emoji == emoji)
        .unwrap()
        .clone()
}
fn focus_chip(app: &TestApp, emoji: &str) {
    let (x, y) = find(&app.render(), emoji);
    for _ in 0..80 {
        if let Some(focused) = app.focused() {
            let rect = focused.rect();
            if rect.height == 1.0 &&
                rect.screen_y == f64::from(y) &&
                f64::from(x) >= rect.screen_x &&
                f64::from(x) < rect.screen_x + f64::from(rect.width)
            {
                return;
            }
        }
        app.press("tab");
    }
    panic!("Tab could not reach the reaction chip");
}

#[test]
fn native_chip_click_adds_then_removes_only_my_reaction_and_acks_update_its_style() {
    let (app, ui, mut rx) = setup();
    let before = app.render();
    let (x, y) = find(&before, "👍 1");
    let unselected = before.cell(x as u32, y as u32).unwrap().bg;
    app.click(x, y);
    assert_eq!(toggles(&mut rx), expected());
    ack(&ui, &app, Ok(true));
    let added = detail(&ui, "👍");
    assert!(added.own);
    assert_eq!(added.count, 2);
    assert!(added.users.iter().any(|user| user.user_id == ME));
    assert!(added.users.iter().any(|user| user.user_id == "@alice:example.org"));
    let frame = app.render();
    let (x, y) = find(&frame, "👍 2");
    assert_ne!(
        frame.cell(x as u32, y as u32).unwrap().bg,
        unselected,
        "my reaction must look selected"
    );
    app.click(x, y);
    assert_eq!(toggles(&mut rx), expected());
    ack(&ui, &app, Ok(false));
    let removed = detail(&ui, "👍");
    assert!(!removed.own);
    assert_eq!(removed.count, 1);
    assert_eq!(removed.users, [person("@alice:example.org", "Alice")]);
    assert_eq!(detail(&ui, "❤️").users, [person("@bob:example.org", "Bob")]);
    assert_eq!(ui.composer.text(), DRAFT);
}

#[test]
fn pending_toggle_is_deduplicated_and_failure_allows_retry_without_exposing_server_diagnostics() {
    let (app, ui, mut rx) = setup();
    let (x, y) = find(&app.render(), "👍 1");
    app.click(x, y);
    let (x, y) = find(&app.render(), "👍 1");
    app.click(x, y);
    assert_eq!(toggles(&mut rx), expected());
    assert_eq!(ui.model.borrow().pending_reactions.len(), 1);
    ack(&ui, &app, Err("PrivateServerDiagnostic access_token=must-not-be-visible".into()));
    assert!(ui.model.borrow().pending_reactions.is_empty());
    let frame = app.render();
    assert!(!frame.text().contains("PrivateServerDiagnostic"));
    assert!(!frame.text().contains("must-not-be-visible"));
    assert!(!detail(&ui, "👍").own);
    let (x, y) = find(&frame, "👍 1");
    app.click(x, y);
    assert_eq!(toggles(&mut rx), expected());
    assert_eq!(ui.composer.text(), DRAFT);
}

#[test]
fn tab_and_enter_toggle_a_chip_while_alt_enter_shows_its_participants_without_toggling() {
    let (app, ui, mut rx) = setup();
    focus_chip(&app, "👍 1");
    app.press("enter");
    assert_eq!(toggles(&mut rx), expected());
    ack(&ui, &app, Ok(true));
    focus_chip(&app, "👍 2");
    app.press("alt+enter");
    assert!(ui.model.borrow().read_by_in_panel && ui.model.borrow().details_open);
    let text = app.render().text();
    assert!(text.contains("Alice") && text.contains("@alice:example.org"));
    assert!(text.contains(ME));
    assert!(!text.contains("@bob:example.org"), "filtered details should show this emoji only");
    assert!(toggles(&mut rx).is_empty());
    app.press("tab");
    app.press("escape");
    assert!(ui.model.borrow().dialog.is_none());
    assert_eq!(ui.composer.text(), DRAFT);
}

#[test]
fn selected_message_opens_participants_with_plain_and_modified_keys_without_sending() {
    let (app, ui, mut rx) = setup();
    for key in ["a", "alt+enter"] {
        app.press("ctrl+k");
        app.press(key);
        assert!(ui.model.borrow().read_by_in_panel && ui.model.borrow().details_open);
        let text = app.render().text();
        assert!(text.contains("@alice:example.org") && text.contains("@bob:example.org"));
        app.press("escape");
        app.press("escape");
        assert!(!ui.model.borrow().details_open);
        assert_eq!(ui.composer.text(), DRAFT);
        assert!(toggles(&mut rx).is_empty());
    }
    app.press("ctrl+j");
    app.type_text("a");
    assert_eq!(ui.composer.text(), format!("{DRAFT}a"));
    assert!(ui.model.borrow().dialog.is_none());
}

#[test]
fn hover_names_reactors_and_right_click_opens_read_only_details() {
    let (app, ui, mut rx) = setup();
    let (x, y) = find(&app.render(), "👍 1");
    app.hover(x, y);
    assert!(ui.status.text().contains("Alice"));
    assert!(!ui.status.text().contains("to see people"));
    app.mouse(MouseEventKind::Down(MouseButton::Right), x, y);
    app.mouse(MouseEventKind::Up(MouseButton::Right), x, y);
    assert!(ui.model.borrow().read_by_in_panel && ui.model.borrow().details_open);
    assert!(app.render().text().contains("@alice:example.org"));
    app.press("enter");
    assert!(toggles(&mut rx).is_empty(), "participant lists are read-only");
    if ui.model.borrow().dialog.is_some() {
        app.press("escape");
    }
    assert_eq!(ui.composer.text(), DRAFT);
}

#[test]
fn who_reacted_message_action_shows_all_emoji_groups_and_preserves_the_draft() {
    let (app, ui, mut rx) = setup();
    let (x, y) = find(&app.render(), &format!("Message {EVENT}"));
    app.click(x, y);
    let (x, y) = find(&app.render(), "More");
    app.click(x, y);
    let (x, y) = find(&app.render(), "Who reacted");
    app.click(x, y);
    assert!(ui.model.borrow().read_by_in_panel && ui.model.borrow().details_open);
    let text = app.render().text();
    assert!(text.contains("@alice:example.org") && text.contains("@bob:example.org"));
    app.press("escape");
    assert!(toggles(&mut rx).is_empty());
    assert_eq!(ui.composer.text(), DRAFT);
}

#[test]
fn reaction_acknowledgements_follow_event_ids_after_history_shifts_and_ignore_removed_targets() {
    let (app, ui, mut rx) = setup();
    ui.toggle_reaction(&app, &view(), EVENT, "👍");
    assert_eq!(toggles(&mut rx), expected());
    show(&ui, &app, vec![message("$inserted"), message(EVENT)]);
    ack(&ui, &app, Ok(true));
    assert!(detail(&ui, "👍").own);
    assert!(!ui.model.borrow().snapshot.messages[0].reaction_details[0].own);
    ui.toggle_reaction(&app, &view(), EVENT, "👍");
    assert_eq!(toggles(&mut rx), expected());
    show(&ui, &app, vec![message("$replacement")]);
    ack(&ui, &app, Ok(false));
    assert!(!ui.model.borrow().snapshot.messages[0].reaction_details[0].own);
    assert!(ui.model.borrow().pending_reactions.is_empty());
    assert_eq!(ui.composer.text(), DRAFT);
}
