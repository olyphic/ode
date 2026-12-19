//! Received reply context, inspector identity and reference navigation through native widgets.
use opentui::testing::TestApp;

use super::*;

const ROOM: &str = "!context:example.org";
const ORIGINAL: &str = "$original";
const REPLY: &str = "$reply";

fn view() -> ViewKey {
    ViewKey { room: ROOM.into(), thread: None }
}

fn message(id: &str, body: &str) -> MessageItem {
    MessageItem {
        id: Some(id.into()),
        sender: "Bob".into(),
        sender_id: "@bob:example.org".into(),
        body: body.into(),
        time: "2026-11-22 10:42".into(),
        ..Default::default()
    }
}

fn reply(availability: ReplyAvailability) -> MessageItem {
    MessageItem {
        reply: Some(ReplyContext {
            event: ORIGINAL.into(),
            sender: "Bob".into(),
            sender_id: "@bob:example.org".into(),
            body: if availability == ReplyAvailability::Ready {
                "Original received ALPHA".into()
            } else {
                String::new()
            },
            availability,
            thread: None,
        }),
        ..message(REPLY, "Received answer BRAVO")
    }
}

fn snapshot(ui: &ClientUi, messages: Vec<MessageItem>) -> Snapshot {
    Snapshot {
        view: Some(view()),
        messages,
        ..ui.model.borrow().snapshot.clone()
    }
}

fn setup(loaded: bool) -> (TestApp, ClientUi, tokio::sync::mpsc::UnboundedReceiver<Intent>) {
    let app = TestApp::with_options(120, 40, appearance::options());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = ClientUi::build(&app, "@you:example.org", Some(tx.into()), false);
    ui.receive(
        &app,
        BackendEvent::Snapshot(Snapshot {
            rooms: vec![RoomItem {
                id: ROOM.into(),
                name: "Context room".into(),
                ..Default::default()
            }],
            ..Default::default()
        }),
    );
    let mut messages = vec![];
    if loaded {
        messages.push(message(ORIGINAL, "Original received ALPHA"));
    }
    messages.push(reply(if loaded {
        ReplyAvailability::Ready
    } else {
        ReplyAvailability::NotLoaded
    }));
    ui.receive(&app, BackendEvent::Snapshot(snapshot(&ui, messages)));
    app.type_text("Keep current draft");
    app.render();
    while rx.try_recv().is_ok() {}
    (app, ui, rx)
}

fn resolve_for_follow(
    app: &App,
    ui: &ClientUi,
    rx: &mut tokio::sync::mpsc::UnboundedReceiver<Intent>,
    thread: Option<String>,
) {
    let (request, source) = std::iter::from_fn(|| rx.try_recv().ok())
        .find_map(|intent| {
            if let Intent::ResolveReply { request, source, .. } = intent {
                Some((request, source))
            } else {
                None
            }
        })
        .unwrap();
    let context = ReplyContext {
        thread,
        ..reply(ReplyAvailability::Ready).reply.unwrap()
    };
    ui.receive(app, BackendEvent::ReplyResolved { view: view(), source, request, context });
}

fn focused(ui: &ClientUi, app: &App) -> String {
    ui.focused_message_target(app).unwrap().event
}

#[test]
fn received_quote_inspection_stays_anchored_and_redaction_erases_the_original_everywhere() {
    let (app, ui, mut rx) = setup(true);
    assert!(app.render().text().contains("↳ Bob: Original received ALPHA"));
    app.press("ctrl+k");
    app.press("i");
    assert!(ui.inspector_visible());
    assert!(ui.details_body.is_focused());
    assert!(app.render().text().contains("Jump to original"));
    app.press("ctrl+h");
    app.press("up");
    assert_eq!(focused(&ui, &app), ORIGINAL);
    assert_eq!(ui.message_details.borrow().target.as_ref().unwrap().event, REPLY);
    let mut removed = reply(ReplyAvailability::Redacted);
    removed.reply.as_mut().unwrap().body.clear();
    ui.receive(
        &app,
        BackendEvent::Snapshot(snapshot(&ui, vec![message(ORIGINAL, "[Redacted]"), removed])),
    );
    let screen = app.render().text();
    assert!(!screen.contains("Original received ALPHA"));
    assert!(screen.contains("Message removed"));
    assert_eq!(ui.composer.text(), "Keep current draft");
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent, Intent::Send { .. }))
    );
}

#[test]
fn following_loaded_original_and_back_preserves_draft_changes_made_after_the_jump() {
    let (app, ui, mut rx) = setup(true);
    app.press("ctrl+k");
    app.press("o");
    assert_eq!(focused(&ui, &app), ORIGINAL, "focus immediately after o");
    app.render();
    assert_eq!(focused(&ui, &app), ORIGINAL);
    assert!(app.render().text().contains("Back to reply · b"));
    app.press("ctrl+j");
    app.type_text(" with a new edit");
    app.press("ctrl+k");
    app.press("b");
    app.render();
    assert_eq!(focused(&ui, &app), REPLY);
    assert_eq!(ui.composer.text(), "Keep current draft with a new edit");
    assert!(ui.message_details.borrow().history.is_empty());
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent, Intent::Send { .. } | Intent::FocusEvent { .. }))
    );
}

#[test]
fn back_restores_the_measured_viewport_inside_a_tall_reply_after_native_layout() {
    let (app, ui, _rx) = setup(true);
    let mut messages = vec![message(ORIGINAL, "Original above the long conversation")];
    messages.extend((0..40).map(|index| {
        message(&format!("$filler-{index}"), &format!("Intervening message {index:02}"))
    }));
    let mut tall_reply = reply(ReplyAvailability::Ready);
    tall_reply.body = (0..80).map(|index| format!("Tall reply line {index:02}\n")).collect();
    messages.push(tall_reply);
    ui.receive(&app, BackendEvent::Snapshot(snapshot(&ui, messages)));
    app.render();
    app.press("ctrl+k");
    app.press("ctrl+d");
    app.press("ctrl+d");
    let before = app.render();
    let target = ui.focused_message_target(&app).unwrap();
    assert_eq!(target.event, REPLY);
    let source_offset = ui
        .message_cards
        .borrow()
        .get(&target)
        .unwrap()
        .upgrade()
        .unwrap()
        .rect()
        .screen_y -
        ui.timeline.rect().screen_y;
    assert!(source_offset < -3.0, "fixture must scroll inside the tall reply");
    let visible_line = (0..80)
        .map(|index| format!("Tall reply line {index:02}"))
        .find(|line| before.text().contains(line))
        .unwrap();

    app.press("o");
    app.render();
    assert_eq!(focused(&ui, &app), ORIGINAL);
    app.press("b");
    let after = app.render();
    assert_eq!(focused(&ui, &app), REPLY);
    let restored_offset = ui
        .message_cards
        .borrow()
        .get(&target)
        .unwrap()
        .upgrade()
        .unwrap()
        .rect()
        .screen_y -
        ui.timeline.rect().screen_y;
    assert!(
        (restored_offset - source_offset).abs() < 1.0,
        "native layout changed the source anchor: before={source_offset}, after={restored_offset}"
    );
    assert!(after.text().contains(&visible_line), "return must restore the source's visible text");
    assert_eq!(ui.composer.text(), "Keep current draft");
}

