//! Spatial focus and local keyboard navigation for the contextual right panel.
use super::*;

const MEMBERS_HINT: &str = "j/k scroll · Tab controls · Ctrl+H back · Esc close";
const READERS_HINT: &str = "j/k scroll · / filter · Tab controls · Ctrl+H back · Esc close";
const FILTER_HINT: &str = "Type to filter · ↓ readers · Tab controls · Ctrl+H back";
const CONTROL_HINT: &str = "Enter activate · Tab controls · Ctrl+H back · Esc close";

#[derive(Default)]
pub(super) struct State {
    return_focus: Option<WeakWidget>,
    return_message: Option<message_interaction::Target>,
    pub(super) hint: Option<&'static str>,
}

impl ClientUi {
    pub(super) fn toggle_context_panel(&self, app: &App) {
        if self.finder.borrow().shown {
            self.close_message_find(app);
            return;
        }
        let opening = !self.model.borrow().details_open;
        let page = self.message_details.borrow().page;
        if !opening && page != message_details_ui::Page::Members {
            self.close_context_surface(app);
            return;
        }
        if opening && app.size().0 < 100 {
            if matches!(
                page,
                message_details_ui::Page::Readers | message_details_ui::Page::Reactions
            ) {
                let target = self.model.borrow().read_by_target.clone();
                if let Some(target) = target {
                    self.mount_participant_page(app, target);
                }
                return;
            }
            if page == message_details_ui::Page::Message {
                let target = self.message_details.borrow().target.clone();
                if let Some(target) = target {
                    self.inspect_message(app, target);
                }
                return;
            }
        }
        if opening && self.message_details.borrow().target.is_some() {
            self.message_details.borrow_mut().shown = true;
        }
        if !opening && self.details_focused(app) {
            if self.model.borrow().read_by_in_panel {
                let saved = self.read_by_return_focus.borrow().clone();
                let mut parent = saved.as_ref().and_then(WeakWidget::upgrade);
                let mut came_from_panel = false;
                while let Some(control) = parent {
                    if control.id() == self.details.id() {
                        came_from_panel = true;
                        break;
                    }
                    parent = control.parent();
                }
                // Readers opened from Message retains that panel's conversation invoker.
                if !came_from_panel {
                    let mut state = self.details_focus.borrow_mut();
                    state.return_focus = saved;
                    state.return_message = self.model.borrow().read_by_target.clone();
                }
            }
            self.leave_details(app);
        }
        {
            let mut model = self.model.borrow_mut();
            model.details_open = opening;
        }
        self.responsive(app);
        if opening {
            self.render_details(app);
        }
    }

    pub(super) fn details_focused(&self, app: &App) -> bool {
        if !self.details.is_shown() {
            return false;
        }
        let mut control = app.focused();
        while let Some(current) = control {
            if current.id() == self.details.id() {
                return true;
            }
            control = current.parent();
        }
        false
    }

    pub(super) fn bind_details_control(&self, control: &impl Widget) {
        let ui = self.clone();
        control.on_focus(move |cx, _| ui.refresh_details_focus(cx));
    }

    pub(super) fn bind_details_focus(&self) {
        self.details_body.focusable(true);
        self.bind_details_control(&self.details_body);
        self.bind_details_control(&self.read_by_filter);
        self.bind_details_control(&self.read_by_close);
        let ui = self.clone();
        self.read_by_close.on_mouse(move |cx, event| {
            if event.kind == MouseEventKind::Down(MouseButton::Left) && !ui.details_focused(cx) {
                let mut state = ui.details_focus.borrow_mut();
                state.return_focus = cx.focused().map(|control| control.downgrade());
                state.return_message = ui.focused_message_target(cx);
            }
        });
    }

    pub(super) fn focus_details(&self, app: &App) {
        if !self.details.is_shown() || self.rooms.is_focused() || self.room_filter.is_focused() {
            self.composer.focus();
            return;
        }
        if self.details_focused(app) {
            return;
        }
        {
            let mut state = self.details_focus.borrow_mut();
            state.return_focus = app.focused().map(|control| control.downgrade());
            state.return_message = self.focused_message_target(app);
        }
        if self.finder.borrow().shown {
            self.search.focus();
        } else if self.model.borrow().read_by_in_panel {
            self.read_by_filter.focus();
        } else {
            self.details_body.focus();
        }
        self.refresh_details_focus(app);
    }

