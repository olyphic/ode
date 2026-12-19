//! Compact shared modal geometry, scrolling, and restoration of invoking focus.
use opentui::testing::TestApp;

use super::*;

fn setup(width: u16, height: u16) -> (TestApp, ClientUi) {
    let app = TestApp::with_options(width, height, appearance::options());
    let ui = ClientUi::build(&app, "@you:example.org", None, true);
    ui.receive(&app, BackendEvent::Snapshot(super::super::demo::snapshot()));
    app.render();
    (app, ui)
}

#[test]
fn simple_forms_and_confirmations_fit_their_content_independently_of_quick_input() {
    let (app, ui) = setup(120, 40);
    ui.open_dialog(&app, Dialog::Palette);
    app.render();
    for kind in [Dialog::Join, Dialog::Upload, Dialog::Logout] {
        ui.open_dialog(&app, kind);
        app.render();
        assert!(ui.modal.rect().height <= 12.0);
        assert!(ui.modal.rect().width <= f32::from(kind.max_width()));
        assert_eq!(ui.modal_buttons.rect().height, 1.0);
        for action in ui.modal_buttons.children() {
            assert_eq!(
                action.rect().height,
                1.0,
                "modal actions share the compact control primitive"
            );
        }
    }
}

#[test]
fn short_dialogs_keep_their_footer_on_screen_and_long_content_can_scroll() {
    for (width, height) in [(60, 12), (40, 10), (28, 8)] {
        let (app, ui) = setup(width, height);
        ui.model.borrow_mut().recovery_status = RecoveryStatus::Needed;
        for kind in [
            Dialog::Join,
            Dialog::Logout,
            Dialog::Recovery,
            Dialog::Verification,
            Dialog::Help,
        ] {
            ui.open_dialog(&app, kind);
            app.render();
            let modal = ui.modal.rect();
            let footer = ui.modal_buttons.rect();
            assert!(modal.screen_y >= 0.0);
            assert!(modal.screen_y + f64::from(modal.height) <= f64::from(height));
            assert_eq!(footer.height, 1.0);
            assert!(footer.screen_y >= modal.screen_y);
            assert!(footer.screen_y + 1.0 <= f64::from(height));
            for action in ui.modal_buttons.children() {
                let action = action.rect();
                assert!(action.screen_x >= modal.screen_x);
                assert!(
                    action.screen_x + f64::from(action.width) <=
                        modal.screen_x + f64::from(modal.width)
                );
            }
        }
        ui.open_dialog(&app, Dialog::Help);
        app.render();
        ui.modal_body.focus();
        app.press("pagedown");
        assert!(ui.modal_body.scroll_position().1 > 0.0);
        assert!(ui.model.borrow().dialog == Some(Dialog::Help));
        app.press("tab");
        assert!(ui.dialog_controls.borrow().iter().any(|control| control.is_focused()));
    }
}

#[test]
fn escape_restores_the_visible_invoking_input_and_preserves_its_value_and_draft() {
    let (app, ui) = setup(100, 32);
    ui.composer.set_text("Unsent conversation draft");
    ui.room_filter.set_value("Studio").focus();
    app.press("ctrl+shift+p");
    assert!(ui.model.borrow().dialog == Some(Dialog::Palette));
    app.press("escape");
    assert!(ui.room_filter.is_focused());
    assert_eq!(ui.room_filter.value(), "Studio");
    assert_eq!(ui.composer.text(), "Unsent conversation draft");
}

#[test]
fn replacing_a_dialog_preserves_the_original_invoker_instead_of_a_hidden_modal_input() {
    let (app, ui) = setup(100, 32);
    ui.room_filter.focus();
    ui.open_dialog(&app, Dialog::Palette);
    ui.open_dialog(&app, Dialog::Join);
    ui.close_dialog(&app);
    assert!(ui.room_filter.is_focused());
    assert!(!ui.modal_input.is_focused());
}

#[test]
fn closing_a_dialog_falls_back_to_the_composer_if_the_invoker_was_detached_or_hidden() {
    let (app, ui) = setup(100, 32);
    let invoking = Text::new(&app, "Temporary control").focusable(true);
    app.root().add(&invoking);
    invoking.focus();
    ui.open_dialog(&app, Dialog::Join);
    invoking.detach();
    ui.close_dialog(&app);
    assert!(ui.composer.is_focused(), "a retained handle to a detached node must not regain focus");
    ui.room_filter.focus();
    ui.open_dialog(&app, Dialog::Join);
    ui.sidebar.visible(false);
    ui.close_dialog(&app);
    assert!(ui.composer.is_focused(), "a control inside a hidden ancestor must not regain focus");
}