#[test]
fn historical_same_window_back_preserves_tall_reply_viewport_despite_history_anchor() {
    let (app, ui, _rx) = setup(true);
    let mut messages = vec![message(ORIGINAL, "Original above the long conversation")];
    messages.extend((0..40).map(|index| {
        message(&format!("$filler-{index}"), &format!("Intervening message {index:02}"))
    }));
    let mut tall_reply = reply(ReplyAvailability::Ready);
    tall_reply.body = (0..80).map(|index| format!("Tall reply line {index:02}\n")).collect();
    messages.push(tall_reply);
    let mut historical = snapshot(&ui, messages);
    historical.history_is_historical = true;
    historical.history_has_newer = true;
    ui.receive(&app, BackendEvent::Snapshot(historical));
    assert!(app.render().text().contains("Jump to latest"));
    app.press("ctrl+k");
    app.press("ctrl+d");
    app.press("ctrl+d");
    let before = app.render();
    let target = ui.focused_message_target(&app).unwrap();
    assert_eq!(target.event, REPLY);
    let source_offset = ui
        .message_cards
        .borrow()
        .get(&target)
        .unwrap()
        .upgrade()
        .unwrap()
        .rect()
        .screen_y -
        ui.timeline.rect().screen_y;
    assert!(source_offset < -3.0, "fixture must scroll inside the tall reply");
    let visible_line = (0..80)
        .map(|index| format!("Tall reply line {index:02}"))
        .find(|line| before.text().contains(line))
        .unwrap();

    app.press("o");
    assert!(
        app.render().text().contains("Original above the long conversation"),
        "following a reference must reveal its target, not just assign focus"
    );
    assert_eq!(focused(&ui, &app), ORIGINAL);
    assert!(ui.model.borrow().snapshot.history_is_historical);
    assert!(
        ui.model
            .borrow()
            .snapshot
            .messages
            .iter()
            .any(|message| message.id.as_deref() == Some(REPLY))
    );
    app.press("b");
    let after = app.render();
    assert_eq!(focused(&ui, &app), REPLY);
    let restored_offset = ui
        .message_cards
        .borrow()
        .get(&target)
        .unwrap()
        .upgrade()
        .unwrap()
        .rect()
        .screen_y -
        ui.timeline.rect().screen_y;
    assert!(
        (restored_offset - source_offset).abs() < 1.0,
        "native layout changed the source anchor: before={source_offset}, after={restored_offset}"
    );
    assert!(after.text().contains(&visible_line), "return must restore the source's visible text");
    assert!(
        ui.model.borrow().snapshot.history_is_historical,
        "reference return must not choose Latest"
    );
    assert_eq!(ui.composer.text(), "Keep current draft");
}

#[test]
fn explicit_preview_accepts_live_invalidation_and_ignores_stale_request_ids() {
    let (app, ui, mut rx) = setup(false);
    app.press("ctrl+k");
    app.press("i");
    let (request, source, target) = std::iter::from_fn(|| rx.try_recv().ok())
        .find_map(|intent| {
            if let Intent::ResolveReply { request, source, target, .. } = intent {
                Some((request, source, target))
            } else {
                None
            }
        })
        .unwrap();
    let ready = reply(ReplyAvailability::Ready).reply.unwrap();
    ui.receive(&app, BackendEvent::ReplyResolved {
        view: view(),
        source: source.clone(),
        request,
        context: ready.clone(),
    });
    assert!(app.render().text().contains("Original received ALPHA"));
    ui.receive(
        &app,
        BackendEvent::Snapshot(snapshot(&ui, vec![reply(ReplyAvailability::NotLoaded)])),
    );
    assert!(
        app.render().text().contains("Original received ALPHA"),
        "unrelated snapshot must not discard explicit preview"
    );
    ui.receive(&app, BackendEvent::ReplyResolved {
        view: view(),
        source: source.clone(),
        request: request + 1,
        context: ReplyContext::unavailable(target.clone(), ReplyAvailability::Unavailable),
    });
    assert!(app.render().text().contains("Original received ALPHA"));
    ui.receive(&app, BackendEvent::ReplyResolved {
        view: view(),
        source,
        request,
        context: ReplyContext::unavailable(target, ReplyAvailability::Redacted),
    });
    assert!(!app.render().text().contains("Original received ALPHA"));
    assert!(app.render().text().contains("Message removed"));
}

#[test]
fn focused_event_completion_before_snapshot_waits_for_the_actual_target() {
    let (app, ui, mut rx) = setup(false);
    app.press("ctrl+k");
    app.press("o");
    resolve_for_follow(&app, &ui, &mut rx, None);
    let request = std::iter::from_fn(|| rx.try_recv().ok())
        .find_map(|intent| {
            if let Intent::FocusEvent { request, .. } = intent {
                Some(request)
            } else {
                None
            }
        })
        .unwrap();
    ui.receive(&app, BackendEvent::EventFocused {
        view: view(),
        event: ORIGINAL.into(),
        request,
        result: Ok(()),
    });
    assert_eq!(focused(&ui, &app), REPLY);
    ui.receive(
        &app,
        BackendEvent::Snapshot(snapshot(&ui, vec![message(ORIGINAL, "Fetched original")])),
    );
    app.render();
    assert_eq!(focused(&ui, &app), ORIGINAL);
    assert_eq!(ui.composer.text(), "Keep current draft");
}

#[test]
fn cross_thread_snapshot_before_completion_is_staged_without_overwriting_source_draft() {
    let (app, ui, mut rx) = setup(false);
    let destination = ViewKey { room: ROOM.into(), thread: Some("$thread".into()) };
    let mut threaded = reply(ReplyAvailability::NotLoaded);
    threaded.reply.as_mut().unwrap().thread = destination.thread.clone();
    ui.receive(&app, BackendEvent::Snapshot(snapshot(&ui, vec![threaded])));
    app.press("ctrl+k");
    app.press("o");
    resolve_for_follow(&app, &ui, &mut rx, destination.thread.clone());
    let request = std::iter::from_fn(|| rx.try_recv().ok())
        .find_map(|intent| {
            if let Intent::FocusEvent { request, .. } = intent {
                Some(request)
            } else {
                None
            }
        })
        .unwrap();
    let focused_snapshot = Snapshot {
        view: Some(destination.clone()),
        messages: vec![message(ORIGINAL, "Thread original")],
        ..Default::default()
    };
    ui.receive(&app, BackendEvent::Snapshot(focused_snapshot));
    assert_eq!(ui.model.borrow().view.as_ref(), Some(&view()));
    assert_eq!(ui.composer.text(), "Keep current draft");
    ui.receive(&app, BackendEvent::EventFocused {
        view: destination.clone(),
        event: ORIGINAL.into(),
        request,
        result: Ok(()),
    });
    app.render();
    assert_eq!(ui.model.borrow().view.as_ref(), Some(&destination));
    assert_eq!(focused(&ui, &app), ORIGINAL);
    assert_eq!(ui.model.borrow().drafts.get(&view()).unwrap().text, "Keep current draft");
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent, Intent::View(_) | Intent::Send { .. }))
    );
}

