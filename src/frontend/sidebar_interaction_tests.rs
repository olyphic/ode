//! Disclosure clicks keep the sidebar cursor independent of the currently open conversation.
use opentui::native::Capture;
use opentui::testing::TestApp;

use super::*;

fn room(id: &str, name: &str, kind: RoomKind, children: &[&str]) -> RoomItem {
    RoomItem {
        id: id.into(),
        name: name.into(),
        kind,
        space_children: children.iter().map(|child| (*child).into()).collect(),
        ..Default::default()
    }
}

fn setup() -> (TestApp, ClientUi) {
    let app = TestApp::with_options(110, 40, appearance::options());
    let ui = ClientUi::build(&app, "@you:example.org", None, true);
    ui.receive(
        &app,
        BackendEvent::Snapshot(Snapshot {
            rooms: vec![
                room("!current:example.org", "Current chat", RoomKind::Room, &[]),
                room("!alpha:example.org", "Alpha space", RoomKind::Space, &[
                    "!current:example.org",
                    "!nested-alpha:example.org",
                ]),
                room("!nested-alpha:example.org", "Nested Alpha", RoomKind::Space, &[
                    "!alpha-chat:example.org",
                ]),
                room("!alpha-chat:example.org", "Alpha chat", RoomKind::Room, &[]),
                room("!beta:example.org", "Beta space", RoomKind::Space, &[
                    "!nested-beta:example.org",
                ]),
                room("!nested-beta:example.org", "Nested Beta", RoomKind::Space, &[
                    "!beta-chat:example.org",
                ]),
                room("!beta-chat:example.org", "Beta chat", RoomKind::Room, &[]),
            ],
            ..Default::default()
        }),
    );
    let mut scoped = ui.model.borrow().snapshot.clone();
    scoped
        .rooms
        .push(room("!workspace:test", "Workspace scope", RoomKind::Space, &[
            "!alpha:example.org",
            "!beta:example.org",
        ]));
    ui.receive(&app, BackendEvent::Snapshot(scoped));
    ui.choose_navigation_scope(&app, sidebar::Scope::Space("!workspace:test".into()));
    ui.composer.focus();
    app.type_text("Keep this conversation draft");
    app.render();
    (app, ui)
}

fn selected(ui: &ClientUi) -> SidebarTarget {
    ui.model.borrow().sidebar_rows[ui.rooms.selected()].target.clone()
}

fn index(ui: &ClientUi, target: SidebarTarget) -> usize {
    ui.model
        .borrow()
        .sidebar_rows
        .iter()
        .position(|row| row.target == target)
        .unwrap()
}

fn find(app: &TestApp, ui: &ClientUi, label: &str) -> (u16, u16) {
    let frame = app.render();
    let bounds = ui.rooms.rect();
    for y in bounds.screen_y as u32..(bounds.screen_y + f64::from(bounds.height)) as u32 {
        for x in bounds.screen_x as u32..(bounds.screen_x + f64::from(bounds.width)) as u32 {
            let mut text = String::new();
            for column in x..(bounds.screen_x + f64::from(bounds.width)) as u32 {
                text.push_str(&frame.cell(column, y).unwrap().symbol);
                if text == label {
                    return (x as u16, y as u16);
                }
                if !label.starts_with(&text) {
                    break;
                }
            }
        }
    }
    panic!("sidebar label {label:?} is absent from:\n{}", frame.text());
}

fn no_triangles(frame: &Capture, ui: &ClientUi) {
    let bounds = ui.rooms.rect();
    for y in bounds.screen_y as u32..(bounds.screen_y + f64::from(bounds.height)) as u32 {
        for x in bounds.screen_x as u32..(bounds.screen_x + f64::from(bounds.width)) as u32 {
            assert!(
                !frame
                    .cell(x, y)
                    .unwrap()
                    .symbol
                    .chars()
                    .any(|glyph| matches!(glyph, '▶' | '▸' | '▾'))
            );
        }
    }
}

fn snapshot(ui: &ClientUi, app: &App) {
    let mut next = ui.model.borrow().snapshot.clone();
    next.rooms[0].unread += 1;
    ui.receive(app, BackendEvent::Snapshot(next));
}

