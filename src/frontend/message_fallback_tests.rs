//! User-facing fallback labels, progressive technical details and capability-safe actions.
use opentui::testing::TestApp;

use super::*;

const ROOM: &str = "!fallbacks:example.org";
const EVENT: &str = "$fallback";
const DRAFT: &str = "Keep this fallback inspection draft";
const EVENT_TYPE: &str = "com.example.technical.event";
const MESSAGE_TYPE: &str = "com.example.technical.message";

fn view() -> ViewKey {
    ViewKey { room: ROOM.into(), thread: None }
}

fn fallback(kind: ContentNoticeKind, text: &str) -> MessageItem {
    MessageItem {
        id: Some(EVENT.into()),
        sender: "Bob".into(),
        sender_id: "@bob:example.org".into(),
        body: text.into(),
        own: true,
        can_edit: true,
        groupable: true,
        has_attachment: true,
        time: "2026-11-22 11:00".into(),
        timestamp_ms: Some(1_795_396_800_000),
        content_notice: Some(ContentNotice {
            kind,
            event_type: EVENT_TYPE.into(),
            message_type: Some(MESSAGE_TYPE.into()),
        }),
        capabilities: Some(MessageCapabilities::default()),
        ..Default::default()
    }
}

fn setup(
    width: u16,
    message: MessageItem,
) -> (TestApp, ClientUi, tokio::sync::mpsc::UnboundedReceiver<Intent>) {
    let app = TestApp::with_options(width, 36, appearance::options());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = ClientUi::build(&app, "@you:example.org", Some(tx.into()), false);
    ui.receive(
        &app,
        BackendEvent::Snapshot(Snapshot {
            rooms: vec![RoomItem {
                id: ROOM.into(),
                name: "Fallback room".into(),
                ..Default::default()
            }],
            ..Default::default()
        }),
    );
    show(&app, &ui, message);
    app.type_text(DRAFT);
    app.render();
    while rx.try_recv().is_ok() {}
    (app, ui, rx)
}

fn show(app: &App, ui: &ClientUi, message: MessageItem) {
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.view = Some(view());
    snapshot.messages = vec![message];
    ui.receive(app, BackendEvent::Snapshot(snapshot));
}

fn area_text(app: &TestApp, widget: &impl Widget) -> String {
    let frame = app.render();
    let rect = widget.rect();
    let mut text = String::new();
    for y in rect.screen_y.max(0.0) as u32..
        ((rect.screen_y + f64::from(rect.height)).max(0.0) as u32).min(frame.height)
    {
        for x in rect.screen_x.max(0.0) as u32..
            ((rect.screen_x + f64::from(rect.width)).max(0.0) as u32).min(frame.width)
        {
            if let Some(cell) = frame.cell(x, y) {
                text.push_str(&cell.symbol);
            }
        }
        text.push('\n');
    }
    text
}

fn click_text(app: &TestApp, label: &str) {
    let frame = app.render();
    let expected: Vec<_> = label.chars().collect();
    for y in 0..frame.height {
        let row: Vec<_> = frame.row(y).chars().collect();
        if let Some(x) = row.windows(expected.len()).position(|window| window == expected) {
            app.click(x as u16, y as u16);
            return;
        }
    }
    panic!("missing control {label:?}: {}", frame.text());
}

#[test]
fn empty_or_repeated_controlled_fallback_has_one_label_and_no_fake_copy_or_server_actions() {
    for text in ["", " \n\t", "Unsupported message"] {
        let message = fallback(ContentNoticeKind::Unsupported, text);
        let (app, ui, mut rx) = setup(76, message.clone());
        let timeline = area_text(&app, &ui.timeline);
        assert_eq!(timeline.matches("Unsupported message").count(), 1);
        assert!(!timeline.contains(EVENT_TYPE));
        assert!(!timeline.contains(MESSAGE_TYPE));
        let actions = message_interaction::actions(&message);
        assert!(!actions.contains(&message_interaction::Action::Copy));
        for forbidden in [
            message_interaction::Action::Reply,
            message_interaction::Action::React,
            message_interaction::Action::Thread,
            message_interaction::Action::Edit,
            message_interaction::Action::Download,
        ] {
            assert!(!actions.contains(&forbidden));
        }
        assert!(actions.contains(&message_interaction::Action::Inspect));
        let commands = commands::commands(commands::Context {
            view: Some(&view()),
            selected: Some(&message),
            ..Default::default()
        });
        assert!(!commands.iter().any(|command| command.action == Action::React));
        app.press("ctrl+k");
        assert_eq!(
            ui.message_actions.children().len(),
            1,
            "only More belongs on the selected strip"
        );
        let target = message_interaction::Target {
            view: view(),
            event: EVENT.into(),
            transaction_id: None,
        };
        ui.execute_message_action(&app, &target, message_interaction::Action::Reply);
        ui.execute_message_action(&app, &target, message_interaction::Action::Download);
        ui.execute_message_action(&app, &target, message_interaction::Action::Copy);
        assert!(
            !std::iter::from_fn(|| rx.try_recv().ok())
                .any(|intent| matches!(intent, Intent::Send { .. } | Intent::Download { .. }))
        );
        assert_eq!(ui.composer.text(), DRAFT);
    }
}