#[test]
fn inspector_migrates_between_narrow_dialog_and_panel_without_cancelling_reply_draft() {
    let (app, ui, _rx) = setup(true);
    ui.model.borrow_mut().draft.reply = Some(ORIGINAL.into());
    app.resize(70, 24);
    app.render();
    app.press("ctrl+k");
    app.press("i");
    app.render();
    assert_eq!(ui.model.borrow().dialog, Some(Dialog::MessageDetails));
    assert!(app.render().text().contains("Jump to original"));
    app.resize(120, 40);
    app.render();
    assert!(ui.model.borrow().dialog.is_none());
    assert!(ui.details_body.is_focused());
    app.resize(70, 24);
    app.render();
    assert_eq!(ui.model.borrow().dialog, Some(Dialog::MessageDetails));
    app.press("escape");
    assert!(ui.model.borrow().dialog.is_none());
    assert_eq!(ui.composer.text(), "Keep current draft");
    assert_eq!(ui.model.borrow().draft.reply.as_deref(), Some(ORIGINAL));
}

#[test]
fn unsupported_self_reference_cannot_bypass_backend_checks_through_loaded_shortcut() {
    let (app, ui, mut rx) = setup(true);
    let mut self_reply = reply(ReplyAvailability::Unsupported);
    self_reply.reply.as_mut().unwrap().event = REPLY.into();
    ui.receive(&app, BackendEvent::Snapshot(snapshot(&ui, vec![self_reply])));
    app.press("ctrl+k");
    app.press("o");
    assert_eq!(focused(&ui, &app), REPLY);
    assert!(ui.message_details.borrow().history.is_empty());
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent, Intent::FocusEvent { .. }))
    );
}

#[test]
fn capability_gates_and_pending_inspection_follow_remote_transaction_identity() {
    let (app, ui, _rx) = setup(true);
    let blocked = MessageItem {
        capabilities: Some(MessageCapabilities::default()),
        ..message("$state", "Room changed")
    };
    let actions = message_interaction::actions(&blocked);
    assert!(!actions.contains(&message_interaction::Action::Reply));
    assert!(!actions.contains(&message_interaction::Action::React));
    assert!(actions.contains(&message_interaction::Action::Inspect));
    let pending = MessageItem {
        id: None,
        transaction_id: Some("txn".into()),
        pending: true,
        send_queue: Some(SendQueueItem { transaction_id: "txn".into(), ..Default::default() }),
        ..message("$unused", "Pending content")
    };
    ui.receive(&app, BackendEvent::Snapshot(snapshot(&ui, vec![pending])));
    app.press("ctrl+k");
    app.press("i");
    let remote = MessageItem {
        transaction_id: Some("txn".into()),
        ..message("$ack", "Pending content")
    };
    ui.receive(&app, BackendEvent::Snapshot(snapshot(&ui, vec![remote])));
    assert_eq!(ui.message_details.borrow().target.as_ref().unwrap().event, "$ack");
    assert!(
        ui.message_details
            .borrow()
            .target
            .as_ref()
            .unwrap()
            .transaction_id
            .is_none()
    );
    assert!(app.render().text().contains("Pending content"));
}

#[test]
fn inspector_uses_safe_body_and_readers_back_returns_to_the_inspected_message() {
    let (app, ui, _rx) = setup(true);
    let safe = MessageItem {
        inspection_body: Some("Spoiler concealed".into()),
        ..message(REPLY, "Hidden secret raw body")
    };
    ui.receive(&app, BackendEvent::Snapshot(snapshot(&ui, vec![safe])));
    app.press("ctrl+k");
    app.press("i");
    let frame = app.render();
    let rect = ui.details.rect();
    let panel = (rect.screen_y.max(0.0) as u32..
        (rect.screen_y.max(0.0) as u32 + rect.height as u32).min(frame.height))
        .map(|y| {
            frame
                .row(y)
                .chars()
                .skip(rect.screen_x.max(0.0) as usize)
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join("\n");
    assert!(panel.contains("Spoiler concealed"));
    assert!(!panel.contains("Hidden secret raw body"));
    let target = ui.message_details.borrow().target.clone().unwrap();
    ui.open_read_by(&app, target);
    ui.details_body.focus();
    app.press("b");
    assert!(!ui.model.borrow().read_by_in_panel);
    assert!(ui.inspector_visible());
    assert_eq!(ui.message_details.borrow().target.as_ref().unwrap().event, REPLY);
    assert!(ui.details_body.is_focused());
}

#[test]
fn narrow_readers_clear_leave_filter_and_back_returns_to_message_without_cancelling_draft() {
    let (app, ui, _rx) = setup(true);
    app.resize(70, 24);
    app.render();
    app.press("ctrl+k");
    app.press("i");
    let target = ui.message_details.borrow().target.clone().unwrap();
    ui.open_read_by(&app, target);
    assert_eq!(ui.model.borrow().dialog, Some(Dialog::ReadBy));
    ui.read_by_filter.set_value("Nobody");
    app.press("escape");
    assert!(ui.read_by_filter.value().is_empty());
    assert!(ui.read_by_filter.is_focused());
    assert_eq!(ui.model.borrow().dialog, Some(Dialog::ReadBy));
    app.press("escape");
    assert!(ui.modal_body.is_focused());
    app.press("b");
    assert_eq!(ui.model.borrow().dialog, Some(Dialog::MessageDetails));
    assert_eq!(ui.message_details.borrow().target.as_ref().unwrap().event, REPLY);
    assert!(app.render().text().contains("Jump to original"));
    app.press("escape");
    assert!(ui.model.borrow().dialog.is_none());
    assert_eq!(ui.composer.text(), "Keep current draft");
}

#[test]
fn failed_explicit_original_resolution_does_not_navigate_on_a_later_subscription_update() {
    let (app, ui, mut rx) = setup(false);
    app.press("ctrl+k");
    app.press("o");
    let (request, source) = std::iter::from_fn(|| rx.try_recv().ok())
        .find_map(|intent| {
            if let Intent::ResolveReply { request, source, .. } = intent {
                Some((request, source))
            } else {
                None
            }
        })
        .unwrap();
    ui.receive(&app, BackendEvent::ReplyResolved {
        view: view(),
        source: source.clone(),
        request,
        context: ReplyContext::unavailable(ORIGINAL.into(), ReplyAvailability::Inaccessible),
    });
    assert_eq!(focused(&ui, &app), REPLY);
    assert!(ui.message_details.borrow().history.is_empty());
    ui.receive(&app, BackendEvent::ReplyResolved {
        view: view(),
        source,
        request,
        context: reply(ReplyAvailability::Ready).reply.unwrap(),
    });
    assert_eq!(focused(&ui, &app), REPLY);
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent, Intent::FocusEvent { .. }))
    );
    assert_eq!(ui.composer.text(), "Keep current draft");
}

