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
fn palette_refresh_preserves_a_room_target_by_id_when_other_rooms_are_inserted() {
    let (app, ui) = setup();
    app.type_text("Keep my draft");
    app.press("ctrl+p");
    app.type_text("Open ");
    let target = Action::Room("!maya:example.org".into());
    let index = ui
        .model
        .borrow()
        .palette_actions
        .iter()
        .position(|action| *action == target)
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
    assert_eq!(ui.model.borrow().palette_actions[ui.modal_list.selected()], target);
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
    app.press("ctrl+p");
    assert!(ui.model.borrow().dialog == Some(Dialog::Palette));
    app.type_text("Focus rooms");
    app.press("enter");
    assert!(ui.rooms.is_focused());
    app.press("ctrl+space");
    assert!(ui.composer.is_focused());
    assert_eq!(ui.composer.text(), "Unsent text");
}

#[test]
fn raw_ctrl_p_and_ctrl_space_have_the_same_effect_in_legacy_and_enhanced_terminals() {
    let (app, ui) = setup();
    app.type_text("Keyboard draft");
    for toggle in [b"\x00".as_slice(), b"\x1b[32;5u".as_slice()] {
        app.feed(toggle);
        assert!(ui.rooms.is_focused());
        app.feed(toggle);
        assert!(ui.composer.is_focused());
        assert_eq!(ui.composer.text(), "Keyboard draft");
    }
    for palette in [b"\x10".as_slice(), b"\x1b[112;5u".as_slice()] {
        app.feed(palette);
        assert!(ui.model.borrow().dialog == Some(Dialog::Palette));
        app.feed(b"\x00");
        assert!(ui.modal_input.is_focused(), "focus switching stays inside an open dialog");
        app.press("escape");
        assert!(ui.composer.is_focused());
    }
    app.press("f6");
    assert!(ui.composer.is_focused(), "F6 is no longer bound to application focus switching");
}
