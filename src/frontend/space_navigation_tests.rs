//! Session scope navigation keeps drafts, shared room identity, and a compact rail.
use opentui::testing::TestApp;

use super::*;
fn room(id: &str, name: &str, kind: RoomKind, children: &[&str]) -> RoomItem {
    RoomItem {
        id: id.into(),
        name: name.into(),
        kind,
        space_children: children.iter().map(|id| (*id).into()).collect(),
        ..Default::default()
    }
}
fn setup(width: u16) -> (TestApp, ClientUi) {
    let app = TestApp::with_options(width, 36, appearance::options());
    let ui = ClientUi::build(&app, "@you:test", None, true);
    let mut home = room("!home", "Home chat", RoomKind::Room, &[]);
    home.favorite = true;
    ui.receive(
        &app,
        BackendEvent::Snapshot(Snapshot {
            rooms: vec![
                home,
                room("!dm", "A person", RoomKind::Direct, &[]),
                room("!a", "Alpha chat", RoomKind::Room, &[]),
                room("!b", "Beta chat", RoomKind::Room, &[]),
                room("!shared", "Shared chat", RoomKind::Room, &[]),
                room("!alpha", "Alpha Space", RoomKind::Space, &["!a", "!shared"]),
                room("!beta", "Beta Space", RoomKind::Space, &["!b", "!shared"]),
                room("!gamma", "Gamma Space", RoomKind::Space, &[]),
                room("!delta", "Delta Space", RoomKind::Space, &[]),
                room("!epsilon", "Epsilon Space", RoomKind::Space, &[]),
                room("!zeta", "Zeta Space", RoomKind::Space, &[]),
            ],
            ..Default::default()
        }),
    );
    app.render();
    (app, ui)
}
fn scope(id: &str) -> sidebar::Scope {
    sidebar::Scope::Space(id.into())
}
fn current(ui: &ClientUi) -> String {
    ui.model.borrow().view.as_ref().unwrap().room.clone()
}

#[test]
fn rail_pointer_and_scope_switching_restore_independent_drafts_and_shared_rooms() {
    let (app, ui) = setup(120);
    app.type_text("Home draft");
    let alpha = ui.pinned_space_ids().iter().position(|id| id == "!alpha").unwrap();
    let button = ui.space_rail.children()[alpha + 2].clone();
    let rect = button.rect();
    app.click(rect.screen_x as u16, rect.screen_y as u16);
    app.render();
    assert_eq!(ui.current_navigation_scope(), scope("!alpha"));
    assert_eq!(current(&ui), "!a");
    assert!(ui.rooms.is_focused());
    assert_active_space_tile(&app, &ui, alpha + 2);
    ui.composer.focus();
    app.type_text("Alpha draft");
    ui.choose_navigation_scope(&app, scope("!beta"));
    assert_eq!(current(&ui), "!b");
    ui.composer.focus();
    app.type_text("Beta draft");
    ui.choose_navigation_scope(&app, scope("!alpha"));
    assert_eq!(current(&ui), "!a");
    assert_eq!(ui.composer.text(), "Alpha draft");
    ui.select_view(&app, ViewKey { room: "!shared".into(), thread: None });
    assert_eq!(ui.current_navigation_scope(), scope("!alpha"));
    app.type_text("Shared draft");
    ui.choose_navigation_scope(&app, scope("!beta"));
    ui.prepare_scope_for_room(&app, "!shared");
    ui.select_view(&app, ViewKey { room: "!shared".into(), thread: None });
    assert_eq!(ui.current_navigation_scope(), scope("!beta"));
    assert_eq!(ui.composer.text(), "Shared draft");
    ui.choose_navigation_scope(&app, sidebar::Scope::Home);
    assert_eq!(ui.composer.text(), "Home draft");
    assert_eq!(ui.recent_room_ids().iter().filter(|id| id.as_str() == "!shared").count(), 1);
}