#[test]
fn original_capability_is_shared_by_menu_palette_and_execution() {
    let (app, ui, mut rx) = setup(false);
    for (event, availability, pending) in [
        (REPLY, ReplyAvailability::Ready, false),
        ("not-an-event-id", ReplyAvailability::Ready, false),
        (ORIGINAL, ReplyAvailability::Unsupported, false),
        (ORIGINAL, ReplyAvailability::Ready, true),
    ] {
        let mut invalid = reply(availability);
        invalid.reply.as_mut().unwrap().event = event.into();
        invalid.pending = pending;
        assert!(!message_interaction::can_follow_original(&invalid));
        assert!(
            !message_interaction::actions(&invalid)
                .contains(&message_interaction::Action::Original)
        );
        let commands = commands::commands(commands::Context {
            view: Some(&view()),
            selected: Some(&invalid),
            ..Default::default()
        });
        assert!(!commands.iter().any(|command| command.action == Action::Original));
        ui.receive(&app, BackendEvent::Snapshot(snapshot(&ui, vec![invalid])));
        let target = message_interaction::Target {
            view: view(),
            event: REPLY.into(),
            transaction_id: None,
        };
        ui.follow_original(&app, &target);
        assert!(ui.message_details.borrow().history.is_empty());
        assert!(!std::iter::from_fn(|| rx.try_recv().ok()).any(|intent| {
            matches!(intent, Intent::ResolveReply { .. } | Intent::FocusEvent { .. })
        }));
    }
    let unloaded = reply(ReplyAvailability::NotLoaded);
    assert!(message_interaction::can_follow_original(&unloaded));
    assert!(
        message_interaction::actions(&unloaded).contains(&message_interaction::Action::Original)
    );
    let commands = commands::commands(commands::Context {
        view: Some(&view()),
        selected: Some(&unloaded),
        ..Default::default()
    });
    assert!(commands.iter().any(|command| command.action == Action::Original));
    ui.receive(&app, BackendEvent::Snapshot(snapshot(&ui, vec![unloaded])));
    app.press("ctrl+k");
    app.press("i");
    assert!(app.render().text().contains("Load original"));
}

#[test]
fn message_action_children_keep_context_and_reference_keys_without_stealing_enter() {
    let (app, ui, mut rx) = setup(true);
    app.press("ctrl+k");
    let source = ui.focused_message_target(&app).unwrap();
    let more = ui.message_actions.children().last().unwrap().clone();
    more.focus();
    assert!(ui.focused_message_target(&app).is_none(), "native control remains focused");
    app.press("f1");
    assert_eq!(ui.help.borrow().origin.context, commands::HelpContext::Message);
    app.press("escape");
    assert!(more.is_focused());
    app.press("ctrl+shift+p");
    assert!(ui.model.borrow().palette_actions.contains(&Action::Original));
    assert!(ui.model.borrow().palette_actions.contains(&Action::Inspect));
    app.press("escape");
    assert!(more.is_focused());
    app.press("o");
    assert_eq!(focused(&ui, &app), ORIGINAL);
    ui.message_actions.children().last().unwrap().focus();
    app.press("b");
    assert_eq!(focused(&ui, &app), REPLY);
    ui.message_actions.children().last().unwrap().focus();
    app.press("i");
    assert_eq!(ui.message_details.borrow().target.as_ref(), Some(&source));
    app.press("escape");
    ui.message_actions.children().last().unwrap().focus();
    app.press("enter");
    assert_eq!(ui.model.borrow().dialog, Some(Dialog::MessageActions));
    assert_eq!(ui.composer.text(), "Keep current draft");
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent, Intent::Send { .. }))
    );
}

fn click_label(app: &TestApp, text: &str) {
    let frame = app.render();
    for y in 0..frame.height {
        for x in 0..frame.width {
            let mut candidate = String::new();
            for column in x..frame.width {
                candidate.push_str(&frame.cell(column, y).unwrap().symbol);
                if candidate == text {
                    app.click(x as u16, y as u16);
                    return;
                }
                if !text.starts_with(&candidate) {
                    break;
                }
            }
        }
    }
    panic!("{text:?} absent from {}", frame.text());
}

#[test]
fn clicking_reply_quote_and_more_original_activates_the_actual_reference() {
    for loaded in [true, false] {
        for more in [true, false] {
            let (app, ui, mut rx) = setup(loaded);
            if more {
                app.press("ctrl+k");
                click_label(&app, "More");
                click_label(&app, "Jump to original");
            } else {
                click_label(
                    &app,
                    if loaded {
                        "↳ Bob: Original received ALPHA"
                    } else {
                        "↳ Original message not loaded"
                    },
                );
            }
            app.render();
            if loaded {
                assert_eq!(focused(&ui, &app), ORIGINAL);
            } else {
                resolve_for_follow(&app, &ui, &mut rx, None);
                let request = std::iter::from_fn(|| rx.try_recv().ok())
                    .find_map(|intent| {
                        if let Intent::FocusEvent { request, .. } = intent {
                            Some(request)
                        } else {
                            None
                        }
                    })
                    .expect(
                        "quote/menu activation should continue through resolution into navigation",
                    );
                ui.receive(
                    &app,
                    BackendEvent::Snapshot(snapshot(&ui, vec![message(
                        ORIGINAL,
                        "Fetched original",
                    )])),
                );
                ui.receive(&app, BackendEvent::EventFocused {
                    view: view(),
                    event: ORIGINAL.into(),
                    request,
                    result: Ok(()),
                });
                app.render();
                assert_eq!(focused(&ui, &app), ORIGINAL);
            }
            assert_eq!(ui.composer.text(), "Keep current draft");
        }
    }
}

fn non_action_nodes(body: &ScrollBox) -> Vec<WeakWidget> {
    body.children()
        .into_iter()
        .filter(|node| !node.is_focusable())
        .map(|node| node.downgrade())
        .collect()
}
fn assert_released(nodes: &[WeakWidget]) {
    assert!(!nodes.is_empty(), "fixture must have rendered message text");
    assert!(
        nodes.iter().all(|node| node.upgrade().is_none()),
        "hidden message text nodes must be released, not just clipped"
    );
}
fn click_inspector_label(app: &TestApp, label: &str) {
    let frame = app.render();
    let expected: Vec<_> = label.chars().collect();
    for y in 0..frame.height {
        let row: Vec<_> = frame.row(y).chars().collect();
        if let Some(x) = row.windows(expected.len()).position(|part| part == expected) {
            app.click(x as u16, y as u16);
            return;
        }
    }
    panic!("missing inspector control {label}");
}
fn removed_message() -> MessageItem {
    MessageItem {
        capabilities: Some(MessageCapabilities::default()),
        ..message(REPLY, "[Redacted]")
    }
}

#[test]
fn closed_inspector_releases_text_and_reopens_redacted_identity_without_changing_draft() {
    let (app, ui, _rx) = setup(true);
    ui.receive(
        &app,
        BackendEvent::Snapshot(snapshot(&ui, vec![message(
            REPLY,
            "Private closed inspector excerpt",
        )])),
    );
    app.press("ctrl+k");
    app.press("i");
    let hidden = non_action_nodes(&ui.details_body);
    app.press("ctrl+\\");
    assert_released(&hidden);
    ui.receive(&app, BackendEvent::Snapshot(snapshot(&ui, vec![removed_message()])));
    app.press("ctrl+\\");
    let frame = app.render().text();
    assert!(frame.contains("[Redacted]"));
    assert!(!frame.contains("Private closed inspector excerpt"));
    assert_eq!(ui.message_details.borrow().target.as_ref().unwrap().event, REPLY);
    assert_eq!(ui.composer.text(), "Keep current draft");
}

