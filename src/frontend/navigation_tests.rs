//! Keyboard and pointer navigation against the native OpenTUI widgets.
use opentui::testing::TestApp;

use super::*;

fn demo(width: u16, height: u16) -> (TestApp, ClientUi) {
    let app = TestApp::with_options(width, height, appearance::options());
    let ui = ClientUi::build(&app, "@you:example.org", None, true);
    ui.receive(&app, BackendEvent::Snapshot(super::super::demo::snapshot()));
    app.render();
    (app, ui)
}

fn connected() -> (TestApp, ClientUi, tokio::sync::mpsc::UnboundedReceiver<Intent>) {
    let app = TestApp::with_options(100, 34, appearance::options());
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let ui = ClientUi::build(&app, "@you:example.org", Some(tx.into()), false);
    let mut snapshot = super::super::demo::snapshot();
    snapshot.view = None;
    ui.receive(&app, BackendEvent::Snapshot(snapshot.clone()));
    snapshot.view = ui.model.borrow().view.clone();
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    app.render();
    while rx.try_recv().is_ok() {}
    (app, ui, rx)
}

fn command(app: &TestApp, name: &str) {
    app.press("ctrl+shift+p");
    app.type_text(name);
    app.press("enter");
}

fn row(ui: &ClientUi, target: SidebarTarget) -> usize {
    ui.model
        .borrow()
        .sidebar_rows
        .iter()
        .position(|row| row.target == target)
        .expect("sidebar target exists")
}

// Select an outer navigation scope so the tested workspace remains a nested folder,
// rather than relying on the former global all-Spaces tree.
fn nested_workspace(app: &TestApp, ui: &ClientUi) {
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.rooms.extend([
        RoomItem {
            id: "!navigation-root".into(),
            name: "Navigation root".into(),
            kind: RoomKind::Space,
            space_children: vec![
                "!workspace:example.org".into(),
                "!navigation-sibling".into(),
            ],
            ..Default::default()
        },
        RoomItem {
            id: "!navigation-sibling".into(),
            name: "Sibling conversation".into(),
            ..Default::default()
        },
    ]);
    ui.receive(app, BackendEvent::Snapshot(snapshot));
    ui.choose_navigation_scope(app, sidebar::Scope::Space("!navigation-root".into()));
    ui.composer.focus();
    app.render();
}

#[test]
fn ctrl_space_reveals_rooms_and_returns_to_composer_without_losing_drafts_at_both_sizes() {
    for width in [120, 60] {
        let (app, ui) = demo(width, 30);
        app.type_text("A draft across panes");
        if width >= 72 {
            app.press("ctrl+b");
        }
        app.render();
        assert!(!ui.sidebar.is_visible());
        app.press("ctrl+space");
        app.render();
        assert!(ui.sidebar.is_visible());
        assert!(ui.rooms.is_focused());
        assert_eq!(ui.composer.text(), "A draft across panes");
        app.press("ctrl+space");
        app.render();
        assert!(ui.composer.is_focused());
        assert_eq!(ui.composer.text(), "A draft across panes");
        if width < 72 {
            assert!(!ui.sidebar.is_visible());
        }
        app.press("ctrl+space");
        assert!(ui.rooms.is_focused());
        app.press("ctrl+l");
        assert!(ui.composer.is_focused());
    }
}

#[test]
fn unread_shortcuts_wrap_across_hidden_rooms_and_keep_independent_drafts() {
    let (app, ui) = demo(120, 36);
    let original = ui.model.borrow().view.clone().unwrap();
    app.type_text("Draft before unread navigation");
    ui.model.borrow_mut().collapsed.insert("!workspace:example.org".into());
    ui.room_filter.set_value("The studio");
    ui.render_rooms(&app);
    assert_eq!(ui.model.borrow().filtered_rooms.as_slice(), std::slice::from_ref(&original.room));
    app.feed(b"\x1b[1;4B"); // Alt+Shift+Down, also understood without enhanced keys.
    assert_eq!(ui.model.borrow().view.as_ref().unwrap().room, "!maya:example.org");
    app.type_text("A direct conversation draft");
    app.press("alt+shift+down");
    assert_eq!(ui.model.borrow().view.as_ref().unwrap().room, "!design:example.org");
    app.press("alt+shift+down");
    assert_eq!(ui.model.borrow().view.as_ref().unwrap().room, "!maya:example.org");
    assert_eq!(ui.composer.text(), "A direct conversation draft");
    app.feed(b"\x1b[1;4A");
    assert_eq!(ui.model.borrow().view.as_ref().unwrap().room, "!design:example.org");
    ui.select_view(&app, original);
    assert_eq!(ui.composer.text(), "Draft before unread navigation");
}

