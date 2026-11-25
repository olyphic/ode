//! Shared one-row application chrome around the native sidebar/chat/details body.
use opentui::testing::TestApp;

use super::*;

fn setup(width: u16, height: u16) -> (TestApp, ClientUi) {
    let app = TestApp::with_options(width, height, appearance::options());
    let ui = ClientUi::build(&app, "@you:example.org", None, true);
    ui.receive(&app, BackendEvent::Snapshot(super::super::demo::snapshot()));
    app.render();
    (app, ui)
}

fn assert_chrome(app: &TestApp, ui: &ClientUi) {
    app.render();
    let (width, height) = app.size();
    let header = ui.header.rect();
    let footer = ui.footer.rect();
    assert_eq!(
        (header.screen_x, header.screen_y, header.width, header.height),
        (0.0, 0.0, f32::from(width), 1.0)
    );
    assert_eq!(
        (footer.screen_x, footer.screen_y, footer.width, footer.height),
        (0.0, f64::from(height - 1), f32::from(width), 1.0)
    );
    assert_eq!(ui.brand.rect().screen_y, 0.0);
    assert_eq!(ui.heading.rect().screen_y, 0.0);
    assert_eq!(ui.heading.rect().height, 1.0);
    assert_eq!(ui.status.rect().screen_y, f64::from(height - 1));
    assert_eq!(ui.status.rect().height, 1.0);
    assert!(ui.status.rect().width > 0.0);
    assert!(ui.status.rect().screen_x + f64::from(ui.status.rect().width) <= f64::from(width));
    assert!(ui.timeline.rect().screen_y >= 1.0);
    assert!(
        ui.composer_frame.rect().screen_y + f64::from(ui.composer_frame.rect().height) <=
            f64::from(height - 1)
    );
}

#[test]
fn shared_header_and_footer_align_wide_sidebar_title_and_quick_actions() {
    let (app, ui) = setup(140, 40);
    assert_chrome(&app, &ui);
    let sidebar = ui.sidebar.rect();
    assert_eq!((sidebar.screen_y, sidebar.height), (1.0, 38.0));
    let leading = sidebar.width + ui.space_rail.rect().width;
    assert_eq!(ui.space_rail.rect().width, 6.0);
    assert_eq!(
        ui.space_rail.content_view().children()[0].rect().screen_y,
        ui.space_rail.rect().screen_y + 1.0
    );
    assert_eq!(ui.header_leading.rect().width, leading);
    assert_eq!(ui.connection_dot.rect().screen_x, sidebar.screen_x + 1.0);
    assert_eq!(
        ui.brand.rect().screen_x + f64::from(ui.brand.rect().width) / 2.0,
        ui.space_rail.rect().screen_x + f64::from(ui.space_rail.rect().width) / 2.0
    );
    assert_eq!(ui.connection_label.rect().screen_y, 39.0);
    assert_eq!(ui.footer_hint.rect().screen_y, 39.0);
    assert!(ui.footer_hint.is_shown());
    assert_eq!(ui.footer_hint.text(), "F1 Help");
    assert_eq!(ui.footer_hint.rect().screen_x + f64::from(ui.footer_hint.rect().width), 138.0);
    assert!(ui.brand.rect().screen_x < f64::from(sidebar.width));
    assert_eq!(ui.heading.rect().screen_x, f64::from(leading) + 2.0);
    assert!(ui.status.rect().screen_x < f64::from(sidebar.width));
    assert!(
        !ui.chrome_buttons.borrow().first().unwrap().is_shown(),
        "the redundant Rooms toggle stays hidden while the sidebar is visible"
    );
    assert!(
        !ui.chrome_buttons
            .borrow()
            .iter()
            .any(|action| action.text().contains("Members"))
    );
    assert!(ui.favorite_button.is_shown(), "favorite remains a room header control");
    for label in ["Find", "Commands"] {
        let action = ui
            .chrome_buttons
            .borrow()
            .iter()
            .find(|action| action.text().trim().trim_start_matches('›').trim() == label)
            .unwrap()
            .clone();
        assert!(action.is_shown(), "wide header must show {label}");
        assert_eq!(action.rect().screen_y, 0.0);
        assert_eq!(action.rect().height, 1.0);
        assert!(action.rect().screen_x + f64::from(action.rect().width) <= 140.0);
    }
}