#[test]
fn scope_heading_and_keyboard_picker_keep_spaces_reachable_when_the_rail_is_hidden() {
    let (app, ui) = setup(120);
    let pins = ui.pinned_space_ids();
    assert_eq!(pins.len(), 3);
    ui.choose_navigation_scope(&app, scope("!zeta"));
    app.render();
    assert!(ui.scope_heading.text().contains("Zeta"));
    assert!(ui.scope_empty.is_shown());
    assert_eq!(ui.scope_empty.text(), "No rooms in this Space.");
    assert_eq!(
        ui.space_rail.children().len(),
        7,
        "Home, DMs, three pins, current unpinned Space, More"
    );
    ui.toggle_space_pin(&app, "!zeta");
    assert!(ui.pinned_space_ids().contains(&"!zeta".into()));
    ui.toggle_space_pin(&app, "!zeta");
    assert!(!ui.pinned_space_ids().contains(&"!zeta".into()));
    app.resize(80, 30);
    app.render();
    assert!(!ui.space_rail.is_shown());
    assert!(ui.scope_heading.is_shown());
    assert_eq!(ui.scope_heading.text(), "Zeta Space");
    assert!(!ui.scope_heading.is_focusable());
    let rect = ui.scope_heading.rect();
    app.click(rect.screen_x as u16, rect.screen_y as u16);
    assert_eq!(ui.model.borrow().dialog, None, "scope heading is informational");
    app.press("ctrl+shift+p");
    app.type_text("Switch space");
    app.press("enter");
    assert_eq!(ui.model.borrow().dialog, Some(Dialog::RoomPicker));
    assert!(ui.space_picker_is_open());
    app.press("escape");
    ui.toggle_sidebar(&app);
    assert!(!ui.space_rail.is_shown());
    ui.toggle_sidebar(&app);
    app.resize(120, 36);
    app.render();
    assert!(ui.space_rail.is_shown());
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.rooms.retain(|room| room.id != "!zeta");
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    assert_eq!(ui.current_navigation_scope(), sidebar::Scope::Home);
    assert!(!ui.scope_heading.text().contains("Zeta"));
}

#[test]
fn explicit_global_destinations_choose_scope_and_recent_history_is_bounded() {
    let (app, ui) = setup(120);
    ui.prepare_scope_for_room(&app, "!dm");
    ui.select_view(&app, ViewKey { room: "!dm".into(), thread: None });
    assert_eq!(ui.current_navigation_scope(), sidebar::Scope::Direct);
    ui.prepare_scope_for_room(&app, "!a");
    ui.select_view(&app, ViewKey { room: "!a".into(), thread: None });
    assert_eq!(ui.current_navigation_scope(), scope("!alpha"));
    let mut snapshot = ui.model.borrow().snapshot.clone();
    for n in 0..15 {
        snapshot.rooms.push(room(
            &format!("!recent{n}"),
            &format!("Recent {n}"),
            RoomKind::Room,
            &[],
        ));
    }
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    for n in 0..15 {
        ui.select_view(&app, ViewKey { room: format!("!recent{n}"), thread: None });
    }
    assert_eq!(ui.recent_room_ids().len(), 10);
    assert_eq!(ui.recent_room_ids()[0], "!recent14");
}

