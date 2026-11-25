//! Actual widget dispatch across pane boundaries, query editing and stable action targets.
use opentui::testing::TestApp;

use super::*;

fn setup() -> (TestApp, ClientUi) {
    let app = TestApp::with_options(140, 38, appearance::options());
    let ui = ClientUi::build(&app, "@you:example.org", None, true);
    ui.receive(&app, BackendEvent::Snapshot(super::super::demo::snapshot()));
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.view = ui.model.borrow().view.clone();
    snapshot.messages = (0..30)
        .map(|n| {
            MessageItem {
                id: Some(format!("$keyboard{n}")),
                body: format!("Searchable message {n}"),
                sender: "You".into(),
                sender_id: "@you:example.org".into(),
                own: true,
                can_edit: true,
                ..Default::default()
            }
        })
        .collect();
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    ui.composer.focus();
    app.type_text("Keep keyboard draft");
    app.render();
    (app, ui)
}

#[test]
fn directional_focus_restores_chat_and_stays_at_edges_and_inside_modals() {
    let (app, ui) = setup();
    let view = ui.model.borrow().view.clone();
    app.press("ctrl+k");
    app.press("k");
    let target = ui.focused_message_target(&app).unwrap();
    app.press("ctrl+k");
    assert_eq!(
        ui.focused_message_target(&app),
        Some(target.clone()),
        "up is the pane edge, not latest"
    );
    app.press("ctrl+h");
    assert!(ui.rooms.is_focused());
    for key in ["ctrl+h", "ctrl+j", "ctrl+k"] {
        app.press(key);
        assert!(ui.rooms.is_focused());
    }
    app.press("ctrl+l");
    assert_eq!(ui.focused_message_target(&app), Some(target.clone()));
    app.press("ctrl+l");
    assert_eq!(
        ui.focused_message_target(&app),
        Some(target.clone()),
        "closed context is not opened"
    );
    ui.execute_action(&app, Action::Members);
    assert!(ui.details_focused(&app));
    for key in ["ctrl+j", "ctrl+k", "ctrl+l"] {
        app.press(key);
        assert!(ui.details_focused(&app));
    }
    app.press("ctrl+h");
    assert_eq!(ui.focused_message_target(&app), Some(target.clone()));
    app.press("ctrl+j");
    assert!(ui.composer.is_focused());
    app.press("ctrl+k");
    assert_eq!(ui.focused_message_target(&app), Some(target));
    app.press("ctrl+j");
    app.press("ctrl+b");
    app.press("ctrl+h");
    assert!(ui.composer.is_focused(), "a hidden sidebar is not opened by pane motion");
    ui.open_dialog(&app, Dialog::Join);
    for key in ["ctrl+h", "ctrl+j", "ctrl+k", "ctrl+l"] {
        app.press(key);
        assert_eq!(ui.model.borrow().dialog, Some(Dialog::Join));
    }
    app.press("escape");
    assert_eq!(ui.composer.text(), "Keep keyboard draft");
    assert_eq!(ui.model.borrow().view, view);
}

#[test]
fn legacy_editing_and_undo_redo_stay_in_composer() {
    let (app, ui) = setup();
    app.type_text("x");
    app.feed(b"\x08");
    assert_eq!(ui.composer.text(), "Keep keyboard draft");
    app.feed(b"\x0a");
    assert!(ui.composer.is_focused());
    assert!(ui.composer.text().ends_with('\n'), "legacy linefeed is a newline in an editor");
    let before = ui.composer.text();
    app.paste("undo canary");
    app.press("ctrl+z");
    assert_eq!(ui.composer.text(), before);
    app.press("ctrl+shift+z");
    assert_eq!(ui.composer.text(), format!("{before}undo canary"));
    app.feed(b"\x03");
    assert_eq!(ui.composer.text(), format!("{before}undo canary"));
}

#[test]
fn reopened_picker_restores_local_motions_without_capturing_query_text() {
    let (app, ui) = setup();
    app.press("ctrl+k");
    app.press("enter");
    assert_eq!(ui.model.borrow().dialog, Some(Dialog::MessageActions));
    app.press("escape");
    app.press("ctrl+p");
    app.type_text("jkg");
    assert_eq!(ui.modal_input.value(), "jkg");
    app.press("ctrl+u");
    assert_eq!(ui.modal_input.value(), "");
    ui.modal_list.focus();
    let count = ui.modal_list.option_count();
    assert!(count > 1);
    app.press("j");
    assert_eq!(ui.modal_list.selected(), 1);
    app.press("shift+g");
    assert_eq!(ui.modal_list.selected(), count - 1);
    app.press("g");
    assert_eq!(ui.modal_list.selected(), count - 1);
    app.press("g");
    assert_eq!(ui.modal_list.selected(), 0);
    app.press("escape");
    assert_eq!(ui.composer.text(), "Keep keyboard draft");
}