#[test]
fn hidden_narrow_sidebar_leaves_no_empty_sidebar_width_in_the_header_or_footer() {
    for width in [60, 44] {
        let (app, ui) = setup(width, 24);
        assert_chrome(&app, &ui);
        assert!(!ui.sidebar.is_visible());
        assert_eq!(ui.header_leading.rect().width, 8.0);
        assert!(ui.heading.rect().screen_x < 12.0);
        assert!(ui.heading.rect().width > 0.0);
        assert!(ui.footer_hint.is_shown());
        assert_eq!(ui.connection_dot.rect().screen_x, 1.0);
        assert!(ui.connection_label.rect().screen_x > ui.connection_dot.rect().screen_x);
        assert!(ui.status.rect().screen_x < 16.0);
    }
}

#[test]
fn right_details_share_the_body_height_while_status_continues_across_the_full_footer() {
    let (app, ui) = setup(140, 40);
    ui.toggle_details(&app);
    assert_chrome(&app, &ui);
    assert!(ui.details.is_visible());
    assert_eq!(ui.details.rect().screen_y, ui.sidebar.rect().screen_y);
    assert_eq!(ui.details.rect().height, ui.sidebar.rect().height);
    assert_eq!(ui.details.rect().screen_y + f64::from(ui.details.rect().height), 39.0);
    assert!(
        ui.status.rect().screen_x + f64::from(ui.status.rect().width) > ui.details.rect().screen_x,
        "status belongs to application chrome rather than the shortened chat column"
    );
    assert_eq!(ui.heading.rect().screen_y, 0.0);
    app.resize(80, 24);
    assert_chrome(&app, &ui);
    assert!(!ui.details.is_visible());
}

#[test]
fn chrome_stays_one_row_while_composer_grows_and_pane_hotkeys_preserve_drafts_across_resizes() {
    let (app, ui) = setup(140, 40);
    let draft = "A draft under shared chrome\nUnicode 🌿 界 and a long wrapped line ".repeat(6);
    app.paste(&draft);
    for (width, height) in [(140, 40), (60, 24), (44, 18), (120, 36)] {
        app.resize(width, height);
        assert_chrome(&app, &ui);
        assert_eq!(ui.composer.text(), draft);
        app.press("ctrl+space");
        assert_chrome(&app, &ui);
        assert!(ui.rooms.is_focused());
        assert!(ui.sidebar.is_visible());
        assert_eq!(ui.sidebar.rect().screen_y, 1.0);
        assert_eq!(ui.sidebar.rect().height, f32::from(height - 2));
        assert_eq!(
            ui.header_leading.rect().width,
            ui.sidebar.rect().width +
                if ui.space_rail.is_shown() {
                    ui.space_rail.rect().width
                } else {
                    0.0
                }
        );
        app.press("ctrl+space");
        assert_chrome(&app, &ui);
        assert!(ui.composer.is_focused());
        assert_eq!(ui.composer.text(), draft);
        if width < 72 {
            assert!(!ui.sidebar.is_visible());
        }
        app.press("ctrl+shift+p");
        assert!(ui.model.borrow().dialog == Some(Dialog::Palette));
        app.press("escape");
        assert!(ui.composer.is_focused());
        assert_eq!(ui.composer.text(), draft);
    }
}

