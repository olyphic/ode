//! Scope-aware room discovery and a separate Space switcher share compact quick input.
use super::*;

#[derive(Default, PartialEq, Eq)]
enum Mode {
    #[default]
    Rooms,
    Spaces,
}

#[derive(Default)]
pub(super) struct State {
    mode: Mode,
    all_rooms: bool,
    query: String,
    selected: Option<String>,
    pub(super) origin: Option<message_interaction::Target>,
    pub(super) entries: Vec<String>,
}

impl State {
    pub(super) fn all_rooms(&self) -> bool {
        self.all_rooms
    }
    pub(super) fn is_spaces(&self) -> bool {
        self.mode == Mode::Spaces
    }
}

const HOME: &str = "scope:home";
const DIRECT: &str = "scope:direct";
const ALL: &str = "browse:all";
fn group(id: &str) -> bool {
    id.starts_with("group:")
}

fn destination_label(rooms: &[RoomItem], room: &RoomItem) -> String {
    if room.kind == RoomKind::Direct {
        return "Direct messages".into();
    }
    sidebar::containing_space(rooms, &room.id)
        .and_then(|id| rooms.iter().find(|candidate| candidate.id == id))
        .map_or_else(|| "Home".into(), |space| space.name.clone())
}

impl ClientUi {
    pub(super) fn room_picker_all_rooms(&self) -> bool {
        self.room_picker.borrow().all_rooms
    }

    pub(super) fn space_picker_is_open(&self) -> bool {
        self.model.borrow().dialog == Some(Dialog::RoomPicker) &&
            self.room_picker.borrow().mode == Mode::Spaces
    }

    pub(super) fn bind_room_picker(&self) {
        let ui = self.clone();
        self.modal_list.on_change(move |cx, _, _| {
            if ui.model.borrow().dialog == Some(Dialog::RoomPicker) {
                ui.refresh_picker_prompt(cx);
            }
        });
    }

    pub(super) fn open_room_picker(&self, app: &App) {
        *self.room_picker.borrow_mut() = State {
            origin: self.invoking_message_target(app),
            ..Default::default()
        };
        self.open_dialog(app, Dialog::RoomPicker);
    }

    pub(super) fn open_space_picker(&self, app: &App) {
        let selected = Some(match self.current_navigation_scope() {
            sidebar::Scope::Home => HOME.into(),
            sidebar::Scope::Direct => DIRECT.into(),
            sidebar::Scope::Space(id) => id,
        });
        *self.room_picker.borrow_mut() = State {
            mode: Mode::Spaces,
            selected,
            origin: self.invoking_message_target(app),
            ..Default::default()
        };
        self.open_dialog(app, Dialog::RoomPicker);
    }

    fn picker_scope_name(&self) -> String {
        match self.current_navigation_scope() {
            sidebar::Scope::Home => "Home".into(),
            sidebar::Scope::Direct => "Direct messages".into(),
            sidebar::Scope::Space(id) => {
                self.model
                    .borrow()
                    .snapshot
                    .rooms
                    .iter()
                    .find(|room| room.id == id)
                    .map_or_else(|| "Space".into(), |room| room.name.clone())
            },
        }
    }

