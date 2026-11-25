//! Registry-backed commands keep their scope and stable targets in the real widget tree.
use opentui::testing::TestApp;

use super::*;

fn setup() -> (TestApp, ClientUi) {
    let app = TestApp::with_options(120, 36, appearance::options());
    let ui = ClientUi::build(&app, "@you:example.org", None, true);
    ui.receive(&app, BackendEvent::Snapshot(super::super::demo::snapshot()));
    app.render();
    (app, ui)
}

#[test]
fn room_picker_refresh_preserves_a_room_target_by_id_when_other_rooms_are_inserted() {
    let (app, ui) = setup();
    app.type_text("Keep my draft");
    app.press("ctrl+p");
    let target = "!maya:example.org".to_string();
    let index = ui
        .room_picker
        .borrow()
        .entries
        .iter()
        .position(|id| id == &target)
        .unwrap();
    ui.modal_list.select(index);
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.view = ui.model.borrow().view.clone();
    snapshot.rooms.insert(0, RoomItem {
        id: "!new:example.org".into(),
        name: "A new conversation".into(),
        ..Default::default()
    });
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    assert_eq!(ui.room_picker.borrow().entries[ui.modal_list.selected()], target);
    app.press("enter");
    assert_eq!(ui.model.borrow().view.as_ref().unwrap().room, "!maya:example.org");
    app.press("ctrl+p");
    app.type_text("The studio");
    app.press("enter");
    assert_eq!(ui.composer.text(), "Keep my draft");
}

#[test]
fn base_shortcuts_do_not_escape_the_dialog_but_global_palette_remains_available() {
    let (app, ui) = setup();
    app.type_text("Unsent text");
    ui.open_dialog(&app, Dialog::Join);
    for key in [
        "ctrl+space",
        "ctrl+f",
        "ctrl+o",
        "ctrl+l",
        "alt+down",
        "alt+shift+down",
        "alt+shift+up",
        "ctrl+k",
    ] {
        app.press(key);
        assert!(ui.model.borrow().dialog == Some(Dialog::Join));
        assert!(!ui.search.is_visible());
        assert!(!ui.rooms.is_focused());
    }
    app.press("ctrl+shift+p");
    assert!(ui.model.borrow().dialog == Some(Dialog::Palette));
    app.type_text("Focus rooms");
    app.press("enter");
    assert!(ui.rooms.is_focused());
    app.press("ctrl+space");
    assert!(ui.composer.is_focused());
    assert_eq!(ui.composer.text(), "Unsent text");
}

#[test]
fn raw_picker_keys_distinguish_rooms_from_commands_and_preserve_the_draft() {
    let (app, ui) = setup();
    app.type_text("Keyboard draft");
    for toggle in [b"\x00".as_slice(), b"\x1b[32;5u".as_slice()] {
        app.feed(toggle);
        assert!(ui.rooms.is_focused());
        app.feed(toggle);
        assert!(ui.composer.is_focused());
        assert_eq!(ui.composer.text(), "Keyboard draft");
    }
    for rooms in [
        b"\x10".as_slice(),
        b"\x1b[112;5u".as_slice(),
        b"\x12".as_slice(),
    ] {
        app.feed(rooms);
        assert!(ui.model.borrow().dialog == Some(Dialog::RoomPicker));
        app.press("escape");
        assert!(ui.composer.is_focused());
    }
    for palette in [b"\x1b[112;6u".as_slice(), b"\x1b[27;6;112~".as_slice()] {
        app.feed(palette);
        assert!(ui.model.borrow().dialog == Some(Dialog::Palette));
        app.feed(b"\x00");
        assert!(ui.modal_input.is_focused(), "focus switching stays inside an open dialog");
        app.press("escape");
        assert!(ui.composer.is_focused());
        assert_eq!(ui.composer.text(), "Keyboard draft");
    }
    app.press("f6");
    assert!(ui.composer.is_focused(), "F6 is no longer bound to application focus switching");
}