#[test]
fn pointer_collapse_of_current_chat_ancestor_keeps_folder_chat_draft_and_focus() {
    let (app, ui) = setup();
    let current = ui.model.borrow().view.clone();
    let focus = app.focused().unwrap().id();
    let target = SidebarTarget::Space("!alpha:example.org".into());
    for collapsed in [true, false, true, false] {
        let (x, y) = find(&app, &ui, "Alpha space");
        app.click(x, y);
        assert_eq!(selected(&ui), target);
        assert_eq!(ui.model.borrow().collapsed.contains("!alpha:example.org"), collapsed);
        assert_eq!(ui.model.borrow().view, current);
        assert_eq!(ui.composer.text(), "Keep this conversation draft");
        assert_eq!(app.focused().unwrap().id(), focus);
        no_triangles(&app.render(), &ui);
        snapshot(&ui, &app);
        assert_eq!(selected(&ui), target);
        assert_eq!(app.focused().unwrap().id(), focus);
    }
}

#[test]
fn clicking_a_different_nested_space_toggles_once_without_opening_another_chat() {
    let (app, ui) = setup();
    let current = ui.model.borrow().view.clone();
    let focus = app.focused().unwrap().id();
    for collapsed in [true, false, true] {
        let (x, y) = find(&app, &ui, "Nested Beta");
        app.click(x, y);
        assert_eq!(selected(&ui), SidebarTarget::Space("!nested-beta:example.org".into()));
        assert_eq!(ui.model.borrow().collapsed.contains("!nested-beta:example.org"), collapsed);
        assert_eq!(ui.model.borrow().view, current);
        assert_eq!(app.focused().unwrap().id(), focus);
        assert_eq!(ui.composer.text(), "Keep this conversation draft");
    }
}

#[test]
fn a_snapshot_between_mouse_down_and_mouse_up_does_not_retarget_the_disclosure() {
    let (app, ui) = setup();
    let current = ui.model.borrow().view.clone();
    let (x, y) = find(&app, &ui, "Nested Beta");
    app.mouse(MouseEventKind::Down(MouseButton::Left), x, y);
    assert_eq!(selected(&ui), SidebarTarget::Space("!nested-beta:example.org".into()));
    snapshot(&ui, &app);
    assert_eq!(selected(&ui), SidebarTarget::Space("!nested-beta:example.org".into()));
    app.mouse(MouseEventKind::Up(MouseButton::Left), x, y);
    assert!(ui.model.borrow().collapsed.contains("!nested-beta:example.org"));
    assert!(!ui.model.borrow().collapsed.contains("!alpha:example.org"));
    assert_eq!(ui.model.borrow().view, current);
}

#[test]
fn direct_focus_arrow_navigation_keeps_its_focus_and_folder_cursor_without_an_indicator_triangle() {
    let (app, ui) = setup();
    app.press("ctrl+space");
    assert!(ui.rooms.is_focused());
    no_triangles(&app.render(), &ui);
    let current = ui.model.borrow().view.clone();
    ui.rooms
        .select(index(&ui, SidebarTarget::Space("!nested-beta:example.org".into())));
    app.press("left");
    assert!(ui.model.borrow().collapsed.contains("!nested-beta:example.org"));
    assert_eq!(selected(&ui), SidebarTarget::Space("!nested-beta:example.org".into()));
    app.press("right");
    assert!(!ui.model.borrow().collapsed.contains("!nested-beta:example.org"));
    app.press("enter");
    assert!(ui.model.borrow().collapsed.contains("!nested-beta:example.org"));
    assert!(ui.rooms.is_focused());
    assert_eq!(ui.model.borrow().view, current);
    app.press("ctrl+space");
    assert!(ui.composer.is_focused());
    snapshot(&ui, &app);
    assert_eq!(selected(&ui), SidebarTarget::Space("!nested-beta:example.org".into()));
    app.press("ctrl+space");
    assert!(ui.rooms.is_focused());
    assert_eq!(selected(&ui), SidebarTarget::Space("!nested-beta:example.org".into()));
    no_triangles(&app.render(), &ui);
}

