//! Finding preserves the complete timeline and uses stable event identities.
use opentui::testing::TestApp;

use super::*;

fn setup(width: u16) -> (TestApp, ClientUi) {
    let app = TestApp::with_options(width, 36, appearance::options());
    let ui = ClientUi::build(&app, "@you:example.org", None, true);
    ui.receive(&app, BackendEvent::Snapshot(super::super::demo::snapshot()));
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.view = ui.model.borrow().view.clone();
    snapshot.messages = (0..30)
        .map(|n| {
            MessageItem {
                id: Some(format!("$find{n}")),
                sender: "Bob".into(),
                sender_id: "@bob:test".into(),
                body: format!("Neighbor message {n}"),
                time: "2026-11-23 10:42".into(),
                ..Default::default()
            }
        })
        .collect();
    snapshot.messages[4].body = "Distinctive result ALPHA".into();
    snapshot.messages[18].body = "Distinctive result BRAVO".into();
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    app.type_text("Keep my current finder draft");
    app.render();
    (app, ui)
}

#[test]
fn finder_keeps_surrounding_timeline_and_current_draft_across_jump_and_back() {
    let (app, ui) = setup(120);
    app.press("ctrl+k");
    let source = ui.focused_message_target(&app).unwrap();
    app.render();
    let card = ui.message_cards.borrow().get(&source).unwrap().upgrade().unwrap();
    let before = card.rect().screen_y - ui.timeline.rect().screen_y;
    app.press("ctrl+f");
    app.type_text("Distinctive");
    app.render();
    assert!(ui.search_browsing());
    assert_eq!(ui.finder_results.option_count(), 2);
    assert_eq!(ui.message_cards.borrow().len(), 30, "search never filters timeline");
    app.press("enter");
    app.render();
    assert_eq!(ui.focused_message_target(&app).unwrap().event, "$find4");
    assert!(!ui.search_browsing());
    assert!(ui.search.is_shown());
    app.press("ctrl+j");
    app.type_text(" changed after jumping");
    app.press("ctrl+k");
    app.press("alt+left");
    app.render();
    assert_eq!(ui.focused_message_target(&app), Some(source.clone()));
    let after = ui
        .message_cards
        .borrow()
        .get(&source)
        .unwrap()
        .upgrade()
        .unwrap()
        .rect()
        .screen_y -
        ui.timeline.rect().screen_y;
    assert!((after - before).abs() < 1.0, "source viewport: {before} -> {after}");
    assert_eq!(ui.composer.text(), "Keep my current finder draft changed after jumping");
    assert_eq!(ui.search.value(), "Distinctive");
}

#[test]
fn finder_tracks_identity_through_insert_edit_redaction_and_safe_summaries() {
    let (app, ui) = setup(120);
    app.press("ctrl+f");
    app.type_text("Distinctive");
    app.press("down");
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.messages.insert(0, MessageItem {
        id: Some("$inserted".into()),
        body: "Distinctive incoming".into(),
        ..Default::default()
    });
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    app.press("enter");
    assert_eq!(ui.focused_message_target(&app).unwrap().event, "$find18");
    app.press("ctrl+f");
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot
        .messages
        .iter_mut()
        .find(|m| m.id.as_deref() == Some("$find18"))
        .unwrap()
        .body = "Message redacted".into();
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    app.press("enter");
    assert!(ui.search.is_focused(), "invalidated identity must not jump to a different match");
    let mut snapshot = ui.model.borrow().snapshot.clone();
    let message = &mut snapshot.messages[1];
    message.body = "SECRET hidden original".into();
    message.inspection_body = Some("[Spoiler]".into());
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    ui.search.set_value("");
    app.type_text("SECRET");
    assert_eq!(ui.finder_results.option_count(), 0);
    ui.search.set_value("");
    app.type_text("Spoiler");
    assert_eq!(ui.finder_results.option_count(), 1);
    assert!(!ui.finder_results.selected_option().unwrap().description.contains("SECRET"));
}

