//! The members panel shares the sidebar outline and fits between the common header and footer.
use opentui::native::Capture;
use opentui::testing::TestApp;

use super::*;

fn setup() -> (TestApp, ClientUi) {
    setup_mode(true)
}

fn setup_mode(demo: bool) -> (TestApp, ClientUi) {
    let app = TestApp::with_options(120, 36, appearance::options());
    let ui = ClientUi::build(&app, "@you:example.org", None, demo);
    ui.receive(
        &app,
        BackendEvent::Snapshot(Snapshot {
            rooms: vec![RoomItem {
                id: "!details:example.org".into(),
                name: "Room information".into(),
                topic: "Topic text".into(),
                members: 2,
                ..Default::default()
            }],
            members: vec![
                "Alice  @alice:example.org".into(),
                "Bob  @bob:example.org".into(),
            ],
            ..Default::default()
        }),
    );
    app.type_text("Keep the composer draft");
    app.press("ctrl+shift+p");
    app.type_text("Room details and members");
    app.press("enter");
    app.render();
    assert!(ui.details.is_visible());
    assert!(ui.details_focused(&app));
    ui.composer.focus();
    (app, ui)
}

fn rgb(color: Color) -> (u8, u8, u8) {
    (color.r, color.g, color.b)
}

fn assert_outline(app: &TestApp, ui: &ClientUi) -> Capture {
    let frame = app.render();
    let left = ui.sidebar.rect();
    let right = ui.details.rect();
    assert!(ui.sidebar.is_visible() && ui.details.is_visible());
    assert_eq!(right.screen_y, 1.0);
    assert_eq!(right.screen_y, left.screen_y);
    assert_eq!(right.height, left.height);
    assert_eq!(right.height, app.size().1 as f32 - 2.0);
    let x = right.screen_x as u32;
    let y = right.screen_y as u32;
    let last_x = x + right.width as u32 - 1;
    let last_y = y + right.height as u32 - 1;
    let left_x = left.screen_x as u32;
    let left_y = left.screen_y as u32;
    let border = rgb(frame.cell(left_x, left_y).unwrap().fg);
    for (x, y, symbol) in [
        (x, y, "╭"),
        (last_x, y, "╮"),
        (x, last_y, "╰"),
        (last_x, last_y, "╯"),
    ] {
        let cell = frame.cell(x, y).unwrap();
        assert_eq!(cell.symbol, symbol, "closed rounded corner at ({x},{y})");
        assert_eq!(rgb(cell.fg), border, "both sidebars use the same border color");
    }
    for column in x + 1..last_x {
        assert_eq!(frame.cell(column, y).unwrap().symbol, "─");
        assert_eq!(frame.cell(column, last_y).unwrap().symbol, "─");
    }
    for row in y + 1..last_y {
        assert_eq!(frame.cell(x, row).unwrap().symbol, "│");
        assert_eq!(frame.cell(last_x, row).unwrap().symbol, "│");
        assert_eq!(rgb(frame.cell(x, row).unwrap().fg), border);
        assert_eq!(rgb(frame.cell(last_x, row).unwrap().fg), border);
    }
    assert_eq!(ui.composer.text(), "Keep the composer draft");
    frame
}

fn find_in_details(frame: &Capture, ui: &ClientUi, needle: &str) -> (u32, u32) {
    let bounds = ui.details.rect();
    for y in bounds.screen_y as u32..(bounds.screen_y + f64::from(bounds.height)) as u32 {
        for x in bounds.screen_x as u32..(bounds.screen_x + f64::from(bounds.width)) as u32 {
            let mut text = String::new();
            for column in x..(bounds.screen_x + f64::from(bounds.width)) as u32 {
                text.push_str(&frame.cell(column, y).unwrap().symbol);
                if text == needle {
                    return (x, y);
                }
                if !needle.starts_with(&text) {
                    break;
                }
            }
        }
    }
    panic!("details do not contain {needle:?}:\n{}", frame.text());
}

