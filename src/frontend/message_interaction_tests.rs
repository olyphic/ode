//! Contextual message controls through native pointer, selection, key, and live-snapshot paths.
use opentui::input::{Event, Modifiers, MouseButton, MouseEvent, MouseEventKind};
use opentui::native::Capture;
use opentui::testing::TestApp;

use super::*;

const ROOM: &str = "!messages:example.org";
const EVENT: &str = "$target";
const BODY: &str = "An original message for pointer selection";
const DRAFT: &str = "Keep this unsent draft";

fn view() -> ViewKey {
    ViewKey { room: ROOM.into(), thread: None }
}
fn message(id: &str, body: &str) -> MessageItem {
    MessageItem {
        id: Some(id.into()),
        body: body.into(),
        sender: "Alice".into(),
        sender_id: "@alice:example.org".into(),
        own: true,
        can_edit: true,
        has_attachment: true,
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
    let app = TestApp::with_options(110, 44, appearance::options());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = ClientUi::build(&app, "@you:example.org", Some(tx.into()), false);
    ui.receive(
        &app,
        BackendEvent::Snapshot(Snapshot {
            rooms: vec![RoomItem {
                id: ROOM.into(),
                name: "Message room".into(),
                ..Default::default()
            }],
            ..Default::default()
        }),
    );
    ui.select_view(&app, view());
    show(&ui, &app, vec![
        message(EVENT, BODY),
        message("$other", "Another message in this room"),
    ]);
    app.type_text(DRAFT);
    while rx.try_recv().is_ok() {}
    app.render();
    (app, ui, rx)
}

#[test]
fn repeated_timeline_replacement_releases_detached_message_cards() {
    let (app, ui, _rx) = setup();
    for iteration in 0..8 {
        let old: Vec<_> = ui.message_cards.borrow().values().cloned().collect();
        assert!(!old.is_empty());
        show(&ui, &app, vec![message(EVENT, &format!("Updated message {iteration}"))]);
        app.render();
        assert!(
            old.iter().all(|widget| widget.upgrade().is_none()),
            "old card callbacks retain a removed conversation subtree"
        );
    }
}

#[test]
fn detached_reaction_chip_does_not_retain_itself_through_focus_styling() {
    let (app, ui, _rx) = setup();
    let chip = ui.reaction_chip(&app, &view(), EVENT, &ReactionItem {
        emoji: "🎉".into(),
        count: 2,
        ..Default::default()
    });
    let weak = chip.downgrade();
    ui.timeline.add(&chip);
    app.render();
    chip.detach();
    drop(chip);
    app.render();
    assert!(weak.upgrade().is_none());
}

#[test]
fn latest_bar_stays_above_composer_uses_honest_unread_counts_and_keeps_the_draft() {
    for width in [44, 120] {
        let (app, ui, mut rx) = setup();
        app.resize(width, 32);
        let mut snapshot = ui.model.borrow().snapshot.clone();
        snapshot.history_is_historical = true;
        snapshot.history_has_newer = true;
        snapshot.rooms[0].unread = 7;
        snapshot.messages = (0..40)
            .map(|index| message(&format!("$bar-{index}"), &format!("Bar message {index:02}")))
            .collect();
        ui.receive(&app, BackendEvent::Snapshot(snapshot));
        app.render();
        assert!(ui.latest_bar.is_shown());
        assert_eq!(ui.latest_button.text(), "↓ Jump to latest · 7 unread");
        let y = ui.latest_bar.rect().screen_y;
        assert!(y >= ui.timeline.rect().screen_y + f64::from(ui.timeline.rect().height));
        assert!(y < ui.composer_frame.rect().screen_y);
        ui.timeline.perform(ScrollAction::Top);
        app.render();
        assert_eq!(ui.latest_bar.rect().screen_y, y);
        ui.timeline.perform(ScrollAction::Bottom);
        app.render();
        assert_eq!(ui.latest_bar.rect().screen_y, y);
        let rect = ui.latest_button.rect();
        app.click(rect.screen_x as u16, rect.screen_y as u16);
        assert!(
            std::iter::from_fn(|| rx.try_recv().ok())
                .any(|intent| matches!(intent, Intent::Latest(current) if current == view()))
        );
        assert!(ui.composer.is_focused());
        assert_eq!(ui.composer.text(), DRAFT);
        let mut snapshot = ui.model.borrow().snapshot.clone();
        snapshot.history_is_historical = false;
        snapshot.history_has_newer = false;
        ui.receive(&app, BackendEvent::Snapshot(snapshot));
        app.render();
        assert!(!ui.latest_bar.is_shown());
        ui.timeline.perform(ScrollAction::Top);
        app.render();
        assert!(ui.latest_bar.is_shown());
        app.render();
        let rect = ui.latest_button.rect();
        app.click(rect.screen_x as u16, rect.screen_y as u16);
        app.render();
        assert!(!ui.latest_bar.is_shown());
        assert_eq!(ui.composer.text(), DRAFT);
    }
}

#[test]
fn latest_bar_omits_room_counts_in_threads_and_refreshes_when_only_unread_changes() {
    let (app, ui, _rx) = setup();
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.history_is_historical = true;
    snapshot.rooms[0].unread = 1;
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    app.render();
    assert!(ui.latest_button.text().contains("1 unread"));
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.rooms[0].unread = 3;
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    assert!(ui.latest_button.text().contains("3 unread"));
    let thread = ViewKey { room: ROOM.into(), thread: Some(EVENT.into()) };
    ui.select_view(&app, thread.clone());
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.view = Some(thread);
    snapshot.history_is_historical = true;
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    app.render();
    assert!(ui.latest_bar.is_shown());
    assert_eq!(ui.latest_button.text(), "↓ Jump to latest");
}

#[test]
fn historical_navigation_has_keyboard_actions_and_palette_return_without_sending() {
    let (app, ui, mut rx) = setup();
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.history_is_historical = true;
    snapshot.history_has_newer = true;
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    let (x, y) = find(&app.render(), "Newer messages");
    let mut focused = false;
    for _ in 0..64 {
        app.press("tab");
        let _ = app.render();
        focused = app.focused().is_some_and(|widget| {
            let rect = widget.rect();
            rect.height == 1.0 &&
                rect.width <= 25.0 &&
                f64::from(x) >= rect.screen_x &&
                f64::from(x) < rect.screen_x + f64::from(rect.width) &&
                f64::from(y) >= rect.screen_y &&
                f64::from(y) < rect.screen_y + f64::from(rect.height)
        });
        if focused {
            break;
        }
    }
    assert!(focused, "historical controls participate in native keyboard focus");
    app.press("enter");
    assert!(
        std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent, Intent::LoadNewer(current) if current == view()))
    );
    app.press("ctrl+shift+p");
    app.type_text("Jump to latest");
    app.press("enter");
    assert!(
        std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent, Intent::Latest(current) if current == view()))
    );
    assert_eq!(ui.composer.text(), DRAFT);
    let mut latest = ui.model.borrow().snapshot.clone();
    latest.history_is_historical = false;
    latest.history_has_newer = false;
    ui.receive(&app, BackendEvent::Snapshot(latest));
    assert!(!app.render().text().contains("Jump to latest"));
    no_sends(&mut rx);
}