#[test]
fn scope_switch_restores_sidebar_cursor_scroll_and_measured_timeline_viewport() {
    let (app, ui) = setup(120);
    ui.choose_navigation_scope(&app, scope("!alpha"));
    let view = ui.model.borrow().view.clone().unwrap();
    let mut snapshot = ui.model.borrow().snapshot.clone();
    for n in 0..40 {
        let id = format!("!extra{n:02}");
        snapshot
            .rooms
            .push(room(&id, &format!("Extra {n:02}"), RoomKind::Room, &[]));
        snapshot
            .rooms
            .iter_mut()
            .find(|room| room.id == "!alpha")
            .unwrap()
            .space_children
            .push(id);
    }
    snapshot.messages = (0..50)
        .map(|n| {
            MessageItem {
                id: Some(format!("$scope{n}")),
                body: format!("Scope viewport message {n:02}"),
                sender: "Bob".into(),
                ..Default::default()
            }
        })
        .collect();
    ui.model
        .borrow_mut()
        .demo_messages
        .insert(view.clone(), snapshot.messages.clone());
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    app.render();
    ui.execute_action(&app, Action::Messages); // Named focus remains available independently of pane direction.
    app.press("ctrl+u");
    app.render();
    let target = ui.focused_message_target(&app).unwrap();
    let before = ui
        .message_cards
        .borrow()
        .get(&target)
        .unwrap()
        .upgrade()
        .unwrap()
        .rect()
        .screen_y -
        ui.timeline.rect().screen_y;
    let cursor = SidebarTarget::Room("!extra30".into());
    let index = ui
        .model
        .borrow()
        .sidebar_rows
        .iter()
        .position(|row| row.target == cursor)
        .unwrap();
    ui.rooms.select(index);
    app.render();
    let sidebar_y = ui.rooms.scroll_position().1;
    ui.choose_navigation_scope(&app, scope("!beta"));
    app.render();
    ui.choose_navigation_scope(&app, scope("!alpha"));
    app.render();
    assert_eq!(ui.model.borrow().view.as_ref(), Some(&view));
    assert_eq!(ui.model.borrow().sidebar_rows[ui.rooms.selected()].target, cursor);
    assert!((ui.rooms.scroll_position().1 - sidebar_y).abs() < 1.0);
    let after = ui
        .message_cards
        .borrow()
        .get(&target)
        .unwrap()
        .upgrade()
        .unwrap()
        .rect()
        .screen_y -
        ui.timeline.rect().screen_y;
    assert!((after - before).abs() < 1.0, "saved viewport: {before} -> {after}");
}

#[test]
fn rail_hover_explains_initials_and_restores_meaningful_status_after_pointer_leaves() {
    let (app, ui) = setup(120);
    ui.choose_navigation_scope(&app, scope("!alpha"));
    app.render();
    ui.set_status("Saved draft status");
    let alpha = ui.pinned_space_ids().iter().position(|id| id == "!alpha").unwrap();
    let rect = ui.space_rail.children()[alpha + 2].rect();
    app.mouse(MouseEventKind::Moved, rect.screen_x as u16, rect.screen_y as u16);
    assert!(ui.status.text().contains("Alpha Space"));
    app.mouse(MouseEventKind::Moved, 70, 0);
    assert_eq!(ui.status.text(), "Saved draft status");
    assert_active_space_tile(&app, &ui, alpha + 2);
}

#[test]
fn keyboard_focus_reveals_more_in_a_short_rail_with_all_pin_slots_used() {
    let (app, ui) = setup(120);
    for id in ["!epsilon", "!gamma"] {
        if !ui.pinned_space_ids().contains(&id.into()) {
            ui.toggle_space_pin(&app, id);
        }
    }
    assert_eq!(ui.pinned_space_ids().len(), 5);
    ui.choose_navigation_scope(&app, scope("!zeta"));
    app.resize(120, 18);
    app.render();
    let more = ui.space_rail.children().last().unwrap().clone();
    more.focus();
    app.render();
    let rect = more.rect();
    let rail = ui.space_rail.rect();
    assert!(rect.screen_y >= rail.screen_y);
    assert!(rect.screen_y + f64::from(rect.height) <= rail.screen_y + f64::from(rail.height));
    app.press("enter");
    assert_eq!(ui.model.borrow().dialog, Some(Dialog::RoomPicker));
}

fn assert_active_space_tile(app: &TestApp, ui: &ClientUi, index: usize) {
    let frame = app.render();
    let tile = ui.space_rail.children()[index].clone();
    let rect = tile.rect();
    assert_eq!((rect.width, rect.height), (6.0, 3.0));
    assert_eq!(frame.cell(rect.screen_x as u32, rect.screen_y as u32 + 1).unwrap().symbol, "•");
    assert!(frame.text().contains("AS"));
}