#[test]
fn members_panel_has_all_four_rounded_edges_matching_the_room_sidebar_in_both_themes() {
    let (app, ui) = setup();
    for appearance in [Appearance::Light, Appearance::Dark] {
        ui.model.borrow_mut().appearance = appearance;
        ui.retheme(&app);
        for (width, height) in [(120, 36), (110, 28), (120, 18)] {
            app.resize(width, height);
            assert_outline(&app, &ui);
        }
    }
}

#[test]
fn room_and_member_metadata_are_muted_while_section_titles_stay_readable() {
    let (app, ui) = setup();
    ui.model.borrow_mut().appearance = Appearance::Light;
    ui.retheme(&app);
    let frame = assert_outline(&app, &ui);
    let (x, y) = find_in_details(&frame, &ui, "Room information");
    assert!(frame.cell(x, y).unwrap().attributes.contains(Attributes::BOLD));
    assert_eq!(rgb(frame.cell(x, y).unwrap().fg), rgb(app.theme().foreground));
    for text in ["Topic text", "Copy room ID", "@alice:example.org"] {
        let (x, y) = find_in_details(&frame, &ui, text);
        assert_eq!(rgb(frame.cell(x, y).unwrap().fg), rgb(app.theme().muted));
    }
    let (x, y) = find_in_details(&frame, &ui, "Members");
    assert!(frame.cell(x, y).unwrap().attributes.contains(Attributes::BOLD));
    assert!(!frame.text().contains("Close details"));
    assert!(!frame.text().contains("!details:example.org"));
}

#[test]
fn responsive_hiding_and_keyboard_toggle_preserve_the_draft_and_reveal_the_same_panel() {
    let (app, ui) = setup();
    let view = ui.model.borrow().view.clone();
    app.resize(90, 26);
    app.render();
    assert!(!ui.details.is_visible());
    assert!(ui.model.borrow().details_open);
    assert_eq!(ui.composer.text(), "Keep the composer draft");
    app.resize(120, 36);
    assert_outline(&app, &ui);
    assert_eq!(ui.model.borrow().view, view);
    for expected in [false, true] {
        app.press("ctrl+shift+p");
        app.type_text("Toggle context panel");
        app.press("enter");
        app.render();
        assert_eq!(ui.details.is_visible(), expected);
        assert!(ui.composer.is_focused());
        assert_eq!(ui.composer.text(), "Keep the composer draft");
    }
}

fn show_keyboard_message(app: &TestApp, ui: &ClientUi) -> message_interaction::Target {
    let mut snapshot = ui.model.borrow().snapshot.clone();
    let view = ui.model.borrow().view.clone().unwrap();
    snapshot.view = Some(view.clone());
    snapshot.messages = vec![MessageItem {
        id: Some("$panel-focus-target".into()),
        sender: "Maya".into(),
        sender_id: "@maya:example.org".into(),
        body: "Keep this message selected across receipt updates".into(),
        ..Default::default()
    }];
    ui.receive(app, BackendEvent::Snapshot(snapshot));
    app.render();
    message_interaction::Target {
        view,
        event: "$panel-focus-target".into(),
        transaction_id: None,
    }
}

fn border_rgb(app: &TestApp, ui: &ClientUi) -> (u8, u8, u8) {
    let frame = app.render();
    let rect = ui.details.rect();
    rgb(frame.cell(rect.screen_x as u32, rect.screen_y as u32).unwrap().fg)
}

