//! End-to-end widget interactions against OpenTUI's actual parser and renderer.
use std::time::Duration;

use opentui::native::Capture;
use opentui::testing::TestApp;

use super::*;

fn demo_app(width: u16, height: u16) -> (TestApp, ClientUi) {
    let app = TestApp::with_options(width, height, appearance::options());
    let ui = ClientUi::build(&app, "@you:example.org", None, true);
    ui.receive(&app, BackendEvent::Snapshot(super::super::demo::snapshot()));
    app.render();
    (app, ui)
}

/// Locate rendered controls by their cell content, including wide Unicode characters.
fn find_text(frame: &Capture, text: &str) -> (u16, u16) {
    for y in 0..frame.height {
        for x in 0..frame.width {
            let mut found = String::new();
            for column in x..frame.width {
                found.push_str(&frame.cell(column, y).unwrap().symbol);
                if found == text {
                    return (x as u16, y as u16);
                }
                if !text.starts_with(&found) {
                    break;
                }
            }
        }
    }
    panic!("control {text:?} is absent from:\n{}", frame.text());
}

fn palette_command(app: &TestApp, query: &str) {
    app.press("ctrl+shift+p");
    app.type_text(query);
    app.press("enter");
}

fn modal_body_text(app: &TestApp, ui: &ClientUi) -> String {
    let frame = app.render();
    let rect = ui.modal_body.rect();
    let mut text = String::new();
    for y in rect.screen_y as u32..(rect.screen_y + f64::from(rect.height)) as u32 {
        for x in rect.screen_x as u32..(rect.screen_x + f64::from(rect.width)) as u32 {
            text.push_str(&frame.cell(x, y).unwrap().symbol);
        }
        text.push(' ');
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn typing_and_pasting_work_immediately_and_enter_sends_the_whole_message() {
    let (app, ui) = demo_app(120, 36);
    let before = ui.model.borrow().snapshot.messages.len();
    app.type_text("j and k are letters: ");
    app.paste("hello 🌿\nsecond line\n");
    assert_eq!(ui.composer.text(), "j and k are letters: hello 🌿\nsecond line\n");
    assert_eq!(ui.model.borrow().snapshot.messages.len(), before);

    app.press("enter");
    assert_eq!(ui.composer.text(), "");
    let model = ui.model.borrow();
    assert_eq!(model.snapshot.messages.len(), before + 1);
    assert_eq!(
        model.snapshot.messages.last().unwrap().body,
        "j and k are letters: hello 🌿\nsecond line\n"
    );
}

#[test]
fn clicking_a_room_opens_it_and_preserves_each_room_draft() {
    let (app, ui) = demo_app(120, 36);
    app.type_text("Studio draft");
    let design_row = ui
        .model
        .borrow()
        .sidebar_rows
        .iter()
        .position(|row| row.target == SidebarTarget::Room("!design:example.org".into()))
        .unwrap();
    let rect = ui.rooms.rect();
    app.click(rect.screen_x as u16 + 2, rect.screen_y as u16 + design_row as u16);
    assert_eq!(ui.model.borrow().view.as_ref().unwrap().room, "!design:example.org");
    assert_eq!(ui.composer.text(), "");
    app.type_text("Design draft");

    // Use the actual keyboard shortcut in the visible room order, skipping group headers.
    let ids = ui.model.borrow().filtered_rooms.clone();
    let studio = ids.iter().position(|id| id == "!studio:example.org").unwrap();
    let design = ids.iter().position(|id| id == "!design:example.org").unwrap();
    let (back, forward) = if studio < design {
        ("alt+up", "alt+down")
    } else {
        ("alt+down", "alt+up")
    };
    for _ in 0..studio.abs_diff(design) {
        app.press(back);
    }
    assert_eq!(ui.composer.text(), "Studio draft");
    for _ in 0..studio.abs_diff(design) {
        app.press(forward);
    }
    assert_eq!(ui.composer.text(), "Design draft");
}

#[test]
fn room_and_thread_drafts_are_independent() {
    let (app, ui) = demo_app(120, 36);
    let room = ui.model.borrow().view.clone().unwrap();
    app.type_text("Main conversation draft");
    let thread = ViewKey {
        room: room.room.clone(),
        thread: Some("$demo-thread".into()),
    };
    ui.select_view(&app, thread.clone());
    assert_eq!(ui.composer.text(), "");
    app.type_text("Thread draft");
    ui.select_view(&app, room);
    assert_eq!(ui.composer.text(), "Main conversation draft");
    ui.select_view(&app, thread);
    assert_eq!(ui.composer.text(), "Thread draft");
}

#[test]
fn command_palette_opens_room_picker_and_leaves_the_composer_draft_alone() {
    let (app, ui) = demo_app(120, 36);
    app.type_text("Do not lose this");
    palette_command(&app, "Go to room");
    assert_eq!(ui.model.borrow().dialog, Some(Dialog::RoomPicker));
    app.type_text("Maya Chen");
    app.press("enter");
    assert_eq!(ui.model.borrow().view.as_ref().unwrap().room, "!maya:example.org");
    assert!(ui.model.borrow().dialog.is_none());
    assert!(ui.composer.is_focused());
    app.press("ctrl+p");
    app.type_text("The studio");
    app.press("enter");
    assert_eq!(ui.composer.text(), "Do not lose this");
}

#[test]
fn appearance_changes_recolor_existing_buttons_and_preserve_the_draft() {
    let (app, ui) = demo_app(120, 36);
    app.type_text("A draft across appearance changes");
    palette_command(&app, "Appearance: Light");
    assert_eq!(app.theme(), Theme::light());
    assert_eq!(ui.composer.text(), "A draft across appearance changes");
    let frame = app.render();
    let (x, y) = find_text(&frame, "Commands");
    assert_eq!(frame.cell(u32::from(x), u32::from(y)).unwrap().fg, Theme::light().muted);

    // A terminal appearance event must not override the user's explicit choice.
    app.event(Event::ThemeMode(ThemeMode::Dark));
    assert_eq!(app.theme(), Theme::light());
    palette_command(&app, "Appearance: Auto");
    assert_eq!(app.theme(), appearance::theme(Appearance::Auto));
    assert_eq!(ui.composer.text(), "A draft across appearance changes");
}

#[test]
fn clicking_send_uses_the_same_submission_path_as_enter() {
    let (app, ui) = demo_app(120, 36);
    app.type_text("A message sent with the mouse");
    let frame = app.render();
    let (x, y) = find_text(&frame, "Send");
    app.click(x, y);
    assert_eq!(ui.composer.text(), "");
    assert_eq!(
        ui.model.borrow().snapshot.messages.last().unwrap().body,
        "A message sent with the mouse"
    );
}

#[test]
fn loaded_find_keeps_the_conversation_and_escape_restores_typing() {
    let (app, ui) = demo_app(120, 36);
    let before = ui.model.borrow().snapshot.messages.len();
    app.press("ctrl+f");
    app.type_text("no matching sentence here");
    let frame = app.render();
    assert!(frame.text().contains("No loaded messages match."));
    assert_eq!(ui.message_cards.borrow().len(), before);
    assert_eq!(ui.model.borrow().snapshot.messages.len(), before);
    app.press("escape");
    app.type_text("Ready to write");
    assert_eq!(ui.composer.text(), "Ready to write");
    assert!(!ui.search.is_visible());
}

#[test]
fn resizing_keeps_the_composer_visible_and_preserves_its_text() {
    let (app, ui) = demo_app(120, 36);
    app.type_text("A draft while resizing");
    for (width, height) in [(60, 24), (100, 30), (44, 18), (120, 36)] {
        app.resize(width, height);
        app.render();
        let composer = ui.composer.rect();
        assert!(composer.width >= 10.0, "composer too narrow at {width}x{height}");
        assert!(composer.screen_x >= 0.0 && composer.screen_y >= 0.0);
        assert!(composer.screen_x + f64::from(composer.width) <= f64::from(width));
        assert!(composer.screen_y + f64::from(composer.height) <= f64::from(height));
        assert_eq!(ui.composer.text(), "A draft while resizing");
    }
}

#[test]
fn narrow_initial_startup_hides_the_sidebar_before_the_first_resize() {
    let (app, ui) = demo_app(44, 18);
    assert!(!ui.sidebar.is_visible());
    let frame = app.render();
    find_text(&frame, "Send");
    assert!(ui.composer.rect().width >= 30.0);
}

#[test]
fn failed_send_is_kept_when_new_typing_and_room_switches_follow_it() {
    let app = TestApp::with_options(120, 36, appearance::options());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = ClientUi::build(&app, "@you:example.org", Some(tx.into()), false);
    let mut snapshot = super::super::demo::snapshot();
    let studio = ViewKey { room: "!studio:example.org".into(), thread: None };
    ui.select_view(&app, studio.clone());
    snapshot.view = Some(studio.clone());
    snapshot.messages = super::super::demo::messages(&studio.room);
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    app.type_text("Failed message");
    app.press("enter");
    let nonce = std::iter::from_fn(|| rx.try_recv().ok())
        .find_map(|intent| {
            match intent {
                Intent::Send { nonce, .. } => Some(nonce),
                _ => None,
            }
        })
        .unwrap();
    app.type_text("New typing");
    ui.receive(&app, BackendEvent::Sent { nonce, result: Err("offline".into()) });
    ui.select_view(&app, ViewKey { room: "!design:example.org".into(), thread: None });
    ui.select_view(&app, studio);
    let text = ui.composer.text();
    assert!(text.contains("Failed message"), "failed draft disappeared: {text:?}");
    assert!(text.contains("New typing"), "new typing disappeared: {text:?}");
}

#[test]
fn saturated_command_admission_restores_the_draft_and_releases_pending_reactions() {
    let app = TestApp::with_options(120, 36, appearance::options());
    let (tx, _rx) = super::super::command_queue::channel();
    for _ in 0..super::super::command_queue::CAPACITY {
        tx.send(Intent::Join("queued".into())).unwrap();
    }
    let ui = ClientUi::build(&app, "@you:example.org", Some(tx.clone()), false);
    let mut snapshot = super::super::demo::snapshot();
    let studio = ViewKey { room: "!studio:example.org".into(), thread: None };
    ui.select_view(&app, studio.clone());
    snapshot.view = Some(studio.clone());
    snapshot.messages = super::super::demo::messages(&studio.room);
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    app.type_text("Do not lose this draft");
    app.press("enter");
    app.advance(Duration::ZERO);
    assert_eq!(ui.composer.text(), "Do not lose this draft");
    assert!(ui.model.borrow().pending.is_empty());

    let event = ui
        .model
        .borrow()
        .snapshot
        .messages
        .iter()
        .find_map(|message| message.id.clone())
        .unwrap();
    ui.toggle_reaction(&app, &studio, &event, "🎉");
    app.advance(Duration::ZERO);
    assert!(ui.model.borrow().pending_reactions.is_empty());
    assert!(app.render().text().contains("Too many requests"));

    // UI admission completes after a producer releases its model borrow, just like a normal
    // backend event; overload must not introduce a RefCell re-entrancy panic.
    let model = ui.model.borrow();
    ui.emit(&app, Intent::CheckUploadLimit { owner: model.dialog_epoch });
    drop(model);
    app.advance(Duration::ZERO);
}

#[test]
fn modal_focus_and_background_clicks_cannot_activate_the_conversation() {
    let (app, ui) = demo_app(120, 36);
    app.type_text("Untouched room draft");
    let current = ui.model.borrow().view.clone();
    app.press("ctrl+shift+p");
    app.render();
    for key in [
        "tab",
        "tab",
        "tab",
        "tab",
        "shift+tab",
        "shift+tab",
        "shift+tab",
    ] {
        app.press(key);
        let focused = app.focused().unwrap().id();
        assert!(ui.dialog_controls.borrow().iter().any(|control| control.id() == focused));
        assert!(!ui.composer.is_focused());
    }
    // The palette is inset; this click lands over a room but outside the modal itself.
    let rooms = ui.rooms.rect();
    app.click(2, rooms.screen_y as u16 + 1);
    assert_eq!(ui.model.borrow().view, current);
    assert_eq!(ui.composer.text(), "Untouched room draft");
}

#[test]
fn canceling_or_sending_an_edit_restores_the_unsent_composer_draft() {
    let (app, ui) = demo_app(120, 36);
    app.type_text("My original draft");
    let own_message = ui
        .model
        .borrow()
        .snapshot
        .messages
        .iter()
        .find(|message| message.own)
        .unwrap()
        .clone();
    ui.reply(&app, &own_message, true);
    assert_eq!(ui.composer.text(), own_message.body);
    app.press("escape");
    assert_eq!(ui.composer.text(), "My original draft");

    ui.reply(&app, &own_message, true);
    app.press("home");
    app.press("shift+end");
    app.type_text("Edited text");
    app.press("enter");
    assert_eq!(ui.composer.text(), "My original draft");
    let model = ui.model.borrow();
    assert_eq!(
        model
            .snapshot
            .messages
            .iter()
            .find(|message| message.id == own_message.id)
            .unwrap()
            .body,
        "Edited text"
    );
}

#[test]
fn changed_message_lists_clear_actions_so_they_cannot_target_a_different_message() {
    let (app, ui) = demo_app(120, 36);
    ui.model.borrow_mut().selected_message = Some(1);
    ui.render_message_actions(&app);
    assert!(ui.message_actions.is_visible());
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.messages.insert(0, MessageItem {
        id: Some("$earlier".into()),
        body: "An earlier message".into(),
        ..MessageItem::default()
    });
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    assert!(ui.model.borrow().selected_message.is_none());
    assert!(!ui.message_actions.is_visible());
}

#[test]
fn keyboard_navigation_can_select_a_message_and_activate_reply() {
    let (app, ui) = demo_app(120, 50);
    let first_message = ui.timeline.children().first().unwrap().id();
    for _ in 0..40 {
        if app.focused().is_some_and(|focused| focused.id() == first_message) {
            break;
        }
        app.press("tab");
    }
    assert_eq!(app.focused().unwrap().id(), first_message);
    app.press("enter");
    assert_eq!(ui.model.borrow().selected_message, Some(0));
    assert!(ui.model.borrow().dialog == Some(Dialog::MessageActions));
    assert!(ui.modal_list.is_focused());
    assert_eq!(
        ui.model.borrow().message_action_choices[ui.modal_list.selected()],
        message_interaction::Action::Reply
    );
    app.press("enter");
    assert!(ui.model.borrow().dialog.is_none());
    assert!(ui.model.borrow().draft.reply.is_some());
    assert!(ui.composer.is_focused());
}

#[test]
fn clicking_a_message_exposes_actions_and_reply_focuses_the_composer() {
    let (app, ui) = demo_app(120, 50);
    let card = ui.timeline.children().first().unwrap().rect();
    app.click(card.screen_x as u16 + 2, card.screen_y as u16);
    assert_eq!(ui.model.borrow().selected_message, Some(0));
    let frame = app.render();
    let (x, y) = find_text(&frame, "Reply");
    app.click(x, y);
    assert!(ui.model.borrow().draft.reply.is_some());
    assert!(ui.composer.is_focused());
}

#[test]
fn palette_up_and_down_choose_commands_while_the_search_input_has_focus() {
    let (app, ui) = demo_app(120, 36);
    app.press("ctrl+shift+p");
    app.type_text("Appearance");
    assert!(ui.modal_input.is_focused());
    assert_eq!(ui.modal_list.option_count(), 3);
    app.press("down");
    assert_eq!(ui.modal_list.selected(), 1);
    app.press("down");
    assert_eq!(ui.modal_list.selected(), 2);
    app.press("up");
    assert_eq!(ui.modal_list.selected(), 1);
    app.press("down");
    app.press("enter");
    assert_eq!(app.theme(), Theme::dark());
    assert!(ui.model.borrow().dialog.is_none());
    assert!(ui.composer.is_focused());
}

fn connected_app(
    width: u16,
    height: u16,
) -> (TestApp, ClientUi, tokio::sync::mpsc::UnboundedReceiver<Intent>) {
    let app = TestApp::with_options(width, height, appearance::options());
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = ClientUi::build(&app, "@alice:example.org", Some(tx.into()), false);
    app.render();
    (app, ui, rx)
}

#[test]
fn recovery_only_prompts_when_needed_and_does_not_replace_an_open_dialog() {
    let (app, ui, _) = connected_app(100, 30);
    ui.enable_recovery_prompt();
    for status in [
        RecoveryStatus::Ready,
        RecoveryStatus::NotConfigured,
        RecoveryStatus::Unavailable("offline".into()),
    ] {
        ui.receive(&app, BackendEvent::RecoveryStatus(status));
        assert!(ui.model.borrow().dialog.is_none());
    }
    ui.open_dialog(&app, Dialog::Help);
    ui.receive(&app, BackendEvent::RecoveryStatus(RecoveryStatus::Needed));
    assert!(ui.model.borrow().dialog == Some(Dialog::Help));
    app.press("escape");
    assert!(ui.model.borrow().dialog == Some(Dialog::Recovery));
    assert!(ui.recovery_field.is_focused());
    app.press("escape");
    ui.receive(&app, BackendEvent::RecoveryStatus(RecoveryStatus::Needed));
    assert!(ui.model.borrow().dialog.is_none());
}

#[test]
fn explicit_recovery_stays_open_when_background_check_finds_keys_already_available() {
    let (app, ui, mut rx) = connected_app(100, 30);
    ui.receive(&app, BackendEvent::RecoveryStatus(RecoveryStatus::Ready));
    palette_command(&app, "Restore encrypted history");
    assert!(matches!(rx.try_recv(), Ok(Intent::CheckRecovery)));
    ui.receive(&app, BackendEvent::RecoveryStatus(RecoveryStatus::Ready));
    assert!(ui.model.borrow().dialog == Some(Dialog::Recovery));
    assert!(app.render().text().contains("Recovery key"));
    assert!(ui.recovery_field.is_focused());
    app.paste("synthetic restore key");
    app.press("enter");
    assert!(matches!(rx.try_recv(), Ok(Intent::Recover(_))));
    ui.receive(&app, BackendEvent::RecoveryStatus(RecoveryStatus::Ready));
    assert!(ui.model.borrow().dialog == Some(Dialog::Recovery));
    ui.receive(&app, BackendEvent::RecoveryFinished(Ok(())));
    assert!(ui.model.borrow().dialog.is_none());
}

#[test]
fn recovery_secret_is_masked_cleared_on_close_and_not_stolen_by_first_snapshot() {
    let (app, ui, _) = connected_app(100, 30);
    ui.enable_recovery_prompt();
    ui.receive(&app, BackendEvent::RecoveryStatus(RecoveryStatus::Needed));
    ui.receive(&app, BackendEvent::Snapshot(super::super::demo::snapshot()));
    assert!(ui.recovery_field.is_focused());
    app.paste("SYNTHETIC recovery key 42");
    assert_eq!(
        ui.recovery_field.with(|field| field.secret.text.clone()),
        "SYNTHETIC recovery key 42"
    );
    let frame = app.render();
    assert!(!frame.text().contains("SYNTHETIC"));
    assert!(!frame.text().contains("key 42"));
    assert!(frame.text().contains("••••"));
    app.press("ctrl+l");
    assert!(ui.recovery_field.is_focused());
    app.press("escape");
    assert!(ui.recovery_field.with(|field| field.secret.text.is_empty()));
    assert!(ui.model.borrow().dialog.is_none());
    assert!(ui.composer.text().is_empty());
}

#[test]
fn recovery_submits_original_secret_once_and_errors_allow_retry_without_echo() {
    let (app, ui, mut rx) = connected_app(100, 30);
    ui.receive(&app, BackendEvent::RecoveryStatus(RecoveryStatus::Needed));
    ui.open_dialog(&app, Dialog::Recovery);
    app.press("enter");
    assert!(rx.try_recv().is_err());
    assert!(app.render().text().contains("Enter your recovery key."));
    app.paste("  synthetic boundary passphrase  ");
    app.press("enter");
    match rx.try_recv().unwrap() {
        Intent::Recover(key) => assert_eq!(key.as_str(), "  synthetic boundary passphrase  "),
        other => panic!("unexpected intent: {other:?}"),
    }
    assert!(ui.recovery_field.with(|field| field.secret.text.is_empty()));
    assert!(ui.model.borrow().recovery_busy);
    ui.submit_recovery(&app);
    assert!(rx.try_recv().is_err());
    app.paste("must not enter disabled field");
    assert!(ui.recovery_field.with(|field| field.secret.text.is_empty()));
    ui.receive(
        &app,
        BackendEvent::RecoveryFinished(Err("server echoed synthetic boundary passphrase".into())),
    );
    let text = app.render().text();
    assert!(!text.contains("server echoed"));
    assert!(!text.contains("synthetic boundary"));
    assert!(text.contains("Could not restore"));
    assert!(ui.recovery_field.is_focused());
    app.paste("replacement");
    app.press("enter");
    assert!(matches!(rx.try_recv(), Ok(Intent::Recover(_))));
    ui.receive(&app, BackendEvent::RecoveryFinished(Ok(())));
    assert!(ui.model.borrow().dialog.is_none());
    assert!(ui.model.borrow().recovery_status == RecoveryStatus::Ready);
}

#[test]
fn recovery_late_results_do_not_close_another_dialog_or_a_reopened_attempt() {
    let (app, ui, mut rx) = connected_app(100, 30);
    ui.receive(&app, BackendEvent::RecoveryStatus(RecoveryStatus::Needed));
    ui.open_dialog(&app, Dialog::Recovery);
    app.paste("synthetic key");
    app.press("enter");
    assert!(matches!(rx.try_recv(), Ok(Intent::Recover(_))));
    app.press("escape");
    ui.open_dialog(&app, Dialog::Help);
    ui.receive(&app, BackendEvent::RecoveryFinished(Ok(())));
    assert!(ui.model.borrow().dialog == Some(Dialog::Help));
    ui.receive(&app, BackendEvent::RecoveryStatus(RecoveryStatus::Ready));
    assert!(ui.model.borrow().dialog == Some(Dialog::Help));

    ui.receive(&app, BackendEvent::RecoveryStatus(RecoveryStatus::Needed));
    ui.open_dialog(&app, Dialog::Recovery);
    app.paste("another key");
    app.press("enter");
    app.press("escape");
    ui.open_dialog(&app, Dialog::Recovery);
    ui.receive(&app, BackendEvent::RecoveryFinished(Ok(())));
    assert!(ui.model.borrow().dialog == Some(Dialog::Recovery));
    let text = modal_body_text(&app, &ui);
    assert!(text.contains("available on this device"), "{text}");
}

#[test]
fn recovery_supports_explicit_retry_and_existing_device_verification() {
    let (app, ui, mut rx) = connected_app(80, 24);
    ui.receive(&app, BackendEvent::RecoveryStatus(RecoveryStatus::Unavailable("offline".into())));
    ui.open_dialog(&app, Dialog::Recovery);
    app.render();
    let retry = ui.modal_buttons.children().first().unwrap().rect();
    app.click(
        (retry.screen_x + f64::from(retry.width) / 2.0) as u16,
        (retry.screen_y + f64::from(retry.height) / 2.0) as u16,
    );
    assert!(matches!(rx.try_recv(), Ok(Intent::CheckRecovery)));
    ui.receive(&app, BackendEvent::RecoveryStatus(RecoveryStatus::Needed));
    app.paste("clear this before verification");
    let frame = app.render();
    let (x, y) = find_text(&frame, "Verify with another device");
    app.click(x, y);
    assert!(ui.model.borrow().dialog == Some(Dialog::Verification));
    assert!(ui.recovery_field.with(|field| field.secret.text.is_empty()));
    assert!(matches!(rx.try_recv(), Ok(Intent::RequestVerification)));
}

#[test]
fn palette_is_narrow_on_wide_terminals_and_clamps_to_small_viewports() {
    let (app, ui) = demo_app(160, 40);
    app.press("ctrl+shift+p");
    app.render();
    assert!(ui.modal.rect().width <= 74.0);
    assert!(ui.modal.rect().screen_x > 40.0);
    for width in [44, 28] {
        app.resize(width, 20);
        app.render();
        let rect = ui.modal.rect();
        assert!(rect.width <= f32::from(width.saturating_sub(4)));
        assert!(rect.screen_x >= 0.0);
        assert!(rect.screen_x + f64::from(rect.width) <= f64::from(width));
    }
}

#[test]
fn logout_is_palette_only_cancel_keeps_draft_and_failure_allows_retry() {
    let (app, ui, mut rx) = connected_app(100, 30);
    ui.composer.set_text("Keep this draft");
    let frame = app.render();
    assert!(!frame.text().contains("Log out"));
    palette_command(&app, "Log out");
    assert!(ui.model.borrow().dialog == Some(Dialog::Logout));
    let text = modal_body_text(&app, &ui);
    assert!(text.contains("local encryption data will be kept"), "{text}");
    assert!(rx.try_recv().is_err());
    let actions = ui.modal_buttons.children();
    assert_eq!(actions[0].rect().height, actions[1].rect().height);
    assert_eq!(actions[0].rect().screen_y, actions[1].rect().screen_y);
    app.press("tab");
    assert!(actions[1].is_focused());
    assert!(app.render().text().contains("› Cancel"));
    app.press("shift+tab");
    assert!(actions[0].is_focused());
    assert!(!app.render().text().contains("› Cancel"));
    app.press("tab");
    app.press("enter");
    assert!(ui.model.borrow().dialog.is_none());
    assert_eq!(ui.composer.text(), "Keep this draft");
    assert!(rx.try_recv().is_err());
    palette_command(&app, "Log out");
    // Full primary rectangle, including its blank top edge, activates once.
    app.render();
    let primary = ui.modal_buttons.children().first().unwrap().rect();
    app.click(primary.screen_x as u16 + 2, primary.screen_y as u16);
    assert!(matches!(rx.try_recv(), Ok(Intent::Logout)));
    ui.submit_logout(&app);
    assert!(rx.try_recv().is_err());
    assert!(ui.model.borrow().logout_busy);
    ui.receive(&app, BackendEvent::LogoutFailed);
    assert!(!ui.model.borrow().logout_busy);
    assert!(app.render().text().contains("Could not log out"));
    ui.submit_logout(&app);
    assert!(matches!(rx.try_recv(), Ok(Intent::Logout)));
}

#[test]
fn logout_navigation_is_only_emitted_after_backend_success() {
    let (app, ui, mut rx) = connected_app(100, 30);
    let logged_out = Rc::new(Cell::new(false));
    let observed = logged_out.clone();
    app.on_message(move |_, navigation: &Navigation| {
        if matches!(navigation, Navigation::LoggedOut) {
            observed.set(true);
        }
    });
    ui.open_dialog(&app, Dialog::Logout);
    ui.submit_logout(&app);
    assert!(matches!(rx.try_recv(), Ok(Intent::Logout)));
    app.advance(std::time::Duration::ZERO);
    assert!(!logged_out.get());
    ui.receive(&app, BackendEvent::LogoutFailed);
    app.advance(std::time::Duration::ZERO);
    assert!(!logged_out.get());
    ui.receive(&app, BackendEvent::LoggedOut);
    app.advance(std::time::Duration::ZERO);
    assert!(logged_out.get());
}

#[test]
fn closing_pending_logout_cannot_switch_accounts_before_the_result() {
    let (app, ui, mut rx) = connected_app(100, 30);
    let switched = Rc::new(Cell::new(false));
    let observed = switched.clone();
    app.on_message(move |_, navigation: &Navigation| {
        if matches!(navigation, Navigation::Accounts) {
            observed.set(true);
        }
    });
    ui.open_dialog(&app, Dialog::Logout);
    ui.submit_logout(&app);
    assert!(matches!(rx.try_recv(), Ok(Intent::Logout)));
    app.press("escape");
    assert!(ui.model.borrow().dialog.is_none());
    palette_command(&app, "Accounts / Sign in");
    app.advance(std::time::Duration::ZERO);
    assert!(!switched.get());
    assert!(app.render().text().contains("Wait for logout to finish"));
    ui.receive(&app, BackendEvent::LogoutFailed);
    palette_command(&app, "Accounts / Sign in");
    app.advance(std::time::Duration::ZERO);
    assert!(switched.get());
}

#[test]
fn terminal_palette_accent_refreshes_existing_chrome_panels_and_message_focus() {
    use opentui::input::{Event, OscColor};

    fn report(app: &TestApp, accent: Color) {
        app.event(Event::Focus(false));
        app.event(Event::Focus(true));
        for index in 0..16 {
            app.event(Event::Color(OscColor::Palette(
                index,
                if index == 6 {
                    accent
                } else {
                    Color::indexed(index)
                },
            )));
        }
        app.event(Event::Color(OscColor::Foreground(Color::hex(0x333331))));
        app.event(Event::Color(OscColor::Background(Color::hex(0xf2f2f0))));
        app.event(Event::Color(OscColor::Cursor(Color::hex(0xffcc00))));
    }

    fn chrome(app: &TestApp, ui: &ClientUi, accent: Color) {
        let frame = app.render();
        let (x, y) = find_text(&frame, "ode");
        assert_eq!(frame.cell(x.into(), y.into()).unwrap().fg, accent);
        let rect = ui.favorite_button.rect();
        assert_eq!(frame.cell(rect.screen_x as u32 + 1, rect.screen_y as u32).unwrap().fg, accent);
    }

    let (app, ui) = demo_app(120, 36);
    app.type_text("A draft through terminal theme changes");
    let red = Color::hex(0xb3402e);
    report(&app, red);
    chrome(&app, &ui, Color::CYAN);
    assert_eq!(appearance::color_snapshot(&app, app.theme().accent), red);
    assert!(ui.composer.is_focused());
    let frame = app.render();
    let rect = ui.composer_frame.rect();
    assert_eq!(frame.cell(rect.screen_x as u32, rect.screen_y as u32 + 1).unwrap().fg, Color::CYAN);
    app.press("ctrl+k");
    let original = ui.invoking_message_target(&app).unwrap();
    let blue = Color::hex(0x6182ab);
    report(&app, blue);
    chrome(&app, &ui, Color::CYAN);
    assert_eq!(appearance::color_snapshot(&app, app.theme().accent), blue);
    assert_eq!(ui.invoking_message_target(&app).as_ref(), Some(&original));
    let frame = app.render();
    let rect = app.focused().unwrap().rect();
    assert_eq!(frame.cell(rect.screen_x as u32, rect.screen_y as u32 + 1).unwrap().fg, Color::CYAN);
    // Explicit application appearances must also recolor existing focused widgets, and returning
    // to Auto must recover the terminal accent instead of an editor's explicit cursor color.
    for mode in [Appearance::Light, Appearance::Dark, Appearance::Auto] {
        ui.execute_action(&app, Action::Appearance(mode));
        ui.composer.focus();
        let expected = if mode == Appearance::Auto {
            Color::CYAN
        } else {
            appearance::theme(mode).accent
        };
        chrome(&app, &ui, expected);
        let frame = app.render();
        let rect = ui.composer_frame.rect();
        assert_eq!(
            frame.cell(rect.screen_x as u32, rect.screen_y as u32 + 1).unwrap().fg,
            expected
        );
    }
    assert_eq!(ui.composer.text(), "A draft through terminal theme changes");
}