#[test]
fn moving_application_chrome_preserves_underlined_native_links_inside_the_body() {
    let app = TestApp::with_hyperlinks(120, 36);
    let ui = ClientUi::build(&app, "@you:example.org", None, true);
    ui.receive(&app, BackendEvent::Snapshot(super::super::demo::snapshot()));
    let url = "https://example.org/long/path?with=a_query&more=1#details";
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.view = ui.model.borrow().view.clone();
    snapshot.messages = vec![MessageItem {
        id: Some("$chrome-link".into()),
        sender: "Alice".into(),
        body: format!("Link {url}"),
        ..Default::default()
    }];
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    for (width, height) in [(120, 36), (60, 24)] {
        app.resize(width, height);
        assert_chrome(&app, &ui);
        let frame = app.render();
        let mut linked = 0;
        for y in 0..frame.height {
            for x in 0..frame.width {
                if let Some(id) = app.session().link_id(x as i32, y as i32).unwrap() &&
                    app.session().context().link_url(id).unwrap() == url
                {
                    linked += 1;
                    assert!(y >= 1 && y < u32::from(height - 1));
                    assert!(frame.cell(x, y).unwrap().attributes.contains(Attributes::UNDERLINE));
                }
            }
        }
        assert!(linked > 0, "the timeline must retain its original native link target");
    }
}

fn footer_text(app: &TestApp) -> String {
    let frame = app.render();
    (0..frame.width)
        .map(|x| frame.cell(x, frame.height - 1).unwrap().symbol.as_str())
        .collect()
}

fn dot_color(app: &TestApp, ui: &ClientUi) -> Color {
    let frame = app.render();
    let rect = ui.connection_dot.rect();
    frame.cell(rect.screen_x as u32, rect.screen_y as u32).unwrap().fg
}

fn dot_rgb(app: &TestApp, ui: &ClientUi) -> (u8, u8, u8) {
    let color = dot_color(app, ui);
    (color.r, color.g, color.b)
}

#[test]
fn connection_dot_tracks_explicit_themes_terminal_palette_and_offline_demo() {
    use opentui::input::{Event, OscColor};
    use opentui::style::Intent as ColorIntent;

    let app = TestApp::with_options(120, 32, appearance::options());
    let ui = ClientUi::build(&app, "@you:example.org", None, false);
    let rgb = |color: Color| (color.r, color.g, color.b);
    for appearance in [Appearance::Light, Appearance::Dark] {
        ui.execute_action(&app, Action::Appearance(appearance));
        for (state, label, color) in [
            (ConnectionStatus::Connecting, "Connecting…", app.theme().muted),
            (ConnectionStatus::Connected, "Connected", app.theme().success),
            (ConnectionStatus::Disconnected, "Disconnected", app.theme().error),
        ] {
            ui.receive(&app, BackendEvent::ConnectionStatus(state));
            assert_eq!(ui.connection_dot.text(), "●");
            assert_eq!(ui.connection_label.text(), label);
            assert_eq!(dot_rgb(&app, &ui), rgb(color));
        }
    }

    ui.execute_action(&app, Action::Appearance(Appearance::Auto));
    let ColorIntent::Indexed(success_index) = app.theme().success.intent() else {
        panic!("terminal success color must retain its palette index");
    };
    let ColorIntent::Indexed(error_index) = app.theme().error.intent() else {
        panic!("terminal error color must retain its palette index");
    };
    let success = Color::rgb(39, 195, 143);
    let error = Color::rgb(235, 70, 102);
    app.refresh_palette();
    for index in 0..16 {
        let color = if index == success_index {
            success
        } else if index == error_index {
            error
        } else {
            Color::indexed(index)
        };
        app.event(Event::Color(OscColor::Palette(index, color)));
    }
    app.event(Event::Color(OscColor::Foreground(Color::rgb(220, 220, 220))));
    app.event(Event::Color(OscColor::Background(Color::rgb(20, 20, 20))));
    app.event(Event::Color(OscColor::Cursor(Color::rgb(220, 220, 220))));
    for (state, index, color) in [
        (ConnectionStatus::Connected, success_index, success),
        (ConnectionStatus::Disconnected, error_index, error),
    ] {
        ui.receive(&app, BackendEvent::ConnectionStatus(state));
        // Capture retains ANSI intent and its fallback RGB; the terminal resolves the actual
        // index against its current palette rather than an RGB value baked into this widget.
        assert_eq!(dot_color(&app, &ui).intent(), ColorIntent::Indexed(index));
        assert_eq!(app.palette().unwrap().colors[usize::from(index)], Some(color));
    }

    let (demo_app, demo_ui) = setup(120, 32);
    demo_ui.execute_action(&demo_app, Action::Appearance(Appearance::Light));
    for state in [ConnectionStatus::Connected, ConnectionStatus::Disconnected] {
        demo_ui.receive(&demo_app, BackendEvent::ConnectionStatus(state));
        assert_eq!(demo_ui.connection_label.text(), "Demo");
        assert_eq!(dot_rgb(&demo_app, &demo_ui), rgb(demo_app.theme().muted));
    }
}