#[test]
fn control_l_enters_members_tab_reaches_copy_and_control_h_restores_composer() {
    let (app, ui) = setup_mode(false);
    let view = ui.model.borrow().view.clone();
    assert_eq!(border_rgb(&app, &ui), rgb(app.theme().border));
    app.press("ctrl+l");
    assert!(ui.details_body.is_focused());
    assert_eq!(border_rgb(&app, &ui), rgb(app.theme().accent));
    assert!(!ui.status.text().contains("j/k scroll"));
    assert_eq!(ui.footer_hint.text(), "? Help");
    // A routine snapshot must not reintroduce a persistent panel shortcut sentence.
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.view = view.clone();
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    assert!(ui.details_body.is_focused());
    assert!(!ui.status.text().contains("Ctrl+H back"));
    app.press("tab");
    assert!(!ui.details_body.is_focused());
    assert!(app.focused().unwrap().is_focusable());
    assert!(!ui.status.text().contains("Enter activate"));
    let frame = app.render();
    let (x, y) = find_in_details(&frame, &ui, "Copy room ID");
    let focused = app.focused().unwrap().rect();
    assert!(
        f64::from(x) >= focused.screen_x &&
            f64::from(x) < focused.screen_x + f64::from(focused.width)
    );
    assert!(
        f64::from(y) >= focused.screen_y &&
            f64::from(y) < focused.screen_y + f64::from(focused.height)
    );
    app.press("ctrl+h");
    assert!(ui.composer.is_focused());
    assert_eq!(border_rgb(&app, &ui), rgb(app.theme().border));
    assert_eq!(ui.composer.text(), "Keep the composer draft");
    assert_eq!(ui.model.borrow().view, view);
    app.press("ctrl+l");
    app.press("escape");
    assert!(ui.composer.is_focused());
    assert!(!ui.details.is_visible());
    assert!(!ui.model.borrow().details_open);
}

#[test]
fn members_panel_scroll_keys_stay_local_and_do_not_edit_the_composer() {
    let (app, ui) = setup_mode(false);
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.view = ui.model.borrow().view.clone();
    snapshot.members = (0..100)
        .map(|index| format!("Member {index:03}  @member{index:03}:example.org"))
        .collect();
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    app.render();
    let timeline = ui.timeline.scroll_position();
    app.press("ctrl+l");
    assert!(ui.details_body.is_focused());
    for (down, up) in [
        ("j", "k"),
        ("down", "up"),
        ("pagedown", "pageup"),
        ("ctrl+d", "ctrl+u"),
    ] {
        ui.details_body.scroll_to(0.0, 0.0);
        app.press(down);
        app.render();
        assert!(ui.details_body.scroll_position().1 > 0.0, "{down} scrolls the members panel");
        app.press(up);
        app.render();
        assert_eq!(ui.details_body.scroll_position().1, 0.0, "{up} returns to the top");
    }
    assert_eq!(ui.timeline.scroll_position(), timeline);
    assert_eq!(ui.composer.text(), "Keep the composer draft");
    app.press("ctrl+h");
    assert!(ui.composer.is_focused());
}

#[test]
fn message_origin_returns_to_the_same_event_after_a_receipt_only_widget_rebuild() {
    let (app, ui) = setup_mode(false);
    let target = show_keyboard_message(&app, &ui);
    ui.focus_messages(&app);
    assert_eq!(ui.focused_message_target(&app), Some(target.clone()));
    let old_card = app.focused().unwrap().id();
    app.press("ctrl+l");
    assert!(ui.details_body.is_focused());
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.view = Some(target.view.clone());
    snapshot.messages[0].read_by = vec![MemberItem {
        user_id: "@reader:example.org".into(),
        display_name: "Reader".into(),
        ..Default::default()
    }]
    .into();
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    app.render();
    assert!(ui.details_body.is_focused());
    assert_ne!(ui.message_cards.borrow().get(&target).unwrap().upgrade().unwrap().id(), old_card);
    app.press("ctrl+h");
    assert_eq!(ui.focused_message_target(&app), Some(target.clone()));
    app.press("ctrl+j");
    assert!(ui.composer.is_focused());
    app.press("ctrl+k");
    assert_eq!(ui.focused_message_target(&app), Some(target.clone()));
    app.press("ctrl+l");
    app.feed(b"\x1c");
    app.render();
    assert_eq!(ui.focused_message_target(&app), Some(target.clone()));
    app.feed(b"\x1c");
    app.render();
    assert!(ui.details.is_shown());
    assert_eq!(ui.focused_message_target(&app), Some(target.clone()));
    app.press("ctrl+l");
    app.press("escape");
    assert_eq!(ui.focused_message_target(&app), Some(target));
    assert_eq!(ui.composer.text(), "Keep the composer draft");
    assert!(!ui.details.is_visible());
}

