//! Session-only Space navigation, separate from room destinations and drafts.
use super::*;

#[derive(Clone, Default)]
struct Memory {
    view: Option<ViewKey>,
    point: Option<message_details_ui::ReturnPoint>,
    sidebar: Option<SidebarTarget>,
    scroll: (f64, f64),
    query: String,
}

#[derive(Default)]
pub(super) struct State {
    scope: sidebar::Scope,
    pinned: Vec<String>,
    initialized: bool,
    recent: Vec<String>,
    memories: HashMap<sidebar::Scope, Memory>,
    pending: Option<Memory>,
    switching: bool,
    prepared: bool,
    epoch: u64,
    rendered: Vec<(sidebar::Scope, String, Option<String>)>,
    rendered_scope: Option<sidebar::Scope>,
    hover_restore: Option<(String, String)>,
    theme: Option<Theme>,
    rail_controls: Vec<(sidebar::Scope, View)>,
    rail_avatars: Vec<(String, View, Text)>,
}

impl ClientUi {
    pub(super) fn navigation_switching(&self) -> bool {
        self.space_navigation.borrow().switching
    }
    pub(super) fn current_navigation_scope(&self) -> sidebar::Scope {
        self.space_navigation.borrow().scope.clone()
    }
    pub(super) fn pinned_space_ids(&self) -> Vec<String> {
        self.space_navigation.borrow().pinned.clone()
    }
    pub(super) fn recent_room_ids(&self) -> Vec<String> {
        self.space_navigation.borrow().recent.clone()
    }
    pub(super) fn bind_space_navigation(&self) {
        let ui = self.clone();
        components::activate(&self.scope_selector, move |cx| ui.open_space_picker(cx));
        let ui = self.clone();
        self.space_rail.on_scroll(move |cx, _| ui.sync_sidebar_avatars(cx));
        let ui = self.clone();
        self.space_rail.on_resize(move |cx, _| ui.sync_sidebar_avatars(cx));
        let ui = self.clone();
        self.space_rail
            .content_view()
            .on_resize(move |cx, _| ui.sync_sidebar_avatars(cx));
    }

    fn navigation_memory(&self, app: &App) -> Memory {
        let point = self
            .invoking_message_target(app)
            .or_else(|| {
                self.visible_message_targets().into_iter().find(|target| {
                    self.message_cards
                        .borrow()
                        .get(target)
                        .and_then(WeakWidget::upgrade)
                        .is_some_and(|card| {
                            card.rect().screen_y + f64::from(card.rect().height) >
                                self.timeline.rect().screen_y
                        })
                })
            })
            .map(|target| self.capture_return_point(target));
        let model = self.model.borrow();
        Memory {
            view: model.view.clone(),
            point,
            sidebar: model.sidebar_rows.get(self.rooms.selected()).map(|row| row.target.clone()),
            scroll: self.rooms.scroll_position(),
            query: self.room_filter.value(),
        }
    }

    fn remember_navigation_scope(&self, app: &App) {
        let memory = self.navigation_memory(app);
        let scope = self.current_navigation_scope();
        self.space_navigation.borrow_mut().memories.insert(scope, memory);
    }

    pub(super) fn prepare_scope_for_room(&self, app: &App, room: &str) {
        let current = self.current_navigation_scope();
        let model = self.model.borrow();
        if current != sidebar::Scope::Home &&
            sidebar::scope_contains(&model.snapshot.rooms, &current, room)
        {
            drop(model);
            self.room_filter.set_value("");
            self.render_rooms(app);
            return;
        }
        let scope = if model
            .snapshot
            .rooms
            .iter()
            .any(|item| item.id == room && item.kind == RoomKind::Direct)
        {
            sidebar::Scope::Direct
        } else {
            sidebar::containing_space(&model.snapshot.rooms, room)
                .map(sidebar::Scope::Space)
                .unwrap_or_default()
        };
        drop(model);
        if scope != current {
            if !self.space_navigation.borrow().switching {
                self.remember_navigation_scope(app);
            }
            self.space_navigation.borrow_mut().scope = scope;
            self.space_navigation.borrow_mut().prepared = true;
            self.space_navigation.borrow_mut().epoch += 1;
            self.room_filter.set_value("");
            self.render_rooms(app);
        }
    }