#[test]
fn connection_changes_and_error_notices_do_not_overwrite_each_other() {
    let app = TestApp::with_options(120, 32, appearance::options());
    let ui = ClientUi::build(&app, "@you:example.org", None, false);
    ui.receive(&app, BackendEvent::ConnectionStatus(ConnectionStatus::Connected));
    let error = "Could not upload attachment. Try again.";
    ui.receive(&app, BackendEvent::Notice(error.into()));
    assert_eq!(ui.connection_label.text(), "Connected");
    assert_eq!(ui.status.text(), error);
    ui.receive(&app, BackendEvent::ConnectionStatus(ConnectionStatus::Disconnected));
    assert_eq!(ui.connection_label.text(), "Disconnected");
    assert_eq!(ui.status.text(), error);
    assert!(footer_text(&app).contains("Disconnected"));
    assert!(footer_text(&app).contains(error));

    // Incidental words in user-facing notices must not be interpreted as transport state.
    let notice = "Connected devices could not be listed.";
    ui.receive(&app, BackendEvent::Notice(notice.into()));
    assert_eq!(ui.connection_label.text(), "Disconnected");
    ui.receive(&app, BackendEvent::ConnectionStatus(ConnectionStatus::Connected));
    assert_eq!(ui.connection_label.text(), "Connected");
    assert_eq!(ui.status.text(), notice);
    let draft = "Keep this unsent draft";
    app.type_text(draft);
    let focus = app.focused().map(|widget| widget.id());
    ui.model.borrow_mut().appearance = Appearance::Light;
    ui.retheme(&app);
    assert_eq!(ui.connection_label.text(), "Connected");
    assert_eq!(ui.status.text(), notice);
    assert_eq!(ui.composer.text(), draft);
    assert_eq!(app.focused().map(|widget| widget.id()), focus);
}

#[test]
fn footer_help_hint_is_right_aligned_compact_and_never_duplicates_context() {
    let (app, ui) = setup(120, 32);
    ui.set_status("Copied");
    assert_chrome(&app, &ui);
    assert!(ui.footer_hint.is_shown());
    assert_eq!(ui.footer_hint.rect().screen_x + f64::from(ui.footer_hint.rect().width), 118.0);
    assert_eq!(footer_text(&app).matches("F1 Help").count(), 1);
    ui.set_status("Use Ctrl+Shift+P to choose a command");
    app.render();
    assert!(ui.footer_hint.is_shown());
    assert_eq!(footer_text(&app).matches("F1 Help").count(), 1);
    ui.set_status("Copied");
    assert!(ui.footer_hint.is_shown());
    app.resize(60, 24);
    assert_chrome(&app, &ui);
    assert!(ui.footer_hint.is_shown());
    assert_eq!(ui.status.text(), "Copied");
    assert!(footer_text(&app).contains("Demo"));
    assert!(footer_text(&app).contains("Copied"));
    app.resize(120, 32);
    assert_chrome(&app, &ui);
    assert!(ui.footer_hint.is_shown());
    assert_eq!(footer_text(&app).matches("F1 Help").count(), 1);
}

