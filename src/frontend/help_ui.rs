//! Searchable shortcut help grouped by the focus that invoked it, not lingering selection.
use super::*;

#[derive(Clone, Default)]
pub(super) struct Origin {
    pub(super) context: commands::HelpContext,
    pub(super) interaction: super::super::keyboard::Interaction,
    pub(super) focus: Option<WeakWidget>,
    pub(super) message: Option<message_interaction::Target>,
    pub(super) message_revision: Option<u64>,
}

#[derive(Default)]
pub(super) struct State {
    pub(super) origin: Origin,
    pub(super) palette_origin: Origin,
    footer_origin: Option<Origin>,
}

impl ClientUi {
    pub(super) fn help_origin(&self, app: &App) -> Origin {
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
        let message = self.invoking_message_target(app).or_else(|| {
            let model = self.model.borrow();
            match model.dialog {
                Some(Dialog::MessageActions) => model.message_action_target.clone(),
                Some(Dialog::MessageDetails) => self.message_details.borrow().target.clone(),
                Some(Dialog::ReadBy) => model.read_by_target.clone(),
                Some(Dialog::ReactionInfo) => {
                    model.reaction_info.as_ref().map(|(view, event, _)| {
                        message_interaction::Target {
                            view: view.clone(),
                            event: event.clone(),
                            transaction_id: None,
                        }
                    })
                },
                _ => None,
            }
        });
        let message_revision =
            message.as_ref().and_then(|target| self.keyboard_message_revision(target));
        Origin {
            context,
            interaction: self.keyboard_interaction(app),
            focus: app.focused().map(|control| control.downgrade()),
            message,
            message_revision,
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
        let origin = self.help.borrow().origin.clone();
        let context = origin.context;
        let query = self.modal_input.value().trim().to_lowercase();
        // Prepare canonical local defaults before querying all current generations.
        self.navigation_effective(&origin.interaction);
        let mut rules = self.foundation_effective(&origin.interaction);
        rules.sort_by_key(|rule| {
            (
                origin.interaction.path.iter().position(|context| context == &rule.context),
                super::super::keyboard::is_local_binding(rule),
                super::super::keyboard::condition_specificity(rule),
                rule.provider,
            )
        });
        rules.reverse();
        let mut seen = std::collections::BTreeSet::new();
        let mut effective = Vec::new();
        let mut inspected = Vec::new();
        let matches = |key: &str, description: &str| {
            query.is_empty() ||
                key.to_lowercase().contains(&query) ||
                description.to_lowercase().contains(&query)
        };
        let custom_commands = self.custom_commands();
        let action_label = |id: &str| {
            custom_commands
                .iter()
                .find(|command| command.id == id)
                .map(|command| command.title.clone())
                .unwrap_or_else(|| {
                    match id {
                        "selection.next" => "Next item".into(),
                        "selection.previous" => "Previous item".into(),
                        "viewport.scroll_up" => "Scroll up (terminal rows)".into(),
                        "viewport.scroll_down" => "Scroll down (terminal rows)".into(),
                        "selection.half_page_up" => "Half-page up (legacy)".into(),
                        "selection.half_page_down" => "Half-page down (legacy)".into(),
                        _ => id.replace(['.', '_'], " "),
                    }
                })
        };
        for rule in &rules {
            let action = rule.action.as_deref().unwrap_or("input.block");
            let reason = self.foundation_action_availability(app, action, &origin).or_else(|| {
                super::super::keyboard_surfaces::invocation_availability(
                    &super::super::keyboard::Invocation {
                        action: action.into(),
                        argument: rule.argument.clone(),
                        origin: origin.interaction.clone(),
                        target: origin.interaction.target.clone(),
                    },
                )
                .err()
            });
            let canonical = super::super::keyboard::canonical_key(&rule.key)
                .map(|sequence| format!("{sequence:?}"))
                .unwrap_or_else(|_| rule.key.clone());
            let winner = seen.insert(canonical);
            let label = action_label(action);
            let description = if let Some(reason) = &reason {
                format!("{label} · unavailable: {reason}")
            } else {
                label
            };
            if winner && matches(&rule.key, &format!("{action} {description}")) {
                effective.push((
                    if rule.count.is_some() {
                        format!("[count] {}", rule.key)
                    } else {
                        rule.key.clone()
                    },
                    description,
                ));
            }
            let inspection = format!(
                "{} · {} · context {} · provider {} · local {} · capability {:?} · facts {:?} · {} · {}",
                if winner { "matching" } else { "shadowed" },
                action,
                rule.context,
                rule.provider,
                super::super::keyboard::is_local_binding(rule),
                rule.capability,
                super::super::keyboard::rule_conditions(rule),
                rule.source,
                reason.as_deref().unwrap_or("available")
            );
            if matches(&rule.key, &inspection) {
                inspected.push((
                    if let Some(count) = &rule.count {
                        format!("[count {}..{}] {}", count.min, count.max, rule.key)
                    } else {
                        rule.key.clone()
                    },
                    inspection,
                ));
            }
        }
        let mut sections: Vec<(String, Vec<(String, String)>)> = Vec::new();
        if !effective.is_empty() {
            sections.push((format!("{} · effective bindings", context.label()), effective));
        }
        let registered = super::super::keyboard_surfaces::registered_actions();
        let bound: std::collections::BTreeSet<_> =
            rules.iter().filter_map(|rule| rule.action.as_ref()).collect();
        let unbound: Vec<_> = registered
            .iter()
            .filter(|action| !bound.contains(action))
            .filter(|action| matches("Unbound", &format!("{} {}", action, action_label(action))))
            .map(|action| ("Unbound here".into(), action_label(action)))
            .collect();
        if !unbound.is_empty() {
            sections.push(("Other contexts · unbound action discovery".into(), unbound));
        }
        let descriptor = format!(
            "path {} · capabilities {:?} · facts {:?} · instance {} · session {} · app {}",
            origin.interaction.path.join(" → "),
            origin.interaction.capabilities,
            origin.interaction.facts,
            origin.interaction.instance,
            origin.interaction.session,
            origin.interaction.app_instance
        );
        if matches("Context inspector", &descriptor) {
            inspected.insert(0, ("Origin".into(), descriptor));
        }
        if !inspected.is_empty() {
            sections.push(("Context inspector · current generation".into(), inspected));
        }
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
            for (title, entries) in sections {
                let group = View::new(app).gap(0).shrink(0.0);
                group.add(
                    &Text::new(app, title)
                        .bold()
                        .fg(app.theme().foreground)
                        .wrap(WrapMode::Word)
                        .shrink(0.0),
                );
                for (key, description) in entries {
                    group.add(
                        &Text::new(app, vec![
                            Span::styled(key, Style::new().fg(app.theme().accent).bold()),
                            Span::raw("  "),
                            Span::raw(description),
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
        let operation = self.navigation_action(
            app,
            key,
            "help.query",
            "help",
            super::keyboard_ui::navigation_defaults("help.query"),
        );
        if matches!(operation, Some("scroll.half_page.up" | "scroll.half_page.down")) {
            let half_page = (f64::from(self.modal_body.rect().height) / 2.0).max(1.0);
            self.modal_body.scroll_by(
                0.0,
                if operation == Some("scroll.half_page.up") {
                    -half_page
                } else {
                    half_page
                },
            );
            return true;
        }
        if operation == Some("help.query.clear") {
            if !self.modal_input.value().is_empty() {
                self.modal_input.set_value("");
                self.render_help(app);
            }
            self.modal_input.focus();
            return true;
        }
        false
    }
}
