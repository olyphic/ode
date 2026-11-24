use opentui::testing::{Capture, TestApp};
use tokio::sync::mpsc::{self, UnboundedReceiver};

use super::*;

#[derive(Clone)]
struct TestCard(AnyWidget);
impl Widget for TestCard {
    fn element(&self) -> &opentui::widget::Element {
        self.0.element()
    }
}
impl Container for TestCard {}

const ROOM: &str = "!receipts:example.org";
const EVENT: &str = "$read-target";

fn member(name: &str, local: &str) -> MemberItem {
    MemberItem {
        display_name: name.into(),
        avatar_url: None,
        user_id: format!("@{local}:example.org"),
    }
}

fn readers() -> Vec<MemberItem> {
    vec![
        member("Alice Adams", "alice"),
        member("Bob Brown", "bob"),
        member("Carol Clark", "carol"),
        member("李 四", "li"),
        member("👩‍💻", "dora"),
    ]
}

fn target() -> message_interaction::Target {
    message_interaction::Target {
        view: ViewKey { room: ROOM.into(), thread: None },
        event: EVENT.into(),
        transaction_id: None,
    }
}

fn finish_native_setup(app: &TestApp) {
    use opentui::native::Pump;
    let mut now = 0;
    for _ in 0..4096 {
        match app.session().pump(now, 1).unwrap() {
            Pump::Idle | Pump::Closed => return,
            Pump::Again => {},
            Pump::WaitUntil(deadline) => now = deadline,
            Pump::OutputPending => {
                let mut bytes = [0; 4096];
                let ticket = app.session().read_output(&mut bytes).unwrap().unwrap();
                app.session().complete_output(ticket, true).unwrap();
            },
        }
    }
    panic!("native fixture setup did not settle");
}

fn setup(width: u16) -> (TestApp, ClientUi, UnboundedReceiver<Intent>) {
    let app = TestApp::with_options(width, 30, appearance::options());
    // Native capability replies require setup before the first accepted frame.
    app.session().setup_terminal(Default::default()).unwrap();
    finish_native_setup(&app);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let ui = ClientUi::build(&app, "@you:example.org", Some(tx.into()), false);
    ui.select_view(&app, target().view);
    ui.receive(
        &app,
        BackendEvent::Snapshot(Snapshot {
            view: Some(target().view),
            rooms: vec![RoomItem {
                id: ROOM.into(),
                name: "Receipts".into(),
                ..Default::default()
            }],
            messages: vec![
                MessageItem {
                    id: Some("$older".into()),
                    sender: "Alex".into(),
                    body: "An older message".into(),
                    read_by: readers().into(),
                    ..Default::default()
                },
                MessageItem {
                    id: Some(EVENT.into()),
                    sender: "Maya".into(),
                    body: "The selected message".into(),
                    read_markers: readers(),
                    read_by: readers().into(),
                    ..Default::default()
                },
            ],
            ..Default::default()
        }),
    );
    app.render();
    while rx.try_recv().is_ok() {}
    (app, ui, rx)
}

fn marker(ui: &ClientUi) -> AnyWidget {
    let card = TestCard(ui.message_cards.borrow().get(&target()).unwrap().upgrade().unwrap());
    TestCard(card.children().last().unwrap().clone())
        .children()
        .first()
        .unwrap()
        .clone()
}

fn body(app: &TestApp, ui: &ClientUi) -> String {
    let frame = app.render();
    let rect = if ui.model.borrow().read_by_in_panel {
        ui.details_body.rect()
    } else {
        ui.modal_body.rect()
    };
    let mut text = String::new();
    for y in rect.screen_y as u32..(rect.screen_y + f64::from(rect.height)) as u32 {
        for x in rect.screen_x as u32..(rect.screen_x + f64::from(rect.width)) as u32 {
            if let Some(cell) = frame.cell(x, y) {
                text.push_str(&cell.symbol);
            }
        }
        text.push('\n');
    }
    text
}

#[test]
fn initials_fit_two_terminal_cells_including_uppercase_expansion_and_emoji_fallback() {
    for (name, local, expected) in [
        ("Alice Adams", "alice", "AA"),
        ("李 四", "li", "李"),
        ("👩‍💻", "dora", "D"),
        ("ß Team", "ss", "SS"),
        ("", "123", "1"),
    ] {
        let label = initials(&member(name, local));
        assert_eq!(label, expected);
        assert!((1..=2).contains(&UnicodeWidthStr::width(label.as_str())));
    }
}

#[test]
fn latest_markers_are_compact_right_aligned_once_and_click_opens_names_without_network() {
    let (app, ui, mut rx) = setup(60);
    app.type_text("Draft v stays ordinary text");
    while rx.try_recv().is_ok() {}
    let frame = app.render();
    assert_eq!(
        frame.text().matches('✓').count(),
        1,
        "cumulative readers do not repeat inline markers"
    );
    assert!(frame.text().contains("✓ +5"));
    let control = marker(&ui);
    let rect = control.rect();
    let card = ui.message_cards.borrow().get(&target()).unwrap().upgrade().unwrap().rect();
    assert!(rect.screen_x >= card.screen_x);
    assert!(rect.screen_x + f64::from(rect.width) <= card.screen_x + f64::from(card.width));
    assert!(rect.screen_x + f64::from(rect.width) <= 60.0);
    ui.set_status("Could not save session");
    app.hover(rect.screen_x as u16 + 2, rect.screen_y as u16);
    assert_eq!(
        ui.status.text(),
        "Could not save session",
        "reader hover must not replace useful status with names"
    );
    app.click(rect.screen_x as u16 + 2, rect.screen_y as u16);
    assert!(ui.model.borrow().dialog == Some(Dialog::ReadBy));
    assert_eq!(ui.modal_title.text(), "Readers");
    assert!(
        body(&app, &ui).contains("@alice:example.org"),
        "reader body {:?}, rect {:?}, full frame {}",
        body(&app, &ui),
        ui.modal_body.rect(),
        app.render().text()
    );
    assert!(rx.try_recv().is_err(), "opening readers must not fetch or send receipts");
    assert!(ui.read_by_filter.is_focused());
    app.press("down");
    assert!(ui.modal_body.is_focused());
    app.press("end");
    assert!(body(&app, &ui).contains("@dora:example.org"));
    app.press("tab");
    assert!(
        ui.modal_body.children().iter().any(|control| control.is_focused()),
        "Back is reachable before Close in the compact surface"
    );
    app.press("tab");
    assert!(ui.modal_buttons.children()[0].is_focused());
    app.press("escape");
    assert!(control.is_focused());
    assert_eq!(ui.composer.text(), "Draft v stays ordinary text");
}