#[test]
fn no_other_unread_room_keeps_reply_focus_and_draft_without_emitting_an_intent() {
    let (app, ui, mut rx) = connected();
    let original = ui.model.borrow().view.clone();
    for room in &mut ui.model.borrow_mut().snapshot.rooms {
        room.unread =
            u64::from(Some(room.id.as_str()) == original.as_ref().map(|view| view.room.as_str()));
    }
    let message = MessageItem {
        id: Some("$reply".into()),
        body: "Reply target".into(),
        ..Default::default()
    };
    app.type_text("An unfinished reply");
    ui.reply(&app, &message, false);
    ui.focus_rooms(&app);
    while rx.try_recv().is_ok() {}
    for key in ["alt+shift+down", "alt+shift+up"] {
        app.press(key);
        assert_eq!(ui.model.borrow().view, original);
        assert_eq!(ui.composer.text(), "An unfinished reply");
        assert_eq!(ui.model.borrow().draft.reply.as_deref(), Some("$reply"));
        assert!(ui.rooms.is_focused());
        assert_eq!(ui.status.text(), "No other unread rooms");
        assert!(rx.try_recv().is_err());
    }
}

#[test]
fn unread_jump_selects_the_containing_space_and_keeps_the_room_visible_after_sync() {
    for width in [120, 60] {
        let (app, ui) = demo(width, 24);
        let mut snapshot = ui.model.borrow().snapshot.clone();
        for room in &mut snapshot.rooms {
            room.unread = 0;
        }
        for number in 0..45 {
            snapshot.rooms.push(RoomItem {
                id: format!("!spacer-{number}:example.org"),
                name: format!("A spacer {number:02}"),
                kind: RoomKind::Space,
                ..Default::default()
            });
        }
        for (id, name, kind, children) in [
            ("!outer", "Z Outer space", RoomKind::Space, vec!["!inner".into()]),
            ("!inner", "Z Inner space", RoomKind::Space, vec!["!unread".into()]),
            ("!unread", "Z Unread target", RoomKind::Room, vec![]),
        ] {
            snapshot.rooms.push(RoomItem {
                id: id.into(),
                name: name.into(),
                kind,
                space_children: children,
                unread: u64::from(id == "!unread"),
                favorite: id == "!unread",
                ..Default::default()
            });
        }
        ui.receive(&app, BackendEvent::Snapshot(snapshot));
        let original = ui.model.borrow().view.clone().unwrap();
        app.type_text("Original unsent draft");
        {
            let mut m = ui.model.borrow_mut();
            m.collapsed.extend([
                "spaces".into(),
                "!outer".into(),
                "!inner".into(),
                "!spacer-0:example.org".into(),
            ]);
            m.sidebar_open = false;
        }
        ui.room_filter.set_value("The studio");
        ui.render_rooms(&app);
        ui.responsive(&app);
        app.press("alt+shift+down");
        let frame = app.render();
        assert!(ui.sidebar.is_visible());
        assert!(ui.composer.is_focused());
        assert_eq!(ui.room_filter.value(), "");
        assert_eq!(ui.model.borrow().view.as_ref().unwrap().room, "!unread");
        let expected = SidebarTarget::Room("!unread".into());
        assert_eq!(ui.current_navigation_scope(), sidebar::Scope::Space("!outer".into()));
        assert_eq!(ui.model.borrow().sidebar_rows[ui.rooms.selected()].target, expected);
        assert!(ui.model.borrow().collapsed.contains("!spacer-0:example.org"));
        assert!(
            !ui.model
                .borrow()
                .sidebar_rows
                .iter()
                .any(|row| { row.target == SidebarTarget::Space("!spacer-0:example.org".into()) }),
            "unread navigation enters the containing Space rather than the global tree"
        );
        let rect = ui.rooms.rect();
        let painted = frame
            .text()
            .lines()
            .skip(rect.screen_y as usize)
            .take(rect.height as usize)
            .collect::<Vec<_>>()
            .join("\n");
        assert!(painted.contains("Z Unread target"), "selected room scrolls into the viewport");
        let mut refreshed = ui.model.borrow().snapshot.clone();
        refreshed.rooms.push(RoomItem {
            id: "!earlier-space".into(),
            name: "A earlier space".into(),
            kind: RoomKind::Space,
            ..Default::default()
        });
        ui.receive(&app, BackendEvent::Snapshot(refreshed));
        app.render();
        assert_eq!(ui.model.borrow().sidebar_rows[ui.rooms.selected()].target, expected);
        assert_eq!(ui.current_navigation_scope(), sidebar::Scope::Space("!outer".into()));
        ui.select_view(&app, original);
        assert_eq!(ui.composer.text(), "Original unsent draft");
    }
}