#[test]
fn readable_fallback_is_preserved_and_technical_identifiers_require_explicit_details() {
    let message =
        fallback(ContentNoticeKind::Unsupported, "A readable fallback supplied by the sender");
    let (app, ui, _rx) = setup(120, message.clone());
    let timeline = area_text(&app, &ui.timeline);
    assert!(timeline.contains("Unsupported message"));
    assert!(timeline.contains("A readable fallback supplied by the sender"));
    assert!(message_interaction::actions(&message).contains(&message_interaction::Action::Copy));
    app.press("ctrl+k");
    app.press("i");
    let panel = area_text(&app, &ui.details_body);
    let readable = panel.split_whitespace().collect::<Vec<_>>().join(" ");
    assert!(readable.contains("This message uses a format ode cannot display yet."));
    assert!(readable.contains("A readable fallback supplied by the sender"));
    assert!(!panel.contains(EVENT_TYPE));
    assert!(!panel.contains(MESSAGE_TYPE));
    click_text(&app, "More details");
    let panel = area_text(&app, &ui.details_body);
    assert!(panel.contains("Event type:"));
    assert!(panel.contains("Message type:"));
    // Long identifiers can wrap; joined cells must still contain every identifier character.
    let compact: String = panel.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains(EVENT_TYPE));
    assert!(compact.contains(MESSAGE_TYPE));
    assert_eq!(ui.composer.text(), DRAFT);
}

#[test]
fn invalid_message_has_a_quiet_narrow_explanation_and_preserves_draft_and_escape_behavior() {
    let (app, ui, _rx) = setup(76, fallback(ContentNoticeKind::Invalid, ""));
    assert_eq!(area_text(&app, &ui.timeline).matches("Message could not be read").count(), 1);
    app.press("ctrl+k");
    app.press("i");
    assert_eq!(ui.model.borrow().dialog, Some(Dialog::MessageDetails));
    let body = area_text(&app, &ui.modal_body);
    assert!(body.contains("The message data could not be read."));
    assert!(!body.contains(EVENT_TYPE));
    assert!(!body.contains(MESSAGE_TYPE));
    app.press("escape");
    assert!(ui.model.borrow().dialog.is_none());
    assert_eq!(ui.focused_message_target(&app).unwrap().event, EVENT);
    assert_eq!(ui.composer.text(), DRAFT);
}

#[test]
fn redaction_clears_readable_fallback_notice_and_expanded_technical_details() {
    let (app, ui, _rx) =
        setup(120, fallback(ContentNoticeKind::Unsupported, "Private fallback before redaction"));
    app.press("ctrl+k");
    app.press("i");
    click_text(&app, "More details");
    let mut removed = fallback(ContentNoticeKind::Unsupported, "[Redacted]");
    removed.content_notice = None;
    removed.can_edit = false;
    removed.has_attachment = false;
    show(&app, &ui, removed);
    let screen = app.render().text();
    assert!(!screen.contains("Private fallback before redaction"));
    assert!(!screen.contains("Unsupported message"));
    assert!(!screen.contains(EVENT_TYPE));
    assert!(!screen.contains(MESSAGE_TYPE));
    assert_eq!(area_text(&app, &ui.timeline).matches("[Redacted]").count(), 1);
    assert_eq!(area_text(&app, &ui.details_body).matches("[Redacted]").count(), 1);
    assert_eq!(ui.composer.text(), DRAFT);
}

#[test]
fn selected_strip_caps_ordinary_and_failed_messages_without_hiding_full_menu_actions() {
    let mut ordinary = fallback(ContentNoticeKind::Unsupported, "A normal text message");
    ordinary.content_notice = None;
    ordinary.capabilities = None;
    let (app, ui, _rx) = setup(120, ordinary.clone());
    app.press("ctrl+k");
    assert_eq!(ui.message_actions.children().len(), 3);
    let strip = area_text(&app, &ui.message_actions);
    assert!(strip.contains("Reply") && strip.contains("React") && strip.contains("More"));
    app.press("enter");
    let choices = ui.model.borrow().message_action_choices.clone();
    for action in [
        message_interaction::Action::Thread,
        message_interaction::Action::Edit,
        message_interaction::Action::Copy,
        message_interaction::Action::Download,
    ] {
        assert!(choices.contains(&action));
    }
    let download_index = choices
        .iter()
        .position(|action| *action == message_interaction::Action::Download)
        .unwrap();
    for _ in 0..download_index {
        app.press("down");
    }
    assert!(app.render().text().contains("Download"), "More actions remain keyboard reachable");
    app.press("escape");
    ordinary.id = None;
    ordinary.pending = true;
    ordinary.send_queue = Some(SendQueueItem {
        transaction_id: "failed-transaction".into(),
        error: Some("Upload failed".into()),
        ..Default::default()
    });
    show(&app, &ui, ordinary);
    app.press("ctrl+k");
    assert_eq!(ui.message_actions.children().len(), 3);
    let strip = area_text(&app, &ui.message_actions);
    assert!(strip.contains("Retry") && strip.contains("Cancel") && strip.contains("More"));
    assert!(!strip.contains("Reply") && !strip.contains("React"));
    assert_eq!(ui.composer.text(), DRAFT);
}

