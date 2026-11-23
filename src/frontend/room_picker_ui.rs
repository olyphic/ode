//! A separate room/Space destination picker; command search contains actions only.
use super::*;

#[derive(Default)]
struct Level {
    space: Option<String>,
    query: String,
    selected: Option<String>,
}

#[derive(Default)]
pub(super) struct State {
    levels: Vec<Level>,
    pub(super) origin: Option<message_interaction::Target>,
    pub(super) entries: Vec<String>,
}

impl ClientUi {
    pub(super) fn open_room_picker(&self, app: &App) {
        *self.room_picker.borrow_mut() = State {
            levels: vec![Level::default()],
            entries: Vec::new(),
            origin: self.invoking_message_target(app),
        };
        self.open_dialog(app, Dialog::RoomPicker);
    }

    pub(super) fn render_room_picker(&self, app: &App) {
        let query = self.modal_input.value();
        let mut picker = self.room_picker.borrow_mut();
        if picker.levels.is_empty() {
            picker.levels.push(Level::default());
        }
        let selected = picker.entries.get(self.modal_list.selected()).cloned();
        let nested = picker.levels.len() > 1;
        let level = picker.levels.last_mut().unwrap();
        let previous = if level.query == query {
            selected.or_else(|| level.selected.clone())
        } else {
            None
        };
        level.query = query.clone();
        let model = self.model.borrow();
        let space = level
            .space
            .as_ref()
            .and_then(|id| model.snapshot.rooms.iter().find(|room| &room.id == id));
        self.modal_title.set_text(
            space
                .map_or_else(|| "Rooms and Spaces".into(), |room| format!("Space · {}", room.name)),
        );
        self.quick_prompt.set_text(if nested { "‹" } else { "#" });
        self.quick_prompt.focusable(nested);
        self.quick_prompt.mouse_pointer(if nested {
            MousePointer::POINTER
        } else {
            MousePointer::DEFAULT
        });
        let missing_space = level.space.is_some() && space.is_none();
        let needle = query.trim().to_lowercase();
        let rooms: Vec<_> = model
            .snapshot
            .rooms
            .iter()
            .filter(|room| {
                !missing_space &&
                    space.is_none_or(|space| space.space_children.contains(&room.id)) &&
                    (room.name.to_lowercase().contains(&needle) ||
                        room.id.to_lowercase().contains(&needle))
            })
            .collect();
        let index = previous
            .as_ref()
            .and_then(|id| rooms.iter().position(|room| &room.id == id))
            .unwrap_or(0);
        picker.entries = rooms.iter().map(|room| room.id.clone()).collect();
        self.modal_list
            .options(rooms.iter().map(|room| {
                (
                    quick_picker_ui::option_label(
                        &room.name,
                        (room.kind == RoomKind::Space).then_some("›"),
                        app.size().0,
                    ),
                    String::new(),
                )
            }))
            .select(index);
        if rooms.is_empty() {
            self.modal_title.set_text("No matching rooms or Spaces");
        }
        self.finish_quick_picker(app, "No matching rooms or Spaces");
    }

    pub(super) fn submit_room_picker(&self, app: &App) {
        let id = self.room_picker.borrow().entries.get(self.modal_list.selected()).cloned();
        let Some(id) = id else {
            return;
        };
        let kind = self
            .model
            .borrow()
            .snapshot
            .rooms
            .iter()
            .find(|room| room.id == id)
            .map(|room| room.kind);
        let Some(kind) = kind else {
            self.render_room_picker(app);
            return;
        };
        let is_space = kind == RoomKind::Space;
        if is_space {
            let mut picker = self.room_picker.borrow_mut();
            if picker.levels.iter().any(|level| level.space.as_ref() == Some(&id)) {
                return;
            }
            let level = picker.levels.last_mut().unwrap();
            level.query = self.modal_input.value();
            level.selected = Some(id.clone());
            picker.levels.push(Level { space: Some(id), ..Default::default() });
            picker.entries.clear();
            drop(picker);
            self.modal_input.set_value("");
            self.render_room_picker(app);
            self.modal_input.focus();
        } else {
            self.close_dialog(app);
            self.execute_action(app, Action::Room(id));
        }
    }

    pub(super) fn handle_room_picker_key(&self, app: &App, key: &KeyEvent) -> bool {
        if self.model.borrow().dialog != Some(Dialog::RoomPicker) {
            return false;
        }
        if (key.matches("escape") || key.matches("alt+left")) &&
            self.room_picker.borrow().levels.len() > 1
        {
            let mut picker = self.room_picker.borrow_mut();
            picker.levels.pop();
            let query = picker.levels.last().unwrap().query.clone();
            picker.entries.clear();
            drop(picker);
            self.modal_input.set_value(query);
            self.render_room_picker(app);
            self.modal_input.focus();
            return true;
        }
        false
    }
}
