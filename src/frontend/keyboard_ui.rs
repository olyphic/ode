//! Focus directions and local motions share ownership rules before native editor defaults.
use super::*;

#[derive(Default)]
pub(super) struct State {
    chat_focus: Option<WeakWidget>,
    chat_message: Option<message_interaction::Target>,
    chat_view: Option<ViewKey>,
    top_prefix: Option<WeakWidget>,
    pub(super) links: Option<(message_interaction::Target, Vec<String>)>,
}

impl ClientUi {
    pub(super) fn bind_keyboard_editing(&self) {
        self.composer
            .bind("ctrl+z", EditorAction::Undo)
            .bind("ctrl+shift+z", EditorAction::Redo);
        for input in [
            &self.room_filter,
            &self.search,
            &self.modal_input,
            &self.read_by_filter,
        ] {
            input
                .bind("ctrl+z", EditorAction::Undo)
                .bind("ctrl+shift+z", EditorAction::Redo);
        }
        for control in [
            self.rooms.as_any(),
            self.modal_list.as_any(),
            self.finder_results.as_any(),
            self.details_body.as_any(),
            self.modal_body.as_any(),
        ] {
            let ui = self.clone();
            control.on_focus(move |_, focused| {
                if !focused {
                    ui.keyboard.borrow_mut().top_prefix = None;
                }
            });
        }
    }

    fn within(&self, app: &App, root: &impl Widget) -> bool {
        let mut current = app.focused();
        while let Some(control) = current {
            if control.id() == root.id() {
                return true;
            }
            current = control.parent();
        }
        false
    }

    fn remember_chat_focus(&self, app: &App) {
        let mut state = self.keyboard.borrow_mut();
        state.chat_focus = app.focused().map(|focus| focus.downgrade());
        state.chat_message = self.invoking_message_target(app);
        state.chat_view = self.model.borrow().view.clone();
    }

    fn restore_chat_focus(&self, app: &App) {
        let (focus, target, view) = {
            let state = self.keyboard.borrow();
            (state.chat_focus.clone(), state.chat_message.clone(), state.chat_view.clone())
        };
        if view == self.model.borrow().view {
            if let Some(focus) = focus.and_then(|focus| focus.upgrade()) &&
                focus.is_shown() &&
                focus.is_focusable() &&
                dialog::is_attached(app, &focus)
            {
                focus.focus();
                return;
            }
            if let Some(target) = target &&
                self.focus_message_target(app, &target)
            {
                return;
            }
        }
        self.composer.focus();
    }

    pub(super) fn focus_pane(&self, app: &App, direction: &Action) {
        if self.model.borrow().dialog.is_some() {
            return;
        }
        if self.details_focused(app) {
            if *direction == Action::PaneLeft {
                self.leave_details(app);
            }
            return;
        }
        let sidebar = self.within(app, &self.sidebar) || self.within(app, &self.space_rail);
        if sidebar {
            if *direction == Action::PaneRight {
                self.restore_chat_focus(app);
            }
            return;
        }
        let composer = self.within(app, &self.composer_frame);
        let message =
            self.invoking_message_target(app).is_some() || self.within(app, &self.timeline);
        if !composer && !message {
            return;
        }
        match direction {
            Action::PaneLeft if self.sidebar.is_shown() => {
                self.remember_chat_focus(app);
                self.rooms.focus();
            },
            Action::PaneRight if self.details.is_shown() => {
                self.remember_chat_focus(app);
                self.focus_details(app);
            },
            Action::PaneUp if composer => {
                let selected = self.selected_message_target();
                if let Some(target) = selected &&
                    self.focus_message_target(app, &target)
                {
                    return;
                }
                self.focus_messages(app);
            },
            Action::PaneDown if message => {
                self.composer.focus();
            },
            _ => {},
        }
    }