#[test]
fn message_local_v_opens_live_reader_target_and_escape_restores_it_after_history_insert() {
    let (app, ui, mut rx) = setup(60);
    app.type_text("v");
    assert_eq!(ui.composer.text(), "v");
    assert!(ui.model.borrow().dialog.is_none());
    assert!(ui.focus_message_target(&app, &target()));
    while rx.try_recv().is_ok() {}
    app.press("v");
    assert!(ui.model.borrow().dialog == Some(Dialog::ReadBy));
    assert!(rx.try_recv().is_err());
    app.press("down");
    let focused_body = ui.modal_body.id();
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.messages.insert(0, MessageItem {
        id: Some("$inserted".into()),
        body: "Inserted history".into(),
        ..Default::default()
    });
    let updated = snapshot
        .messages
        .iter_mut()
        .find(|message| message.id.as_deref() == Some(EVENT))
        .unwrap();
    updated.read_by = vec![member("Dave", "dave")].into();
    updated.read_markers = updated.read_by.iter().cloned().collect();
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    app.press("end");
    assert!(
        body(&app, &ui).contains("Dave"),
        "updated body {:?}, rect {:?}, full frame {}",
        body(&app, &ui),
        ui.modal_body.rect(),
        app.render().text()
    );
    assert!(body(&app, &ui).contains("@dave:example.org"));
    assert_eq!(app.focused().unwrap().id(), focused_body);
    app.press("escape");
    assert_eq!(ui.focused_message_target(&app), Some(target()));
    let card = ui.message_cards.borrow().get(&target()).unwrap().upgrade().unwrap();
    assert!(card.is_focused(), "stable message identity replaces the detached old focus widget");
    assert_eq!(ui.composer.text(), "v");
}

#[test]
fn reader_menu_palette_and_empty_data_remain_discoverable_without_a_global_v_binding() {
    let (app, ui, _rx) = setup(60);
    assert!(
        commands::shortcut_action(&KeyEvent::new(KeyCode::Char('v'), Modifiers::NONE)).is_none()
    );
    assert!(ui.focus_message_target(&app, &target()));
    ui.open_message_actions(&app, target());
    let choice = ui
        .model
        .borrow()
        .message_action_choices
        .iter()
        .position(|action| *action == message_interaction::Action::ReadBy)
        .unwrap();
    ui.modal_list.select(choice);
    app.press("enter");
    assert!(ui.model.borrow().dialog == Some(Dialog::ReadBy));
    app.press("escape"); // Leave the empty reader filter first.
    assert!(ui.model.borrow().dialog == Some(Dialog::ReadBy));
    app.press("escape");
    assert_eq!(ui.focused_message_target(&app), Some(target()));
    app.press("ctrl+shift+p");
    app.type_text("Who has read");
    app.press("enter");
    assert!(ui.model.borrow().dialog == Some(Dialog::ReadBy));
    app.press("escape");
    let mut snapshot = ui.model.borrow().snapshot.clone();
    let message = snapshot
        .messages
        .iter_mut()
        .find(|message| message.id.as_deref() == Some(EVENT))
        .unwrap();
    message.read_markers.clear();
    message.read_by.clear();
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    ui.open_read_by(&app, target());
    assert!(body(&app, &ui).contains("No shared read receipts available."));
    app.press("escape");
    ui.open_read_by(&app, target());
    ui.select_view(&app, ViewKey { room: ROOM.into(), thread: Some("$thread".into()) });
    assert!(ui.model.borrow().dialog.is_none());
}

#[test]
fn removal_closes_the_reader_dialog_and_composer_origin_keeps_its_focus_after_live_updates() {
    let (app, ui, _rx) = setup(60);
    ui.composer.focus();
    ui.open_read_by(&app, target());
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.messages[1].read_by = vec![member("Updated", "updated")].into();
    ui.receive(&app, BackendEvent::Snapshot(snapshot.clone()));
    app.press("escape");
    assert!(ui.modal_body.is_focused(), "empty filter Escape first returns to results");
    assert_eq!(ui.model.borrow().dialog, Some(Dialog::ReadBy));
    app.press("escape");
    assert!(ui.composer.is_focused());
    ui.open_read_by(&app, target());
    snapshot.messages.retain(|message| message.id.as_deref() != Some(EVENT));
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    assert!(ui.model.borrow().dialog.is_none());
    assert!(ui.composer.is_focused());
    assert!(ui.model.borrow().read_by_target.is_none());
}

#[test]
fn wide_readers_panel_searches_groups_without_duplicate_rows_and_members_switches_back() {
    let (app, ui, mut rx) = setup(120);
    app.type_text("Keep this draft");
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.messages[1].read_by.push(member("Further Reader", "further"));
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    ui.open_read_by(&app, target());
    assert!(ui.model.borrow().dialog.is_none());
    assert!(ui.model.borrow().read_by_in_panel);
    assert!(ui.details.is_shown());
    app.render();
    assert_eq!(ui.details.rect().width, 34.0);
    assert!(ui.read_by_filter.is_focused());
    assert!(body(&app, &ui).contains("Here · 5"));
    ui.details_body.perform(ScrollAction::Bottom);
    assert!(body(&app, &ui).contains("Further ahead · 1"));
    app.type_text("@further:");
    let filtered = body(&app, &ui);
    assert!(filtered.contains("@further:example.org"));
    assert!(!filtered.contains("Alice Adams"));
    assert_eq!(
        filtered.matches("@further:example.org").count(),
        1,
        "filtered reader must appear once despite page navigation controls"
    );
    ui.execute_action(&app, Action::Members);
    app.render();
    assert!(ui.details.is_shown());
    assert!(!ui.model.borrow().read_by_in_panel);
    assert!(!ui.read_by_filter.is_shown());
    assert!(body_in(&app, &ui.details_body).contains("Receipts"));
    assert_eq!(ui.composer.text(), "Keep this draft");
    assert!(
        !std::iter::from_fn(|| rx.try_recv().ok())
            .any(|intent| matches!(intent, Intent::Send { .. }))
    );
}