#[test]
fn live_retheme_preserves_form_input_focus_and_existing_semantic_action_widgets() {
    let (app, ui) = setup(100, 32);
    ui.open_dialog(&app, Dialog::Join);
    ui.modal_input.set_value("#design:example.org").focus();
    let before: Vec<_> = ui
        .dialog_actions
        .borrow()
        .iter()
        .map(|(text, role, _)| (text.id(), *role))
        .collect();
    ui.model.borrow_mut().appearance = Appearance::Light;
    ui.retheme(&app);
    let frame = app.render();
    assert_eq!(ui.modal_input.value(), "#design:example.org");
    assert!(ui.modal_input.is_focused());
    let after: Vec<_> = ui
        .dialog_actions
        .borrow()
        .iter()
        .map(|(text, role, _)| (text.id(), *role))
        .collect();
    assert_eq!(before, after, "recoloring an open form must not replace its controls");
    for (text, role, _) in ui.dialog_actions.borrow().iter() {
        let rect = text.rect();
        let foreground = frame.cell(rect.screen_x as u32 + 2, rect.screen_y as u32).unwrap().fg;
        assert_eq!(
            foreground,
            if *role == ActionRole::Secondary {
                app.theme().muted
            } else {
                app.theme().foreground
            }
        );
    }
}

#[test]
fn resizing_an_open_form_shortens_footer_labels_without_replacing_actions_or_losing_focus() {
    let (app, ui) = setup(100, 32);
    ui.open_dialog(&app, Dialog::Upload);
    ui.modal_input.set_value("/tmp/picture.png");
    let before: Vec<_> = ui.dialog_actions.borrow().iter().map(|(text, _, _)| text.id()).collect();
    app.resize(28, 12);
    let narrow = app.render();
    assert!(ui.modal_input.is_focused());
    assert_eq!(ui.modal_input.value(), "/tmp/picture.png");
    assert!(narrow.text().contains("Attach"));
    assert!(!ui.modal_buttons.children().is_empty());
    app.resize(100, 32);
    let wide = app.render();
    assert!(wide.text().contains("Attach"));
    assert!(wide.text().contains("Close · Esc"));
    let after: Vec<_> = ui.dialog_actions.borrow().iter().map(|(text, _, _)| text.id()).collect();
    assert_eq!(before, after);
    assert!(ui.modal_input.is_focused());
}

#[test]
fn terminal_palette_replies_refresh_focused_primary_contrast_without_rebuilding_the_form() {
    use opentui::input::{Event, OscColor};
    use opentui::style::Intent;

    fn palette_replies(app: &TestApp, accent_index: u8, accent: Color) {
        for index in 0..16 {
            app.event(Event::Color(OscColor::Palette(
                index,
                if index == accent_index {
                    accent
                } else {
                    Color::indexed(index)
                },
            )));
        }
        app.event(Event::Color(OscColor::Foreground(Color::rgb(220, 220, 220))));
        app.event(Event::Color(OscColor::Background(Color::rgb(20, 20, 20))));
        app.event(Event::Color(OscColor::Cursor(Color::rgb(220, 220, 220))));
    }

    let (app, ui) = setup(100, 32);
    ui.open_dialog(&app, Dialog::Join);
    ui.modal_input.set_value("#palette:example.org");
    app.press("tab");
    app.press("tab");
    let primary = ui
        .dialog_actions
        .borrow()
        .iter()
        .find(|(_, role, _)| *role == ActionRole::Primary)
        .unwrap()
        .0
        .clone();
    assert!(primary.is_focused());
    let ids: Vec<_> = ui.dialog_actions.borrow().iter().map(|(text, _, _)| text.id()).collect();
    let Intent::Indexed(accent_index) = app.theme().accent.intent() else {
        panic!("Auto accent must retain the terminal palette index");
    };
    app.refresh_palette();
    palette_replies(&app, accent_index, Color::rgb(255, 255, 255));
    let bright_frame = app.render();
    let rect = primary.rect();
    let bright = bright_frame
        .cell(rect.screen_x as u32 + 2, rect.screen_y as u32)
        .unwrap()
        .fg;
    assert_eq!(bright, Color::rgb(0, 0, 0));

    // The scheme handler recolors once using the old snapshot; arriving OSC replies must fix it.
    app.event(Event::ColorScheme);
    palette_replies(&app, accent_index, Color::rgb(0, 0, 0));
    let frame = app.render();
    let dark = frame.cell(rect.screen_x as u32 + 2, rect.screen_y as u32).unwrap().fg;
    assert_eq!(dark, Color::rgb(255, 255, 255));
    assert!(primary.is_focused());
    assert_eq!(ui.modal_input.value(), "#palette:example.org");
    let after: Vec<_> = ui.dialog_actions.borrow().iter().map(|(text, _, _)| text.id()).collect();
    assert_eq!(ids, after);
    assert!(ui.model.borrow().dialog == Some(Dialog::Join));
}