#[test]
fn finder_migrates_narrow_and_wide_and_reopens_query_without_losing_panel_context() {
    let (app, ui) = setup(120);
    app.press("ctrl+k");
    app.press("i");
    let inspected = ui.message_details.borrow().target.clone();
    app.press("ctrl+f");
    app.type_text("BRAVO");
    app.resize(60, 28);
    app.render();
    assert_eq!(ui.model.borrow().dialog, Some(Dialog::MessageFind));
    assert!(ui.search.is_focused());
    assert_eq!(ui.search.value(), "BRAVO");
    app.press("escape");
    assert!(!ui.finder.borrow().shown);
    app.press("ctrl+f");
    assert_eq!(ui.search.value(), "BRAVO");
    app.resize(120, 36);
    app.render();
    assert!(ui.model.borrow().dialog.is_none());
    assert!(ui.search.is_focused());
    let close = ui.read_by_close.rect();
    app.click(close.screen_x as u16, close.screen_y as u16);
    assert!(!ui.finder.borrow().shown);
    assert_eq!(ui.message_details.borrow().target, inspected);
    app.press("ctrl+\\");
    app.render();
    assert_eq!(ui.message_details.borrow().target, inspected);
    assert!(!ui.search.is_shown());
}

#[test]
fn narrow_back_dismisses_preview_and_keeps_query_for_reopening() {
    let (app, ui) = setup(60);
    app.press("ctrl+k");
    app.render();
    let source = ui.focused_message_target(&app).unwrap();
    app.press("ctrl+f");
    app.type_text("ALPHA");
    ui.modal_body
        .children()
        .into_iter()
        .find(|control| control.is_focusable())
        .unwrap()
        .focus();
    app.press("enter");
    app.render();
    assert!(ui.model.borrow().dialog.is_none());
    assert!(!ui.modal.is_shown());
    assert_eq!(ui.focused_message_target(&app), Some(source));
    assert!(!ui.search_browsing());
    app.press("ctrl+f");
    assert_eq!(ui.search.value(), "ALPHA");
    assert!(ui.search.is_focused());
}

#[test]
fn a_single_result_keeps_back_visible_above_preview_at_wide_and_narrow_widths() {
    for width in [120, 60] {
        let (app, ui) = setup(width);
        app.press("ctrl+k");
        app.render();
        let source = ui.focused_message_target(&app).unwrap();
        app.press("ctrl+f");
        app.type_text("ALPHA");
        let frame = app.render();
        assert_eq!(ui.finder_results.option_count(), 1);
        assert_eq!(
            ui.finder_results.rect().height,
            2.0,
            "one match gets two rows, not blank flex space"
        );
        let body = if width < 100 {
            &ui.modal_body
        } else {
            &ui.details_body
        };
        let back = body.children().into_iter().find(|control| control.is_focusable()).unwrap();
        let rect = back.rect();
        let viewport = body.rect();
        assert!(rect.screen_y >= viewport.screen_y);
        assert!(
            rect.screen_y + f64::from(rect.height) <=
                viewport.screen_y + f64::from(viewport.height)
        );
        assert!(
            frame.text().contains("Back to source"),
            "Back is visible without scrolling at width {width}"
        );
        app.click(rect.screen_x as u16, rect.screen_y as u16);
        app.render();
        assert_eq!(ui.focused_message_target(&app), Some(source));
        assert_eq!(ui.composer.text(), "Keep my current finder draft");
    }
}

fn find_text_nodes(body: &ScrollBox) -> Vec<WeakWidget> {
    body.children()
        .into_iter()
        .filter(|node| !node.is_focusable())
        .map(|node| node.downgrade())
        .collect()
}