fn body_in(app: &TestApp, widget: &ScrollBox) -> String {
    let frame = app.render();
    let rect = widget.rect();
    let mut text = String::new();
    for y in rect.screen_y as u32..(rect.screen_y + f64::from(rect.height)) as u32 {
        for x in rect.screen_x as u32..(rect.screen_x + f64::from(rect.width)) as u32 {
            if let Some(cell) = frame.cell(x, y) {
                text.push_str(&cell.symbol);
            }
        }
        text.push('\n');
    }
    text
}

#[test]
fn reader_search_and_message_focus_survive_narrow_and_wide_resize() {
    let (app, ui, _rx) = setup(120);
    app.type_text("Untouched draft");
    assert!(ui.focus_message_target(&app, &target()));
    app.press("v");
    app.type_text("alice");
    assert!(
        body(&app, &ui).contains("Alice Adams"),
        "filtered body {:?}, rect {:?}, full frame {}",
        body(&app, &ui),
        ui.modal_body.rect(),
        app.render().text()
    );
    app.resize(80, 30);
    app.render();
    assert!(ui.model.borrow().dialog == Some(Dialog::ReadBy));
    assert!(ui.read_by_filter.is_focused());
    assert_eq!(ui.read_by_filter.value(), "alice");
    assert!(ui.details_body.children().is_empty());
    assert!(
        body(&app, &ui).contains("Alice Adams"),
        "filtered body {:?}, rect {:?}, full frame {}",
        body(&app, &ui),
        ui.modal_body.rect(),
        app.render().text()
    );
    app.resize(120, 30);
    app.render();
    assert!(ui.model.borrow().dialog.is_none());
    assert!(ui.model.borrow().read_by_in_panel);
    assert!(ui.read_by_filter.is_focused());
    assert_eq!(ui.read_by_filter.value(), "alice");
    assert!(ui.modal_body.children().is_empty());
    app.resize(80, 30);
    app.render();
    app.press("escape");
    assert!(ui.read_by_filter.value().is_empty());
    assert!(ui.read_by_filter.is_focused());
    app.press("escape");
    assert!(ui.modal_body.is_focused());
    app.press("escape");
    assert_eq!(ui.focused_message_target(&app), Some(target()));
    assert!(
        ui.message_cards
            .borrow()
            .get(&target())
            .unwrap()
            .upgrade()
            .unwrap()
            .is_focused()
    );
    assert_eq!(ui.composer.text(), "Untouched draft");
}

#[test]
fn large_reader_panel_keeps_scrolling_tab_escape_and_live_filter_local() {
    let (app, ui, _rx) = setup(120);
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.messages[1].read_markers = (0..220)
        .map(|i| member(&format!("Reader {i:03}"), &format!("reader{i:03}")))
        .collect();
    snapshot.messages[1].read_by = snapshot.messages[1].read_markers.clone().into();
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    app.type_text("Conversation draft");
    assert!(ui.focus_message_target(&app, &target()));
    app.press("v");
    app.type_text("v");
    assert_eq!(ui.read_by_filter.value(), "v");
    assert!(body(&app, &ui).contains("No matching readers."));
    ui.read_by_filter.perform(EditorAction::SelectAll);
    app.press("backspace");
    let chat_position = ui.timeline.scroll_position();
    app.press("down");
    assert!(ui.details_body.is_focused());
    app.press("end");
    assert!(body(&app, &ui).contains("@reader219:example.org"));
    assert_eq!(ui.timeline.scroll_position(), chat_position);
    app.press("home");
    assert!(body(&app, &ui).contains("Here · 220"));
    app.press("pagedown");
    assert!(ui.details_body.scroll_position().1 > 0.0);
    let position = ui.details_body.scroll_position();
    let mut receipt_refresh = ui.model.borrow().snapshot.clone();
    receipt_refresh.messages[0].read_by.pop();
    ui.receive(&app, BackendEvent::Snapshot(receipt_refresh));
    app.render();
    assert!(ui.details_body.is_focused());
    assert_eq!(ui.details_body.scroll_position(), position);
    app.press("tab");
    assert!(
        ui.details_body.children().iter().any(|control| control.is_focused()),
        "Back is reachable before the shared Close"
    );
    app.press("tab");
    assert!(ui.read_by_close.is_focused());
    app.press("tab");
    assert!(ui.read_by_filter.is_focused());
    app.press("shift+tab");
    assert!(ui.read_by_close.is_focused());
    let mut changed = ui.model.borrow().snapshot.clone();
    changed.messages[1].read_markers = vec![member("Live Update", "updated")];
    changed.messages[1].read_by = changed.messages[1].read_markers.clone().into();
    ui.receive(&app, BackendEvent::Snapshot(changed));
    assert!(ui.read_by_close.is_focused());
    assert!(body(&app, &ui).contains("Live Update"));
    app.press("escape");
    assert_eq!(ui.focused_message_target(&app), Some(target()));
    assert!(
        ui.message_cards
            .borrow()
            .get(&target())
            .unwrap()
            .upgrade()
            .unwrap()
            .is_focused()
    );
    assert_eq!(ui.composer.text(), "Conversation draft");
}

