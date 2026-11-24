//! Help search and grouping preserve the actual invoking focus, including palette/footer routes.
use opentui::testing::TestApp;

use super::*;

fn setup(width: u16) -> (TestApp, ClientUi) {
    let app = TestApp::with_options(width, 32, appearance::options());
    let ui = ClientUi::build(&app, "@you:example.org", None, true);
    ui.receive(&app, BackendEvent::Snapshot(super::super::demo::snapshot()));
    app.type_text("Keep my help-search draft");
    app.render();
    (app, ui)
}

fn body_text(app: &TestApp, ui: &ClientUi) -> String {
    let frame = app.render();
    let rect = ui.modal_body.rect();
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

#[test]
fn help_groups_actual_message_or_composer_focus_instead_of_lingering_selection() {
    let (app, ui) = setup(120);
    app.press("ctrl+k");
    let target = ui.focused_message_target(&app).unwrap();
    app.press("?");
    assert_eq!(ui.help.borrow().origin.context, commands::HelpContext::Message);
    assert!(ui.modal_input.is_focused());
    assert!(app.render().text().contains("Search shortcuts…"));
    assert!(body_text(&app, &ui).trim_start().starts_with("Message"));
    app.press("escape");
    assert_eq!(ui.focused_message_target(&app), Some(target));
    app.press("ctrl+j");
    assert!(ui.model.borrow().selected_message.is_some());
    app.press("f1");
    assert_eq!(ui.help.borrow().origin.context, commands::HelpContext::Composer);
    assert!(body_text(&app, &ui).trim_start().starts_with("Composer"));
    app.press("escape");
    assert!(ui.composer.is_focused());
    assert_eq!(ui.composer.text(), "Keep my help-search draft");
}

#[test]
fn help_filters_across_contexts_and_clears_no_matches_at_narrow_and_wide_sizes() {
    for width in [44, 120] {
        let (app, ui) = setup(width);
        app.press("f1");
        app.type_text("reply");
        let text = body_text(&app, &ui).split_whitespace().collect::<Vec<_>>().join(" ");
        assert!(text.contains("reply"), "cross-context search must find message actions: {text}");
        assert!(!text.contains("No shortcuts"));
        assert_eq!(ui.help.borrow().origin.context, commands::HelpContext::Composer);
        ui.modal_input.set_value("");
        app.type_text("no-such-shortcut-123");
        assert!(
            body_text(&app, &ui)
                .split_whitespace()
                .collect::<Vec<_>>()
                .join(" ")
                .contains("No shortcuts match your search.")
        );
        app.press("escape");
        assert_eq!(ui.model.borrow().dialog, Some(Dialog::Help));
        assert!(ui.modal_input.value().is_empty());
        assert!(body_text(&app, &ui).trim_start().starts_with("Composer"));
        assert!(ui.modal_input.is_focused());
        app.press("escape");
        assert!(ui.composer.is_focused());
        assert_eq!(ui.composer.text(), "Keep my help-search draft");
    }
}

#[test]
fn footer_help_preserves_the_focus_and_context_that_existed_before_the_click() {
    let (app, ui) = setup(120);
    app.press("ctrl+k");
    let target = ui.focused_message_target(&app).unwrap();
    let rect = ui.footer_hint.rect();
    app.click(rect.screen_x as u16, rect.screen_y as u16);
    assert_eq!(ui.help.borrow().origin.context, commands::HelpContext::Message);
    app.press("escape");
    assert_eq!(ui.focused_message_target(&app), Some(target));
    app.press("ctrl+j");
    app.click(rect.screen_x as u16, rect.screen_y as u16);
    assert_eq!(ui.help.borrow().origin.context, commands::HelpContext::Composer);
    app.press("escape");
    assert!(ui.composer.is_focused());
}

#[test]
fn palette_help_keeps_original_message_context_and_search_does_not_replace_the_draft() {
    let (app, ui) = setup(120);
    app.press("ctrl+k");
    let target = ui.focused_message_target(&app).unwrap();
    app.press("ctrl+shift+p");
    app.type_text("Keyboard shortcuts");
    app.press("enter");
    assert_eq!(ui.model.borrow().dialog, Some(Dialog::Help));
    assert_eq!(ui.help.borrow().origin.context, commands::HelpContext::Message);
    assert!(ui.modal_input.value().is_empty());
    app.type_text("original");
    assert!(body_text(&app, &ui).contains("original"));
    app.press("escape");
    app.press("escape");
    assert_eq!(ui.focused_message_target(&app), Some(target));
    assert_eq!(ui.composer.text(), "Keep my help-search draft");
}

#[test]
fn help_half_page_keys_scroll_results_without_editing_search_or_moving_focus() {
    for width in [44, 120] {
        let (app, ui) = setup(width);
        app.press("f1");
        app.type_text("o");
        app.render();
        assert!(ui.modal_input.is_focused());
        assert_eq!(ui.modal_body.scroll_position().1, 0.0);
        app.press("ctrl+d");
        app.render();
        assert!(ui.modal_body.scroll_position().1 > 0.0);
        assert!(ui.modal_input.is_focused());
        assert_eq!(ui.modal_input.value(), "o");
        app.press("ctrl+u");
        app.render();
        assert_eq!(ui.modal_body.scroll_position().1, 0.0);
        assert_eq!(ui.modal_input.value(), "o");
        app.press("down");
        assert!(ui.modal_body.is_focused());
        app.press("ctrl+d");
        app.render();
        assert!(ui.modal_body.scroll_position().1 > 0.0);
        assert!(ui.modal_body.is_focused());
        app.press("ctrl+u");
        app.render();
        assert_eq!(ui.modal_body.scroll_position().1, 0.0);
        app.press("escape");
        app.press("escape");
        assert_eq!(ui.composer.text(), "Keep my help-search draft");
    }
}

#[test]
fn help_body_scrolls_while_search_stays_visible_and_context_tracks_rooms_search_and_details() {
    let (app, ui) = setup(120);
    app.press("ctrl+h");
    app.press("f1");
    assert_eq!(ui.help.borrow().origin.context, commands::HelpContext::Rooms);
    app.press("down");
    assert!(ui.modal_body.is_focused());
    app.press("pagedown");
    app.render();
    assert!(ui.modal_body.scroll_position().1 > 0.0);
    assert!(ui.modal_input.is_shown());
    app.press("escape");
    ui.room_filter.focus();
    app.press("f1");
    assert_eq!(ui.help.borrow().origin.context, commands::HelpContext::Search);
    app.press("escape");
    ui.model.borrow_mut().details_open = true;
    ui.responsive(&app);
    ui.composer.focus();
    app.press("ctrl+l");
    app.press("f1");
    assert_eq!(ui.help.borrow().origin.context, commands::HelpContext::Details);
    assert!(ui.modal_title.text().contains("Context panel"));
}