    pub(super) fn render_room_picker(&self, app: &App) {
        let query = self.modal_input.value();
        let needle = query.trim().to_lowercase();
        let scope = self.current_navigation_scope();
        let pinned = self.pinned_space_ids();
        let recent = self.recent_room_ids();
        let (spaces, all_rooms, previous) = {
            let picker = self.room_picker.borrow();
            let previous = (picker.query == query)
                .then(|| {
                    picker
                        .entries
                        .get(self.modal_list.selected())
                        .cloned()
                        .or_else(|| picker.selected.clone())
                })
                .flatten();
            (picker.mode == Mode::Spaces, picker.all_rooms, previous)
        };
        let mut entries = Vec::new();
        let mut labels = Vec::new();
        let mut push = |id: String, label: String| {
            entries.push(id);
            labels.push(label);
        };
        let model = self.model.borrow();
        let rooms = &model.snapshot.rooms;
        if spaces {
            self.modal_title.set_text("Spaces");
            self.modal_input.placeholder("Switch Space… · Ctrl+Enter pins");
            for (id, name) in [(HOME, "Home"), (DIRECT, "Direct messages")] {
                if name.to_lowercase().contains(&needle) {
                    push(id.into(), name.into());
                }
            }
            let mut ids = sidebar::space_ids(rooms);
            ids.sort_by_key(|id| pinned.iter().position(|pin| pin == id).unwrap_or(usize::MAX));
            for id in ids {
                let Some(room) = rooms.iter().find(|room| room.id == id) else {
                    continue;
                };
                if room.name.to_lowercase().contains(&needle) || id.to_lowercase().contains(&needle)
                {
                    let active = scope == sidebar::Scope::Space(id.clone());
                    push(
                        id.clone(),
                        quick_picker_ui::option_label(
                            &format!(
                                "{}{}",
                                if pinned.contains(&id) { "★ " } else { "" },
                                room.name
                            ),
                            active.then_some("Current"),
                            app.size().0,
                        ),
                    );
                }
            }
        } else {
            let name = self.picker_scope_name();
            self.modal_title.set_text(if all_rooms {
                "All rooms".into()
            } else {
                format!("Rooms · {name}")
            });
            self.modal_input.placeholder("Find a room… · searches all Spaces");
            let in_scope: HashSet<_> = match &scope {
                sidebar::Scope::Home => {
                    rooms
                        .iter()
                        .filter(|r| !matches!(r.kind, RoomKind::Space | RoomKind::Invite))
                        .map(|r| r.id.clone())
                        .collect()
                },
                sidebar::Scope::Direct => {
                    rooms
                        .iter()
                        .filter(|r| r.kind == RoomKind::Direct)
                        .map(|r| r.id.clone())
                        .collect()
                },
                sidebar::Scope::Space(_) => {
                    sidebar::scoped_rows(rooms, &HashSet::new(), "", &scope, &recent)
                        .into_iter()
                        .filter_map(|row| {
                            if let SidebarTarget::Room(id) = row.target {
                                Some(id)
                            } else {
                                None
                            }
                        })
                        .collect()
                },
            };
            let mut seen = HashSet::new();
            let mut candidates: Vec<_> = rooms
                .iter()
                .filter(|room| seen.insert(room.id.as_str()))
                .filter(|room| !matches!(room.kind, RoomKind::Space | RoomKind::Invite))
                .filter(|room| {
                    room.name.to_lowercase().contains(&needle) ||
                        room.id.to_lowercase().contains(&needle)
                })
                .collect();
            candidates.sort_by_cached_key(|room| {
                (
                    !room.favorite,
                    recent.iter().position(|id| id == &room.id).unwrap_or(usize::MAX),
                    room.name.to_lowercase(),
                    room.id.clone(),
                )
            });
            candidates.dedup_by(|a, b| a.id == b.id);
            let primary: Vec<_> = candidates
                .iter()
                .copied()
                .filter(|room| in_scope.contains(&room.id))
                .filter(|room| {
                    !needle.is_empty() ||
                        all_rooms ||
                        scope != sidebar::Scope::Home ||
                        room.favorite ||
                        room.unread > 0 ||
                        recent.contains(&room.id) ||
                        model.view.as_ref().is_some_and(|view| view.room == room.id)
                })
                .collect();
            let secondary: Vec<_> = candidates
                .iter()
                .copied()
                .filter(|room| !in_scope.contains(&room.id))
                .collect();
            if !primary.is_empty() && (!secondary.is_empty() && (!needle.is_empty() || all_rooms)) {
                push("group:current".into(), format!("── {name} ──"));
            }
            for room in primary {
                push(
                    room.id.clone(),
                    quick_picker_ui::option_label(
                        &room.name,
                        (scope == sidebar::Scope::Home)
                            .then(|| destination_label(rooms, room))
                            .as_deref(),
                        app.size().0,
                    ),
                );
            }
            if (!needle.is_empty() || all_rooms) && !secondary.is_empty() {
                push("group:other".into(), "── Other Spaces ──".into());
                for room in secondary {
                    let parent = destination_label(rooms, room);
                    push(
                        room.id.clone(),
                        quick_picker_ui::option_label(&room.name, Some(&parent), app.size().0),
                    );
                }
            }
            if needle.is_empty() && !all_rooms {
                push(ALL.into(), "Browse all rooms…".into());
            }
        }
        drop(model);
        let selected = previous
            .as_ref()
            .and_then(|id| entries.iter().position(|candidate| candidate == id))
            .or_else(|| entries.iter().position(|id| !group(id)))
            .unwrap_or(0);
        {
            let mut picker = self.room_picker.borrow_mut();
            picker.query = query;
            picker.selected = entries.get(selected).cloned();
            picker.entries = entries;
        }
        self.modal_list.options(labels).select(selected);
        self.refresh_picker_prompt(app);
        self.finish_quick_picker(
            app,
            if spaces {
                "No matching Spaces"
            } else {
                "No matching rooms"
            },
        );
    }

    fn refresh_picker_prompt(&self, app: &App) {
        let picker = self.room_picker.borrow();
        let selected = picker.entries.get(self.modal_list.selected());
        let pinnable =
            picker.mode == Mode::Spaces && selected.is_some_and(|id| id.starts_with('!'));
        self.quick_prompt.set_text(if pinnable {
            if self.pinned_space_ids().iter().any(|id| Some(id) == selected) {
                "★"
            } else {
                "☆"
            }
        } else if picker.all_rooms {
            "‹"
        } else {
            "#"
        });
        self.quick_prompt.focusable(pinnable || picker.all_rooms).mouse_pointer(
            if pinnable || picker.all_rooms {
                MousePointer::POINTER
            } else {
                MousePointer::DEFAULT
            },
        );
        components::restyle_compact_action(app, &self.quick_prompt);
        let mut controls = self.dialog_controls.borrow_mut();
        controls.retain(|control| control.id() != self.quick_prompt.id());
        if pinnable || picker.all_rooms {
            controls.insert(0, self.quick_prompt.as_any());
        }
    }