#[test]
fn reader_panel_does_not_consume_composer_reply_cancel_and_removed_target_returns_members() {
    let (app, ui, _rx) = setup(120);
    ui.open_read_by(&app, target());
    ui.model.borrow_mut().draft.reply = Some(EVENT.into());
    ui.composer.focus();
    app.press("escape");
    assert!(ui.model.borrow().draft.reply.is_none());
    assert!(ui.model.borrow().read_by_in_panel);
    app.press("escape");
    assert!(!ui.model.borrow().details_open);
    assert!(ui.model.borrow().read_by_in_panel, "ordinary Close retains the page for reopening");
    assert_eq!(ui.model.borrow().read_by_target, Some(target()));
    ui.open_read_by(&app, target());
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.messages.retain(|message| message.id.as_deref() != Some(EVENT));
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    assert!(!ui.model.borrow().read_by_in_panel);
    assert!(ui.model.borrow().read_by_target.is_none(), "eviction discards the unavailable target");
    assert_eq!(ui.message_details.borrow().page, message_details_ui::Page::Members);
    assert!(!ui.details.is_shown(), "unavailable participant content is dismissed");
    assert!(ui.details_body.children().is_empty());
    assert!(ui.composer.is_focused());
}

#[test]
fn a_clicked_marker_returns_to_its_message_after_a_live_receipt_rebuild() {
    let (app, ui, _rx) = setup(120);
    let rect = marker(&ui).rect();
    app.click(rect.screen_x as u16 + 2, rect.screen_y as u16);
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.messages[1].read_markers = vec![member("New Marker", "new")];
    snapshot.messages[1].read_by = snapshot.messages[1].read_markers.clone().into();
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    app.press("escape");
    assert!(ui.details_body.is_focused(), "empty reader filter Escape returns to results first");
    app.press("escape");
    assert_eq!(ui.focused_message_target(&app), Some(target()));
}

#[test]
fn switching_members_and_reader_context_starts_at_top_instead_of_inheriting_old_scroll() {
    let (app, ui, _rx) = setup(120);
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.members = (0..100).map(|i| format!("Member {i}  @member{i}:example.org")).collect();
    snapshot.messages[1].read_markers = (0..100)
        .map(|i| member(&format!("Reader {i}"), &format!("reader{i}")))
        .collect();
    snapshot.messages[1].read_by = snapshot.messages[1].read_markers.clone().into();
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    ui.open_read_by(&app, target());
    app.render();
    app.press("down");
    app.press("end");
    app.render();
    assert!(ui.details_body.scroll_position().1 > 0.0);
    ui.execute_action(&app, Action::Members);
    assert!(body_in(&app, &ui.details_body).contains("Receipts"));
    assert_eq!(ui.details_body.scroll_position().1, 0.0);
    ui.details_body.perform(ScrollAction::Bottom);
    app.render();
    assert!(ui.details_body.scroll_position().1 > 0.0);
    ui.open_read_by(&app, target());
    assert!(body(&app, &ui).contains("Here · 100"));
    assert_eq!(ui.details_body.scroll_position().1, 0.0);
}

fn kitty(app: &TestApp) {
    app.session()
        .control(opentui::native::Control::CapabilityResponse(b"\x1b_Gi=31337;OK\x1b\\"))
        .unwrap();
    assert_eq!(avatar_protocol(app), Some(ImageProtocol::Kitty));
}

fn avatar_member(name: &str, local: &str, uri: Option<&str>) -> MemberItem {
    let mut member = member(name, local);
    member.avatar_url = uri.map(str::to_owned);
    member
}

fn change_readers(app: &TestApp, ui: &ClientUi, members: Vec<MemberItem>) {
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.messages[1].read_markers = members.clone();
    snapshot.messages[1].read_by = members.into();
    ui.receive(app, BackendEvent::Snapshot(snapshot));
    app.render();
}

#[test]
fn repeated_reader_badge_rebuild_releases_previous_badge_callbacks() {
    let (app, ui, _rx) = setup(120);
    for index in 0..8 {
        let old: Vec<_> = ui.avatars.borrow().badges.values().cloned().collect();
        assert!(!old.is_empty());
        change_readers(&app, &ui, vec![member(&format!("Reader {index}"), "reader")]);
        assert!(
            old.iter().all(|badge| badge.upgrade().is_none()),
            "detached avatar badge owns its own hover/focus callback"
        );
    }
}

fn avatar_requests(rx: &mut UnboundedReceiver<Intent>) -> Vec<String> {
    std::iter::from_fn(|| rx.try_recv().ok())
        .filter_map(|intent| {
            match intent {
                Intent::LoadAvatar { uri } => Some(uri),
                _ => None,
            }
        })
        .collect()
}

fn avatar_png() -> std::sync::Arc<Vec<u8>> {
    let rgba = image::RgbaImage::from_pixel(64, 64, image::Rgba([40, 120, 200, 255]));
    let mut bytes = std::io::Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(rgba)
        .write_to(&mut bytes, image::ImageFormat::Png)
        .unwrap();
    std::sync::Arc::new(bytes.into_inner())
}

fn sidebar_space(app: &TestApp, ui: &ClientUi, uri: Option<&str>) {
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.rooms.retain(|room| {
        !["!space:example.org", "!avatar-navigation-root:example.org"].contains(&room.id.as_str())
    });
    snapshot.rooms.push(RoomItem {
        id: "!avatar-navigation-root:example.org".into(),
        name: "Avatar navigation root".into(),
        kind: RoomKind::Space,
        space_children: vec!["!space:example.org".into()],
        ..Default::default()
    });
    snapshot.rooms.push(RoomItem {
        id: "!space:example.org".into(),
        name: "Alpha Space".into(),
        kind: RoomKind::Space,
        avatar_url: uri.map(str::to_owned),
        space_children: vec![ROOM.into()],
        ..Default::default()
    });
    ui.receive(app, BackendEvent::Snapshot(snapshot));
    // A selected Space is represented by the scope selector; the avatar under test
    // belongs to its nested Space row, with an independent native widget lifetime.
    let scope = sidebar::Scope::Space("!avatar-navigation-root:example.org".into());
    if ui.current_navigation_scope() != scope {
        ui.choose_navigation_scope(app, scope);
    }
    app.render();
    ui.sync_sidebar_avatars(app);
    app.render();
}