#[test]
fn context_half_pages_and_double_g_match_message_navigation() {
    let (app, ui) = setup();
    ui.execute_action(&app, Action::Members);
    ui.details_body.clear();
    ui.details_body.add(
        &Text::new(&app, (0..100).map(|n| format!("Row {n}\n")).collect::<String>()).shrink(0.0),
    );
    ui.details_body.focus();
    app.render();
    ui.details_body.scroll_to(0.0, 0.0);
    let half = f64::from(ui.details_body.rect().height) / 2.0;
    app.press("ctrl+d");
    app.render();
    assert!((ui.details_body.scroll_position().1 - half).abs() <= 1.0);
    let before = ui.details_body.scroll_position().1;
    app.press("pagedown");
    app.render();
    assert!(ui.details_body.scroll_position().1 - before > half);
    let before = ui.details_body.scroll_position();
    app.press("g");
    assert_eq!(ui.details_body.scroll_position(), before);
    app.press("g");
    assert_eq!(ui.details_body.scroll_position().1, 0.0);
}

#[test]
fn message_palette_and_local_actions_share_eligible_stable_targets() {
    let (app, ui) = setup();
    app.press("ctrl+k");
    app.press("ctrl+shift+p");
    app.type_text("Edit message");
    assert!(ui.model.borrow().palette_actions.contains(&Action::Edit));
    app.press("enter");
    assert_eq!(ui.model.borrow().draft.edit.as_deref(), Some("$keyboard29"));
    assert_eq!(ui.composer.text(), "Searchable message 29");
    app.press("escape");
    assert_eq!(ui.composer.text(), "Keep keyboard draft");
    app.press("ctrl+k");
    app.press("f2");
    assert_eq!(ui.model.borrow().draft.edit.as_deref(), Some("$keyboard29"));
    app.press("escape");
    app.press("ctrl+k");
    app.press("t");
    assert_eq!(ui.model.borrow().view.as_ref().unwrap().thread.as_deref(), Some("$keyboard29"));
}

#[test]
fn link_picker_lists_later_links_and_rejects_a_changed_message_before_opening() {
    let (app, ui) = setup();
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.messages[29].body = "https://example.org/first https://example.org/second".into();
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    app.press("ctrl+k");
    app.press("ctrl+shift+p");
    app.type_text("Open message links");
    app.press("enter");
    assert_eq!(ui.model.borrow().dialog, Some(Dialog::Links));
    assert_eq!(ui.modal_list.option_count(), 2);
    app.press("down");
    assert!(ui.modal_list.selected_option().unwrap().name.contains("/second"));
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.messages[29].body = "https://example.org/changed".into();
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    app.press("enter");
    assert!(ui.status.text().contains("links changed"));
    assert_eq!(ui.model.borrow().dialog, None);
    assert_eq!(ui.composer.text(), "Keep keyboard draft");
}

#[test]
fn pasted_palette_queries_resolve_the_live_command_before_enter() {
    let (app, ui) = setup();
    app.press("ctrl+k");
    app.press("k");
    app.press("ctrl+shift+p");
    app.feed(b"\x1b[200~Focus messages\x1b[201~\r");
    assert_eq!(ui.model.borrow().dialog, None);
    assert_eq!(ui.focused_message_target(&app).unwrap().event, "$keyboard29");
    app.press("ctrl+shift+p");
    app.feed(b"\x1b[200~Write a message\x1b[201~\r");
    assert!(ui.composer.is_focused());
    assert_eq!(ui.composer.text(), "Keep keyboard draft");
}

#[test]
fn superseded_focus_notifications_cannot_reselect_an_older_message() {
    let (app, ui) = setup();
    let targets = ui.visible_message_targets();
    let notifications = Rc::new(Cell::new(0));
    for target in [&targets[0], &targets[29]] {
        let count = notifications.clone();
        ui.message_cards.borrow()[target]
            .upgrade()
            .unwrap()
            .on_focus(move |_, focused| {
                if focused {
                    count.set(count.get() + 1);
                }
            });
    }
    // Both focus changes happen before the event loop delivers either notification,
    // like restoring a palette invoker and then executing a focus command.
    assert!(ui.focus_message_target(&app, &targets[0]));
    assert!(ui.focus_message_target(&app, &targets[29]));
    app.render();
    assert!(
        notifications.get() <= 2,
        "superseded focus must quiesce, observed {} gain notifications",
        notifications.get()
    );
    assert_eq!(ui.focused_message_target(&app), Some(targets[29].clone()));
    assert_eq!(ui.model.borrow().selected_message, Some(29));
    app.feed(b"kkv");
    assert_eq!(
        ui.model.borrow().read_by_target.as_ref().map(|target| &target.event),
        Some(&targets[27].event)
    );
}

#[test]
fn named_room_focus_from_palette_keeps_the_compact_sidebar_visible() {
    let (app, ui) = setup();
    app.resize(60, 30);
    app.press("ctrl+shift+p");
    app.type_text("Focus rooms");
    app.press("enter");
    app.render();
    assert!(ui.rooms.is_focused());
    assert!(ui.sidebar.is_shown());
    assert_eq!(ui.composer.text(), "Keep keyboard draft");
}