#[test]
fn warning_only_snapshot_changes_render_one_unindexed_room_line_and_clear_on_reset() {
    let message = MessageItem {
        content_notice: None,
        capabilities: None,
        has_attachment: false,
        ..fallback(ContentNoticeKind::Unsupported, "Existing valid message")
    };
    let (app, ui, mut rx) = setup(76, message);
    let initial_ids: Vec<_> = ui.message_cards.borrow().keys().cloned().collect();
    let mut warning = ui.model.borrow().snapshot.clone();
    warning.content_warning = true;
    ui.receive(&app, BackendEvent::Snapshot(warning.clone()));
    let timeline = area_text(&app, &ui.timeline);
    assert_eq!(timeline.matches("Some messages could not be read.").count(), 1);
    assert!(timeline.contains("Existing valid message"));
    assert_eq!(ui.message_cards.borrow().keys().cloned().collect::<Vec<_>>(), initial_ids);
    app.press("ctrl+k");
    assert_eq!(ui.focused_message_target(&app).unwrap().event, EVENT);
    warning.messages.clear();
    ui.receive(&app, BackendEvent::Snapshot(warning.clone()));
    assert!(ui.message_cards.borrow().is_empty());
    let timeline = area_text(&app, &ui.timeline);
    assert!(timeline.contains("Some messages could not be read."));
    assert!(
        !timeline.contains("Send a message to begin"),
        "unreadable events do not mean an empty conversation"
    );
    warning.content_warning = false;
    ui.receive(&app, BackendEvent::Snapshot(warning));
    assert!(!area_text(&app, &ui.timeline).contains("Some messages could not be read."));
    assert_eq!(ui.composer.text(), DRAFT);
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent, Intent::Read(_) | Intent::Send { .. }))
    );
}

#[test]
fn read_only_reaction_counts_open_people_without_toggling_or_bypassing_capabilities() {
    let mut message = fallback(ContentNoticeKind::Unsupported, "Readable fallback");
    message.reactions = vec![("+".into(), 1)];
    message.reaction_details = vec![ReactionItem {
        emoji: "+".into(),
        count: 1,
        users: vec![MemberItem {
            user_id: "@reader:example.org".into(),
            display_name: "Reader".into(),
            ..Default::default()
        }],
        ..Default::default()
    }];
    let (app, ui, mut rx) = setup(120, message);
    ui.toggle_reaction(&app, &view(), EVENT, "+");
    assert!(ui.model.borrow().pending_reactions.is_empty());
    app.press("ctrl+k");
    ui.execute_action(&app, Action::React);
    assert!(ui.model.borrow().dialog.is_none(), "stale palette actions must revalidate");
    click_text(&app, "+ 1");
    assert!(ui.model.borrow().dialog.is_none());
    assert!(ui.model.borrow().details_open && ui.model.borrow().read_by_in_panel);
    assert_eq!(ui.message_details.borrow().page, message_details_ui::Page::Reactions);
    assert!(app.render().text().contains("@reader:example.org"));
    app.press("escape");
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent, Intent::React { .. } | Intent::ToggleReaction { .. }))
    );
    assert_eq!(ui.composer.text(), DRAFT);
}

#[test]
fn reaction_picker_revalidates_when_a_message_becomes_unreadable_before_submission() {
    let mut message = fallback(ContentNoticeKind::Unsupported, "Initially supported message");
    message.content_notice = None;
    message.capabilities = None;
    let (app, ui, mut rx) = setup(120, message);
    app.press("ctrl+k");
    app.press("e");
    assert_eq!(ui.model.borrow().dialog, Some(Dialog::Reaction));
    show(&app, &ui, fallback(ContentNoticeKind::Invalid, ""));
    app.press("enter");
    assert!(ui.model.borrow().dialog.is_none());
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent, Intent::React { .. } | Intent::ToggleReaction { .. }))
    );
    assert_eq!(ui.composer.text(), DRAFT);
}