#[test]
fn prepending_a_historical_window_keeps_the_visible_event_at_its_screen_position() {
    let (app, ui, _rx) = setup();
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.history_is_historical = true;
    snapshot.history_has_newer = true;
    snapshot.messages = (0..64)
        .map(|index| {
            message(
                &format!("$history-{index}"),
                &format!("Historical message {index}\nSecond line"),
            )
        })
        .collect();
    ui.receive(&app, BackendEvent::Snapshot(snapshot.clone()));
    ui.timeline.scroll_to(0.0, 50.0);
    app.render();
    let viewport = ui.timeline.rect();
    let (target, old_y) = ui
        .message_cards
        .borrow()
        .iter()
        .filter_map(|(target, widget)| {
            let rect = widget.upgrade()?.rect();
            (rect.screen_y >= viewport.screen_y &&
                rect.screen_y < viewport.screen_y + f64::from(viewport.height))
            .then(|| (target.clone(), rect.screen_y))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .unwrap();
    let mut older: Vec<_> = (0..20)
        .map(|index| message(&format!("$older-{index}"), "Older context\nSecond line"))
        .collect();
    older.extend(snapshot.messages);
    snapshot.messages = older;
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    app.render();
    let next_y = ui
        .message_cards
        .borrow()
        .get(&target)
        .unwrap()
        .upgrade()
        .unwrap()
        .rect()
        .screen_y;
    assert!((next_y - old_y).abs() < 1.0, "historical anchor moved from {old_y} to {next_y}");
    assert_eq!(ui.composer.text(), DRAFT);
}
#[test]
fn visiting_empty_threads_does_not_cache_drafts_and_active_work_survives_navigation() {
    let (app, ui, _rx) = setup();
    for index in 0..80 {
        ui.select_view(&app, ViewKey {
            room: ROOM.into(),
            thread: Some(format!("$empty-{index}")),
        });
        assert_eq!(ui.model.borrow().drafts.len(), 1, "empty views must not grow the draft cache");
        assert_eq!(ui.save_drafts().drafts.len(), 1);
    }
    ui.select_view(&app, view());
    assert_eq!(ui.composer.text(), DRAFT);
    for (index, draft) in [
        Draft {
            reply: Some(EVENT.into()),
            context: "Reply to Alice".into(),
            ..Default::default()
        },
        Draft {
            edit: Some(EVENT.into()),
            before_edit: Some(DRAFT.into()),
            ..Default::default()
        },
    ]
    .into_iter()
    .enumerate()
    {
        ui.model.borrow_mut().draft = draft.clone();
        ui.select_view(&app, ViewKey {
            room: ROOM.into(),
            thread: Some(format!("$active-{index}")),
        });
        ui.select_view(&app, view());
        let model = ui.model.borrow();
        assert_eq!(model.draft.reply, draft.reply);
        assert_eq!(model.draft.edit, draft.edit);
        assert_eq!(model.draft.before_edit, draft.before_edit);
    }
}

#[test]
fn a_history_notice_keeps_the_viewport_and_draft_and_allows_an_immediate_retry() {
    let (app, ui, mut rx) = setup();
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.can_load_more = true;
    snapshot.history_is_historical = true;
    snapshot.history_has_newer = true;
    snapshot.messages = (0..64)
        .map(|index| message(&format!("$retry-{index}"), &format!("Retained message {index}")))
        .collect();
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    app.render(); // Measure the new scroll extent before issuing an absolute scroll.
    ui.timeline.scroll_to(0.0, 0.0);
    let (x, y) = find(&app.render(), "Load earlier messages");
    app.click(x, y);
    app.render();
    let position = ui.timeline.scroll_position();
    let before = ui.model.borrow().snapshot.clone();
    ui.receive(
        &app,
        BackendEvent::Notice("Could not load history: synthetic offline error".into()),
    );
    app.render();
    assert_eq!(ui.timeline.scroll_position(), position);
    assert_eq!(ui.model.borrow().snapshot, before);
    assert_eq!(ui.composer.text(), DRAFT);
    let (x, y) = find(&app.render(), "Load earlier messages");
    app.click(x, y);
    let requests = std::iter::from_fn(|| rx.try_recv().ok())
        .filter(|intent| matches!(intent, Intent::LoadMore(current) if current == &view()))
        .count();
    assert_eq!(requests, 2, "a failed history notice must not leave its control disabled");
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
    panic!("{text:?} missing from:\n{}", frame.text());
}
fn find_in_control(frame: &Capture, text: &str, control: &impl Widget) -> (u16, u16) {
    let rect = control.rect();
    let first_x = rect.screen_x.max(0.0) as u32;
    let first_y = rect.screen_y.max(0.0) as u32;
    let last_x = (rect.screen_x + f64::from(rect.width)).max(0.0) as u32;
    let last_y = (rect.screen_y + f64::from(rect.height)).max(0.0) as u32;
    for y in first_y..last_y.min(frame.height) {
        for x in first_x..last_x.min(frame.width) {
            let mut candidate = String::new();
            for column in x..last_x.min(frame.width) {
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
    panic!("{text:?} missing from scoped control");
}

fn click_message(app: &TestApp, body: &str) {
    let (x, y) = find(&app.render(), body);
    app.click(x, y);
}
fn right_menu(app: &TestApp, ui: &ClientUi) {
    let (x, y) = find(&app.render(), BODY);
    app.mouse(MouseEventKind::Down(MouseButton::Right), x, y);
    app.mouse(MouseEventKind::Up(MouseButton::Right), x, y);
    assert!(ui.model.borrow().dialog == Some(Dialog::MessageActions));
}
fn choose(ui: &ClientUi, app: &TestApp, action: message_interaction::Action) {
    let index = ui
        .model
        .borrow()
        .message_action_choices
        .iter()
        .position(|choice| *choice == action)
        .unwrap();
    ui.modal_list.select(index);
    app.press("enter");
}
fn no_sends(rx: &mut tokio::sync::mpsc::UnboundedReceiver<Intent>) {
    for intent in std::iter::from_fn(|| rx.try_recv().ok()) {
        assert!(!matches!(intent, Intent::Send { .. }), "message controls must not send the draft");
    }
}

#[test]
fn ordinary_click_exposes_one_compact_strip_inside_only_the_selected_message() {
    let (app, ui, mut rx) = setup();
    click_message(&app, BODY);
    let frame = app.render();
    assert_eq!(ui.model.borrow().selected_message, Some(0));
    assert!(ui.model.borrow().dialog.is_none());
    assert!(
        frame.text().contains("Reply") &&
            frame.text().contains("React") &&
            frame.text().contains("More")
    );
    assert!(!frame.text().contains("Download"), "less common actions belong in More");
    let first_parent = ui.message_actions.parent().unwrap().id();
    click_message(&app, "Another message in this room");
    app.render();
    assert_eq!(ui.model.borrow().selected_message, Some(1));
    assert_ne!(ui.message_actions.parent().unwrap().id(), first_parent);
    assert_eq!(ui.composer.text(), DRAFT);
    no_sends(&mut rx);
}

#[test]
fn dragging_text_and_modified_clicks_never_select_a_message_or_open_its_menu() {
    let (app, ui, mut rx) = setup();
    let (x, y) = find(&app.render(), BODY);
    app.drag((x, y), (x + 15, y));
    assert!(app.selected_text().is_some());
    assert!(ui.model.borrow().selected_message.is_none());
    assert!(!ui.message_actions.is_visible());
    app.mouse(MouseEventKind::Down(MouseButton::Right), x, y);
    app.mouse(MouseEventKind::Up(MouseButton::Right), x, y);
    assert!(
        ui.model.borrow().dialog.is_none(),
        "right click must preserve existing text selection"
    );
    app.clear_selection();
    for kind in [
        MouseEventKind::Down(MouseButton::Left),
        MouseEventKind::Up(MouseButton::Left),
    ] {
        app.event(Event::Mouse(MouseEvent { kind, x, y, modifiers: Modifiers::CTRL }));
    }
    assert!(ui.model.borrow().selected_message.is_none());
    assert!(ui.model.borrow().dialog.is_none());
    assert_eq!(ui.composer.text(), DRAFT);
    no_sends(&mut rx);
}

#[test]
fn more_and_right_click_open_the_same_bounded_keyboard_action_menu() {
    let (app, ui, mut rx) = setup();
    click_message(&app, BODY);
    let (x, y) = find(&app.render(), "More");
    app.click(x, y);
    assert!(ui.model.borrow().dialog == Some(Dialog::MessageActions));
    let choices = ui.model.borrow().message_action_choices.clone();
    let frame = app.render();
    assert!(
        frame.text().contains("Edit") &&
            frame.text().contains("Copy") &&
            frame.text().contains("Download")
    );
    assert!(ui.modal.rect().width <= 50.0);
    app.press("escape");
    right_menu(&app, &ui);
    assert_eq!(choices, ui.model.borrow().message_action_choices);
    assert!(ui.modal_list.is_focused());
    app.press("enter");
    assert_eq!(ui.model.borrow().draft.reply.as_deref(), Some(EVENT));
    assert!(ui.composer.is_focused());
    assert_eq!(ui.composer.text(), DRAFT);
    no_sends(&mut rx);
}

#[test]
fn menu_arrow_navigation_and_space_activate_the_chosen_thread_without_sending() {
    let (app, ui, mut rx) = setup();
    right_menu(&app, &ui);
    app.press("down");
    app.press("down");
    app.press("space");
    assert_eq!(
        ui.model.borrow().view,
        Some(ViewKey { room: ROOM.into(), thread: Some(EVENT.into()) })
    );
    assert!(std::iter::from_fn(|| rx.try_recv().ok()).any(|intent| matches!(intent, Intent::View(ViewKey { thread: Some(event), .. }) if event == EVENT)));
    assert!(ui.model.borrow().dialog.is_none());
    no_sends(&mut rx);
}

#[test]
fn live_history_changes_keep_menu_target_and_edit_uses_the_latest_authorized_body() {
    let (app, ui, mut rx) = setup();
    right_menu(&app, &ui);
    show(&ui, &app, vec![
        message("$inserted", "New history"),
        message(EVENT, "Updated authoritative body"),
        message("$other", "Another message in this room"),
    ]);
    assert_eq!(ui.model.borrow().message_action_target.as_ref().unwrap().event, EVENT);
    choose(&ui, &app, message_interaction::Action::Edit);
    assert_eq!(ui.model.borrow().draft.edit.as_deref(), Some(EVENT));
    assert_eq!(ui.composer.text(), "Updated authoritative body");
    assert_eq!(ui.model.borrow().draft.before_edit.as_deref(), Some(DRAFT));
    no_sends(&mut rx);
}

#[test]
fn removed_targets_and_revoked_ownership_cannot_retarget_an_existing_action() {
    let (app, ui, mut rx) = setup();
    let target = message_interaction::Target {
        view: view(),
        event: EVENT.into(),
        transaction_id: None,
    };
    right_menu(&app, &ui);
    let edit = ui
        .model
        .borrow()
        .message_action_choices
        .iter()
        .position(|action| *action == message_interaction::Action::Edit)
        .unwrap();
    ui.modal_list.select(edit);
    let mut other_owned = message(EVENT, BODY);
    other_owned.own = false;
    show(&ui, &app, vec![other_owned]);
    assert!(ui.model.borrow().dialog.is_none());
    ui.execute_message_action(&app, &target, message_interaction::Action::Edit);
    assert!(ui.model.borrow().draft.edit.is_none());
    show(&ui, &app, vec![message("$replacement", "A different message")]);
    ui.execute_message_action(&app, &target, message_interaction::Action::Reply);
    assert!(ui.model.borrow().draft.reply.is_none());
    assert_eq!(ui.composer.text(), DRAFT);
    no_sends(&mut rx);
}

#[test]
fn selecting_a_message_keeps_its_native_text_identity_for_double_click_word_selection() {
    let (app, ui, mut rx) = setup();
    let (x, y) = find(&app.render(), BODY);
    app.click(x, y);
    let first_card = ui.message_actions.parent().unwrap().id();
    app.click(x, y);
    assert!(app.selected_text().is_some_and(|text| text.contains("An")));
    assert_eq!(
        ui.message_actions.parent().unwrap().id(),
        first_card,
        "plain selection must not rebuild the message body"
    );
    assert!(ui.model.borrow().dialog.is_none());
    assert_eq!(ui.composer.text(), DRAFT);
    no_sends(&mut rx);
}

#[test]
fn an_already_selected_menu_row_activates_on_release_once_and_a_drag_cancels_it() {
    let (app, ui, mut rx) = setup();
    right_menu(&app, &ui);
    let (x, y) = find_in_control(&app.render(), "Reply", &ui.modal_list);
    app.mouse(MouseEventKind::Down(MouseButton::Left), x, y);
    assert!(ui.model.borrow().dialog == Some(Dialog::MessageActions));
    assert!(
        ui.model.borrow().draft.reply.is_none(),
        "mouse press only selects; it must not activate Reply"
    );
    app.mouse(MouseEventKind::Drag(MouseButton::Left), x + 2, y);
    app.mouse(MouseEventKind::Up(MouseButton::Left), x + 2, y);
    assert!(ui.model.borrow().dialog == Some(Dialog::MessageActions));
    assert!(ui.model.borrow().draft.reply.is_none());
    app.click(x, y);
    assert!(ui.model.borrow().dialog.is_none());
    assert_eq!(ui.model.borrow().draft.reply.as_deref(), Some(EVENT));
    assert_eq!(ui.composer.text(), DRAFT);
    no_sends(&mut rx);
}

#[test]
fn the_single_selected_strip_wraps_complete_controls_on_a_narrow_terminal() {
    let (app, ui, mut rx) = setup();
    let mut target = message(EVENT, BODY);
    target.reactions = vec![("👍".into(), 1)];
    show(&ui, &app, vec![target]);
    click_message(&app, BODY);
    app.resize(28, 24);
    app.render();
    let strip = ui.message_actions.rect();
    assert!(strip.height >= 2.0, "contextual controls should wrap instead of being clipped");
    for action in ui.message_actions.children() {
        let rect = action.rect();
        assert_eq!(rect.height, 1.0);
        assert!(rect.screen_x >= strip.screen_x);
        assert!(rect.screen_x + f64::from(rect.width) <= strip.screen_x + f64::from(strip.width));
        assert!(rect.screen_y + 1.0 <= strip.screen_y + f64::from(strip.height));
    }
    assert_eq!(ui.composer.text(), DRAFT);
    no_sends(&mut rx);
}

#[test]
fn control_k_selects_the_latest_message_and_arrow_r_replies_without_changing_the_draft() {
    let (app, ui, mut rx) = setup();
    app.press("ctrl+k");
    assert_eq!(ui.focused_message_target(&app).unwrap().event, "$other");
    assert_eq!(ui.model.borrow().selected_message, Some(1));
    assert_eq!(ui.composer.text(), DRAFT);
    app.press("up");
    assert_eq!(ui.focused_message_target(&app).unwrap().event, EVENT);
    app.press("r");
    assert!(ui.composer.is_focused());
    assert_eq!(ui.model.borrow().draft.reply.as_deref(), Some(EVENT));
    assert_eq!(ui.composer.text(), DRAFT);
    assert_ne!(ui.status.text(), message_interaction::KEYBOARD_HINT);
    no_sends(&mut rx);
}

#[test]
fn raw_home_row_shortcuts_focus_panes_without_using_mission_control_or_breaking_backspace() {
    let (app, ui, mut rx) = setup();
    for (messages, composer) in [
        (b"\x0b".as_slice(), b"\x0a".as_slice()),
        (b"\x1b[107;5u".as_slice(), b"\x1b[106;5u".as_slice()),
    ] {
        app.feed(messages);
        assert_eq!(ui.focused_message_target(&app).unwrap().event, "$other");
        app.feed(composer);
        assert!(ui.composer.is_focused());
        assert_eq!(ui.composer.text(), DRAFT);
    }
    app.feed(b"\x1b[104;5u"); // Enhanced terminals distinguish Ctrl+H from Backspace.
    assert!(ui.rooms.is_focused());
    app.feed(b"\x0c");
    assert!(ui.composer.is_focused());
    for backspace in [b"\x7f", b"\x08"] {
        app.type_text("x");
        app.feed(backspace);
        assert!(ui.composer.is_focused());
        assert_eq!(ui.composer.text(), DRAFT);
    }
    app.press("shift+enter");
    assert_eq!(ui.composer.text(), format!("{DRAFT}\n"));
    assert_eq!(commands::shortcut_action(&KeyEvent::from_shortcut("ctrl+up").unwrap()), None);
    no_sends(&mut rx);
}

#[test]
fn keyboard_message_react_copy_more_and_escape_preserve_the_composer_and_existing_context() {
    let (app, ui, mut rx) = setup();
    app.press("ctrl+k");
    app.press("y");
    assert_eq!(ui.focused_message_target(&app).unwrap().event, "$other");
    let copy_notice = ui.status.text();
    assert!(copy_notice.contains("Copied") || copy_notice.contains("Clipboard"));
    app.press("ctrl+j");
    assert!(ui.composer.is_focused());
    assert_eq!(ui.status.text(), copy_notice, "returning to compose must preserve outcome notices");
    app.press("ctrl+k");
    app.press("e");
    assert!(ui.model.borrow().dialog == Some(Dialog::Reaction));
    assert_eq!(ui.model.borrow().reaction_target.as_ref().unwrap().1, "$other");
    app.press("escape");
    assert_eq!(ui.focused_message_target(&app).unwrap().event, "$other");
    app.press("enter");
    assert!(ui.model.borrow().dialog == Some(Dialog::MessageActions));
    app.press("escape");
    {
        let mut m = ui.model.borrow_mut();
        m.draft.reply = Some("$existing-reply".into());
        m.draft.context = "Keep my existing reply context".into();
    }
    app.press("escape");
    assert!(ui.composer.is_focused());
    assert!(ui.model.borrow().selected_message.is_none());
    assert_eq!(ui.model.borrow().draft.reply.as_deref(), Some("$existing-reply"));
    assert_eq!(ui.model.borrow().draft.context, "Keep my existing reply context");
    assert_eq!(ui.composer.text(), DRAFT);
    no_sends(&mut rx);
}

#[test]
fn keyboard_navigation_skips_unactionable_rows_and_clamps_at_the_loaded_boundaries() {
    let (app, ui, mut rx) = setup();
    let mut pending = message("$pending", "Still sending");
    pending.pending = true;
    show(&ui, &app, vec![
        message("$old", "Oldest message"),
        MessageItem {
            body: "Untargetable row".into(),
            ..Default::default()
        },
        message("$middle", "Middle message"),
        pending,
        message("$new", "Newest message"),
    ]);
    app.press("ctrl+k");
    assert_eq!(ui.focused_message_target(&app).unwrap().event, "$new");
    app.press("up");
    assert_eq!(ui.focused_message_target(&app).unwrap().event, "$middle");
    app.press("k");
    app.press("up");
    assert_eq!(ui.focused_message_target(&app).unwrap().event, "$old");
    app.press("j");
    app.press("down");
    app.press("down");
    assert_eq!(ui.focused_message_target(&app).unwrap().event, "$new");
    assert_eq!(ui.composer.text(), DRAFT);
    no_sends(&mut rx);
}

#[test]
fn live_snapshots_keep_keyboard_focus_on_the_same_event_and_removal_returns_to_composing() {
    let (app, ui, mut rx) = setup();
    app.press("ctrl+k");
    show(&ui, &app, vec![
        message("$history", "Earlier history"),
        message(EVENT, BODY),
        message("$other", "Edited selected message"),
        message("$arrival", "Newly arrived message"),
    ]);
    app.render();
    assert_eq!(ui.focused_message_target(&app).unwrap().event, "$other");
    assert_eq!(ui.model.borrow().selected_message, Some(2));
    show(&ui, &app, vec![message("$replacement", "Replacement after removal")]);
    assert!(ui.composer.is_focused());
    assert!(ui.model.borrow().selected_message.is_none());
    app.press("r");
    assert!(
        ui.model.borrow().draft.reply.is_none(),
        "a removed target must never silently become its replacement"
    );
    assert_eq!(ui.composer.text(), format!("{DRAFT}r"));
    no_sends(&mut rx);
}

#[test]
fn keyboard_traversal_reveals_each_focused_message_after_layout() {
    let (app, ui, mut rx) = setup();
    show(
        &ui,
        &app,
        (0..30)
            .map(|index| {
                message(&format!("$message-{index}"), &format!("Keyboard message {index:02}"))
            })
            .collect(),
    );
    app.resize(75, 22);
    app.render();
    app.press("ctrl+k");
    assert!(app.render().text().contains("Keyboard message 29"));
    let bottom = ui.timeline.scroll_position().1;
    for _ in 0..29 {
        app.press("up");
    }
    let frame = app.render();
    assert_eq!(ui.focused_message_target(&app).unwrap().event, "$message-0");
    assert!(frame.text().contains("Keyboard message 00"));
    assert!(ui.timeline.scroll_position().1 < bottom);
    let focused = app.focused().unwrap().rect();
    let viewport = ui.timeline.rect();
    assert!(focused.screen_y >= viewport.screen_y);
    assert!(
        focused.screen_y + f64::from(focused.height) <=
            viewport.screen_y + f64::from(viewport.height)
    );
    no_sends(&mut rx);
}

#[test]
fn message_edges_use_gg_and_uppercase_g_without_loading_history_or_changing_drafts() {
    let (app, ui, mut rx) = setup();
    show(
        &ui,
        &app,
        (0..60)
            .map(|index| message(&format!("$edge-{index}"), &format!("Edge message {index:02}")))
            .collect(),
    );
    app.resize(90, 28);
    app.render();
    app.press("ctrl+k");
    let last = ui.focused_message_target(&app).unwrap();
    app.press("g");
    assert_eq!(ui.focused_message_target(&app), Some(last));
    app.feed(b"\x1b[103;1:3u"); // Enhanced g release must not cancel the sequence.
    app.press("g");
    app.render();
    assert_eq!(ui.focused_message_target(&app).unwrap().event, "$edge-0");
    assert_eq!(ui.timeline.scroll_position().1, 0.0);
    app.feed(b"G"); // Legacy uppercase, without enhanced modifier information.
    app.render();
    assert_eq!(ui.focused_message_target(&app).unwrap().event, "$edge-59");
    assert!(app.render().text().contains("Edge message 59"));
    app.press("g");
    app.press("k"); // A different key cancels the pending sequence.
    let previous = ui.focused_message_target(&app).unwrap();
    app.press("g");
    assert_eq!(ui.focused_message_target(&app), Some(previous));
    app.press("ctrl+j");
    app.type_text("gGp");
    assert_eq!(ui.composer.text(), format!("{DRAFT}gGp"));
    app.press("ctrl+k");
    let last = ui.focused_message_target(&app).unwrap();
    app.press("g"); // Focus changes also cancel a pending sequence.
    assert_eq!(ui.focused_message_target(&app), Some(last));
    app.press("g");
    app.render();
    app.press("shift+g");
    app.render();
    assert_eq!(ui.focused_message_target(&app).unwrap().event, "$edge-59");
    let intents: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
    assert!(!intents.iter().any(|intent| {
        matches!(intent, Intent::LoadMore(_) | Intent::Latest(_) | Intent::Send { .. })
    }));
}

#[test]
fn earlier_history_has_a_message_key_and_searchable_command_guarded_by_live_availability() {
    let (app, ui, mut rx) = setup();
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.can_load_more = true;
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    app.press("ctrl+k");
    let target = ui.focused_message_target(&app).unwrap();
    app.press("p");
    assert!(
        std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent, Intent::LoadMore(current) if current == view()))
    );
    assert_eq!(ui.focused_message_target(&app), Some(target.clone()));
    assert_eq!(ui.composer.text(), DRAFT);
    app.press("ctrl+shift+p");
    app.type_text("Load earlier messages");
    app.press("enter");
    assert!(
        std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent, Intent::LoadMore(current) if current == view()))
    );
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.can_load_more = false;
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    ui.focus_message_target(&app, &target);
    app.press("p");
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent, Intent::LoadMore(_)))
    );
    app.press("ctrl+shift+p");
    app.type_text("Load earlier messages");
    assert!(!ui.model.borrow().palette_actions.contains(&Action::LoadOlder));
    app.press("escape");
    assert_eq!(ui.composer.text(), DRAFT);
}