    pub(super) fn record_navigation_view(&self, app: &App, view: &ViewKey) {
        if !self.space_navigation.borrow().switching &&
            !self.space_navigation.borrow().prepared &&
            self.model.borrow().view.as_ref() != Some(view)
        {
            self.remember_navigation_scope(app);
            let contains = sidebar::scope_contains(
                &self.model.borrow().snapshot.rooms,
                &self.current_navigation_scope(),
                &view.room,
            );
            if !contains {
                self.prepare_scope_for_room(app, &view.room);
            }
        }
        let mut state = self.space_navigation.borrow_mut();
        state.prepared = false;
        if self.model.borrow().view.as_ref() != Some(view) {
            state.epoch += 1;
        }
        let scope = state.scope.clone();
        let memory = state.memories.entry(scope).or_default();
        if memory.view.as_ref() != Some(view) {
            memory.point = None;
        }
        memory.view = Some(view.clone());
        state.recent.retain(|room| room != &view.room);
        state.recent.insert(0, view.room.clone());
        state.recent.truncate(10);
    }

    pub(super) fn choose_navigation_scope(&self, app: &App, scope: sidebar::Scope) {
        self.refresh_space_navigation(app);
        let scope = if let sidebar::Scope::Space(id) = &scope {
            if self
                .model
                .borrow()
                .snapshot
                .rooms
                .iter()
                .any(|room| &room.id == id && room.kind == RoomKind::Space)
            {
                scope
            } else {
                sidebar::Scope::Home
            }
        } else {
            scope
        };
        if scope == self.current_navigation_scope() {
            self.focus_rooms(app);
            return;
        }
        self.remember_navigation_scope(app);
        let memory = self
            .space_navigation
            .borrow()
            .memories
            .get(&scope)
            .cloned()
            .unwrap_or_default();
        let view = memory
            .view
            .clone()
            .filter(|view| {
                sidebar::scope_contains(&self.model.borrow().snapshot.rooms, &scope, &view.room)
            })
            .or_else(|| {
                self.model.borrow().view.clone().filter(|view| {
                    sidebar::scope_contains(&self.model.borrow().snapshot.rooms, &scope, &view.room)
                })
            })
            .or_else(|| {
                self.model
                    .borrow()
                    .snapshot
                    .rooms
                    .iter()
                    .find(|room| {
                        room.kind != RoomKind::Space &&
                            room.kind != RoomKind::Invite &&
                            sidebar::scope_contains(
                                &self.model.borrow().snapshot.rooms,
                                &scope,
                                &room.id,
                            )
                    })
                    .map(|room| ViewKey { room: room.id.clone(), thread: None })
            });
        {
            let mut state = self.space_navigation.borrow_mut();
            state.scope = scope;
            state.switching = true;
            state.epoch += 1;
            state.pending = Some(memory.clone());
        }
        self.room_filter.set_value(&memory.query);
        self.model.borrow_mut().sidebar_rows.clear();
        if let Some(view) = view {
            self.select_view(app, view);
        }
        self.space_navigation.borrow_mut().switching = false;
        self.focus_rooms(app);
        self.restore_navigation_view(app);
    }

    pub(super) fn toggle_space_pin(&self, app: &App, id: &str) {
        self.refresh_space_navigation(app);
        if !self
            .model
            .borrow()
            .snapshot
            .rooms
            .iter()
            .any(|room| room.id == id && room.kind == RoomKind::Space)
        {
            return;
        }
        let mut state = self.space_navigation.borrow_mut();
        if state.pinned.iter().any(|candidate| candidate == id) {
            state.pinned.retain(|candidate| candidate != id);
        } else if state.pinned.len() < 5 {
            state.pinned.push(id.into());
        } else {
            drop(state);
            self.set_status("Pin up to five Spaces; unpin one to add another.");
            return;
        }
        drop(state);
        self.refresh_space_navigation(app);
    }