#[test]
fn command_palette_is_a_top_anchored_single_line_quick_pick_that_shrinks_with_results() {
    for (width, height) in [(120, 36), (44, 18), (28, 8)] {
        let (app, ui) = setup();
        app.resize(width, height);
        app.type_text("Preserved quick-pick draft");
        app.press("ctrl+shift+p");
        app.render();
        let full_height = ui.modal.rect().height;
        assert!(!ui.modal_buttons.is_shown());
        assert_eq!(ui.modal_title.parent().unwrap().id(), ui.modal_input_row.id());
        assert_eq!(ui.modal_input.rect().screen_y, ui.modal_title.rect().screen_y);
        assert!(full_height <= 10.0);
        assert!(ui.modal.rect().screen_y <= 2.0);
        assert!(ui.modal.rect().screen_y + f64::from(full_height) <= f64::from(height));
        assert!(ui.modal_list.option(0).unwrap().name.starts_with("Go to ro"));
        assert_eq!(ui.modal_input.rect().height, 1.0);
        if width >= 44 {
            assert!(ui.modal_list.option(0).unwrap().name.ends_with("Ctrl+P / Ctrl+R"));
        }
        app.type_text("Appearance: Auto");
        app.render();
        assert_eq!(ui.modal_list.option_count(), 1);
        assert!(ui.modal.rect().height <= full_height);
        app.press("ctrl+u");
        app.type_text("nothing-matches-quick-input");
        app.render();
        assert!(ui.modal_body.is_shown());
        assert!(app.render().text().contains("No matching") || width < 44);
        assert!(ui.modal.rect().height <= 4.0);
        app.press("escape");
        assert!(ui.composer.is_focused());
        assert_eq!(ui.composer.text(), "Preserved quick-pick draft");
        app.press("f1");
        app.render();
        assert!(ui.modal_buttons.is_shown(), "ordinary dialogs retain their footer");
        assert_eq!(ui.modal_title.parent().unwrap().id(), ui.modal.id());
    }
}

#[test]
fn palette_defaults_follow_actual_focus_and_search_commands_never_rooms() {
    let (app, ui) = setup();
    app.type_text("My current draft");
    app.press("ctrl+k");
    app.press("ctrl+j"); // Keep a selected message, while composing.
    app.press("ctrl+shift+p");
    let actions = ui.model.borrow().palette_actions.clone();
    assert!(actions.len() <= 6);
    assert!(actions.contains(&Action::RoomPicker));
    assert!(actions.contains(&Action::Upload));
    assert!(actions.contains(&Action::Members));
    assert!(!actions.contains(&Action::Inspect));
    assert!(
        !actions
            .iter()
            .any(|action| matches!(action, Action::Appearance(_) | Action::Room(_)))
    );
    app.type_text("Appearance");
    assert_eq!(ui.model.borrow().palette_actions.len(), 3);
    ui.modal_input.set_value("");
    app.type_text("The studio");
    assert!(
        !ui.model
            .borrow()
            .palette_actions
            .iter()
            .any(|action| matches!(action, Action::Room(_)))
    );
    app.press("escape");
    assert!(ui.composer.is_focused());
    assert_eq!(ui.composer.text(), "My current draft");
    app.press("ctrl+k");
    let target = ui.focused_message_target(&app).unwrap();
    app.press("ctrl+shift+p");
    assert!(ui.model.borrow().palette_actions.contains(&Action::Inspect));
    assert!(!ui.model.borrow().palette_actions.contains(&Action::React));
    assert!(!ui.model.borrow().palette_actions.contains(&Action::ReadBy));
    assert!(!ui.model.borrow().palette_actions.contains(&Action::Upload));
    app.type_text("Who has read");
    assert!(ui.model.borrow().palette_actions.contains(&Action::ReadBy));
    ui.modal_input.set_value("");
    app.type_text("Attach a file");
    assert!(ui.model.borrow().palette_actions.contains(&Action::Upload));
    app.press("escape");
    assert_eq!(ui.focused_message_target(&app), Some(target));
}