#[test]
fn inspector_resize_releases_inactive_copy_and_redaction_cannot_repopulate_it() {
    let (app, ui, _rx) = setup(true);
    ui.receive(
        &app,
        BackendEvent::Snapshot(snapshot(&ui, vec![message(
            REPLY,
            "Private migrated inspector excerpt",
        )])),
    );
    app.press("ctrl+k");
    app.press("i");
    let wide = non_action_nodes(&ui.details_body);
    app.resize(76, 32);
    app.render();
    assert_released(&wide);
    assert_eq!(ui.model.borrow().dialog, Some(Dialog::MessageDetails));
    let narrow = non_action_nodes(&ui.modal_body);
    ui.receive(&app, BackendEvent::Snapshot(snapshot(&ui, vec![removed_message()])));
    assert_released(&narrow);
    assert!(
        ui.details_body.children().is_empty(),
        "hidden wide body must stay empty during narrow redaction"
    );
    let narrow_redacted = non_action_nodes(&ui.modal_body);
    ui.close_dialog(&app);
    assert_released(&narrow_redacted);
    assert_eq!(ui.composer.text(), "Keep current draft");
    app.press("ctrl+k");
    app.press("i");
    app.render();
    assert!(app.render().text().contains("[Redacted]"));
    assert!(!app.render().text().contains("Private migrated inspector excerpt"));
    app.resize(120, 36);
    app.render();
    assert!(ui.modal_body.children().is_empty());
    assert_eq!(ui.composer.text(), "Keep current draft");
}

fn inspection_area_text(app: &TestApp, body: &ScrollBox) -> String {
    let frame = app.render();
    let rect = body.rect();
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
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[test]
fn hidden_inspector_cleanup_never_erases_help_members_or_reader_panels() {
    let (app, ui, _rx) = setup(true);
    app.resize(76, 32);
    app.press("ctrl+k");
    app.press("i");
    ui.execute_action(&app, Action::Help);
    ui.modal_input.set_value("");
    app.type_text("newline");
    let help = app.render().text();
    assert!(help.contains("Keyboard shortcuts"));
    let help_nodes: Vec<_> = ui.modal_body.children().iter().map(|node| node.id()).collect();
    ui.receive(&app, BackendEvent::Snapshot(snapshot(&ui, vec![removed_message()])));
    let help = app.render().text();
    assert!(help.contains("Keyboard shortcuts"));
    assert_eq!(ui.modal_input.value(), "newline");
    assert_eq!(
        ui.modal_body.children().iter().map(|node| node.id()).collect::<Vec<_>>(),
        help_nodes,
        "hidden inspector refresh must not replace Help results"
    );
    assert!(!help.contains("Private"));
    app.press("escape");
    app.press("escape");
    app.resize(120, 36);
    app.press("ctrl+k");
    app.press("i");
    let target = ui.message_details.borrow().target.clone().unwrap();
    ui.open_read_by(&app, target);
    assert!(ui.model.borrow().read_by_in_panel);
    let reader_nodes: Vec<_> = ui.details_body.children().iter().map(|node| node.id()).collect();
    ui.clear_hidden_message_surfaces();
    assert_eq!(
        ui.details_body.children().iter().map(|node| node.id()).collect::<Vec<_>>(),
        reader_nodes,
        "cleanup must leave current Readers widgets intact"
    );
    let readers = inspection_area_text(&app, &ui.details_body);
    assert!(
        readers.contains("No shared read receipts available."),
        "expected wrapped Readers text in the panel: {readers:?}\n{}",
        app.render().text()
    );
    app.press("down");
    app.press("b");
    click_inspector_label(&app, "Members");
    ui.clear_hidden_message_surfaces();
    assert!(inspection_area_text(&app, &ui.details_body).contains("Context room"));
    assert!(!ui.details_body.children().is_empty());
    assert_eq!(ui.composer.text(), "Keep current draft");
}

#[test]
fn stale_copy_and_server_actions_cannot_use_inspected_text_after_unreadable_replacement() {
    let (app, ui, mut rx) = setup(true);
    ui.receive(
        &app,
        BackendEvent::Snapshot(snapshot(&ui, vec![message(REPLY, "Private stale action body")])),
    );
    app.press("ctrl+k");
    let target = ui.focused_message_target(&app).unwrap();
    app.press("i");
    let old = non_action_nodes(&ui.details_body);
    let unreadable = MessageItem {
        content_notice: Some(ContentNotice {
            kind: ContentNoticeKind::Invalid,
            event_type: "m.room.message".into(),
            message_type: Some("m.image".into()),
        }),
        capabilities: Some(MessageCapabilities::default()),
        ..message(REPLY, "")
    };
    ui.receive(&app, BackendEvent::Snapshot(snapshot(&ui, vec![unreadable])));
    assert_released(&old);
    for action in [
        message_interaction::Action::Copy,
        message_interaction::Action::Reply,
        message_interaction::Action::Download,
    ] {
        ui.execute_message_action(&app, &target, action);
        assert!(ui.status.text().contains("no longer available"));
    }
    assert!(!app.render().text().contains("Private stale action body"));
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent, Intent::Send { .. } | Intent::Download { .. }))
    );
    assert_eq!(ui.composer.text(), "Keep current draft");
}

#[test]
fn late_resolved_excerpt_cannot_resurrect_after_authoritative_redaction_while_closed() {
    let (app, ui, mut rx) = setup(false);
    app.press("ctrl+k");
    app.press("i");
    let request = std::iter::from_fn(|| rx.try_recv().ok())
        .find_map(|intent| {
            if let Intent::ResolveReply { request, .. } = intent {
                Some(request)
            } else {
                None
            }
        })
        .unwrap();
    let context = ReplyContext {
        event: ORIGINAL.into(),
        sender: "Bob".into(),
        sender_id: "@bob:test".into(),
        body: "Private fetched excerpt".into(),
        availability: ReplyAvailability::Ready,
        thread: None,
    };
    ui.reply_resolved(&app, view(), REPLY.into(), request, context.clone());
    app.press("escape");
    let mut redacted = reply(ReplyAvailability::Redacted);
    redacted.reply.as_mut().unwrap().body.clear();
    ui.receive(&app, BackendEvent::Snapshot(snapshot(&ui, vec![redacted])));
    ui.reply_resolved(&app, view(), REPLY.into(), request, context);
    // A later bounded window can lack the target again; an obsolete completion
    // must not become a retained fallback when the loaded projection disappears.
    ui.receive(
        &app,
        BackendEvent::Snapshot(snapshot(&ui, vec![reply(ReplyAvailability::NotLoaded)])),
    );
    assert!(!app.render().text().contains("Private fetched excerpt"));
    assert_eq!(ui.composer.text(), "Keep current draft");
}