#[test]
fn space_and_read_avatars_share_a_source_but_keep_independent_widget_lifetimes() {
    let (app, ui, mut rx) = setup(120);
    kitty(&app);
    let uri = "mxc://example.org/shared-space-and-reader";
    change_readers(&app, &ui, vec![avatar_member("Alice Adams", "alice", Some(uri))]);
    sidebar_space(&app, &ui, Some(uri));
    assert_eq!(avatar_requests(&mut rx), [uri], "the two consumers share one source load");
    assert_eq!(
        ui.avatars.borrow().sidebar_slots.len(),
        2,
        "nested row and rail own separate placements for one source URI"
    );
    ui.receive(&app, BackendEvent::AvatarLoaded { uri: uri.into(), result: Ok(avatar_png()) });
    let reader = ui.avatars.borrow().slots[0].picture.clone().unwrap();
    let space = ui.avatars.borrow().sidebar_slots[0].picture.clone().unwrap();
    let rail_slot = ui
        .visible_space_rail_avatars()
        .into_iter()
        .find(|(source, _, _)| source == uri)
        .unwrap()
        .1
        .id();
    let rail = ui
        .avatars
        .borrow()
        .sidebar_slots
        .iter()
        .find(|slot| slot.slot.id() == rail_slot)
        .unwrap()
        .picture
        .clone()
        .unwrap();
    assert_ne!(space.id(), rail.id(), "rail never reparents the nested Space's image");
    assert_ne!(reader.id(), rail.id());
    assert_ne!(space.id(), reader.id(), "native image placements belong to individual rows");
    ui.render_timeline(&app);
    app.render();
    assert_eq!(ui.avatars.borrow().sidebar_slots[0].picture.as_ref().unwrap().id(), space.id());
    assert!(avatar_requests(&mut rx).is_empty());

    // Inspect the native image's actual pixels without depending on an external Kitty renderer.
    space.protocol(ImageProtocol::Blocks);
    let pixels = |frame: &Capture| {
        frame
            .cells
            .iter()
            .filter(|cell| {
                [cell.fg, cell.bg]
                    .iter()
                    .any(|color| (color.r, color.g, color.b) == (40, 120, 200))
            })
            .count()
    };
    assert!(pixels(&app.render()) > 0);
    ui.open_dialog(&app, Dialog::Palette);
    ui.modal.visible(false);
    ui.backdrop.visible(false);
    assert_eq!(pixels(&app.render()), 0, "Space graphics must disappear behind dialogs");
    ui.modal.visible(true);
    ui.backdrop.visible(true);
    ui.close_dialog(&app);
    assert!(pixels(&app.render()) > 0);

    ui.room_filter.set_value("no matching space or room");
    ui.render_rooms(&app);
    app.render();
    ui.sync_sidebar_avatars(&app);
    assert_eq!(
        ui.avatars.borrow().sidebar_slots.len(),
        1,
        "filtering scoped rows keeps the independent rail placement"
    );
    assert_eq!(ui.avatars.borrow().sidebar_slots[0].slot.id(), rail_slot);
    assert_eq!(ui.avatars.borrow().sidebar_slots[0].picture.as_ref().unwrap().id(), rail.id());
    assert!(!ui.avatars.borrow().slots.is_empty(), "filtering the sidebar keeps read placements");
    ui.room_filter.set_value("");
    ui.render_rooms(&app);
    app.render();
    ui.sync_sidebar_avatars(&app);
    assert!(ui.avatars.borrow().sidebar_slots[0].picture.is_some());
    assert!(avatar_requests(&mut rx).is_empty(), "a remounted Space reuses the account cache");
}

#[test]
fn sidebar_avatar_profile_changes_ignore_stale_results_and_keep_initials_on_failure() {
    let (app, ui, mut rx) = setup(120);
    sidebar_space(&app, &ui, Some("mxc://example.org/plain"));
    assert!(avatar_requests(&mut rx).is_empty(), "text-only terminals never fetch Space avatars");
    assert!(app.render().text().contains("AS"));
    kitty(&app);
    ui.refresh_avatar_capabilities(&app);
    app.render();
    ui.sync_sidebar_avatars(&app);
    assert_eq!(avatar_requests(&mut rx), ["mxc://example.org/plain"]);
    sidebar_space(&app, &ui, Some("mxc://example.org/updated"));
    assert_eq!(avatar_requests(&mut rx), ["mxc://example.org/updated"]);
    ui.receive(&app, BackendEvent::AvatarLoaded {
        uri: "mxc://example.org/plain".into(),
        result: Ok(avatar_png()),
    });
    assert!(ui.avatars.borrow().sidebar_slots.iter().all(|slot| slot.picture.is_none()));
    ui.receive(&app, BackendEvent::AvatarLoaded {
        uri: "mxc://example.org/updated".into(),
        result: Err("not found".into()),
    });
    ui.render_rooms(&app);
    app.render();
    ui.sync_sidebar_avatars(&app);
    assert!(ui.avatars.borrow().sidebar_slots.iter().all(|slot| slot.picture.is_none()));
    assert!(app.render().text().contains("AS"));
    assert!(avatar_requests(&mut rx).is_empty(), "failed portraits do not retry every snapshot");
    sidebar_space(&app, &ui, None);
    assert!(ui.avatars.borrow().sidebar_slots.is_empty());
    assert!(app.render().text().contains("Alpha Space"));
    assert!(app.render().text().contains("AS"));
}

#[test]
fn unsupported_graphics_and_large_receipt_counts_keep_initials_without_avatar_requests() {
    let (app, ui, mut rx) = setup(120);
    assert_eq!(avatar_protocol(&app), None);
    change_readers(&app, &ui, vec![avatar_member(
        "Alice Adams",
        "alice",
        Some("mxc://example.org/alice"),
    )]);
    assert!(app.render().text().contains("✓ AA"));
    assert!(avatar_requests(&mut rx).is_empty());
    assert!(ui.inline_images.borrow().is_empty());
    // Sixel without observable pixel geometry must not become a tiny half-block picture.
    app.session()
        .control(opentui::native::Control::CapabilityResponse(b"\x1b[?62;1;2;4;6c"))
        .unwrap();
    assert_eq!(avatar_protocol(&app), None);
    kitty(&app);
    let members = (0..5)
        .map(|i| {
            avatar_member(
                &format!("Reader {i}"),
                &format!("reader{i}"),
                Some(&format!("mxc://example.org/{i}")),
            )
        })
        .collect();
    change_readers(&app, &ui, members);
    assert!(app.render().text().contains("✓ +5"));
    assert!(avatar_requests(&mut rx).is_empty());
}