    pub(super) fn leave_details(&self, app: &App) {
        let (saved, message) = {
            let mut state = self.details_focus.borrow_mut();
            (state.return_focus.take(), state.return_message.take())
        };
        if let Some(saved) = saved.and_then(|saved| saved.upgrade()) &&
            saved.is_shown() &&
            saved.is_focusable() &&
            dialog::is_attached(app, &saved)
        {
            saved.focus();
        } else if let Some(message) = message &&
            self.focus_message_target(app, &message)
        {
            // A live timeline rebuild can replace the original focused widget.
        } else {
            self.composer.focus();
        }
        self.refresh_details_focus(app);
        if self.focused_message_target(app).is_some() {
            self.refresh_message_hint();
        }
    }

    pub(super) fn refresh_details_focus(&self, app: &App) {
        if !self.details.is_shown() && self.details_focus.borrow().hint.is_some() {
            let mut control = app.focused();
            while let Some(current) = control {
                if current.id() == self.details.id() {
                    self.leave_details(app);
                    return;
                }
                control = current.parent();
            }
        }
        let focused = self.details_focused(app) && self.model.borrow().dialog.is_none();
        self.details.border_color(if focused {
            app.theme().accent
        } else {
            app.theme().border
        });
        let hint = focused.then(|| {
            if self.read_by_filter.is_focused() {
                FILTER_HINT
            } else if !self.details_body.is_focused() {
                CONTROL_HINT
            } else if self.model.borrow().read_by_in_panel {
                READERS_HINT
            } else {
                MEMBERS_HINT
            }
        });
        // Focus help is available through ? / F1 instead of replacing useful
        // operation/error status with a persistent shortcut sentence.
        self.details_focus.borrow_mut().hint = hint;
    }

    pub(super) fn handle_details_key(&self, app: &App, key: &KeyEvent) -> bool {
        if self.finder.borrow().shown {
            return false;
        }
        if self.model.borrow().dialog.is_some() || !self.details_focused(app) {
            return false;
        }
        let operation = self.navigation_action(
            app,
            key,
            "details.controls",
            "details",
            super::keyboard_ui::navigation_defaults("details.controls"),
        );
        if operation == Some("context.leave") {
            self.leave_details(app);
            return true;
        }
        let readers = self.model.borrow().read_by_in_panel;
        if operation == Some("context.close") {
            if readers {
                self.close_read_by_panel(app);
            } else {
                self.model.borrow_mut().details_open = false;
                self.leave_details(app);
                self.responsive(app);
            }
            return true;
        }
        if self.details_body.is_focused() {
            let action = if operation == Some("scroll.row.down") {
                Some(ScrollAction::Down)
            } else if operation == Some("scroll.row.up") {
                Some(ScrollAction::Up)
            } else if operation == Some("scroll.half_page.down") ||
                operation == Some("scroll.page.down")
            {
                Some(ScrollAction::PageDown)
            } else if operation == Some("scroll.half_page.up") ||
                operation == Some("scroll.page.up")
            {
                Some(ScrollAction::PageUp)
            } else if operation == Some("scroll.first") {
                Some(ScrollAction::Top)
            } else if operation == Some("scroll.last") {
                Some(ScrollAction::Bottom)
            } else {
                None
            };
            if let Some(action) = action {
                self.details_body.perform(action);
                return true;
            }
            if readers && operation == Some("context.filter.focus") {
                self.read_by_filter.focus();
                return true;
            }
        }
        if !readers && (operation == Some("focus.next") || operation == Some("focus.previous")) {
            let mut controls = vec![self.details_body.as_any()];
            if self.message_details.borrow().page == message_details_ui::Page::Message {
                controls.extend(self.inspector_focus_controls());
            } else {
                controls.extend(
                    self.details_body
                        .children()
                        .into_iter()
                        .filter(|control| control.is_shown() && control.is_focusable()),
                );
            }
            controls.push(self.read_by_close.as_any());
            let current = controls.iter().position(|control| control.is_focused()).unwrap_or(0);
            let next = if operation == Some("focus.previous") {
                (current + controls.len() - 1) % controls.len()
            } else {
                (current + 1) % controls.len()
            };
            controls[next].focus();
            if controls[next].id() != self.read_by_close.id() {
                self.details_body.scroll_into_view(&controls[next]);
            }
            return true;
        }
        false
    }
}