#[test]
fn redacted_compact_inspector_can_reopen_as_a_fresh_wide_context_panel() {
    let (app, ui, _rx) = setup(true);
    app.resize(76, 32);
    app.press("ctrl+k");
    app.press("i");
    let hidden = non_action_nodes(&ui.modal_body);
    ui.close_dialog(&app);
    assert_released(&hidden);
    ui.receive(&app, BackendEvent::Snapshot(snapshot(&ui, vec![removed_message()])));
    app.resize(120, 36);
    app.press("ctrl+\\");
    app.render();
    assert!(ui.details.is_shown());
    assert!(ui.model.borrow().dialog.is_none());
    assert!(inspection_area_text(&app, &ui.details_body).contains("[Redacted]"));
    assert!(ui.modal_body.children().is_empty());
    assert_eq!(ui.message_details.borrow().target.as_ref().unwrap().event, REPLY);
    assert_eq!(ui.composer.text(), "Keep current draft");
}

#[test]
fn inspector_redaction_preserves_technical_control_focus_and_escape_ownership() {
    for width in [120, 76] {
        let (app, ui, _rx) = setup(true);
        app.resize(width, 36);
        let mut original = message(REPLY, "Readable content before redaction");
        original.content_notice = Some(ContentNotice {
            kind: ContentNoticeKind::Unsupported,
            event_type: "org.example.extension".into(),
            message_type: Some("org.example.message".into()),
        });
        ui.receive(&app, BackendEvent::Snapshot(snapshot(&ui, vec![original])));
        app.press("ctrl+k");
        app.press("i");
        click_inspector_label(&app, "More details");
        let body = if width < 100 {
            &ui.modal_body
        } else {
            &ui.details_body
        };
        app.render();
        assert!(
            body.children().iter().any(|node| node.is_focused()),
            "technical control must own focus before redaction at width {width}"
        );
        ui.receive(&app, BackendEvent::Snapshot(snapshot(&ui, vec![removed_message()])));
        let frame = app.render();
        assert!(frame.text().contains("[Redacted]"));
        assert!(!frame.text().contains("Readable content before redaction"));
        assert!(
            body.is_focused() || body.children().iter().any(|node| node.is_focused()),
            "redaction must preserve inspector keyboard ownership at width {width}"
        );
        app.press("escape");
        app.render();
        assert!(!ui.message_details.borrow().shown);
        assert_eq!(ui.composer.text(), "Keep current draft");
    }
}

#[test]
fn inspector_removed_control_falls_back_locally_but_never_takes_composer_focus() {
    for width in [120, 76] {
        let (app, ui, _rx) = setup(true);
        app.resize(width, 36);
        app.press("ctrl+k");
        app.press("i");
        click_inspector_label(&app, "More details");
        let body = if width < 100 {
            &ui.modal_body
        } else {
            &ui.details_body
        };
        // Eviction removes all message-specific controls, including the focused technical toggle.
        ui.receive(&app, BackendEvent::Snapshot(snapshot(&ui, vec![])));
        app.render();
        assert!(body.is_focused(), "removed control must fall back to the surviving body");
        app.press("escape");
        app.render();
        assert!(!ui.message_details.borrow().shown);
        assert_eq!(ui.composer.text(), "Keep current draft");

        if width >= 100 {
            ui.receive(
                &app,
                BackendEvent::Snapshot(snapshot(&ui, vec![reply(ReplyAvailability::Ready)])),
            );
            app.press("ctrl+k");
            app.press("i");
            ui.composer.focus();
            ui.receive(&app, BackendEvent::Snapshot(snapshot(&ui, vec![removed_message()])));
            app.render();
            assert!(
                ui.composer.is_focused(),
                "an unrelated snapshot must not steal composer focus"
            );
            assert_eq!(ui.composer.text(), "Keep current draft");
        }
    }
}

fn surface_message() -> MessageItem {
    let mut result = message(REPLY, "Surface anchor");
    let alice = MemberItem {
        user_id: "@alice:example.org".into(),
        display_name: "Same name".into(),
        ..Default::default()
    };
    let bob = MemberItem {
        user_id: "@bob:example.org".into(),
        display_name: "Same name".into(),
        ..Default::default()
    };
    result.reactions = vec![("👍".into(), 2)];
    result.reaction_details = vec![ReactionItem {
        emoji: "👍".into(),
        count: 2,
        own: false,
        users: vec![alice.clone(), bob.clone()],
    }];
    result.read_by = vec![alice, bob].into();
    result
}

#[test]
fn surface_reactions_filter_hide_reopen_resize_and_back_keep_the_anchored_message() {
    for initial_width in [120, 76] {
        let (app, ui, mut rx) = setup(true);
        app.resize(initial_width, 24);
        ui.receive(&app, BackendEvent::Snapshot(snapshot(&ui, vec![surface_message()])));
        app.press("ctrl+k");
        app.press("i");
        ui.open_reaction_info(&app, &view(), REPLY, None);
        assert_eq!(ui.message_details.borrow().page, message_details_ui::Page::Reactions);
        assert_eq!(ui.message_details.borrow().parent, message_details_ui::Page::Message);
        assert!(ui.read_by_filter.is_focused());
        app.type_text("@alice:example.org");
        let text = app.render().text();
        assert!(text.contains("@alice:example.org"));
        assert!(
            !text.contains("@bob:example.org"),
            "filter uses stable identity despite duplicate names"
        );
        ui.close_context_surface(&app);
        app.render();
        assert!(!ui.model.borrow().details_open);
        assert!(ui.model.borrow().dialog.is_none());
        assert_eq!(ui.read_by_filter.value(), "@alice:example.org");
        assert!(ui.details_body.children().is_empty(), "closed participant widgets are released");
        ui.toggle_context_panel(&app);
        app.render();
        assert_eq!(ui.read_by_filter.value(), "@alice:example.org");
        app.resize(if initial_width == 120 { 76 } else { 120 }, 20);
        app.render();
        assert_eq!(ui.read_by_filter.value(), "@alice:example.org");
        assert_eq!(ui.model.borrow().read_by_target.as_ref().unwrap().event, REPLY);
        // The compact filter must be painted, not merely retain an invisible Input value.
        app.resize(76, 20);
        let frame = app.render();
        assert!(ui.read_by_filter.is_shown());
        assert!(ui.read_by_filter.rect().width > 0.0);
        assert!(
            frame.text().contains("@alice:example.org"),
            "compact query is visible after resize: {}",
            frame.text()
        );
        let mut changed = surface_message();
        changed.reaction_details[0]
            .users
            .retain(|user| user.user_id != "@alice:example.org");
        changed.reaction_details[0].count = 1;
        changed.reactions[0].1 = 1;
        ui.receive(&app, BackendEvent::Snapshot(snapshot(&ui, vec![changed])));
        let frame = app.render();
        assert_eq!(ui.message_details.borrow().page, message_details_ui::Page::Reactions);
        assert_eq!(ui.message_details.borrow().parent, message_details_ui::Page::Message);
        assert!(ui.read_by_filter.is_shown());
        assert!(ui.read_by_filter.rect().width > 0.0);
        assert_eq!(ui.read_by_filter.value(), "@alice:example.org");
        assert!(frame.text().contains("No matching reactions."));
        assert_eq!(
            frame.text().matches("@alice:example.org").count(),
            1,
            "removed participant leaves exactly the painted query: {}",
            frame.text()
        );
        app.press("escape");
        assert!(ui.read_by_filter.value().is_empty());
        app.press("escape");
        let body = if ui.model.borrow().read_by_in_panel {
            &ui.details_body
        } else {
            &ui.modal_body
        };
        assert!(body.is_focused());
        app.press("b");
        app.render();
        assert_eq!(ui.message_details.borrow().page, message_details_ui::Page::Message);
        assert_eq!(ui.message_details.borrow().target.as_ref().unwrap().event, REPLY);
        assert_eq!(ui.composer.text(), "Keep current draft");
        assert!(!std::iter::from_fn(|| rx.try_recv().ok()).any(|intent| {
            matches!(
                intent,
                Intent::Send { .. } | Intent::ToggleReaction { .. } | Intent::React { .. }
            )
        }));
    }
}

