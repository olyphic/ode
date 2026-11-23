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