#[test]
fn control_u_and_d_jump_by_viewport_rows_keep_the_target_visible_and_clamp_at_the_ends() {
    let (app, ui, mut rx) = setup();
    show(
        &ui,
        &app,
        (0..60)
            .map(|index| {
                message(&format!("$page-{index}"), &format!("Half-page message {index:02}"))
            })
            .collect(),
    );
    app.resize(90, 28);
    app.render();
    app.press("ctrl+k");
    app.render();
    let half = (f64::from(ui.timeline.rect().height) / 2.0).floor();
    let bottom = ui.timeline.scroll_position().1;
    app.feed(b"\x15"); // Legacy Ctrl+U.
    app.render();
    let first_jump = ui.timeline.scroll_position().1;
    assert!(
        (bottom - first_jump - half).abs() <= 1.0,
        "expected half a viewport ({half}), moved {}",
        bottom - first_jump
    );
    let selected = ui.model.borrow().selected_message.unwrap();
    assert!(selected < 58, "jump skips multiple short messages");
    let focused = app.focused().unwrap().rect();
    let viewport = ui.timeline.rect();
    assert!(focused.screen_y < viewport.screen_y + f64::from(viewport.height));
    assert!(focused.screen_y + f64::from(focused.height) > viewport.screen_y);
    app.press("r");
    assert_eq!(ui.model.borrow().draft.reply, Some(format!("$page-{selected}")));
    assert_eq!(ui.composer.text(), DRAFT);
    app.press("escape");
    app.press("ctrl+k");
    for _ in 0..50 {
        app.press("ctrl+u");
        app.render();
    }
    assert_eq!(ui.timeline.scroll_position().1, 0.0);
    assert_eq!(ui.focused_message_target(&app).unwrap().event, "$page-0");
    let before = ui.timeline.scroll_position().1;
    app.feed(b"\x1b[100;5u"); // Enhanced Ctrl+D.
    app.render();
    assert!((ui.timeline.scroll_position().1 - before - half).abs() <= 1.0);
    for _ in 0..50 {
        app.press("ctrl+d");
        app.render();
    }
    assert_eq!(ui.focused_message_target(&app).unwrap().event, "$page-59");
    assert!(app.render().text().contains("Half-page message 59"));
    assert_eq!(ui.composer.text(), DRAFT);
    no_sends(&mut rx);
}