    pub(super) fn refresh_space_navigation(&self, app: &App) {
        let ids = sidebar::space_ids(&self.model.borrow().snapshot.rooms);
        let mut state = self.space_navigation.borrow_mut();
        if !state.initialized && !ids.is_empty() {
            state.pinned = ids.iter().take(3).cloned().collect();
            state.initialized = true;
        }
        state.pinned.retain(|id| ids.contains(id));
        let room_ids: HashSet<_> = self
            .model
            .borrow()
            .snapshot
            .rooms
            .iter()
            .filter(|room| room.kind != RoomKind::Space)
            .map(|room| room.id.clone())
            .collect();
        state.recent.retain(|id| room_ids.contains(id));
        if let Some(view) = &self.model.borrow().view &&
            room_ids.contains(&view.room) &&
            !state.recent.contains(&view.room)
        {
            state.recent.insert(0, view.room.clone());
            state.recent.truncate(10);
        }
        if matches!(&state.scope, sidebar::Scope::Space(id) if !ids.contains(id)) {
            state.scope = sidebar::Scope::Home;
            state.pending = None;
            state.epoch += 1;
        }
        let scope = state.scope.clone();
        let mut visible = state.pinned.clone();
        if let sidebar::Scope::Space(id) = &scope &&
            !visible.contains(id)
        {
            visible.push(id.clone());
        }
        let model = self.model.borrow();
        let mut choices = vec![
            (sidebar::Scope::Home, "Home".into(), None),
            (sidebar::Scope::Direct, "Direct messages".into(), None),
        ];
        choices.extend(visible.iter().filter_map(|id| {
            model.snapshot.rooms.iter().find(|room| &room.id == id).map(|room| {
                (sidebar::Scope::Space(id.clone()), room.name.clone(), room.avatar_url.clone())
            })
        }));
        let label = match &scope {
            sidebar::Scope::Home => "Home".into(),
            sidebar::Scope::Direct => "Direct messages".into(),
            sidebar::Scope::Space(id) => {
                model
                    .snapshot
                    .rooms
                    .iter()
                    .find(|room| &room.id == id)
                    .map(|room| room.name.clone())
                    .unwrap_or_else(|| "Home".into())
            },
        };
        self.scope_selector.set_text(format!("{label} ▾"));
        components::restyle_compact_action(app, &self.scope_selector);
        if state.rendered == choices &&
            state.rendered_scope.as_ref() == Some(&scope) &&
            state.theme == Some(app.theme())
        {
            return;
        }
        let focused = state
            .rail_controls
            .iter()
            .find(|(_, control)| control.is_focused())
            .map(|(scope, _)| scope.clone());
        state.rendered = choices.clone();
        state.rendered_scope = Some(scope.clone());
        state.theme = Some(app.theme());
        state.rail_controls.clear();
        state.rail_avatars.clear();
        drop(state);
        drop(model);
        self.space_rail.clear();
        for (choice, name, uri) in choices {
            let label = match &choice {
                sidebar::Scope::Home => "HM".into(),
                sidebar::Scope::Direct => "DM".into(),
                sidebar::Scope::Space(id) => super::read_receipts_ui::space_initials(&name, id),
            };
            let color = if choice == scope {
                app.theme().accent
            } else {
                app.theme().muted
            };
            let marker = Text::new(app, if choice == scope { "•" } else { " " })
                .width(1)
                .height(1)
                .fg(color)
                .shrink(0.0);
            let (slot_width, slot_height) = if uri.is_some() { (4, 2) } else { (2, 1) };
            let fallback = Text::new(app, label).width(2).height(1).fg(color).shrink(0.0);
            let slot = View::new(app)
                .width(slot_width)
                .height(slot_height)
                .shrink(0.0)
                .child(&fallback);
            let control = View::new(app)
                .row()
                .height(slot_height)
                .shrink(0.0)
                .focusable(true)
                .mouse_pointer(MousePointer::POINTER)
                .child(&marker)
                .child(&slot);
            if let Some(uri) = uri {
                self.space_navigation.borrow_mut().rail_avatars.push((
                    uri,
                    slot.clone(),
                    fallback.clone(),
                ));
            }
            let ui = self.clone();
            slot.on_resize(move |cx, _| ui.sync_sidebar_avatars(cx));
            let ui = self.clone();
            let hint = format!("Navigation · {name}");
            let hovered = control.downgrade();
            let colored = marker.clone();
            let initials = fallback.clone();
            let active = choice == scope;
            let hovering = Rc::new(Cell::new(false));
            let hover_state = hovering.clone();
            control.on_hover(move |cx, over| {
                hover_state.set(over);
                if over {
                    let previous = ui.status.text();
                    ui.space_navigation.borrow_mut().hover_restore = Some((hint.clone(), previous));
                    ui.set_status(&hint);
                } else if let Some((shown, previous)) =
                    ui.space_navigation.borrow_mut().hover_restore.take() &&
                    ui.status.text() == shown
                {
                    ui.set_status(previous);
                }
                let highlighted =
                    over || hovered.upgrade().is_some_and(|control| control.is_focused());
                let color = if active || highlighted {
                    cx.theme().accent
                } else {
                    cx.theme().muted
                };
                colored
                    .set_text(if active {
                        "•"
                    } else if highlighted {
                        "›"
                    } else {
                        " "
                    })
                    .fg(color);
                initials.fg(color);
            });
            let ui = self.clone();
            let visible = control.downgrade();
            control.on_focus(move |cx, focused| {
                let focused =
                    focused && visible.upgrade().is_some_and(|control| control.is_focused());
                if focused && let Some(control) = visible.upgrade() {
                    ui.space_rail.scroll_into_view(&control);
                }
                let highlighted = focused || hovering.get();
                let color = if active || highlighted {
                    cx.theme().accent
                } else {
                    cx.theme().muted
                };
                marker
                    .set_text(if active {
                        "•"
                    } else if highlighted {
                        "›"
                    } else {
                        " "
                    })
                    .fg(color);
                fallback.fg(color);
            });
            let ui = self.clone();
            let target = choice.clone();
            components::activate(&control, move |cx| {
                ui.choose_navigation_scope(cx, target.clone())
            });
            self.space_rail.add(&control);
            self.space_navigation
                .borrow_mut()
                .rail_controls
                .push((choice.clone(), control.clone()));
            if focused.as_ref() == Some(&choice) {
                control.focus();
            }
        }
        let more = button(app, "…", {
            let ui = self.clone();
            move |cx| ui.open_space_picker(cx)
        });
        let ui = self.clone();
        let visible = more.downgrade();
        more.on_focus(move |_, focused| {
            if focused &&
                let Some(control) = visible.upgrade() &&
                control.is_focused()
            {
                ui.space_rail.scroll_into_view(&control);
            }
        });
        self.space_rail.add(&more);
        self.sync_sidebar_avatars(app);
    }