#[test]
fn surface_direct_participants_return_to_members_and_never_inherit_a_hidden_inspector_parent() {
    let (app, ui, _rx) = setup(true);
    ui.receive(&app, BackendEvent::Snapshot(snapshot(&ui, vec![surface_message()])));
    app.press("ctrl+k");
    app.press("i");
    ui.close_context_surface(&app);
    ui.open_reaction_info(&app, &view(), REPLY, None);
    assert_eq!(ui.message_details.borrow().parent, message_details_ui::Page::Members);
    app.press("down");
    app.press("b");
    app.render();
    assert_eq!(ui.message_details.borrow().page, message_details_ui::Page::Members);
    assert!(!ui.inspector_visible());
    assert!(!ui.model.borrow().read_by_in_panel);
    assert_eq!(ui.composer.text(), "Keep current draft");
}

#[test]
fn surface_context_rejects_same_event_from_a_different_thread_and_clears_on_navigation() {
    let (app, ui, mut rx) = setup(true);
    ui.receive(&app, BackendEvent::Snapshot(snapshot(&ui, vec![surface_message()])));
    let thread = ViewKey {
        room: ROOM.into(),
        thread: Some("$other-thread".into()),
    };
    ui.open_reaction_info(&app, &thread, REPLY, None);
    assert_ne!(ui.message_details.borrow().page, message_details_ui::Page::Reactions);
    ui.open_reaction_info(&app, &view(), REPLY, None);
    app.type_text("alice");
    ui.select_view(&app, thread);
    app.render();
    assert_eq!(ui.message_details.borrow().page, message_details_ui::Page::Members);
    assert!(ui.model.borrow().read_by_target.is_none());
    assert!(ui.model.borrow().reaction_info.is_none());
    assert!(!ui.details_body.children().iter().any(|node| node.is_focused()));
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent, Intent::Send { .. }))
    );
}

fn surface_control(app: &TestApp, ui: &ClientUi, label: &str) -> AnyWidget {
    let frame = app.render();
    let body = if ui.model.borrow().dialog == Some(Dialog::MessageDetails) {
        &ui.modal_body
    } else {
        &ui.details_body
    };
    for y in 0..frame.height {
        for x in 0..frame.width {
            let mut found = String::new();
            for column in x..frame.width {
                found.push_str(&frame.cell(column, y).unwrap().symbol);
                if found == label {
                    return body
                        .children()
                        .into_iter()
                        .find(|node| {
                            let rect = node.rect();
                            f64::from(x) >= rect.screen_x &&
                                f64::from(x) < rect.screen_x + f64::from(rect.width) &&
                                f64::from(y) >= rect.screen_y &&
                                f64::from(y) < rect.screen_y + f64::from(rect.height)
                        })
                        .expect("visible control belongs to inspector");
                }
                if !label.starts_with(&found) {
                    break;
                }
            }
        }
    }
    panic!("missing {label}");
}

#[test]
fn surface_metadata_gallery_beyond_inline_limit_and_retained_image_action_revalidate_content() {
    for width in [120, 76] {
        let (app, ui, mut rx) = setup(true);
        app.resize(width, if width < 100 { 20 } else { 32 });
        let image = media::ImageAttachment {
            source: matrix_sdk::ruma::events::room::MediaSource::Plain(
                "mxc://example.org/sixth".into(),
            ),
            width: Some(20),
            height: Some(10),
            mime: Some("image/png".into()),
            size: Some(100),
        };
        let mut shown = surface_message();
        shown.metadata = MessageMetadata {
            edited: true,
            event_type: "m.room.message".into(),
            message_type: Some("m.gallery".into()),
            media: None,
        };
        shown.replies = 2;
        shown.gallery = (0..6)
            .map(|index| {
                GalleryItem {
                    index,
                    label: format!("file-{index}"),
                    image: (index == 5).then(|| image.clone()),
                    full_image: (index == 5).then(|| image.clone()),
                    audio: None,
                    video: None,
                    export: None,
                    metadata: Some(MediaMetadata {
                        kind: if index == 5 {
                            MediaKind::Image
                        } else {
                            MediaKind::File
                        },
                        mime: Some(
                            if index == 5 {
                                "image/png"
                            } else {
                                "application/pdf"
                            }
                            .into(),
                        ),
                        size_bytes: Some(100),
                        width: (index == 5).then_some(20),
                        height: (index == 5).then_some(10),
                        duration_ms: None,
                    }),
                }
            })
            .collect();
        ui.receive(&app, BackendEvent::Snapshot(snapshot(&ui, vec![shown.clone()])));
        app.press("ctrl+k");
        app.press("i");
        app.render();
        let body = if width < 100 {
            &ui.modal_body
        } else {
            &ui.details_body
        };
        let nodes = body.children();
        assert!(nodes.iter().filter(|node| node.is_focusable()).count() >= 6);
        body.perform(ScrollAction::Top);
        let text = app.render().text();
        assert!(text.contains("Edited"));
        assert!(text.contains("2 loaded replies"));
        assert!(!text.contains("m.gallery"), "technical type stays behind More details");
        // Start at the actual inspector body and traverse controls with real keys.
        // A duplicate body in dialog_controls traps Tab and must fail this proof.
        assert!(body.is_focused());
        let mut reached_sixth = false;
        for _ in 0..40 {
            app.press("tab");
            let frame = app.render();
            if frame.text().contains("› View image 6") {
                assert!(surface_control(&app, &ui, "View image 6").is_focused());
                reached_sixth = true;
                break;
            }
        }
        assert!(
            reached_sixth,
            "repeated Tab must reach and reveal image 6 at width {width}: {}",
            app.render().text()
        );
        assert!(
            body.scroll_position().1 > 0.0,
            "keyboard navigation scrolls the offscreen attachment into view"
        );
        app.press("enter");
        assert!(std::iter::from_fn(|| rx.try_recv().ok()).any(|intent| matches!(intent, Intent::LoadFullImage { target, .. } if target.item == Some(5))));
        assert_eq!(ui.model.borrow().dialog, Some(Dialog::Image));
        // A live unrelated change replaces widgets while preserving the exact media source.
        let mut refreshed = shown.clone();
        refreshed.reaction_details[0].count += 1;
        refreshed.reactions[0].1 += 1;
        ui.receive(&app, BackendEvent::Snapshot(snapshot(&ui, vec![refreshed])));
        assert_eq!(ui.model.borrow().dialog, Some(Dialog::Image));
        ui.close_dialog(&app);
        let returned = app.render();
        if width < 100 {
            assert_eq!(ui.model.borrow().dialog, Some(Dialog::MessageDetails));
        } else {
            assert!(ui.model.borrow().dialog.is_none());
            assert!(ui.model.borrow().details_open);
        }
        assert_eq!(ui.message_details.borrow().target.as_ref().unwrap().event, REPLY);
        assert!(
            returned.text().contains("› View image 6"),
            "viewer Close restores the visible invoking attachment control: {}",
            returned.text()
        );
        let stale = surface_control(&app, &ui, "View image 6");
        assert!(
            stale.is_focused(),
            "return uses semantic attachment identity after the live widget rebuild"
        );
        assert_eq!(ui.composer.text(), "Keep current draft");
        shown.gallery[5].full_image = None;
        shown.gallery[5].image = None;
        shown.metadata.edited = false;
        ui.receive(&app, BackendEvent::Snapshot(snapshot(&ui, vec![shown])));
        while rx.try_recv().is_ok() {}
        stale.focus();
        app.press("enter");
        assert!(
            !std::iter::from_fn(|| rx.try_recv().ok())
                .any(|intent| matches!(intent, Intent::LoadFullImage { .. }))
        );
        assert_eq!(ui.composer.text(), "Keep current draft");
    }
}