#[test]
fn folders_expand_and_collapse_with_keyboard_without_opening_a_space_as_a_chat() {
    let (app, ui) = demo(120, 36);
    nested_workspace(&app, &ui);
    app.type_text("Keep this draft");
    let old_view = ui.model.borrow().view.clone();
    ui.focus_rooms(&app);
    let space = "!workspace:example.org".to_owned();
    ui.rooms.select(row(&ui, SidebarTarget::Space(space.clone())));
    app.press("enter");
    assert!(ui.model.borrow().collapsed.contains(&space));
    assert!(ui.rooms.is_focused());
    assert_eq!(ui.model.borrow().view, old_view);
    assert_eq!(ui.composer.text(), "Keep this draft");
    app.press("right");
    assert!(!ui.model.borrow().collapsed.contains(&space));
    app.press("left");
    assert!(ui.model.borrow().collapsed.contains(&space));
    app.press("enter");
    assert!(!ui.model.borrow().collapsed.contains(&space));
    assert_eq!(ui.model.borrow().view, old_view);
    ui.rooms.select(row(&ui, SidebarTarget::Group("rooms".into())));
    app.press("enter");
    assert!(ui.model.borrow().collapsed.contains("rooms"));
    assert!(ui.rooms.is_focused());
    assert_eq!(ui.model.borrow().view, old_view);
}

#[test]
fn room_arrows_keep_list_focus_and_enter_returns_to_the_composer() {
    let (app, ui) = demo(120, 36);
    let original = ui.model.borrow().view.clone().unwrap();
    app.type_text("Original room draft");
    ui.focus_rooms(&app);
    app.press("down");
    assert!(ui.rooms.is_focused());
    ui.rooms
        .select(row(&ui, SidebarTarget::Room("!design:example.org".into())));
    app.press("enter");
    assert_eq!(ui.model.borrow().view.as_ref().unwrap().room, "!design:example.org");
    assert!(ui.composer.is_focused());
    ui.select_view(&app, original);
    assert_eq!(ui.composer.text(), "Original room draft");
}

#[test]
fn room_letter_motions_match_arrows_without_touching_drafts_or_stealing_focus() {
    let (app, ui) = demo(120, 36);
    let (arrows, reference) = demo(120, 36);
    let original = ui.model.borrow().view.clone().unwrap();
    app.type_text("Keep this draft");
    ui.focus_rooms(&app);
    reference.focus_rooms(&arrows);
    for key in "jjkjkjkjjkj".chars() {
        app.press(&key.to_string());
        arrows.press(if key == 'j' { "down" } else { "up" });
        assert_eq!(ui.rooms.selected(), reference.rooms.selected());
        assert_eq!(ui.model.borrow().view, reference.model.borrow().view);
        assert!(ui.rooms.is_focused());
    }
    // Letter keys in the composer remain text, including the slash search shortcut.
    ui.select_view(&app, original);
    ui.composer.focus();
    app.type_text(" jkh/l");
    assert_eq!(ui.composer.text(), "Keep this draft jkh/l");
    assert!(ui.composer.is_focused());
}

#[test]
fn room_search_shortcuts_keep_literal_queries_and_preserve_reply_context() {
    for width in [120, 60] {
        let (app, ui) = demo(width, 30);
        app.type_text("Unsent reply");
        let message = ui.model.borrow().snapshot.messages[0].clone();
        ui.reply(&app, &message, false);
        let reply = ui.model.borrow().draft.reply.clone();
        app.press("ctrl+space");
        app.press("/");
        assert!(ui.room_filter.is_focused());
        assert_eq!(ui.room_filter.value(), "");
        app.type_text("jk/h/l");
        assert_eq!(ui.room_filter.value(), "jk/h/l");
        assert!(ui.room_filter.is_focused());
        app.press("escape");
        assert!(ui.rooms.is_focused());
        assert_eq!(ui.room_filter.value(), "");
        assert_eq!(ui.model.borrow().draft.reply, reply);
        assert_eq!(ui.composer.text(), "Unsent reply");
        assert!(ui.sidebar.is_visible());

        app.press("/");
        app.type_text("Design");
        app.press("enter");
        assert!(ui.rooms.is_focused());
        assert_eq!(ui.room_filter.value(), "Design");
        ui.rooms
            .select(row(&ui, SidebarTarget::Room("!design:example.org".into())));
        app.press("enter");
        assert_eq!(ui.model.borrow().view.as_ref().unwrap().room, "!design:example.org");
        assert!(ui.composer.is_focused());
    }
}