    pub(super) fn visible_space_rail_avatars(&self) -> Vec<(String, View, Text)> {
        if !self.space_rail.is_shown() {
            return Vec::new();
        }
        let viewport = self.space_rail.rect();
        self.space_navigation
            .borrow()
            .rail_avatars
            .iter()
            .filter(|(_, slot, _)| {
                let rect = slot.rect();
                slot.is_shown() &&
                    rect.width > 0.0 &&
                    rect.height > 0.0 &&
                    rect.screen_x >= viewport.screen_x &&
                    rect.screen_x + f64::from(rect.width) <=
                        viewport.screen_x + f64::from(viewport.width) &&
                    rect.screen_y >= viewport.screen_y &&
                    rect.screen_y + f64::from(rect.height) <=
                        viewport.screen_y + f64::from(viewport.height)
            })
            .cloned()
            .collect()
    }

    pub(super) fn restore_navigation_view(&self, app: &App) {
        if self.space_navigation.borrow().switching {
            return;
        }
        let Some(memory) = self.space_navigation.borrow().pending.clone() else {
            return;
        };
        if let Some(view) = &memory.view &&
            self.model.borrow().view.as_ref() != Some(view)
        {
            return;
        }
        if let Some(target) = &memory.sidebar &&
            let Some(index) = self
                .model
                .borrow()
                .sidebar_rows
                .iter()
                .position(|row| &row.target == target)
        {
            self.rooms.select(index);
        }
        let ui = self.clone();
        let sidebar_epoch = self.space_navigation.borrow().epoch;
        self.rooms.restore_scroll(memory.scroll.0, memory.scroll.1, move || {
            ui.space_navigation.borrow().epoch == sidebar_epoch
        });
        if let Some(point) = memory.point {
            if self.resolve_message_target(&point.target).is_none() {
                return;
            }
            if let Some(card) = self
                .message_cards
                .borrow()
                .get(&point.target)
                .and_then(WeakWidget::upgrade)
            {
                let (x, y) = self.timeline.scroll_position();
                let origin = self.timeline.content_view().rect().screen_y + y -
                    self.timeline.rect().screen_y;
                self.timeline
                    .scroll_to(x, f64::from(card.rect().top) + origin - point.offset);
                let ui = self.clone();
                let epoch = self.space_navigation.borrow().epoch;
                let once = Cell::new(true);
                card.on_resize(move |_, rect| {
                    if !once.replace(false) ||
                        ui.space_navigation.borrow().epoch != epoch ||
                        ui.model.borrow().view.as_ref() != Some(&point.target.view)
                    {
                        return;
                    }
                    let (x, y) = ui.timeline.scroll_position();
                    let origin = ui.timeline.content_view().rect().screen_y + y -
                        ui.timeline.rect().screen_y;
                    ui.message_paging.set(true);
                    ui.timeline.scroll_to(x, f64::from(rect.top) + origin - point.offset);
                });
            }
        }
        self.space_navigation.borrow_mut().pending = None;
        let _ = app;
    }
}
