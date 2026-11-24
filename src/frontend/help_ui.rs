//! Searchable shortcut help grouped by the focus that invoked it, not lingering selection.
use super::*;

#[derive(Clone, Default)]
pub(super) struct Origin {
    pub(super) context: commands::HelpContext,
    focus: Option<WeakWidget>,
    pub(super) message: Option<message_interaction::Target>,
}

#[derive(Default)]
pub(super) struct State {
    pub(super) origin: Origin,
    pub(super) palette_origin: Origin,
    footer_origin: Option<Origin>,
}

impl ClientUi {
    fn help_origin(&self, app: &App) -> Origin {
        use commands::HelpContext;
        let context = if self.composer.is_focused() {
            HelpContext::Composer
        } else if self.room_filter.is_focused() || self.search.is_focused() {
            HelpContext::Search
        } else if self.rooms.is_focused() {
            HelpContext::Rooms
        } else if self.invoking_message_target(app).is_some() {
            HelpContext::Message
        } else if self.details_focused(app) ||
            matches!(
                self.model.borrow().dialog,
                Some(Dialog::MessageDetails | Dialog::ReadBy | Dialog::ReactionInfo)
            )
        {
            HelpContext::Details
        } else if self.model.borrow().dialog.is_some() {
            HelpContext::Dialog
        } else {
            HelpContext::General
        };
        Origin {
            context,
            focus: app.focused().map(|control| control.downgrade()),
            message: self.invoking_message_target(app),
        }
    }

    pub(super) fn bind_help_origin(&self) {
        let ui = self.clone();
        self.footer_hint.on_mouse(move |cx, event| {
            if event.kind == MouseEventKind::Down(MouseButton::Left) {
                ui.help.borrow_mut().footer_origin = Some(ui.help_origin(cx));
            } else if event.kind == MouseEventKind::Drag(MouseButton::Left) {
                ui.help.borrow_mut().footer_origin = None;
            }
        });
    }

    pub(super) fn capture_palette_help_origin(&self, app: &App) {
        self.help.borrow_mut().palette_origin = self.help_origin(app);
    }

    pub(super) fn open_contextual_help(&self, app: &App) {
        if self.model.borrow().dialog == Some(Dialog::Help) {
            self.modal_input.focus();
            return;
        }
        let origin = if self.model.borrow().dialog == Some(Dialog::Palette) {
            self.help.borrow().palette_origin.clone()
        } else if self.footer_hint.is_focused() {
            self.help
                .borrow_mut()
                .footer_origin
                .take()
                .unwrap_or_else(|| self.help_origin(app))
        } else {
            self.help.borrow_mut().footer_origin = None;
            self.help_origin(app)
        };
        self.open_help_with_origin(app, origin);
    }

    pub(super) fn open_help_with_origin(&self, app: &App, origin: Origin) {
        self.help.borrow_mut().origin = origin.clone();
        self.open_dialog(app, Dialog::Help);
        *self.dialog_return_focus.borrow_mut() = origin.focus;
    }

    pub(super) fn render_help(&self, app: &App) {
        let context = self.help.borrow().origin.context;
        let sections = commands::help_sections(context, &self.modal_input.value());
        self.modal_title
            .set_text(format!("Keyboard shortcuts · {}", context.label()));
        self.modal_body.clear().content_gap(1);
        if sections.is_empty() {
            self.modal_body.add(
                &Text::new(app, "No shortcuts match your search.")
                    .fg(app.theme().muted)
                    .wrap(WrapMode::Word)
                    .shrink(0.0),
            );
        } else {
            for section in sections {
                let group = View::new(app).gap(0).shrink(0.0);
                group.add(
                    &Text::new(app, section.title)
                        .bold()
                        .fg(app.theme().foreground)
                        .wrap(WrapMode::Word)
                        .shrink(0.0),
                );
                for entry in section.entries {
                    group.add(
                        &Text::new(app, vec![
                            Span::styled(entry.key, Style::new().fg(app.theme().accent).bold()),
                            Span::raw("  "),
                            Span::raw(entry.description),
                        ])
                        .fg(app.theme().foreground)
                        .wrap(WrapMode::Word)
                        .shrink(0.0),
                    );
                }
                self.modal_body.add(&group);
            }
        }
        self.modal_body.scroll_to(0.0, 0.0);
        let mut controls = vec![self.modal_input.as_any(), self.modal_body.as_any()];
        controls.extend(
            self.modal_buttons
                .children()
                .into_iter()
                .filter(|control| control.is_focusable()),
        );
        *self.dialog_controls.borrow_mut() = controls;
    }

    pub(super) fn handle_help_key(&self, app: &App, key: &KeyEvent) -> bool {
        if self.model.borrow().dialog != Some(Dialog::Help) {
            return false;
        }
        if key.matches("ctrl+u") || key.matches("ctrl+d") {
            let half_page = (f64::from(self.modal_body.rect().height) / 2.0).max(1.0);
            self.modal_body.scroll_by(
                0.0,
                if key.matches("ctrl+u") {
                    -half_page
                } else {
                    half_page
                },
            );
            return true;
        }
        if key.matches("escape") && !self.modal_input.value().is_empty() {
            self.modal_input.set_value("");
            self.render_help(app);
            self.modal_input.focus();
            return true;
        }
        false
    }
}