#[test]
fn surface_custom_reaction_uses_friendly_label_and_shared_themed_controls() {
    let (app, ui, _rx) = setup(true);
    let mut shown = surface_message();
    shown.reactions = vec![("mxc://example.org/custom".into(), 1)];
    shown.reaction_details = vec![ReactionItem {
        emoji: "mxc://example.org/custom".into(),
        count: 1,
        own: false,
        users: vec![],
    }];
    ui.receive(&app, BackendEvent::Snapshot(snapshot(&ui, vec![shown])));
    ui.open_reaction_info(&app, &view(), REPLY, None);
    let text = app.render().text();
    assert!(text.contains("Custom emoji"));
    let panel = ui.details.rect();
    let capture = app.render();
    for y in panel.screen_y as usize..
        (panel.screen_y as usize + panel.height as usize).min(capture.height as usize)
    {
        let line: String = (panel.screen_x as usize..
            (panel.screen_x as usize + panel.width as usize).min(capture.width as usize))
            .map(|x| capture.cell(x as u32, y as u32).unwrap().symbol.clone())
            .collect();
        assert!(!line.contains("mxc://"), "custom URI is not a friendly display label");
    }
    assert!(ui.model.borrow().dialog.is_none());
}

#[test]
fn surface_narrow_direct_participant_back_returns_to_members_and_the_composer_opener() {
    for reactions in [false, true] {
        let (app, ui, mut rx) = setup(true);
        app.resize(76, 20);
        ui.receive(&app, BackendEvent::Snapshot(snapshot(&ui, vec![surface_message()])));
        ui.composer.focus();
        if reactions {
            ui.open_reaction_info(&app, &view(), REPLY, None);
        } else {
            ui.open_read_by(&app, message_interaction::Target {
                view: view(),
                event: REPLY.into(),
                transaction_id: None,
            });
        }
        assert_eq!(ui.message_details.borrow().parent, message_details_ui::Page::Members);
        app.press("down");
        app.press("b");
        app.render();
        assert_eq!(ui.message_details.borrow().page, message_details_ui::Page::Members);
        assert!(ui.model.borrow().dialog.is_none());
        assert!(ui.model.borrow().read_by_target.is_none());
        assert!(!ui.model.borrow().read_by_in_panel);
        assert!(
            ui.composer.is_focused(),
            "compact Members parent returns to the conversation opener"
        );
        assert_eq!(ui.composer.text(), "Keep current draft");
        assert!(
            !std::iter::from_fn(|| rx.try_recv().ok())
                .any(|intent| matches!(intent, Intent::Send { .. }))
        );
    }
}

#[test]
fn surface_composer_origin_close_preserves_focus_while_retaining_the_participant_page() {
    for width in [120, 76] {
        for reactions in [false, true] {
            let (app, ui, mut rx) = setup(true);
            app.resize(width, 24);
            ui.receive(&app, BackendEvent::Snapshot(snapshot(&ui, vec![surface_message()])));
            ui.composer.focus();
            if reactions {
                ui.open_reaction_info(&app, &view(), REPLY, None);
            } else {
                ui.open_read_by(&app, message_interaction::Target {
                    view: view(),
                    event: REPLY.into(),
                    transaction_id: None,
                });
            }
            app.type_text("alice");
            if width >= 100 {
                ui.read_by_close.focus();
                app.press("enter");
            } else {
                app.press("escape");
                assert!(ui.read_by_filter.value().is_empty());
                app.press("escape");
                assert!(ui.modal_body.is_focused());
                app.press("escape");
            }
            app.render();
            assert!(
                ui.composer.is_focused(),
                "width {width}, reactions={reactions}: close must not turn a composer opener into selected-message focus"
            );
            assert!(!ui.model.borrow().details_open);
            assert!(ui.model.borrow().dialog.is_none());
            assert_eq!(
                ui.message_details.borrow().page,
                if reactions {
                    message_details_ui::Page::Reactions
                } else {
                    message_details_ui::Page::Readers
                }
            );
            assert_eq!(ui.model.borrow().read_by_target.as_ref().unwrap().event, REPLY);
            assert_eq!(ui.composer.text(), "Keep current draft");
            assert!(
                !std::iter::from_fn(|| rx.try_recv().ok())
                    .any(|intent| matches!(intent, Intent::Send { .. }))
            );
        }
    }
}

#[test]
fn surface_scoped_reactions_retain_their_identity_and_query_after_palette_close() {
    for width in [120, 76] {
        let (app, ui, _rx) = setup(true);
        app.resize(width, 28);
        let mut shown = surface_message();
        shown.reactions.push(("🎉".into(), 1));
        shown.reaction_details.push(ReactionItem {
            emoji: "🎉".into(),
            count: 1,
            own: false,
            users: vec![MemberItem {
                user_id: "@eve:example.org".into(),
                display_name: "Eve".into(),
                ..Default::default()
            }],
        });
        ui.receive(&app, BackendEvent::Snapshot(snapshot(&ui, vec![shown])));
        ui.open_reaction_info(&app, &view(), REPLY, Some("👍".into()));
        app.type_text("@alice:example.org");
        let scope = ui.model.borrow().reaction_info.clone();
        ui.open_dialog(&app, Dialog::Palette);
        app.press("escape");
        assert_eq!(ui.model.borrow().reaction_info, scope);
        assert_eq!(ui.read_by_filter.value(), "@alice:example.org");
        if width < 100 {
            ui.toggle_context_panel(&app);
        }
        ui.read_by_filter.set_value("");
        ui.render_read_by(&app);
        let frame = app.render().text();
        assert!(frame.contains("@alice:example.org"));
        assert!(
            !frame.contains("@eve:example.org"),
            "closing a global overlay must not widen the selected emoji scope"
        );
        assert_eq!(ui.composer.text(), "Keep current draft");
    }
}