    pub(super) fn activate_picker_prompt(&self, app: &App) {
        let (spaces, id) = {
            let p = self.room_picker.borrow();
            (p.mode == Mode::Spaces, p.entries.get(self.modal_list.selected()).cloned())
        };
        if spaces {
            if let Some(id) = id.filter(|id| id.starts_with('!')) {
                self.toggle_space_pin(app, &id);
                self.render_room_picker(app);
            }
        } else {
            self.room_picker.borrow_mut().all_rooms = false;
            self.render_room_picker(app);
        }
        self.modal_input.focus();
    }

    pub(super) fn submit_room_picker(&self, app: &App) {
        let (spaces, id) = {
            let p = self.room_picker.borrow();
            (p.mode == Mode::Spaces, p.entries.get(self.modal_list.selected()).cloned())
        };
        let Some(id) = id else {
            return;
        };
        if group(&id) {
            return;
        }
        if id == ALL {
            self.room_picker.borrow_mut().all_rooms = true;
            self.render_room_picker(app);
            self.modal_input.focus();
        } else if spaces {
            let scope = match id.as_str() {
                HOME => sidebar::Scope::Home,
                DIRECT => sidebar::Scope::Direct,
                _ if self
                    .model
                    .borrow()
                    .snapshot
                    .rooms
                    .iter()
                    .any(|r| r.id == id && r.kind == RoomKind::Space) =>
                {
                    sidebar::Scope::Space(id)
                },
                _ => {
                    self.render_room_picker(app);
                    return;
                },
            };
            self.close_dialog(app);
            self.choose_navigation_scope(app, scope);
        } else if self
            .model
            .borrow()
            .snapshot
            .rooms
            .iter()
            .any(|r| r.id == id && !matches!(r.kind, RoomKind::Space | RoomKind::Invite))
        {
            self.close_dialog(app);
            self.prepare_scope_for_room(app, &id);
            self.execute_action(app, Action::Room(id));
            self.composer.focus();
        } else {
            self.render_room_picker(app);
        }
    }

    pub(super) fn handle_room_picker_key(&self, app: &App, key: &KeyEvent) -> bool {
        if self.model.borrow().dialog != Some(Dialog::RoomPicker) {
            return false;
        }
        let selected = self.navigation_action_with_argument(
            app,
            key,
            "room_picker.controls",
            "room_picker",
            super::keyboard_ui::navigation_defaults("room_picker.controls"),
        );
        let operation = selected.as_ref().map(|(operation, _)| *operation);
        if operation == Some("space.pin.toggle") && self.room_picker.borrow().mode == Mode::Spaces {
            self.activate_picker_prompt(app);
            return true;
        }
        if (operation == Some("picker.back")) && self.room_picker.borrow().all_rooms {
            self.room_picker.borrow_mut().all_rooms = false;
            self.render_room_picker(app);
            self.modal_input.focus();
            return true;
        }
        if operation == Some("selection.next") || operation == Some("selection.previous") {
            let picker = self.room_picker.borrow();
            let current = self.modal_list.selected();
            let amount = match &selected.as_ref().unwrap().1 {
                super::super::keyboard::Argument::Integer(amount) => *amount as usize,
                _ => 1,
            };
            let down = operation == Some("selection.next");
            // Count actionable items, excluding structural group headings, then
            // notify the native widget once at the final selected row.
            let mut destination = current;
            if down {
                for (step, index) in picker
                    .entries
                    .iter()
                    .enumerate()
                    .filter(|(index, id)| *index > current && !group(id))
                    .map(|(index, _)| index)
                    .enumerate()
                {
                    destination = index;
                    if step + 1 >= amount {
                        break;
                    }
                }
            } else {
                for (step, index) in picker
                    .entries
                    .iter()
                    .enumerate()
                    .rev()
                    .filter(|(index, id)| *index < current && !group(id))
                    .map(|(index, _)| index)
                    .enumerate()
                {
                    destination = index;
                    if step + 1 >= amount {
                        break;
                    }
                }
            }
            drop(picker);
            if destination != current {
                super::super::keyboard_surfaces::perform_select_navigation(
                    &self.modal_list,
                    if down {
                        SelectAction::MoveDown
                    } else {
                        SelectAction::MoveUp
                    },
                    &super::super::keyboard::Argument::Integer(destination.abs_diff(current) as i64),
                );
            }
            return true;
        }
        false
    }
}