#[test]
fn ordinary_modal_surfaces_follow_terminal_light_and_dark_after_picker_remounts() {
    use opentui::input::{Event, OscColor};
    let (app, ui) = setup(120, 36);
    app.type_text("Retain my modal draft");
    assert!(app.palette().and_then(|palette| palette.background).is_none());
    ui.open_dialog(&app, Dialog::Help);
    assert_eq!(
        overlay_color(&app).intent(),
        opentui::style::Intent::Default,
        "an unknown terminal background must remain its own default color"
    );
    assert_eq!(backdrop_color(&app), Color::TRANSPARENT);
    ui.close_dialog(&app);
    for background in [Color::rgb(249, 247, 243), Color::rgb(24, 26, 30)] {
        ui.open_dialog(&app, Dialog::Help);
        assert_eq!(
            backdrop_color(&app),
            Color::TRANSPARENT,
            "Auto never alpha-blends the terminal's default canvas"
        );
        app.refresh_palette();
        for index in 0..16 {
            app.event(Event::Color(OscColor::Palette(index, Color::indexed(index))));
        }
        app.event(Event::Color(OscColor::Foreground(if background.r > 128 {
            Color::rgb(20, 20, 20)
        } else {
            Color::rgb(235, 235, 235)
        })));
        app.event(Event::Color(OscColor::Background(background)));
        app.event(Event::Color(OscColor::Cursor(Color::rgb(100, 100, 100))));
        let frame = app.render();
        let rect = ui.modal.rect();
        let cell = frame.cell(rect.screen_x as u32 + 1, rect.screen_y as u32 + 1).unwrap();
        assert_eq!(
            (cell.bg.r, cell.bg.g, cell.bg.b),
            (app.theme().surface.r, app.theme().surface.g, app.theme().surface.b),
            "a late terminal palette reply updates the already-open raised modal"
        );
        assert_eq!(
            overlay_color(&app).intent(),
            opentui::style::Intent::Rgb,
            "opaque modal output must not rely on terminal Default intent"
        );
        ui.close_dialog(&app);
        for kind in [
            Dialog::Help,
            Dialog::MessageActions,
            Dialog::Upload,
            Dialog::Verification,
            Dialog::Join,
        ] {
            ui.open_dialog(&app, Dialog::Palette);
            if kind == Dialog::MessageActions {
                let target = {
                    let model = ui.model.borrow();
                    message_interaction::Target::new(
                        model.view.as_ref().unwrap(),
                        model.snapshot.messages.last().unwrap(),
                    )
                    .unwrap()
                };
                ui.open_message_actions(&app, target);
            } else {
                ui.open_dialog(&app, kind);
            }
            assert!(ui.modal.is_shown(), "{kind:?} fixture must exercise an open modal");
            let frame = app.render();
            let rect = ui.modal.rect();
            let cell = frame.cell(rect.screen_x as u32 + 1, rect.screen_y as u32 + 1).unwrap();
            assert_eq!(
                (cell.bg.r, cell.bg.g, cell.bg.b),
                (app.theme().surface.r, app.theme().surface.g, app.theme().surface.b),
                "{kind:?} must use the derived terminal surface even after quick picker remount"
            );
            assert_eq!(cell.bg.a, 255, "modal must cover the darkened backdrop");
            ui.close_dialog(&app);
        }
        assert_eq!(ui.composer.text(), "Retain my modal draft");
    }
    for appearance in [Appearance::Light, Appearance::Dark] {
        ui.execute_action(&app, Action::Appearance(appearance));
        ui.open_dialog(&app, Dialog::Help);
        assert_eq!(overlay_color(&app), app.theme().surface);
        ui.close_dialog(&app);
    }
}
