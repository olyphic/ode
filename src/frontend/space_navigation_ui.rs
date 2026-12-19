//! Session-only Space navigation, separate from room destinations and drafts.
use super::*;

fn rail_background(app: &App) -> Color {
    let background = app.theme().background;
    if background.a != 0 {
        background
    } else {
        Color::DEFAULT_BACKGROUND
    }
}

type RailIcon = (ImageView, &'static [u8]);

fn tint_rail_icon(app: &App, icon: &RailIcon, color: Color) {
    let color = appearance::color_snapshot(app, color);
    let Ok(image) = image::load_from_memory(icon.1) else {
        return;
    };
    let mut image = image.to_rgba8();
    for pixel in image.pixels_mut() {
        pixel.0[..3].copy_from_slice(&[color.r, color.g, color.b]);
    }
    let mut bytes = std::io::Cursor::new(Vec::new());
    if image.write_to(&mut bytes, image::ImageFormat::Png).is_ok() &&
        let Ok(bytes) = media::rail_pixels(app, bytes.get_ref(), 4, 3)
    {
        let _ = icon.0.load(&bytes);
    }
}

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
    icon_colors: Option<(Color, Color)>,
    protocol: Option<opentui::native::ImageProtocol>,
    resolution: Option<(u32, u32, u32, u32)>,
    rail_controls: Vec<(sidebar::Scope, View)>,
    rail_avatars: Vec<(String, View, Text)>,
    rail_icons: Vec<ImageView>,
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
        self.scope_heading.set_text(label).fg(app.theme().foreground);
        let icon_colors = (
            appearance::color_snapshot(app, app.theme().accent),
            appearance::color_snapshot(app, app.theme().muted),
        );
        if state.rendered == choices &&
            state.rendered_scope.as_ref() == Some(&scope) &&
            state.theme == Some(app.theme()) &&
            state.icon_colors == Some(icon_colors) &&
            state.protocol == read_receipts_ui::avatar_protocol(app) &&
            state.resolution == app.session().image_resolution()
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
        state.icon_colors = Some(icon_colors);
        state.protocol = read_receipts_ui::avatar_protocol(app);
        state.resolution = app.session().image_resolution();
        state.rail_controls.clear();
        state.rail_avatars.clear();
        state.rail_icons.clear();
        drop(state);
        drop(model);
        self.space_rail.wrapper_view().bg(rail_background(app));
        self.space_rail.content_view().bg(rail_background(app));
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
                .bg(rail_background(app))
                .shrink(0.0)
                .absolute()
                .position(Edge::Left, 0)
                .position(Edge::Top, 1)
                .z_index(1)
                .visible(choice == scope);
            let fallback = Text::new(app, label)
                .width(4)
                .height(1)
                .align(Alignment::Center)
                .fg(color)
                .shrink(0.0);
            let slot = View::new(app)
                .width(4)
                .height(3)
                .justify(Justify::Center)
                .align_items(Align::Center)
                .shrink(0.0)
                .child(&fallback);
            let control = View::new(app)
                .bg(rail_background(app))
                .width(6)
                .height(3)
                .align_items(Align::Center)
                .shrink(0.0)
                .focusable(true)
                .mouse_pointer(MousePointer::POINTER)
                .child(&slot)
                .child(&marker);
            let icon_bytes: Option<&'static [u8]> = match &choice {
                sidebar::Scope::Home => Some(include_bytes!("../../assets/rail/home.png")),
                sidebar::Scope::Direct => Some(include_bytes!("../../assets/rail/direct.png")),
                sidebar::Scope::Space(_) => None,
            };
            let icon = icon_bytes.and_then(|bytes| {
                let protocol = read_receipts_ui::avatar_protocol(app)?;
                let picture = media::rail_preview(app, bytes, 4, 3).ok()?;
                picture.protocol(protocol).opacity(self.rail_image_opacity());
                let icon = (picture, bytes);
                tint_rail_icon(app, &icon, color);
                slot.clear().add(&icon.0);
                self.space_navigation.borrow_mut().rail_icons.push(icon.0.clone());
                Some(icon)
            });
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
            let hovered = control.downgrade_typed();
            let colored = marker.clone();
            let initials = fallback.clone();
            let active = choice == scope;
            let hovered_icon = icon.clone();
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
                    .visible(active || highlighted)
                    .set_text(if active {
                        "•"
                    } else if highlighted {
                        "›"
                    } else {
                        " "
                    })
                    .fg(color)
                    .bg(if highlighted {
                        cx.theme().highlight_bg
                    } else {
                        rail_background(cx)
                    });
                initials.fg(color);
                if let Some(control) = hovered.upgrade() {
                    control.bg(if highlighted {
                        cx.theme().highlight_bg
                    } else {
                        rail_background(cx)
                    });
                }
                if let Some(icon) = &hovered_icon {
                    tint_rail_icon(cx, icon, color);
                }
            });
            let ui = self.clone();
            let visible = control.downgrade_typed();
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
                    .visible(active || highlighted)
                    .set_text(if active {
                        "•"
                    } else if highlighted {
                        "›"
                    } else {
                        " "
                    })
                    .fg(color)
                    .bg(if highlighted {
                        cx.theme().highlight_bg
                    } else {
                        rail_background(cx)
                    });
                fallback.fg(color);
                if let Some(control) = visible.upgrade() {
                    control.bg(if highlighted {
                        cx.theme().highlight_bg
                    } else {
                        rail_background(cx)
                    });
                }
                if let Some(icon) = &icon {
                    tint_rail_icon(cx, icon, color);
                }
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
        let more_label = Text::new(app, "…")
            .width(6)
            .height(1)
            .align(Alignment::Center)
            .fg(app.theme().muted);
        let more = View::new(app)
            .bg(rail_background(app))
            .width(6)
            .height(3)
            .shrink(0.0)
            .justify(Justify::Center)
            .align_items(Align::Center)
            .focusable(true)
            .mouse_pointer(MousePointer::POINTER)
            .child(&more_label);
        let more_icon = read_receipts_ui::avatar_protocol(app).and_then(|protocol| {
            let bytes: &'static [u8] = include_bytes!("../../assets/rail/more.png");
            let picture = media::rail_preview(app, bytes, 4, 3).ok()?;
            picture.protocol(protocol).opacity(self.rail_image_opacity());
            let icon = (picture, bytes);
            tint_rail_icon(app, &icon, app.theme().muted);
            more.clear().add(&icon.0);
            self.space_navigation.borrow_mut().rail_icons.push(icon.0.clone());
            Some(icon)
        });
        components::activate(&more, {
            let ui = self.clone();
            move |cx| ui.open_space_picker(cx)
        });
        let hovered_more = more.downgrade_typed();
        let hovering_more = Rc::new(Cell::new(false));
        let pointer_more = hovering_more.clone();
        let hovered_more_icon = more_icon.clone();
        more.on_hover(move |cx, over| {
            pointer_more.set(over);
            if let Some(control) = hovered_more.upgrade() {
                let highlighted = over || control.is_focused();
                if let Some(icon) = &hovered_more_icon {
                    tint_rail_icon(
                        cx,
                        icon,
                        if highlighted {
                            cx.theme().accent
                        } else {
                            cx.theme().muted
                        },
                    );
                }
                control.bg(if highlighted {
                    cx.theme().highlight_bg
                } else {
                    rail_background(cx)
                });
            }
        });
        let ui = self.clone();
        let visible = more.downgrade_typed();
        more.on_focus(move |cx, focused| {
            if let Some(control) = visible.upgrade() {
                let highlighted = focused || hovering_more.get();
                if let Some(icon) = &more_icon {
                    tint_rail_icon(
                        cx,
                        icon,
                        if highlighted {
                            cx.theme().accent
                        } else {
                            cx.theme().muted
                        },
                    );
                }
                control.bg(if highlighted {
                    cx.theme().highlight_bg
                } else {
                    rail_background(cx)
                });
            }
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

    pub(super) fn rail_image_opacity(&self) -> f32 {
        if self.space_picker_is_open() {
            1.0
        } else {
            self.inline_image_opacity()
        }
    }

    pub(super) fn sync_rail_icon_opacity(&self, opacity: f32) {
        let opacity = if self.space_picker_is_open() {
            1.0
        } else {
            opacity
        };
        for picture in &self.space_navigation.borrow().rail_icons {
            picture.opacity(opacity);
        }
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

#[cfg(test)]
mod tile_tests {
    use opentui::native::{Control, ImageProtocol, Pump};
    use opentui::testing::TestApp;

    use super::*;

    fn terminal_app() -> TestApp {
        let app = TestApp::with_options(120, 36, appearance::options());
        app.session().setup_terminal(Default::default()).unwrap();
        let mut now = 0;
        for _ in 0..4096 {
            match app.session().pump(now, 1).unwrap() {
                Pump::Idle | Pump::Closed => break,
                Pump::Again => {},
                Pump::WaitUntil(deadline) => now = deadline,
                Pump::OutputPending => {
                    let mut bytes = [0; 4096];
                    let ticket = app.session().read_output(&mut bytes).unwrap().unwrap();
                    app.session().complete_output(ticket, true).unwrap();
                },
            }
        }
        app
    }

    #[test]
    fn rail_tiles_center_content_and_local_icons_follow_theme_focus_and_modal_visibility() {
        let app = terminal_app();
        let ui = ClientUi::build(&app, "@you:test", None, true);
        ui.receive(&app, BackendEvent::Snapshot(Snapshot::default()));
        ui.composer.focus();
        app.type_text("Keep this draft");
        app.render();
        assert!(ui.space_navigation.borrow().rail_icons.is_empty());
        assert!(app.render().text().contains("HM"));
        app.session()
            .control(Control::CapabilityResponse(b"\x1b_Gi=31337;OK\x1b\\"))
            .unwrap();
        ui.refresh_space_navigation(&app);
        app.render();
        assert_eq!(ui.space_navigation.borrow().rail_icons.len(), 3);
        let home = ui.space_navigation.borrow().rail_controls[0].1.clone();
        let rect = home.rect();
        assert_eq!((rect.width, rect.height), (6.0, 3.0));
        let slot = home.children()[0].rect();
        assert_eq!((slot.screen_x, slot.width), (rect.screen_x + 1.0, 4.0));
        assert_eq!(rail_background(&app).intent(), opentui::style::Intent::Default);
        let count_icon_cells = || {
            for picture in &ui.space_navigation.borrow().rail_icons {
                picture.protocol(ImageProtocol::Blocks);
            }
            let frame = app.render();
            (rect.screen_y as u32..(rect.screen_y + 3.0) as u32)
                .flat_map(|y| {
                    (rect.screen_x as u32..(rect.screen_x + 6.0) as u32).map(move |x| (x, y))
                })
                .filter(|(x, y)| {
                    frame.cell(*x, *y).is_some_and(|cell| {
                        cell.symbol != " " && cell.symbol != "•" && cell.symbol != "›"
                    })
                })
                .count()
        };
        assert!(count_icon_cells() > 2, "local icon must paint real pixels");
        home.focus();
        let frame = app.render();
        assert_eq!(
            frame.cell(rect.screen_x as u32, rect.screen_y as u32).unwrap().bg,
            app.theme().highlight_bg
        );
        ui.open_dialog(&app, Dialog::Help);
        ui.modal.visible(false);
        ui.backdrop.visible(false);
        assert_eq!(count_icon_cells(), 0, "local icons must not leak through dialogs");
        ui.modal.visible(true);
        ui.backdrop.visible(true);
        ui.close_dialog(&app);
        assert!(count_icon_cells() > 2);
        ui.open_space_picker(&app);
        assert_eq!(ui.rail_image_opacity(), 1.0);
        assert!(count_icon_cells() > 2, "rail icons remain visible beside the Space picker");
        ui.close_dialog(&app);
        app.set_theme(Theme::light());
        ui.refresh_space_navigation(&app);
        assert_eq!(ui.space_navigation.borrow().theme, Some(Theme::light()));
        assert!(count_icon_cells() > 2);
        let direct = ui.space_navigation.borrow().rail_controls[1].1.clone();
        let target = direct.rect();
        app.click(target.screen_x as u16 + 4, target.screen_y as u16 + 2);
        assert_eq!(ui.current_navigation_scope(), sidebar::Scope::Direct);
        assert_eq!(ui.composer.text(), "Keep this draft");
    }

    #[test]
    fn terminal_palette_refresh_retints_icon_pixels_and_preserves_focus_and_draft() {
        use opentui::input::{Event, OscColor};
        use opentui::style::Intent;

        fn report_palette(app: &TestApp, accent: Color, cursor: Color) {
            app.refresh_palette();
            for index in 0..16 {
                app.event(Event::Color(OscColor::Palette(
                    index,
                    if index == 6 {
                        accent
                    } else {
                        Color::indexed(index)
                    },
                )));
            }
            app.event(Event::Color(OscColor::Foreground(Color::rgb(220, 220, 220))));
            app.event(Event::Color(OscColor::Background(Color::rgb(20, 20, 20))));
            app.event(Event::Color(OscColor::Cursor(cursor)));
        }

        fn icon_ink(app: &TestApp, ui: &ClientUi, red: bool) -> usize {
            for picture in &ui.space_navigation.borrow().rail_icons {
                picture.protocol(ImageProtocol::Blocks);
            }
            let frame = app.render();
            let rect = ui.space_navigation.borrow().rail_controls[0].1.children()[0].rect();
            (rect.screen_y as u32..(rect.screen_y + f64::from(rect.height)) as u32)
                .flat_map(|y| {
                    (rect.screen_x as u32..(rect.screen_x + f64::from(rect.width)) as u32)
                        .map(move |x| (x, y))
                })
                .filter(|(x, y)| {
                    frame.cell(*x, *y).is_some_and(|cell| {
                        let color = cell.fg;
                        if red {
                            color.r > color.b.saturating_add(30)
                        } else {
                            color.b > color.r.saturating_add(30)
                        }
                    })
                })
                .count()
        }

        let app = terminal_app();
        let ui = ClientUi::build(&app, "@you:test", None, true);
        ui.receive(&app, BackendEvent::Snapshot(Snapshot::default()));
        app.session()
            .control(Control::CapabilityResponse(b"\x1b_Gi=31337;OK\x1b\\"))
            .unwrap();
        ui.refresh_space_navigation(&app);
        ui.composer.focus();
        app.type_text("Keep the current draft");
        report_palette(&app, Color::rgb(240, 30, 30), Color::rgb(220, 220, 220));
        assert!(icon_ink(&app, &ui, true) > 0, "icon pixels must use reported red");
        assert_eq!(icon_ink(&app, &ui, false), 0);
        assert!(ui.composer.is_focused());
        let frame = app.render();
        let rect = ui.composer_frame.rect();
        assert_eq!(
            frame
                .cell(rect.screen_x as u32, rect.screen_y as u32 + 1)
                .unwrap()
                .fg
                .intent(),
            Intent::Indexed(6),
            "focused borders must keep terminal palette intent rather than fixed RGB",
        );
        ui.space_navigation.borrow().rail_controls[0].1.focus();
        report_palette(&app, Color::rgb(30, 30, 240), Color::rgb(220, 220, 220));
        assert!(icon_ink(&app, &ui, false) > 0, "same live icon must follow reported blue");
        assert_eq!(icon_ink(&app, &ui, true), 0);
        assert!(ui.space_navigation.borrow().rail_controls[0].1.is_focused());
        assert_eq!(ui.composer.text(), "Keep the current draft");
        assert_eq!(app.theme().accent.intent(), Intent::Indexed(6));
        let cursor_accent = Color::rgb(240, 30, 30);
        report_palette(&app, Color::rgb(30, 30, 240), cursor_accent);
        assert_eq!(app.theme().accent, Color::CYAN);
        assert_eq!(icon_ink(&app, &ui, true), 0, "cursor color must not retint accent pixels");
        assert!(icon_ink(&app, &ui, false) > 0, "icon must retain terminal cyan-slot pixels");
        assert!(ui.space_navigation.borrow().rail_controls[0].1.is_focused());
        assert_eq!(ui.composer.text(), "Keep the current draft");

        assert_eq!(
            appearance::color_snapshot(&app, Color::hex(0x123456)),
            Color::hex(0x123456),
            "explicit RGB appearances must not be replaced by the terminal palette",
        );
    }
}