#[test]
fn backend_room_updates_keep_a_distant_folder_in_view_instead_of_scrolling_to_current_chat() {
    let (app, ui) = setup();
    let mut next = ui.model.borrow().snapshot.clone();
    for number in 0..40 {
        next.rooms.push(room(
            &format!("!extra-{number}:example.org"),
            &format!("Extra {number:02}"),
            RoomKind::Space,
            &[],
        ));
    }
    next.rooms
        .iter_mut()
        .find(|room| room.id == "!workspace:test")
        .unwrap()
        .space_children
        .extend((0..40).map(|number| format!("!extra-{number}:example.org")));
    ui.receive(&app, BackendEvent::Snapshot(next));
    let target = SidebarTarget::Space("!extra-30:example.org".into());
    ui.rooms.select(index(&ui, target.clone()));
    let (_, before_y) = find(&app, &ui, "Extra 30");
    let before_scroll = ui.rooms.scroll_position();
    let before_index = ui.rooms.selected();
    let mut next = ui.model.borrow().snapshot.clone();
    next.rooms
        .push(room("!first:example.org", "000 new space", RoomKind::Space, &[]));
    next.rooms
        .iter_mut()
        .find(|room| room.id == "!workspace:test")
        .unwrap()
        .space_children
        .push("!first:example.org".into());
    ui.receive(&app, BackendEvent::Snapshot(next));
    assert_eq!(selected(&ui), target);
    let (_, after_y) = find(&app, &ui, "Extra 30");
    assert_eq!(
        before_y,
        after_y,
        "selected index {before_index} -> {}, scroll {before_scroll:?} -> {:?}",
        ui.rooms.selected(),
        ui.rooms.scroll_position()
    );
    assert!(ui.composer.is_focused());
    no_triangles(&app.render(), &ui);
}

#[test]
fn an_unfocused_room_cursor_follows_an_external_picker_room_switch() {
    let (app, ui) = setup();
    ui.rooms
        .select(index(&ui, SidebarTarget::Room("!current:example.org".into())));
    assert!(ui.composer.is_focused());
    app.press("ctrl+p");
    app.type_text("Beta chat");
    app.press("enter");
    assert_eq!(ui.model.borrow().view.as_ref().unwrap().room, "!beta-chat:example.org");
    assert_eq!(selected(&ui), SidebarTarget::Room("!beta-chat:example.org".into()));
    assert!(ui.composer.is_focused());
}

fn assert_sidebar_edge_pixels(app: &TestApp, ui: &ClientUi) {
    let frame = app.render();
    let rect = ui.sidebar.rect();
    assert!(ui.sidebar.is_visible());
    assert_eq!(rect.screen_x, if ui.space_rail.is_shown() { 6.0 } else { 0.0 });
    assert_eq!(rect.screen_y, 1.0);
    assert_eq!(rect.height, frame.height as f32 - 2.0);
    let expected = app.theme().background;
    let rgb = |color: Color| (color.r, color.g, color.b);
    for y in [
        rect.screen_y as u32,
        rect.screen_y as u32 + rect.height as u32 - 1,
    ] {
        for x in 0..rect.width as u32 {
            assert_eq!(
                rgb(frame.cell(rect.screen_x as u32 + x, y).unwrap().bg),
                rgb(expected),
                "sidebar edge cell ({x}, {y}) in {}×{} differs from its surface",
                frame.width,
                frame.height,
            );
        }
    }
    // The leftmost padding column must be continuous between the two terminal edges too.
    for y in 0..frame.height {
        assert_eq!(rgb(frame.cell(0, y).unwrap().bg), rgb(expected), "left edge row {y}");
    }
    println!(
        "sidebar surface {:?}: all {} columns on rows 0/{} and full left edge match {:?}",
        ui.model.borrow().appearance,
        rect.width,
        frame.height - 1,
        rgb(expected),
    );
}

#[test]
fn sidebar_paints_every_top_and_bottom_edge_cell_across_resize_and_explicit_appearances() {
    let (app, ui) = setup();
    for appearance in [Appearance::Light, Appearance::Dark] {
        ui.model.borrow_mut().appearance = appearance;
        ui.retheme(&app);
        for (width, height) in [(120, 36), (82, 28), (110, 40)] {
            app.resize(width, height);
            assert_sidebar_edge_pixels(&app, &ui);
        }
        app.resize(60, 24);
        app.press("ctrl+space");
        assert_sidebar_edge_pixels(&app, &ui);
        app.press("ctrl+space");
    }
}

#[test]
fn auto_sidebar_keeps_the_main_background_after_terminal_palette_changes() {
    use opentui::input::OscColor;
    let (app, ui) = setup();
    for (background, foreground) in [
        (Color::rgb(20, 28, 40), Color::rgb(220, 230, 240)),
        (Color::rgb(248, 240, 224), Color::rgb(32, 48, 64)),
    ] {
        app.refresh_palette();
        for index in 0..16 {
            app.event(Event::Color(OscColor::Palette(index, Color::indexed(index))));
        }
        app.event(Event::Color(OscColor::Background(background)));
        app.event(Event::Color(OscColor::Foreground(foreground)));
        app.event(Event::Color(OscColor::Cursor(foreground)));
        assert_sidebar_edge_pixels(&app, &ui);
        app.resize(82, 28);
        assert_sidebar_edge_pixels(&app, &ui);
    }
}