#[test]
fn readers_entry_focuses_filter_and_modal_shortcuts_cannot_escape_into_the_panel() {
    let (app, ui) = setup_mode(false);
    let target = show_keyboard_message(&app, &ui);
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.view = Some(target.view.clone());
    snapshot.messages[0].read_by = (0..80)
        .map(|index| {
            MemberItem {
                user_id: format!("@reader{index:03}:example.org"),
                display_name: format!("Reader {index:03}"),
                ..Default::default()
            }
        })
        .collect();
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    ui.open_read_by(&app, target);
    assert!(ui.model.borrow().read_by_in_panel);
    app.press("ctrl+h");
    app.press("ctrl+j");
    assert!(ui.composer.is_focused());
    app.press("ctrl+l");
    assert!(ui.read_by_filter.is_focused());
    assert!(!ui.status.text().contains("Type to filter"));
    assert_eq!(ui.footer_hint.text(), "F1 Help", "the editable reader filter keeps ? literal");
    app.type_text("Reader");
    app.press("down");
    assert!(ui.details_body.is_focused());
    app.press("j");
    app.render();
    assert!(ui.details_body.scroll_position().1 > 0.0);
    app.press("/");
    assert!(ui.read_by_filter.is_focused());
    app.press("ctrl+shift+p");
    assert!(ui.model.borrow().dialog == Some(Dialog::Palette));
    for key in ["ctrl+h", "ctrl+l"] {
        app.press(key);
        assert!(ui.model.borrow().dialog == Some(Dialog::Palette));
        assert!(ui.modal_input.is_focused());
    }
    app.press("escape");
    assert!(ui.read_by_filter.is_focused());
    app.press("ctrl+h");
    assert!(ui.composer.is_focused());
    assert_eq!(ui.read_by_filter.value(), "Reader");
    assert_eq!(ui.composer.text(), "Keep the composer draft");
}

#[test]
fn raw_context_toggle_keeps_members_scroll_and_draft_across_hidden_updates() {
    let (app, ui) = setup_mode(false);
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.view = ui.model.borrow().view.clone();
    snapshot.members = (0..100)
        .map(|index| format!("Member {index:03}  @member{index:03}:example.org"))
        .collect();
    ui.receive(&app, BackendEvent::Snapshot(snapshot.clone()));
    app.render();
    app.press("ctrl+l");
    ui.details_body.scroll_to(0.0, 43.0);
    app.render();
    let scroll = ui.details_body.scroll_position();
    assert!(scroll.1 > 0.0);
    app.feed(b"\x1c"); // Raw Ctrl+backslash, including terminals without enhanced keys.
    app.render();
    assert!(!ui.model.borrow().details_open);
    assert!(!ui.details.is_shown());
    assert!(ui.composer.is_focused());
    snapshot.members.push("New arrival  @new:example.org".into());
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    app.render();
    app.resize(90, 26);
    app.render();
    app.resize(120, 36);
    app.render();
    app.feed(b"\x1c");
    app.render();
    assert!(ui.details.is_shown());
    assert!(!ui.model.borrow().read_by_in_panel);
    assert_eq!(ui.details_body.scroll_position(), scroll);
    assert!(ui.composer.is_focused(), "visibility toggle keeps chat focus");
    assert_eq!(ui.composer.text(), "Keep the composer draft");
}