#[test]
fn avatar_results_replace_only_the_matching_slots_without_changing_focus_or_retrying_failures() {
    let (app, ui, mut rx) = setup(120);
    kitty(&app);
    change_readers(&app, &ui, vec![
        avatar_member("Alice Adams", "alice", Some("mxc://example.org/shared")),
        avatar_member("Bob Brown", "bob", Some("mxc://example.org/shared")),
        member("Carol Clark", "carol"),
    ]);
    assert_eq!(avatar_requests(&mut rx), ["mxc://example.org/shared"]);
    let badge = marker(&ui);
    badge.focus();
    ui.receive(&app, BackendEvent::AvatarLoaded {
        uri: "mxc://example.org/shared".into(),
        result: Ok(avatar_png()),
    });
    app.render();
    assert!(badge.is_focused());
    assert_eq!(ui.avatars.borrow().slots.len(), 2);
    let images: Vec<_> = ui
        .avatars
        .borrow()
        .slots
        .iter()
        .map(|slot| slot.picture.clone().unwrap())
        .collect();
    assert_ne!(
        images[0].id(),
        images[1].id(),
        "one placement per occurrence, one download per URI"
    );
    assert!(
        images
            .iter()
            .all(|image| image.rect().width == 2.0 && image.rect().height == 1.0)
    );
    assert!(app.render().text().contains("CC"));
    // A profile picture changes while its old request finishes: only the new URI's slot is eligible.
    change_readers(&app, &ui, vec![avatar_member(
        "Alice Adams",
        "alice",
        Some("mxc://example.org/waiting"),
    )]);
    assert_eq!(avatar_requests(&mut rx), ["mxc://example.org/waiting"]);
    assert!(marker(&ui).is_focused(), "a profile update preserves the focused receipt badge");
    change_readers(&app, &ui, vec![avatar_member(
        "Alice Adams",
        "alice",
        Some("mxc://example.org/new"),
    )]);
    assert_eq!(avatar_requests(&mut rx), ["mxc://example.org/new"]);
    ui.receive(&app, BackendEvent::AvatarLoaded {
        uri: "mxc://example.org/waiting".into(),
        result: Ok(avatar_png()),
    });
    assert!(ui.avatars.borrow().slots[0].picture.is_none());
    ui.receive(&app, BackendEvent::AvatarLoaded {
        uri: "mxc://example.org/new".into(),
        result: Err("unavailable".into()),
    });
    ui.render_timeline(&app);
    app.render();
    assert!(avatar_requests(&mut rx).is_empty());
    assert!(ui.avatars.borrow().slots[0].picture.is_none());
    assert!(app.render().text().contains("✓ AA"));
    change_readers(&app, &ui, vec![]);
    assert_eq!(
        ui.focused_message_target(&app),
        Some(target()),
        "a vanished badge returns to its message"
    );
}

#[test]
fn late_graphics_detection_keeps_the_badge_focus_and_modal_arrivals_stay_suppressed() {
    let (app, ui, mut rx) = setup(80);
    change_readers(&app, &ui, vec![avatar_member(
        "Alice Adams",
        "alice",
        Some("mxc://example.org/alice"),
    )]);
    let initial = marker(&ui);
    initial.focus();
    assert!(avatar_requests(&mut rx).is_empty());
    kitty(&app);
    app.advance(std::time::Duration::from_millis(500));
    app.render();
    let badge = marker(&ui);
    assert!(badge.is_focused());
    assert_eq!(avatar_requests(&mut rx), ["mxc://example.org/alice"]);
    ui.open_read_by(&app, target());
    ui.receive(&app, BackendEvent::AvatarLoaded {
        uri: "mxc://example.org/alice".into(),
        result: Ok(avatar_png()),
    });
    assert!(ui.read_by_filter.is_focused());
    let image = ui.avatars.borrow().slots[0].picture.clone().unwrap();
    // Force the test's image transport to Blocks solely to inspect actual native pixel paint.
    image.protocol(ImageProtocol::Blocks);
    ui.modal.visible(false);
    ui.backdrop.visible(false);
    let avatar_pixels = |frame: &Capture| {
        frame
            .cells
            .iter()
            .filter(|cell| {
                [cell.fg, cell.bg]
                    .iter()
                    .any(|color| (color.r, color.g, color.b) == (40, 120, 200))
            })
            .count()
    };
    assert_eq!(
        avatar_pixels(&app.render()),
        0,
        "the avatar itself must be suppressed, not merely covered"
    );
    ui.modal.visible(true);
    ui.backdrop.visible(true);
    assert!(ui.inline_images.borrow().iter().any(|picture| picture.id() == image.id()));
    app.press("escape");
    assert!(badge.is_focused());
    assert!(avatar_pixels(&app.render()) > 0);
}