#[test]
fn half_page_keys_scroll_inside_one_tall_message_and_leave_editor_and_dialog_keys_alone() {
    let (app, ui, mut rx) = setup();
    let body = (0..100)
        .map(|line| format!("Long message line {line:03}"))
        .collect::<Vec<_>>()
        .join("\n");
    show(&ui, &app, vec![message(EVENT, &body)]);
    app.resize(90, 28);
    app.render();
    app.press("ctrl+k");
    app.render();
    let before = ui.timeline.scroll_position().1;
    app.press("ctrl+d");
    app.render();
    let half = (f64::from(ui.timeline.rect().height) / 2.0).floor();
    assert!((ui.timeline.scroll_position().1 - before - half).abs() <= 1.0);
    assert_eq!(ui.focused_message_target(&app).unwrap().event, EVENT);
    app.press("ctrl+u");
    app.render();
    assert!((ui.timeline.scroll_position().1 - before).abs() <= 1.0);
    app.press("ctrl+j");
    app.press("ctrl+u");
    assert!(ui.composer.is_focused());
    assert_eq!(ui.composer.text(), "");
    app.type_text("abcd");
    app.press("home");
    app.press("ctrl+d");
    assert_eq!(ui.composer.text(), "bcd");
    app.press("ctrl+o");
    assert!(ui.model.borrow().dialog == Some(Dialog::Upload));
    app.type_text("temporary");
    app.press("ctrl+u");
    assert_eq!(ui.modal_input.value(), "");
    assert!(ui.modal_input.is_focused());
    app.press("escape");
    assert!(ui.composer.is_focused());
    assert_eq!(ui.composer.text(), "bcd");
    no_sends(&mut rx);
}