#[test]
fn context_toggle_preserves_reader_target_filter_and_scroll_while_hidden() {
    let (app, ui) = setup_mode(false);
    let target = show_keyboard_message(&app, &ui);
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.view = Some(target.view.clone());
    snapshot.messages[0].read_by = (0..100)
        .map(|index| {
            MemberItem {
                user_id: format!("@reader{index:03}:example.org"),
                display_name: format!("Reader {index:03}"),
                ..Default::default()
            }
        })
        .collect();
    ui.receive(&app, BackendEvent::Snapshot(snapshot.clone()));
    ui.open_read_by(&app, target.clone());
    app.type_text("reader");
    app.press("down");
    app.render();
    ui.details_body.scroll_to(0.0, 57.0);
    app.render();
    let scroll = ui.details_body.scroll_position();
    assert!(scroll.1 > 0.0);
    app.feed(b"\x1c");
    app.render();
    assert!(!ui.details.is_shown());
    assert!(ui.composer.is_focused());
    snapshot.messages[0].read_by.push(MemberItem {
        display_name: "Reader arrived".into(),
        user_id: "@reader:new.example.org".into(),
        ..Default::default()
    });
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    app.render();
    app.press("escape"); // Hidden reader context must not consume composer Escape.
    app.resize(90, 26);
    app.render();
    assert!(ui.model.borrow().dialog.is_none(), "hidden readers must not reopen as a modal");
    app.resize(120, 36);
    app.render();
    assert!(!ui.details.is_shown());
    app.feed(b"\x1c");
    app.render();
    assert!(ui.details.is_shown());
    assert!(ui.model.borrow().read_by_in_panel);
    assert_eq!(ui.model.borrow().read_by_target, Some(target));
    assert_eq!(ui.read_by_filter.value(), "reader");
    assert_eq!(ui.details_body.scroll_position(), scroll);
    assert_eq!(ui.composer.text(), "Keep the composer draft");
    app.press("ctrl+l");
    assert!(ui.read_by_filter.is_focused());
    ui.open_dialog(&app, Dialog::Help);
    app.feed(b"\x1c");
    assert!(ui.model.borrow().dialog == Some(Dialog::Help));
    assert!(ui.model.borrow().details_open, "a modal retains its key scope");
}

#[test]
fn shared_panel_close_retains_each_context_and_restores_the_conversation() {
    for mode in ["room", "message", "readers"] {
        let app = TestApp::with_options(120, 36, appearance::options());
        let ui = ClientUi::build(&app, "@you:example.org", None, true);
        ui.receive(&app, BackendEvent::Snapshot(super::super::demo::snapshot()));
        app.type_text("Keep this current draft");
        app.press("ctrl+k");
        let source = ui.focused_message_target(&app).unwrap();
        match mode {
            "room" => {
                ui.toggle_details(&app);
            },
            "message" => {
                app.press("i");
            },
            _ => {
                ui.open_read_by(&app, source.clone());
            },
        }
        app.render();
        let inspector = ui.message_details.borrow().target.clone();
        let readers = ui.model.borrow().read_by_target.clone();
        let close = ui.read_by_close.rect();
        let panel = ui.details.rect();
        assert!(close.screen_y < ui.details_body.rect().screen_y);
        assert!(close.screen_x > panel.screen_x + f64::from(panel.width) / 2.0);
        app.click(close.screen_x as u16, close.screen_y as u16);
        assert!(!ui.model.borrow().details_open, "{mode}");
        assert!(!ui.details.is_shown());
        assert_eq!(ui.focused_message_target(&app), Some(source.clone()), "{mode}");
        assert_eq!(ui.composer.text(), "Keep this current draft");
        assert_eq!(ui.message_details.borrow().target, inspector);
        assert_eq!(ui.model.borrow().read_by_target, readers);
        ui.toggle_context_panel(&app);
        app.render();
        assert!(ui.details.is_shown());
        assert_eq!(ui.message_details.borrow().target, inspector);
        assert_eq!(ui.model.borrow().read_by_target, readers);
        assert_eq!(ui.model.borrow().read_by_in_panel, mode == "readers");
        assert!(ui.read_by_close.is_shown());
        // The shared header action is keyboard reachable in every panel state.
        ui.focus_details(&app);
        for _ in 0..30 {
            if ui.read_by_close.is_focused() {
                break;
            }
            app.press("tab");
        }
        assert!(ui.read_by_close.is_focused(), "{mode}");
        app.press("enter");
        assert!(!ui.details.is_shown());
        assert_eq!(ui.composer.text(), "Keep this current draft");
    }
}