    pub(super) fn handle_keyboard_key(&self, app: &mut Cx<'_>, key: &KeyEvent) -> bool {
        if key.kind == opentui::input::KeyEventKind::Release {
            return false;
        }
        if !key.matches("g") {
            self.keyboard.borrow_mut().top_prefix = None;
        }
        if key.matches("ctrl+c") {
            let mut text = app.selected_text().unwrap_or_default();
            if self.composer.is_focused() {
                text = self.composer.selected_text();
            }
            for input in [
                &self.room_filter,
                &self.search,
                &self.modal_input,
                &self.read_by_filter,
            ] {
                if input.is_focused() {
                    text = input.selected_text();
                }
            }
            if !text.is_empty() {
                app.copy_to_clipboard(&text);
            }
            return true;
        }
        // Legacy Ctrl+J arrives as linefeed. Outside editors it can move down; inside
        // a text editor it must remain the native newline/submit event.
        if key.matches("linefeed") &&
            self.model.borrow().dialog.is_none() &&
            !app.focused().is_some_and(|focus| focus.element().is_editor())
        {
            self.focus_pane(app, &Action::PaneDown);
            return true;
        }
        if let Some(
            action @ (Action::PaneLeft | Action::PaneDown | Action::PaneUp | Action::PaneRight),
        ) = commands::shortcut_action(key) &&
            self.model.borrow().dialog.is_none()
        {
            self.focus_pane(app, &action);
            return true;
        }
        // A text field owns deletion/editing, except Help's documented half-page shortcut.
        if app.focused().is_some_and(|focus| focus.element().is_editor()) {
            return false;
        }
        let half = key.matches("ctrl+u") || key.matches("ctrl+d");
        let first = if key.matches("g") {
            let focused = app.focused();
            let previous = self
                .keyboard
                .borrow_mut()
                .top_prefix
                .take()
                .and_then(|focus| focus.upgrade());
            let second = previous
                .as_ref()
                .zip(focused.as_ref())
                .is_some_and(|(a, b)| a.id() == b.id());
            if !second {
                self.keyboard.borrow_mut().top_prefix = focused.map(|focus| focus.downgrade());
            }
            second
        } else {
            false
        };
        let last = key.matches("shift+g");
        let list = if self.rooms.is_focused() {
            Some(self.rooms.as_any())
        } else if self.modal_list.is_focused() {
            Some(self.modal_list.as_any())
        } else if self.finder_results.is_focused() {
            Some(self.finder_results.as_any())
        } else {
            None
        };
        if let Some(list) = list {
            if half || first || last {
                let action = if first {
                    SelectAction::First
                } else if last {
                    SelectAction::Last
                } else if key.matches("ctrl+u") {
                    SelectAction::MoveUp
                } else {
                    SelectAction::MoveDown
                };
                let steps = if half {
                    (list.rect().height as usize / 2).max(1)
                } else {
                    1
                };
                for _ in 0..steps {
                    if self.rooms.is_focused() {
                        self.rooms.perform(app, action);
                    } else if self.modal_list.is_focused() {
                        self.modal_list.perform(action);
                    } else {
                        self.finder_results.perform(action);
                    }
                }
                return true;
            }
            return key.matches("g");
        }
        let paging = half || key.matches("pageup") || key.matches("pagedown");
        let details = self.details_body.is_focused() || (paging && self.details_focused(app));
        let modal = self.modal_body.is_focused() ||
            (paging &&
                matches!(
                    self.model.borrow().dialog,
                    Some(
                        Dialog::Help |
                            Dialog::MessageDetails |
                            Dialog::ReadBy |
                            Dialog::ReactionInfo
                    )
                ));
        if details || modal {
            let body = if details {
                &self.details_body
            } else {
                &self.modal_body
            };
            if key.matches("pageup") || key.matches("pagedown") {
                let distance = f64::from(body.rect().height).max(1.0);
                body.scroll_by(
                    0.0,
                    if key.matches("pageup") {
                        -distance
                    } else {
                        distance
                    },
                );
                return true;
            }
            if key.matches("j") || key.matches("down") || key.matches("k") || key.matches("up") {
                body.scroll_by(
                    0.0,
                    if key.matches("k") || key.matches("up") {
                        -1.0
                    } else {
                        1.0
                    },
                );
                return true;
            }
            if half {
                let distance = (f64::from(body.rect().height) / 2.0).max(1.0);
                body.scroll_by(
                    0.0,
                    if key.matches("ctrl+u") {
                        -distance
                    } else {
                        distance
                    },
                );
                return true;
            }
            if first || last {
                body.perform(if first {
                    ScrollAction::Top
                } else {
                    ScrollAction::Bottom
                });
                return true;
            }
            return key.matches("g");
        }
        false
    }
}

impl ClientUi {
    fn message_link_choices(&self, message: &MessageItem) -> Vec<String> {
        self.visible_message(message)
            .links
            .into_iter()
            .filter(|link| {
                url::Url::parse(link).is_ok_and(|url| matches!(url.scheme(), "http" | "https"))
            })
            .collect()
    }

    pub(super) fn open_message_links(
        &self,
        app: &App,
        target: &message_interaction::Target,
        message: &MessageItem,
    ) {
        let links = self.message_link_choices(message);
        if links.len() == 1 {
            let link = links[0].clone();
            std::thread::spawn(move || {
                let _ = open::that(link);
            });
        } else if !links.is_empty() {
            self.open_dialog(app, Dialog::Links);
            self.keyboard.borrow_mut().links = Some((target.clone(), links.clone()));
            self.modal_list.options(links).select(0).focus();
            self.responsive(app);
        }
    }

    pub(super) fn submit_message_link(&self, app: &App) {
        let selected = self.modal_list.selected();
        let choice = self.keyboard.borrow_mut().links.take();
        let Some((target, links)) = choice else {
            return;
        };
        let current = self
            .resolve_message_target(&target)
            .map(|(_, message)| self.message_link_choices(&message));
        self.close_dialog(app);
        if current.as_ref() != Some(&links) {
            self.set_status("That message's links changed. Open its links again.");
            return;
        }
        if let Some(link) = links.get(selected).cloned() {
            std::thread::spawn(move || {
                let _ = open::that(link);
            });
        }
    }
}