#[test]
fn space_picker_and_global_room_results_preserve_scopes_and_conversation_drafts() {
    for width in [44, 120] {
        let app = TestApp::with_options(width, 32, appearance::options());
        let ui = ClientUi::build(&app, "@you:example.org", None, true);
        let mut snapshot = super::super::demo::snapshot();
        snapshot.rooms.extend([
            RoomItem {
                id: "!space:test".into(),
                name: "Test Space".into(),
                kind: RoomKind::Space,
                space_children: vec!["!nested:test".into()],
                ..Default::default()
            },
            RoomItem {
                id: "!nested:test".into(),
                name: "Nested Space".into(),
                kind: RoomKind::Space,
                space_children: vec!["!child:test".into()],
                ..Default::default()
            },
            RoomItem {
                id: "!child:test".into(),
                name: "Child room".into(),
                ..Default::default()
            },
        ]);
        ui.receive(&app, BackendEvent::Snapshot(snapshot));
        app.type_text("Leave my draft intact");
        let original = ui.model.borrow().view.clone().unwrap();
        ui.open_space_picker(&app);
        app.type_text("Test Space");
        assert_eq!(ui.room_picker.borrow().entries, ["!space:test"]);
        if ui.pinned_space_ids().contains(&"!space:test".to_string()) {
            app.press("ctrl+enter");
        }
        app.press("ctrl+enter");
        assert!(ui.pinned_space_ids().contains(&"!space:test".to_string()));
        app.press("enter");
        assert_eq!(ui.current_navigation_scope(), sidebar::Scope::Space("!space:test".into()));
        app.press("ctrl+p");
        app.type_text("Child room");
        app.press("enter");
        assert_eq!(ui.model.borrow().view.as_ref().unwrap().room, "!child:test");
        assert_eq!(
            ui.current_navigation_scope(),
            sidebar::Scope::Space("!space:test".into()),
            "shared descendant keeps current scope"
        );
        app.type_text("Child draft");
        app.press("ctrl+p");
        app.type_text("Maya Chen");
        assert!(ui.room_picker.borrow().entries.iter().any(|id| id == "group:other"));
        app.press("enter");
        assert_eq!(ui.current_navigation_scope(), sidebar::Scope::Direct);
        assert_eq!(ui.model.borrow().view.as_ref().unwrap().room, "!maya:example.org");
        ui.choose_navigation_scope(&app, sidebar::Scope::Space("!space:test".into()));
        assert_eq!(ui.model.borrow().view.as_ref().unwrap().room, "!child:test");
        assert_eq!(ui.composer.text(), "Child draft");
        ui.choose_navigation_scope(&app, sidebar::Scope::Home);
        assert_eq!(ui.model.borrow().view.as_ref(), Some(&original));
        assert_eq!(ui.composer.text(), "Leave my draft intact");
        let invoking = app.focused().unwrap().id();
        app.press("ctrl+p");
        let all = ui
            .room_picker
            .borrow()
            .entries
            .iter()
            .position(|id| id == "browse:all")
            .unwrap();
        ui.modal_list.select(all);
        app.press("enter");
        assert!(ui.room_picker.borrow().entries.iter().any(|id| id == "!child:test"));
        app.press("escape");
        assert!(ui.modal_title.text().contains("Home"));
        app.press("escape");
        assert!(ui.model.borrow().dialog.is_none());
        assert_eq!(
            app.focused().unwrap().id(),
            invoking,
            "width={width}, sidebar shown={}, compact={}, rooms focused={}",
            ui.sidebar.is_shown(),
            ui.model.borrow().compact_sidebar_focus,
            ui.rooms.is_focused()
        );
        assert_eq!(ui.composer.text(), "Leave my draft intact");
    }
}

#[test]
fn show_members_is_idempotent_and_focuses_the_existing_panel() {
    let (app, ui) = setup();
    app.type_text("Keep the members draft");
    for _ in 0..2 {
        app.press("ctrl+shift+p");
        app.type_text("Show members");
        app.press("enter");
        assert!(ui.model.borrow().details_open);
        assert!(ui.details_focused(&app));
        assert_eq!(ui.composer.text(), "Keep the members draft");
    }
}