#[test]
fn avatar_cache_and_automatic_attempts_are_bounded_and_account_local() {
    let (app, ui, mut rx) = setup(120);
    kitty(&app);
    let mut snapshot = ui.model.borrow().snapshot.clone();
    let original = snapshot.clone();
    snapshot.messages = (0..180)
        .map(|i| {
            MessageItem {
                id: Some(format!("$marker{i}")),
                body: format!("Message {i}"),
                read_markers: vec![avatar_member(
                    "Reader",
                    &format!("reader{i}"),
                    Some(&format!("mxc://example.org/{i}")),
                )],
                ..Default::default()
            }
        })
        .collect();
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    assert_eq!(avatar_requests(&mut rx).len(), AVATAR_AUTOMATIC_LIMIT);
    ui.render_timeline(&app);
    assert!(
        avatar_requests(&mut rx).is_empty(),
        "a render does not churn or retry active requests"
    );
    assert!(ui.avatars.borrow().entries.len() <= AVATAR_CACHE_LIMIT);
    ui.receive(&app, BackendEvent::Snapshot(original));
    for i in 0..150 {
        change_readers(&app, &ui, vec![avatar_member(
            "New Reader",
            "new",
            Some(&format!("mxc://example.org/change{i}")),
        )]);
        avatar_requests(&mut rx);
    }
    assert!(ui.avatars.borrow().entries.len() <= AVATAR_CACHE_LIMIT);
    assert_eq!(ui.avatars.borrow().entries.len(), AVATAR_CACHE_LIMIT);
    let (other, second, mut other_rx) = setup(120);
    kitty(&other);
    change_readers(&other, &second, vec![avatar_member(
        "New Reader",
        "new",
        Some("mxc://example.org/change149"),
    )]);
    assert_eq!(avatar_requests(&mut other_rx), ["mxc://example.org/change149"]);
}

#[test]
fn a_timeline_refresh_cannot_consume_late_sidebar_graphics_detection() {
    let (app, ui, mut rx) = setup(120);
    let uri = "mxc://example.org/late-shared";
    change_readers(&app, &ui, vec![avatar_member("Alice Adams", "alice", Some(uri))]);
    sidebar_space(&app, &ui, Some(uri));
    // The real native list has already published its unchanged visible slot signature.
    ui.rooms.notify_visible(&app);
    app.render();
    assert_eq!(ui.rooms.visible_avatars().len(), 1);
    assert!(ui.avatars.borrow().sidebar_slots.is_empty());
    assert!(avatar_requests(&mut rx).is_empty());

    kitty(&app);
    // Simulate a sync arriving before the capability polling timer: this consumes the reader's
    // protocol transition, while the sidebar's rows and their dimensions remain unchanged.
    let mut snapshot = ui.model.borrow().snapshot.clone();
    snapshot.messages[1].body.push_str(" after sync");
    ui.receive(&app, BackendEvent::Snapshot(snapshot));
    app.render();
    assert_eq!(avatar_requests(&mut rx), [uri]);
    assert!(
        !ui.avatars.borrow().sidebar_slots.is_empty(),
        "rebuilding rail icons after graphics detection also mounts visible sidebar avatars"
    );
    ui.receive(&app, BackendEvent::AvatarLoaded { uri: uri.into(), result: Ok(avatar_png()) });
    assert!(ui.avatars.borrow().slots[0].picture.is_some());
    app.advance(std::time::Duration::from_millis(500));
    app.render();
    assert!(
        ui.avatars.borrow().sidebar_slots[0].picture.is_some(),
        "sidebar capability detection must remain pending independently of chat"
    );
    let (_, slot, fallback) = ui.rooms.visible_avatars().remove(0);
    assert_ne!(slot.children()[0].id(), fallback.id());
    assert!(
        avatar_requests(&mut rx).is_empty(),
        "the sidebar reuses the already loaded reader source"
    );
}

#[test]
fn rail_space_avatar_paints_pixels_and_keeps_image_click_keyboard_and_modal_opacity() {
    let (app, ui, mut rx) = setup(120);
    ui.composer.focus();
    app.type_text("Conversation draft");
    kitty(&app);
    let uri = "mxc://example.org/rail-visible-image";
    sidebar_space(&app, &ui, Some(uri));
    ui.choose_navigation_scope(&app, sidebar::Scope::Home);
    app.render();
    ui.sync_sidebar_avatars(&app);
    assert_eq!(
        avatar_requests(&mut rx),
        [uri],
        "rail and nested Space deduplicate authenticated source requests"
    );
    ui.receive(&app, BackendEvent::AvatarLoaded { uri: uri.into(), result: Ok(avatar_png()) });
    let (_, slot, _) = ui
        .visible_space_rail_avatars()
        .into_iter()
        .find(|(source, _, _)| source == uri)
        .unwrap();
    let picture = ui
        .avatars
        .borrow()
        .sidebar_slots
        .iter()
        .find(|binding| binding.slot.id() == slot.id())
        .unwrap()
        .picture
        .clone()
        .unwrap();
    picture.protocol(ImageProtocol::Blocks);
    let painted = |frame: &Capture| {
        let rail = ui.space_rail.rect();
        (rail.screen_y as u32..(rail.screen_y + f64::from(rail.height)) as u32)
            .flat_map(|y| {
                (rail.screen_x as u32..(rail.screen_x + f64::from(rail.width)) as u32)
                    .map(move |x| (x, y))
            })
            .filter(|(x, y)| {
                frame.cell(*x, *y).is_some_and(|cell| {
                    [cell.fg, cell.bg]
                        .iter()
                        .any(|color| (color.r, color.g, color.b) == (40, 120, 200))
                })
            })
            .count()
    };
    assert!(
        painted(&app.render()) > 0,
        "actual image pixels are painted in the rail, not just cached"
    );
    ui.open_dialog(&app, Dialog::Help);
    ui.modal.visible(false);
    ui.backdrop.visible(false);
    assert_eq!(painted(&app.render()), 0, "rail Kitty placements are suppressed behind dialogs");
    ui.modal.visible(true);
    ui.backdrop.visible(true);
    ui.close_dialog(&app);
    assert!(painted(&app.render()) > 0);
    ui.open_space_picker(&app);
    assert!(painted(&app.render()) > 0, "rail avatars remain visible beside the Space picker");
    ui.close_dialog(&app);
    let rect = slot.rect();
    assert_eq!((rect.width, rect.height), (4.0, 3.0));
    assert_eq!((picture.rect().width, picture.rect().height), (4.0, 3.0));
    let control = slot.parent().unwrap();
    assert_eq!(
        rect.screen_x,
        control.rect().screen_x + 1.0,
        "image is centered between equal gutters"
    );
    control.focus();
    let frame = app.render();
    let bounds = control.rect();
    assert_eq!(
        frame
            .cell(bounds.screen_x as u32, bounds.screen_y as u32 + 1)
            .unwrap()
            .symbol,
        "›",
        "image controls keep visible keyboard focus after initials are replaced"
    );
    ui.composer.focus();
    app.click(rect.screen_x as u16, rect.screen_y as u16);
    app.render();
    assert_eq!(ui.current_navigation_scope(), sidebar::Scope::Space("!space:example.org".into()));
    let (_, slot, _) = ui
        .visible_space_rail_avatars()
        .into_iter()
        .find(|(source, _, _)| source == uri)
        .unwrap();
    slot.parent().unwrap().focus();
    app.press("enter");
    assert!(ui.rooms.is_focused());
    assert_eq!(ui.composer.text(), "Conversation draft");
    assert!(avatar_requests(&mut rx).is_empty());
}