#[test]
fn composer_discovery_is_quiet_and_help_uses_visible_hover_feedback() {
    let (app, ui) = setup(120, 32);
    app.type_text("Keep this draft");
    assert_eq!(ui.compose_hint.text(), "");
    assert_eq!(ui.footer_hint.text(), "F1 Help");
    let rect = ui.footer_hint.rect();
    let x = rect.screen_x as u16;
    let y = rect.screen_y as u16;
    let before = app.render().cell(u32::from(x), u32::from(y)).unwrap().bg;
    app.hover(x, y);
    let after = app.render().cell(u32::from(x), u32::from(y)).unwrap().bg;
    assert_eq!(after, app.theme().highlight_bg);
    assert_ne!(before, after);
    app.hover(0, 0);
    app.press("ctrl+k");
    assert_eq!(ui.footer_hint.text(), "? Help");
    app.press("ctrl+j");
    assert_eq!(ui.footer_hint.text(), "F1 Help");
    app.press("ctrl+o");
    assert_eq!(ui.model.borrow().dialog, Some(Dialog::Upload));
    app.press("escape");
    assert!(ui.composer.is_focused());
    app.press("f1");
    assert_eq!(ui.model.borrow().dialog, Some(Dialog::Help));
    app.press("escape");
    assert_eq!(ui.composer.text(), "Keep this draft");
}

#[test]
fn compact_footer_preserves_meaningful_status_and_opens_full_help_by_click_or_question() {
    for width in [44, 120] {
        let (app, ui) = setup(width, 32);
        app.type_text("Keep this draft");
        ui.set_status("Could not save session");
        app.press("ctrl+k");
        let footer = footer_text(&app);
        assert!(footer.contains("? Help"));
        assert!(!footer.contains("r reply") && !footer.contains("Ctrl+Shift+P commands"));
        assert_eq!(ui.status.text(), "Could not save session");
        app.press("?");
        assert_eq!(ui.model.borrow().dialog, Some(Dialog::Help));
        let origin = ui.help.borrow().origin.interaction.clone();
        let effective = ui.foundation_effective(&origin);
        for action in ["message.inspect", "message.original"] {
            assert!(
                effective.iter().any(|rule| rule.action.as_deref() == Some(action)),
                "Help must query the real originating binding for {action}"
            );
        }
        app.press("escape");
        let rect = ui.footer_hint.rect();
        app.click(rect.screen_x as u16, rect.screen_y as u16);
        assert_eq!(ui.model.borrow().dialog, Some(Dialog::Help));
        app.press("escape");
        assert_eq!(ui.composer.text(), "Keep this draft");
        assert_eq!(ui.status.text(), "Could not save session");
    }
}

#[test]
fn question_is_literal_in_text_fields_and_f1_opens_help_without_changing_the_draft() {
    let (app, ui) = setup(100, 36);
    app.type_text("Can we ship");
    app.press("?");
    assert_eq!(ui.composer.text(), "Can we ship?");
    assert!(ui.model.borrow().dialog.is_none());
    app.press("f1");
    assert_eq!(ui.model.borrow().dialog, Some(Dialog::Help));
    let origin = ui.help.borrow().origin.interaction.clone();
    assert!(ui.foundation_effective(&origin).iter().any(|rule| {
        rule.action.as_deref() == Some("app.quit") &&
            super::super::keyboard::canonical_key(&rule.key) ==
                super::super::keyboard::canonical_key("ctrl+q")
    }));
    app.press("escape");
    assert!(ui.composer.is_focused());
    assert_eq!(ui.composer.text(), "Can we ship?");
    ui.room_filter.focus();
    app.press("?");
    assert!(ui.model.borrow().dialog.is_none());
    assert_eq!(ui.room_filter.value(), "?");
}