#[test]
fn room_letter_disclosure_and_scoped_paging_preserve_drafts() {
    let (app, ui) = demo(120, 24);
    nested_workspace(&app, &ui);
    app.type_text("Draft before browsing");
    let original = ui.model.borrow().view.clone();
    ui.focus_rooms(&app);
    let space = "!workspace:example.org".to_owned();
    ui.rooms.select(row(&ui, SidebarTarget::Space(space.clone())));
    app.press("h");
    assert!(ui.model.borrow().collapsed.contains(&space));
    app.press("l");
    assert!(!ui.model.borrow().collapsed.contains(&space));
    assert_eq!(ui.model.borrow().view, original);

    app.press("home");
    assert_eq!(ui.rooms.selected(), 0);
    app.press("pagedown");
    assert!(ui.rooms.selected() > 0, "PageDown moves the room list, not the timeline");
    app.press("pageup");
    assert_eq!(ui.rooms.selected(), 0);
    app.press("end");
    assert_eq!(ui.rooms.selected(), ui.rooms.option_count() - 1);
    assert!(ui.rooms.is_focused());
    app.press("ctrl+space");
    ui.select_view(&app, original.unwrap());
    assert_eq!(ui.composer.text(), "Draft before browsing");
}

#[test]
fn search_reveals_rooms_inside_collapsed_spaces_without_losing_the_saved_collapse() {
    let (app, ui) = demo(120, 36);
    nested_workspace(&app, &ui);
    ui.focus_rooms(&app);
    let space = "!workspace:example.org".to_owned();
    ui.rooms.select(row(&ui, SidebarTarget::Space(space.clone())));
    app.press("enter");
    assert!(ui.model.borrow().collapsed.contains(&space));
    ui.room_filter.focus();
    app.type_text("Design");
    assert!(
        ui.model
            .borrow()
            .sidebar_rows
            .iter()
            .any(|row| row.target == SidebarTarget::Room("!design:example.org".into()))
    );
    assert!(
        ui.model
            .borrow()
            .sidebar_rows
            .iter()
            .any(|row| row.target == SidebarTarget::Space(space.clone()))
    );
    assert!(ui.model.borrow().collapsed.contains(&space));
}

#[test]
fn command_palette_can_focus_rooms_and_toggle_demo_favorites_immediately() {
    let (app, ui) = demo(120, 36);
    command(&app, "Focus rooms");
    assert!(ui.rooms.is_focused());
    app.press("ctrl+l");
    command(&app, "Remove favorite");
    assert!(
        !ui.model
            .borrow()
            .snapshot
            .rooms
            .iter()
            .find(|room| room.id == "!studio:example.org")
            .unwrap()
            .favorite
    );
    assert!(
        !ui.model
            .borrow()
            .sidebar_rows
            .iter()
            .any(|row| row.target == SidebarTarget::Group("favorites".into()))
    );
    command(&app, "Favorite room");
    assert!(
        ui.model
            .borrow()
            .snapshot
            .rooms
            .iter()
            .find(|room| room.id == "!studio:example.org")
            .unwrap()
            .favorite
    );
}

#[test]
fn favorite_action_emits_the_server_intent_for_the_current_room() {
    let (app, ui, mut rx) = connected();
    let current = ui.model.borrow().view.as_ref().unwrap().room.clone();
    command(&app, "Remove favorite");
    let intents: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
    assert!(intents.iter().any(
        |intent| matches!(intent, Intent::Favorite { room, favorite: false } if room == &current)
    ));
}