#[test]
fn message_keys_do_not_intercept_editor_typing_text_selection_or_reaction_chip_focus() {
    let (app, ui, mut rx) = setup();
    app.type_text("reykj");
    assert_eq!(ui.composer.text(), format!("{DRAFT}reykj"));
    assert!(ui.model.borrow().dialog.is_none());
    let (x, y) = find(&app.render(), BODY);
    app.drag((x, y), (x + 12, y));
    assert!(app.selected_text().is_some());
    assert!(!ui.handle_message_key(&app, &KeyEvent::from_shortcut("r").unwrap()));
    app.clear_selection();
    let mut reacted = message(EVENT, BODY);
    reacted.reactions = vec![("👍".into(), 1)];
    show(&ui, &app, vec![reacted]);
    app.press("ctrl+k");
    app.press("tab");
    let focused = app.focused().unwrap().id();
    assert_ne!(focused, ui.message_actions.parent().unwrap().id());
    app.press("e");
    assert!(ui.model.borrow().dialog.is_none());
    assert_eq!(app.focused().unwrap().id(), focused);
    assert_eq!(ui.composer.text(), format!("{DRAFT}reykj"));
    no_sends(&mut rx);
}

#[test]
fn unsupported_media_edit_controls_and_stale_actions_preserve_the_unsent_draft() {
    let (app, ui, mut rx) = setup();
    for label in [
        "[Image: photo.png]",
        "[Video: clip.mov]",
        "[Gallery: 2 items]",
        "[Poll]",
        "[Sticker]",
    ] {
        let mut unsupported = message(EVENT, label);
        unsupported.can_edit = false;
        show(&ui, &app, vec![unsupported.clone()]);
        assert!(
            !message_interaction::actions(&unsupported)
                .contains(&message_interaction::Action::Edit)
        );
        assert!(
            message_interaction::actions(&unsupported)
                .contains(&message_interaction::Action::Reply)
        );
        assert!(
            message_interaction::actions(&unsupported)
                .contains(&message_interaction::Action::React)
        );
        let target = message_interaction::Target::new(&view(), &unsupported).unwrap();
        ui.execute_message_action(&app, &target, message_interaction::Action::Edit);
        ui.reply(&app, &unsupported, true); // Defensive check for programmatic/stale invocation too.
        assert_eq!(ui.composer.text(), DRAFT);
        assert!(ui.model.borrow().draft.edit.is_none());
        assert!(ui.status.text().contains("kept unchanged"));
        no_sends(&mut rx);
    }
    // A once-open text action cannot edit a target whose authoritative type changed.
    show(&ui, &app, vec![message(EVENT, BODY)]);
    right_menu(&app, &ui);
    let edit = ui
        .model
        .borrow()
        .message_action_choices
        .iter()
        .position(|action| *action == message_interaction::Action::Edit)
        .unwrap();
    ui.modal_list.select(edit);
    let mut changed = message(EVENT, "[Gallery: 2 items]");
    changed.can_edit = false;
    show(&ui, &app, vec![changed]);
    assert!(ui.model.borrow().dialog.is_none());
    assert_eq!(ui.composer.text(), DRAFT);
    no_sends(&mut rx);
}