#[test]
fn closed_finder_erases_result_strings_and_redaction_cannot_reactivate_stale_selection() {
    for width in [120, 76] {
        let (app, ui) = setup(width);
        app.press("ctrl+f");
        app.type_text("Distinctive");
        app.press("down");
        app.render();
        let body = if width < 100 {
            &ui.modal_body
        } else {
            &ui.details_body
        };
        let hidden = find_text_nodes(body);
        assert!(!hidden.is_empty());
        app.press("escape");
        assert_eq!(
            ui.finder_results.option_count(),
            0,
            "closed native Select must not retain private descriptions"
        );
        assert!(hidden.iter().all(|node| node.upgrade().is_none()));
        assert_eq!(ui.search.value(), "Distinctive");
        let mut snapshot = ui.model.borrow().snapshot.clone();
        let message = snapshot
            .messages
            .iter_mut()
            .find(|message| message.id.as_deref() == Some("$find18"))
            .unwrap();
        message.body = "[Redacted]".into();
        message.capabilities = Some(MessageCapabilities::default());
        ui.receive(&app, BackendEvent::Snapshot(snapshot));
        assert_eq!(ui.finder_results.option_count(), 0);
        app.press("ctrl+f");
        app.press("enter");
        assert!(ui.search.is_focused(), "a saved removed match must not jump to the remaining row");
        assert_eq!(ui.finder_results.option_count(), 1);
        assert!(!ui.finder_results.selected_option().unwrap().description.contains("BRAVO"));
        assert_eq!(ui.composer.text(), "Keep my current finder draft");
    }
}

#[test]
fn finder_resize_and_modal_jump_release_hidden_previews_but_keep_query_and_selected_identity() {
    let (app, ui) = setup(120);
    app.press("ctrl+f");
    app.type_text("BRAVO");
    app.render();
    let wide = find_text_nodes(&ui.details_body);
    app.resize(76, 32);
    app.render();
    assert!(wide.iter().all(|node| node.upgrade().is_none()));
    assert!(ui.details_body.children().is_empty());
    let narrow = find_text_nodes(&ui.modal_body);
    app.press("enter");
    app.render();
    assert!(ui.model.borrow().dialog.is_none());
    assert_eq!(ui.finder_results.option_count(), 0);
    assert!(narrow.iter().all(|node| node.upgrade().is_none()));
    assert_eq!(ui.focused_message_target(&app).unwrap().event, "$find18");
    app.press("ctrl+j");
    app.type_text(" changed after jump");
    app.press("ctrl+f");
    assert_eq!(ui.search.value(), "BRAVO");
    app.press("enter");
    assert_eq!(ui.focused_message_target(&app).unwrap().event, "$find18");
    assert_eq!(ui.composer.text(), "Keep my current finder draft changed after jump");
}

#[test]
fn slash_and_match_navigation_preserve_queries_and_only_enter_commits_the_jump() {
    for width in [120, 70] {
        let (app, ui) = setup(width);
        app.press("ctrl+k");
        let source = ui.focused_message_target(&app).unwrap();
        app.press("/");
        app.type_text("Distinctive");
        assert_eq!(ui.finder_results.option_count(), 2);
        let before = ui.model.borrow().selected_message;
        app.press("f3");
        assert_eq!(ui.finder_results.selected(), 1);
        assert_eq!(
            ui.model.borrow().selected_message,
            before,
            "preview does not select a timeline message"
        );
        app.type_text("n");
        assert_eq!(ui.search.value(), "Distinctiven", "n remains text in the query");
        app.press("backspace");
        ui.finder_results.focus();
        app.press("n");
        let selected = ui.finder_results.selected();
        app.press("shift+n");
        assert_ne!(ui.finder_results.selected(), selected);
        app.press("shift+f3");
        assert_eq!(ui.finder_results.selected(), selected);
        app.press("enter");
        assert!(ui.focused_message_target(&app).is_some());
        let committed = ui.model.borrow().selected_message;
        app.press("n");
        assert!(
            ui.finder_results.is_shown(),
            "cycling from a compact timeline reopens the results"
        );
        assert!(ui.finder_results.is_focused());
        assert_eq!(ui.model.borrow().selected_message, committed, "reopened results only preview");
        app.press("enter");
        assert!(ui.focused_message_target(&app).is_some());
        app.press("alt+left");
        assert_eq!(ui.focused_message_target(&app), Some(source));
        assert_eq!(ui.composer.text(), "Keep my current finder draft");
    }
}