#[test]
fn mention_arrows_and_enter_complete_before_a_second_enter_sends() {
    let (app, ui, mut rx) = connected();
    app.type_text("Hello @");
    assert!(ui.mention_list.is_visible());
    assert_eq!(ui.mention_list.option_count(), 2);
    assert!(ui.composer.is_focused());
    app.press("down");
    assert_eq!(ui.mention_list.selected(), 1);
    app.press("enter");
    assert_eq!(ui.composer.text(), "Hello @maya:example.org ");
    assert!(!ui.mention_list.is_visible());
    assert!(ui.composer.is_focused());
    let first: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
    assert!(!first.iter().any(|intent| matches!(intent, Intent::Send { .. })));
    app.press("enter");
    let second: Vec<_> = std::iter::from_fn(|| rx.try_recv().ok()).collect();
    assert!(second.iter().any(
        |intent| matches!(intent, Intent::Send { text, .. } if text == "Hello @maya:example.org ")
    ));
}

#[test]
fn mention_tab_accepts_and_escape_dismisses_without_editing_the_draft() {
    let (app, ui) = demo(120, 36);
    app.type_text("@al");
    assert!(ui.mention_list.is_visible());
    app.press("tab");
    assert_eq!(ui.composer.text(), "@alex:example.org ");
    assert!(ui.composer.is_focused());
    assert!(!ui.mention_list.is_visible());
    app.type_text("@ma");
    assert!(ui.mention_list.is_visible());
    let before = ui.composer.text();
    app.press("escape");
    assert_eq!(ui.composer.text(), before);
    assert!(!ui.mention_list.is_visible());
    assert!(ui.composer.is_focused());
}

#[test]
fn mention_click_accepts_the_native_popup_option() {
    let (app, ui) = demo(120, 36);
    app.type_text("Hi @ma");
    app.render();
    let popup = ui.mention_list.rect();
    assert!(popup.height > 0.0);
    app.click(popup.screen_x as u16 + 2, popup.screen_y as u16);
    assert_eq!(ui.composer.text(), "Hi @maya:example.org ");
    assert!(ui.composer.is_focused());
    assert!(!ui.mention_list.is_visible());
}

#[test]
fn mention_replacement_uses_native_unicode_cursor_conversion_and_preserves_mid_token_suffix() {
    let (app, ui) = demo(120, 36);
    let text = "👩🏽‍💻 café\n你好 @alex後 remains";
    ui.composer.set_text(text);
    let cursor = text.find("alex").unwrap() + 2;
    let cells = ui.composer.buffer().byte_index_to_cell_offset(cursor).unwrap();
    ui.composer.set_cursor_offset(cells);
    ui.update_mentions(&app);
    assert!(ui.mention_list.is_visible());
    app.press("tab");
    assert_eq!(ui.composer.text(), "👩🏽‍💻 café\n你好 @alex:example.org remains");
    let bytes = ui
        .composer
        .buffer()
        .cell_offset_to_byte_index(ui.composer.cursor_offset())
        .unwrap();
    assert_eq!(&ui.composer.text()[bytes..], "remains");
    app.type_text("new ");
    assert_eq!(ui.composer.text(), "👩🏽‍💻 café\n你好 @alex:example.org new remains");
}

#[test]
fn email_and_code_tokens_never_open_the_native_mention_popup() {
    let (app, ui) = demo(120, 36);
    for text in [
        "name@example.org",
        "`@alex",
        "```rust\n@alex",
        "@alex:example.org ",
    ] {
        ui.composer.set_text(text);
        ui.update_mentions(&app);
        assert!(!ui.mention_list.is_visible(), "{text}");
    }
}

#[test]
fn matching_live_snapshots_render_new_messages_after_a_stale_view_snapshot() {
    let (app, ui) = demo(120, 36);
    ui.timeline.scroll_to_bottom();
    app.render();
    let current = ui.model.borrow().view.clone();
    let mut stale = ui.model.borrow().snapshot.clone();
    stale.view = Some(ViewKey { room: "!another:example.org".into(), thread: None });
    stale.messages = vec![MessageItem {
        body: "Wrong room snapshot must stay hidden".into(),
        ..Default::default()
    }];
    ui.receive(&app, BackendEvent::Snapshot(stale));
    assert!(!app.render().text().contains("Wrong room snapshot"));
    let mut live = ui.model.borrow().snapshot.clone();
    live.view = current;
    live.messages.push(MessageItem {
        id: Some("$fresh-live-message".into()),
        sender: "Maya".into(),
        sender_id: "@maya:example.org".into(),
        body: "A newly synced message at the live edge".into(),
        ..Default::default()
    });
    ui.receive(&app, BackendEvent::Snapshot(live));
    assert!(
        ui.model
            .borrow()
            .snapshot
            .messages
            .iter()
            .any(|message| message.id.as_deref() == Some("$fresh-live-message"))
    );
    assert!(app.render().text().contains("A newly synced message at the live edge"));
}