#[test]
fn hidden_or_unpinned_rail_releases_placements_and_reuses_source_cache_when_restored() {
    let (app, ui, mut rx) = setup(120);
    kitty(&app);
    let uri = "mxc://example.org/rail-release-image";
    sidebar_space(&app, &ui, Some(uri));
    ui.choose_navigation_scope(&app, sidebar::Scope::Home);
    app.render();
    ui.sync_sidebar_avatars(&app);
    assert_eq!(avatar_requests(&mut rx), [uri]);
    ui.receive(&app, BackendEvent::AvatarLoaded { uri: uri.into(), result: Ok(avatar_png()) });
    let (_, slot, _) = ui
        .visible_space_rail_avatars()
        .into_iter()
        .find(|(source, _, _)| source == uri)
        .unwrap();
    let before = ui
        .avatars
        .borrow()
        .sidebar_slots
        .iter()
        .find(|binding| binding.slot.id() == slot.id())
        .unwrap()
        .picture
        .as_ref()
        .unwrap()
        .downgrade();
    drop(slot);
    app.resize(80, 36);
    app.render();
    ui.sync_sidebar_avatars(&app);
    assert!(ui.visible_space_rail_avatars().is_empty());
    assert!(ui.avatars.borrow().sidebar_slots.is_empty());
    assert!(before.upgrade().is_none(), "hidden rail releases its native placement");
    app.resize(120, 36);
    app.render();
    ui.sync_sidebar_avatars(&app);
    assert!(
        ui.avatars
            .borrow()
            .sidebar_slots
            .iter()
            .any(|slot| slot.uri == uri && slot.picture.is_some())
    );
    let before = ui
        .avatars
        .borrow()
        .sidebar_slots
        .iter()
        .find(|slot| slot.uri == uri)
        .unwrap()
        .picture
        .as_ref()
        .unwrap()
        .downgrade();
    ui.toggle_space_pin(&app, "!space:example.org");
    app.render();
    ui.sync_sidebar_avatars(&app);
    assert!(!ui.pinned_space_ids().contains(&"!space:example.org".into()));
    assert!(ui.avatars.borrow().sidebar_slots.is_empty());
    assert!(before.upgrade().is_none(), "unpinning a non-current Space releases its placement");
    ui.toggle_space_pin(&app, "!space:example.org");
    app.render();
    ui.sync_sidebar_avatars(&app);
    assert!(
        ui.avatars
            .borrow()
            .sidebar_slots
            .iter()
            .any(|slot| slot.uri == uri && slot.picture.is_some())
    );
    assert!(
        avatar_requests(&mut rx).is_empty(),
        "restoring the same source must not fetch it again"
    );
}

#[test]
fn participant_back_focus_and_unique_controls_survive_live_refresh_at_both_widths() {
    for width in [120, 76] {
        for reactions in [false, true] {
            let (app, ui, mut rx) = setup(width);
            app.type_text("Keep participant navigation draft");
            let mut initial = ui.model.borrow().snapshot.clone();
            initial.messages[1].reactions = vec![("👍".into(), 1)];
            initial.messages[1].reaction_details = vec![ReactionItem {
                emoji: "👍".into(),
                count: 1,
                own: false,
                users: vec![member("Alice Adams", "alice")],
            }];
            ui.receive(&app, BackendEvent::Snapshot(initial));
            if reactions {
                ui.open_reaction_info(&app, &target().view, EVENT, None);
            } else {
                ui.open_read_by(&app, target());
            }
            app.press("down");
            app.press("tab");
            let surface = if width < 100 {
                &ui.modal_body
            } else {
                &ui.details_body
            };
            assert!(
                surface
                    .children()
                    .iter()
                    .find(|control| control.is_focusable())
                    .unwrap()
                    .is_focused(),
                "Back owns focus before live update"
            );
            let mut updated = ui.model.borrow().snapshot.clone();
            updated.messages[1].read_by.push(member("Live Reader", "live"));
            updated.messages[1].reaction_details[0]
                .users
                .push(member("Live Reactor", "live"));
            updated.messages[1].reaction_details[0].count = 2;
            updated.messages[1].reactions[0].1 = 2;
            ui.receive(&app, BackendEvent::Snapshot(updated));
            app.render();
            assert!(
                surface
                    .children()
                    .iter()
                    .find(|control| control.is_focusable())
                    .unwrap()
                    .is_focused(),
                "Back keeps semantic focus after live update at width {width}, reactions={reactions}"
            );
            if width < 100 {
                let controls = ui.dialog_controls.borrow();
                let unique: HashSet<_> = controls.iter().map(|control| control.id()).collect();
                assert_eq!(
                    unique.len(),
                    controls.len(),
                    "compact participant controls contain no duplicates"
                );
                assert_eq!(
                    controls.len(),
                    4,
                    "filter, body, Back and Close are each reachable once"
                );
            }
            app.press("enter");
            app.render();
            assert_eq!(ui.message_details.borrow().page, message_details_ui::Page::Members);
            assert!(!ui.model.borrow().read_by_in_panel);
            assert!(ui.model.borrow().read_by_target.is_none());
            assert_eq!(ui.composer.text(), "Keep participant navigation draft");
            assert!(!std::iter::from_fn(|| rx.try_recv().ok()).any(|intent| {
                matches!(
                    intent,
                    Intent::Send { .. } | Intent::React { .. } | Intent::ToggleReaction { .. }
                )
            }));
        }
    }
}
