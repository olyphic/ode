//! Focus directions and local motions share ownership rules before native editor defaults.
use super::*;

#[derive(Default)]
pub(super) struct State {
    chat_focus: Option<WeakWidget>,
    chat_message: Option<message_interaction::Target>,
    chat_view: Option<ViewKey>,
    bindings: std::collections::HashMap<
        &'static str,
        super::super::keyboard_surfaces::SurfaceBindings<&'static str>,
    >,
    pub(super) links: Option<(message_interaction::Target, Vec<String>)>,
}

impl ClientUi {
    pub(super) fn cancel_navigation_pending(&self) {
        for bindings in self.keyboard.borrow().bindings.values() {
            bindings.cancel_pending();
        }
    }

    fn make_navigation_bindings(
        &self,
        keyset: &'static str,
        context: &'static str,
        defaults: &[(&str, &'static str)],
    ) -> super::super::keyboard_surfaces::SurfaceBindings<&'static str> {
        let bindings = navigation_bindings(keyset, context, defaults);
        let model = Rc::downgrade(&self.model);
        let state = Rc::downgrade(&self.foundation);
        let finder = Rc::downgrade(&self.finder);
        let picker = Rc::downgrade(&self.room_picker);
        let cards = Rc::downgrade(&self.message_cards);
        let owner = self.header.downgrade_typed();
        bindings.set_availability(move |operation, invocation| {
            let model = model
                .upgrade()
                .ok_or_else(|| "The originating scene is no longer available.".to_owned())?;
            let state = state
                .upgrade()
                .ok_or_else(|| "The originating scene is no longer available.".to_owned())?;
            let state = state.borrow();
            let app =
                state.app.as_ref().and_then(|app| app.upgrade()).ok_or_else(|| {
                    "The originating application is no longer available.".to_owned()
                })?;
            if owner.upgrade().is_none_or(|owner| !dialog::is_attached(&app, &owner)) ||
                !invocation
                    .origin
                    .facts
                    .contains(&format!("client.instance:{}", state.client_session))
            {
                return Err("The originating scene has been replaced.".into());
            }
            let model = model.borrow();
            if invocation.origin.session !=
                keyboard_client::session_identity(
                    &app,
                    model.view.as_ref(),
                    state.session_epoch,
                    state.client_session,
                )
            {
                return Err("The originating interaction has been replaced.".into());
            }
            if let Some(epoch) = invocation
                .origin
                .target
                .as_deref()
                .and_then(|target| target.strip_prefix("dialog:")) &&
                epoch.parse::<u64>().ok() != Some(model.dialog_epoch)
            {
                return Err("The originating dialog has been replaced.".into());
            }
            if operation.starts_with("search.") {
                let finder = finder
                    .upgrade()
                    .ok_or_else(|| "The message search is no longer available.".to_owned())?;
                let finder = finder.borrow();
                if !finder.shown {
                    return Err("Open message search before using this action.".into());
                }
                if *operation == "search.source" {
                    let source = finder
                        .source_target()
                        .ok_or_else(|| "The source message is no longer available.".to_owned())?;
                    if model.view.as_ref() != Some(&source.view) ||
                        cards.upgrade().is_none_or(|cards| {
                            cards.borrow().get(source).and_then(|card| card.upgrade()).is_none()
                        })
                    {
                        return Err("The source message is no longer available.".into());
                    }
                }
            }
            match *operation {
                "selection.next" | "selection.previous"
                    if keyset == "dialog.query.selection" &&
                        model.dialog == Some(Dialog::Help) &&
                        invocation.argument != super::super::keyboard::Argument::None =>
                {
                    Err("Help has no selectable results; use a scrolling action for distances."
                        .into())
                },
                "picker.back"
                    if picker.upgrade().is_none_or(|picker| !picker.borrow().all_rooms()) =>
                {
                    Err("There is no broader room search to return from.".into())
                },
                "space.pin.toggle"
                    if picker.upgrade().is_none_or(|picker| !picker.borrow().is_spaces()) =>
                {
                    Err("Choose a Space before changing its pinned state.".into())
                },
                "recovery.submit"
                    if !invocation.origin.facts.contains("recovery.secret_focused") =>
                {
                    Err("Focus the recovery secret field before submitting.".into())
                },
                "pane.focus.down"
                    if keyset == "chat.routing" &&
                        !invocation.origin.facts.contains("chat.non_editor") =>
                {
                    Err("This navigation action is unavailable in the current control.".into())
                },
                "context.close"
                    if keyset == "readers.controls" &&
                        !(model.read_by_in_panel && model.details_open ||
                            matches!(
                                model.dialog,
                                Some(Dialog::ReadBy | Dialog::ReactionInfo)
                            )) =>
                {
                    Err("The readers panel is not open.".into())
                },
                "context.close"
                    if keyset == "readers.controls" &&
                        !invocation
                            .origin
                            .path
                            .iter()
                            .any(|context| context == "readers" || context == "reactions") &&
                        (model.draft.reply.is_some() || model.draft.edit.is_some()) =>
                {
                    Err("Finish the active reply or edit before closing the readers panel.".into())
                },
                _ => Ok(()),
            }
        });
        bindings
    }

    /// Resolve a surface's named operations through the shared generation compiler.
    /// The runtime is owned by this UI, so chords cannot leak into another client.
    pub(super) fn navigation_action(
        &self,
        app: &App,
        key: &KeyEvent,
        keyset: &'static str,
        context: &'static str,
        defaults: &[(&str, &'static str)],
    ) -> Option<&'static str> {
        self.navigation_action_with_argument(app, key, keyset, context, defaults)
            .map(|(operation, _)| operation)
    }

    pub(super) fn navigation_action_with_argument(
        &self,
        app: &App,
        key: &KeyEvent,
        keyset: &'static str,
        context: &'static str,
        defaults: &[(&str, &'static str)],
    ) -> Option<(&'static str, super::super::keyboard::Argument)> {
        use super::super::keyboard_surfaces::Selection;
        let mut interaction = self.keyboard_interaction(app);
        // The caller has established the surface boundary before asking for keys.
        if !interaction.path.iter().any(|part| part == context) {
            interaction.path.push(context.into());
        }
        self.navigation_facts(app, &mut interaction);
        let bindings = {
            let mut state = self.keyboard.borrow_mut();
            state
                .bindings
                .entry(keyset)
                .or_insert_with(|| self.make_navigation_bindings(keyset, context, defaults))
                .clone()
        };
        bindings.set_app_instance(app.instance_id());
        match bindings.dispatch_with_argument(key, interaction) {
            Selection::Action(operation) => Some(operation),
            Selection::Pending | Selection::Blocked => {
                Some(("input.consume", super::super::keyboard::Argument::None))
            },
            Selection::Unavailable(reason) => {
                self.set_status(reason);
                Some(("input.consume", super::super::keyboard::Argument::None))
            },
            Selection::NoMatch => None,
        }
    }

    /// Snapshot only descriptors/booleans; no draft, query, or secret text is retained.
    pub(super) fn navigation_facts(
        &self,
        app: &App,
        interaction: &mut super::super::keyboard::Interaction,
    ) {
        let body = self.details_body.is_focused() || self.modal_body.is_focused();
        let non_editor = !app.focused().is_some_and(|focus| focus.element().is_editor());
        let finder_focus = self.search.is_focused() || self.finder_results.is_focused();
        let finder_context = finder_focus ||
            self.details_focused(app) ||
            self.model.borrow().dialog == Some(Dialog::MessageFind);
        let panel_focused = self.read_by_filter.is_focused() ||
            self.details_focused(app) ||
            matches!(self.model.borrow().dialog, Some(Dialog::ReadBy | Dialog::ReactionInfo));
        let draft_editing =
            self.model.borrow().draft.reply.is_some() || self.model.borrow().draft.edit.is_some();
        for (fact, eligible) in [
            ("surface.body", body),
            (
                "surface.list",
                self.rooms.is_focused() ||
                    self.modal_list.is_focused() ||
                    self.finder_results.is_focused(),
            ),
            ("surface.non_editor", non_editor),
            ("chat.non_editor", non_editor && self.model.borrow().dialog.is_none()),
            (
                "readers.modal",
                matches!(self.model.borrow().dialog, Some(Dialog::ReadBy | Dialog::ReactionInfo)),
            ),
            ("readers.filter", self.read_by_filter.is_focused()),
            ("recovery.secret_focused", self.recovery_field.is_focused()),
            ("help.query.nonempty", !self.modal_input.value().is_empty()),
            ("picker.spaces", self.space_picker_is_open()),
            ("picker.all", self.room_picker_all_rooms()),
            ("finder.focused", finder_focus),
            ("finder.shown", self.finder.borrow().shown),
            (
                "readers.panel.open",
                self.model.borrow().read_by_in_panel &&
                    self.model.borrow().details_open &&
                    self.model.borrow().dialog.is_none(),
            ),
            ("finder.context", finder_context),
            ("finder.source", finder_context || self.invoking_message_target(app).is_some()),
            ("details.members", !self.model.borrow().read_by_in_panel),
            ("details.readers.body", self.model.borrow().read_by_in_panel && body),
            ("readers.close.eligible", panel_focused || !draft_editing),
        ] {
            if eligible {
                interaction.facts.insert(fact.into());
            }
        }
    }

    pub(super) fn navigation_effective(
        &self,
        origin: &super::super::keyboard::Interaction,
    ) -> Vec<super::super::keyboard::Rule> {
        {
            let mut state = self.keyboard.borrow_mut();
            for &(keyset, context) in NAVIGATION_CONTEXTS {
                state.bindings.entry(keyset).or_insert_with(|| {
                    let bindings =
                        self.make_navigation_bindings(keyset, context, navigation_defaults(keyset));
                    bindings.set_app_instance(origin.app_instance);
                    bindings
                });
            }
        }
        let mut bindings: Vec<_> = self
            .keyboard
            .borrow()
            .bindings
            .values()
            .flat_map(|runtime| runtime.effective(origin))
            .collect();
        bindings.extend(self.rooms.effective_bindings(origin));
        bindings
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
        let routing = self.navigation_action(
            app,
            key,
            "chat.routing",
            "app",
            super::keyboard_ui::navigation_defaults("chat.routing"),
        );
        if routing == Some("selection.copy") {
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
            if !text.is_empty() && !app.copy_to_clipboard(&text) {
                self.set_status("Clipboard is unavailable.");
            }
            return true;
        }
        // Legacy Ctrl+J arrives as linefeed. Outside editors it can move down; inside
        // a text editor it must remain the native newline/submit event.
        if routing == Some("pane.focus.down") &&
            self.model.borrow().dialog.is_none() &&
            !app.focused().is_some_and(|focus| focus.element().is_editor())
        {
            self.focus_pane(app, &Action::PaneDown);
            return true;
        }
        // A text field owns deletion/editing, except Help's documented half-page shortcut.
        if app.focused().is_some_and(|focus| focus.element().is_editor()) {
            return false;
        }
        let list = if self.rooms.is_focused() {
            Some(self.rooms.as_any())
        } else if self.modal_list.is_focused() {
            Some(self.modal_list.as_any())
        } else if self.finder_results.is_focused() {
            Some(self.finder_results.as_any())
        } else {
            None
        };
        let body_focused = self.details_body.is_focused() || self.modal_body.is_focused();
        let body_within = self.details_focused(app) ||
            matches!(
                self.model.borrow().dialog,
                Some(Dialog::Help | Dialog::MessageDetails | Dialog::ReadBy | Dialog::ReactionInfo)
            );
        if list.is_none() && !body_within && !body_focused {
            return false;
        }
        let (keyset, context) = if self.rooms.is_focused() {
            ("navigation.room_list", "room_list")
        } else if self.finder_results.is_focused() {
            ("navigation.finder", "conversation_search")
        } else if list.is_some() {
            match self.model.borrow().dialog {
                Some(Dialog::Palette) => ("navigation.palette", "palette"),
                Some(Dialog::RoomPicker) => ("navigation.room_picker", "room_picker"),
                Some(Dialog::MessageActions) => ("navigation.message_actions", "message_actions"),
                _ => ("navigation.dialog_list", "dialog"),
            }
        } else {
            match self.model.borrow().dialog {
                Some(Dialog::Help) => ("navigation.help_body", "help"),
                Some(Dialog::MessageDetails) => ("navigation.inspector_body", "message_details"),
                Some(Dialog::ReadBy) => ("navigation.readers_body", "readers"),
                Some(Dialog::ReactionInfo) => ("navigation.reactions_body", "reactions"),
                _ if self.model.borrow().read_by_in_panel => ("navigation.readers_body", "readers"),
                _ if self.inspector_visible() => ("navigation.inspector_body", "message_details"),
                _ => ("navigation.details_body", "details"),
            }
        };
        let operation =
            self.navigation_action(app, key, keyset, context, navigation_defaults(keyset));
        let half = matches!(operation, Some("scroll.half_page.up" | "scroll.half_page.down"));
        let first = matches!(operation, Some("selection.first" | "scroll.first"));
        let last = matches!(operation, Some("selection.last" | "scroll.last"));
        if let Some(list) = list {
            if half || first || last {
                let action = if first {
                    SelectAction::First
                } else if last {
                    SelectAction::Last
                } else if operation == Some("scroll.half_page.up") {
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
            return operation == Some("input.consume");
        }
        let paging = half || matches!(operation, Some("scroll.page.up" | "scroll.page.down"));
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
            if matches!(operation, Some("scroll.page.up" | "scroll.page.down")) {
                let distance = f64::from(body.rect().height).max(1.0);
                body.scroll_by(
                    0.0,
                    if operation == Some("scroll.page.up") {
                        -distance
                    } else {
                        distance
                    },
                );
                return true;
            }
            if matches!(operation, Some("scroll.row.down" | "scroll.row.up")) {
                body.scroll_by(
                    0.0,
                    if operation == Some("scroll.row.up") {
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
                    if operation == Some("scroll.half_page.up") {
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
            return operation == Some("input.consume");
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

/// Canonical Rust defaults also used to prepare discovery before a surface receives input.
pub(super) fn navigation_defaults(keyset: &str) -> &'static [(&'static str, &'static str)] {
    match keyset {
        "room_search.activate" => &[("enter", "room_list.focus"), ("down", "room_list.focus")],
        "room_list.local" => {
            &[
                ("enter", "control.activate"),
                ("space", "control.activate"),
                ("left", "tree.collapse"),
                ("h", "tree.collapse"),
                ("right", "tree.expand"),
                ("l", "tree.expand"),
                ("/", "room_search.focus"),
            ]
        },
        "message_actions.activate" => &[("space", "control.activate")],
        "dialog.query.selection" => &[("down", "selection.next"), ("up", "selection.previous")],
        "recovery.submit" => &[("enter", "recovery.submit")],
        "reaction.activate" => {
            &[
                ("alt+enter", "message.reactions.show"),
                ("enter", "reaction.toggle"),
                ("space", "reaction.toggle"),
            ]
        },
        "image.activate" => &[("enter", "control.activate"), ("space", "control.activate")],
        "chat.routing" => {
            &[
                ("ctrl+c", "selection.copy"),
                ("linefeed", "pane.focus.down"),
            ]
        },
        "help.query" => {
            &[
                ("ctrl+u", "scroll.half_page.up"),
                ("ctrl+d", "scroll.half_page.down"),
                ("escape", "help.query.clear"),
            ]
        },
        "room_picker.controls" => {
            &[
                ("ctrl+enter", "space.pin.toggle"),
                ("escape", "picker.back"),
                ("alt+left", "picker.back"),
                ("down", "selection.next"),
                ("up", "selection.previous"),
            ]
        },
        "conversation_search.controls" => {
            &[
                ("f3", "search.next"),
                ("n", "search.next"),
                ("shift+f3", "search.previous"),
                ("shift+n", "search.previous"),
                ("alt+left", "search.source"),
                ("escape", "search.close"),
                ("tab", "focus.next"),
                ("shift+tab", "focus.previous"),
                ("down", "selection.next"),
                ("up", "selection.previous"),
                ("enter", "search.result.open"),
            ]
        },
        "details.controls" => {
            &[
                ("ctrl+h", "context.leave"),
                ("escape", "context.close"),
                ("j", "scroll.row.down"),
                ("down", "scroll.row.down"),
                ("k", "scroll.row.up"),
                ("up", "scroll.row.up"),
                ("ctrl+d", "scroll.half_page.down"),
                ("pagedown", "scroll.page.down"),
                ("ctrl+u", "scroll.half_page.up"),
                ("pageup", "scroll.page.up"),
                ("home", "scroll.first"),
                ("end", "scroll.last"),
                ("shift+g", "scroll.last"),
                ("/", "context.filter.focus"),
                ("tab", "focus.next"),
                ("shift+tab", "focus.previous"),
            ]
        },
        "context.readers" => {
            &[
                ("ctrl+h", "context.leave"),
                ("tab", "focus.next"),
                ("shift+tab", "focus.previous"),
                ("escape", "context.filter.leave"),
                ("escape", "context.close"),
                ("b", "context.parent"),
                ("/", "context.filter.focus"),
                ("j", "scroll.row.down"),
                ("down", "scroll.row.down"),
                ("k", "scroll.row.up"),
                ("up", "scroll.row.up"),
                ("ctrl+d", "scroll.half_page.down"),
                ("pagedown", "scroll.page.down"),
                ("ctrl+u", "scroll.half_page.up"),
                ("pageup", "scroll.page.up"),
            ]
        },
        "context.inspector" => {
            &[
                ("escape", "context.close"),
                ("b", "context.parent"),
                ("o", "message.original"),
                ("j", "scroll.row.down"),
                ("down", "scroll.row.down"),
                ("k", "scroll.row.up"),
                ("up", "scroll.row.up"),
                ("ctrl+d", "scroll.half_page.down"),
                ("pagedown", "scroll.page.down"),
                ("ctrl+u", "scroll.half_page.up"),
                ("pageup", "scroll.page.up"),
            ]
        },
        "readers.filter" => {
            &[
                ("down", "context.body.focus"),
                ("enter", "context.body.focus"),
            ]
        },
        "readers.controls" => {
            &[
                ("ctrl+h", "context.leave"),
                ("escape", "context.close"),
                ("pageup", "scroll.page.up"),
                ("pagedown", "scroll.page.down"),
                ("home", "scroll.first"),
                ("end", "scroll.last"),
                ("up", "scroll.row.up"),
                ("down", "scroll.row.down"),
                ("tab", "focus.next"),
                ("shift+tab", "focus.previous"),
            ]
        },
        "navigation.room_list" |
        "navigation.finder" |
        "navigation.palette" |
        "navigation.room_picker" |
        "navigation.message_actions" |
        "navigation.dialog_list" => {
            &[
                ("gg", "selection.first"),
                ("shift+g", "selection.last"),
                ("ctrl+u", "scroll.half_page.up"),
                ("ctrl+d", "scroll.half_page.down"),
            ]
        },
        "navigation.help_body" |
        "navigation.inspector_body" |
        "navigation.readers_body" |
        "navigation.reactions_body" |
        "navigation.details_body" => {
            &[
                ("gg", "scroll.first"),
                ("shift+g", "scroll.last"),
                ("ctrl+u", "scroll.half_page.up"),
                ("ctrl+d", "scroll.half_page.down"),
                ("pageup", "scroll.page.up"),
                ("pagedown", "scroll.page.down"),
                ("j", "scroll.row.down"),
                ("down", "scroll.row.down"),
                ("k", "scroll.row.up"),
                ("up", "scroll.row.up"),
            ]
        },
        _ => &[],
    }
}

const NAVIGATION_CONTEXTS: &[(&str, &str)] = &[
    ("navigation.room_list", "room_list"),
    ("navigation.finder", "conversation_search"),
    ("navigation.palette", "palette"),
    ("navigation.room_picker", "room_picker"),
    ("navigation.message_actions", "message_actions"),
    ("navigation.dialog_list", "dialog"),
    ("navigation.help_body", "help"),
    ("navigation.inspector_body", "message_details"),
    ("navigation.readers_body", "readers"),
    ("navigation.reactions_body", "reactions"),
    ("navigation.details_body", "details"),
    ("room_search.activate", "room_search"),
    ("room_list.local", "room_list"),
    ("message_actions.activate", "message_actions"),
    ("dialog.query.selection", "dialog.query"),
    ("recovery.submit", "recovery"),
    ("reaction.activate", "message.reaction"),
    ("image.activate", "message.attachment"),
    ("chat.routing", "app"),
    ("help.query", "help"),
    ("room_picker.controls", "room_picker"),
    ("conversation_search.controls", "conversation_search"),
    ("details.controls", "details"),
    ("context.readers", "readers"),
    ("context.inspector", "message_details"),
    ("readers.filter", "readers"),
    ("readers.controls", "readers"),
];

fn navigation_bindings(
    keyset: &'static str,
    context: &'static str,
    defaults: &[(&str, &'static str)],
) -> super::super::keyboard_surfaces::SurfaceBindings<&'static str> {
    super::super::keyboard_surfaces::SurfaceBindings::new(navigation_specs(
        keyset, context, defaults,
    ))
}

pub(super) fn catalogue_specs() -> Vec<super::super::keyboard_surfaces::BindingSpec<&'static str>> {
    NAVIGATION_CONTEXTS
        .iter()
        .flat_map(|&(keyset, context)| {
            navigation_specs(keyset, context, navigation_defaults(keyset))
        })
        .collect()
}

fn navigation_specs(
    keyset: &'static str,
    context: &'static str,
    defaults: &[(&str, &'static str)],
) -> Vec<super::super::keyboard_surfaces::BindingSpec<&'static str>> {
    use super::super::keyboard_surfaces::BindingSpec;
    defaults
        .iter()
        .flat_map(|(key, operation)| {
            let condition = match (keyset, *operation) {
                (set, "scroll.first" | "scroll.last" | "scroll.row.down" | "scroll.row.up")
                    if set.ends_with("_body") =>
                {
                    Some("surface.body")
                },
                ("message_actions.activate", _) => Some("surface.list"),
                ("recovery.submit", _) => Some("recovery.secret_focused"),
                ("chat.routing", "pane.focus.down") => Some("chat.non_editor"),
                ("help.query", "help.query.clear") => Some("help.query.nonempty"),
                ("room_picker.controls", "space.pin.toggle") => Some("picker.spaces"),
                ("room_picker.controls", "picker.back") => Some("picker.all"),
                ("details.controls", "context.filter.focus") => Some("details.readers.body"),
                ("details.controls", "focus.next" | "focus.previous") => Some("details.members"),
                ("details.controls", op) if op.starts_with("scroll.") => Some("surface.body"),
                ("conversation_search.controls", _) if matches!(*key, "n" | "shift+n") => {
                    Some("surface.non_editor")
                },
                ("conversation_search.controls", "search.source") => Some("finder.source"),
                (
                    "conversation_search.controls",
                    "search.close" | "focus.next" | "focus.previous",
                ) => Some("finder.context"),
                (
                    "conversation_search.controls",
                    "selection.next" | "selection.previous" | "search.result.open",
                ) => Some("finder.focused"),
                ("context.readers", "context.leave" | "focus.next" | "focus.previous") => {
                    Some("readers.modal")
                },
                ("readers.controls", "context.leave") => Some("!readers.modal"),
                ("context.readers", "context.filter.leave") => Some("readers.filter"),
                ("context.readers", "context.close") => Some("readers.close.eligible"),
                ("context.readers", _) => Some("surface.body"),
                ("context.inspector", "context.close") => None,
                ("context.inspector", _) => Some("surface.body"),
                ("readers.filter", _) => Some("readers.filter"),
                ("readers.controls", "context.close") => Some("readers.close.eligible"),
                ("readers.controls", op) if op.starts_with("scroll.") => Some("surface.body"),
                _ => None,
            };
            let mut contexts = vec![(context, 1)];
            if context == "readers" {
                contexts.push(("reactions", 1));
            }
            if context == "room_picker" {
                contexts.push(("space_picker", 1));
            }
            match keyset {
                "help.query" => contexts.push(("help.query", 1)),
                "room_picker.controls" => {
                    contexts.push(("room_picker.query", 1));
                    contexts.push(("space_picker.query", 1));
                    contexts.push(("room_picker.results", 1));
                    contexts.push(("space_picker.results", 1));
                },
                "navigation.room_picker" => {
                    contexts.push(("room_picker.results", 1));
                    contexts.push(("space_picker.results", 1));
                },
                "conversation_search.controls" => {
                    contexts.push(("conversation_search.query", 1));
                    if matches!(*operation, "search.next" | "search.previous" | "search.source") {
                        contexts.push(("chat", 1));
                    }
                },
                "readers.controls" if *operation == "context.close" => contexts.push(("chat", 1)),
                "readers.filter" => {
                    contexts.push(("readers.query", 1));
                    contexts.push(("reactions.query", 1));
                },
                "context.readers" if *operation == "context.filter.leave" => {
                    contexts.push(("readers.query", 1));
                    contexts.push(("reactions.query", 1));
                },
                _ => {},
            }
            let body_defaults = keyset.ends_with("_body") ||
                (matches!(
                    keyset,
                    "details.controls" |
                        "readers.controls" |
                        "context.readers" |
                        "context.inspector"
                ) && operation.starts_with("scroll."));
            if body_defaults {
                for (base, _) in contexts.clone() {
                    let body = match base {
                        "help" => Some("help.body"),
                        "details" => Some("details.body"),
                        "readers" => Some("readers.body"),
                        "reactions" => Some("reactions.body"),
                        "message_details" => Some("message_details.body"),
                        _ => None,
                    };
                    if let Some(body) = body {
                        contexts.push((body, 1));
                    }
                }
            }
            contexts
                .into_iter()
                .map(move |(context, provider)| {
                    let spec =
                        BindingSpec::new(context, *operation, *key, *operation).provider(provider);
                    let spec = if matches!(keyset, "room_list.local" | "message_actions.activate") {
                        spec.when("!editing")
                    } else {
                        spec
                    };
                    let spec = if keyset.starts_with("navigation.") {
                        spec.when("!editing")
                    } else {
                        spec
                    };
                    let spec = if keyset.starts_with("navigation.") && !keyset.ends_with("_body") {
                        spec.when("surface.list")
                    } else {
                        spec
                    };
                    let spec = if condition == Some("surface.body") || context.ends_with(".body") {
                        spec.when("!editing")
                    } else {
                        spec
                    };
                    let spec = if context.ends_with(".body") {
                        spec.when("surface.body")
                    } else {
                        spec
                    };
                    let spec = if keyset == "readers.filter" {
                        spec.when("!surface.body")
                    } else {
                        spec
                    };
                    let spec = if matches!(keyset, "readers.controls" | "context.readers") &&
                        *operation == "context.close"
                    {
                        spec.when("!readers.filter")
                    } else {
                        spec
                    };
                    let spec = if keyset == "readers.controls" && context == "chat" {
                        spec.when("readers.panel.open")
                    } else {
                        spec
                    };
                    let spec = if keyset == "conversation_search.controls" {
                        spec.when("finder.shown")
                    } else {
                        spec
                    };
                    if let Some(fact) = condition {
                        spec.when(fact)
                    } else {
                        spec
                    }
                })
                .collect::<Vec<_>>()
        })
        .collect()
}

#[cfg(test)]
mod foundation_tests {
    use opentui::testing::TestApp;

    use super::*;

    fn setup() -> (TestApp, ClientUi) {
        let app = TestApp::with_options(140, 38, appearance::options());
        let ui = ClientUi::build(&app, "@you:example.org", None, true);
        ui.receive(&app, BackendEvent::Snapshot(super::super::super::demo::snapshot()));
        app.render();
        (app, ui)
    }

    #[test]
    fn help_snapshot_keeps_composer_and_picker_instance_after_taking_focus() {
        let (app, ui) = setup();
        ui.composer.focus();
        let composer = ui.keyboard_interaction(&app);
        ui.open_contextual_help(&app);
        assert_eq!(ui.help.borrow().origin.interaction, composer);
        assert!(ui.modal_input.is_focused());
        app.type_text("gg keyboard");
        assert_eq!(ui.help.borrow().origin.interaction, composer);
        ui.close_dialog(&app);
        ui.open_room_picker(&app);
        let query = ui.keyboard_interaction(&app);
        assert!(query.path.iter().any(|context| context == "room_picker.query"));
        ui.open_contextual_help(&app);
        assert_eq!(ui.help.borrow().origin.interaction, query);
        ui.close_dialog(&app);
        ui.open_room_picker(&app);
        ui.modal_list.focus();
        let results = ui.keyboard_interaction(&app);
        assert!(results.path.iter().any(|context| context == "room_picker.results"));
        ui.open_contextual_help(&app);
        assert_eq!(ui.help.borrow().origin.interaction, results);
        ui.close_dialog(&app);
        ui.open_space_picker(&app);
        let spaces = ui.keyboard_interaction(&app);
        assert!(spaces.path.iter().any(|context| context == "space_picker.query"));
        assert!(!spaces.path.iter().any(|context| context == "room_picker"));
        ui.open_contextual_help(&app);
        assert_eq!(ui.help.borrow().origin.interaction, spaces);
        ui.close_dialog(&app);
        ui.open_space_picker(&app);
        ui.modal_list.focus();
        let spaces = ui.keyboard_interaction(&app);
        assert!(spaces.path.iter().any(|context| context == "space_picker.results"));
        ui.open_contextual_help(&app);
        assert_eq!(ui.help.borrow().origin.interaction, spaces);
    }

    #[test]
    fn help_rechecks_a_vanished_message_without_retargeting_to_the_new_selection() {
        let (app, ui) = setup();
        app.press("ctrl+k");
        let target = ui.focused_message_target(&app).expect("message focus");
        ui.open_contextual_help(&app);
        let origin = ui.help.borrow().origin.clone();
        assert_eq!(origin.message.as_ref(), Some(&target));
        ui.model.borrow_mut().snapshot.messages.clear();
        let reason = ui.foundation_action_availability(&app, "message.reply", &origin);
        assert!(
            reason
                .as_deref()
                .is_some_and(|reason| reason.contains("no longer available"))
        );
        ui.modal_input.set_value("message reply");
        let screen = app.render().text();
        assert!(screen.contains("unavailable"), "Help must refresh live availability: {screen}");
        assert_eq!(ui.help.borrow().origin.message.as_ref(), Some(&target));
    }

    #[test]
    fn list_chord_is_cancelled_when_editor_takes_focus_then_returns() {
        let (app, ui) = setup();
        ui.rooms.focus();
        let count = ui.rooms.option_count();
        assert!(count > 1);
        ui.rooms.select(count - 1);
        let selected = ui.rooms.selected();
        assert!(selected > 0);
        app.press("g");
        ui.composer.focus();
        ui.rooms.focus();
        app.press("g");
        assert_eq!(ui.rooms.selected(), selected, "returning focus begins a new chord");
        app.press("g");
        assert_eq!(ui.rooms.selected(), 0);
    }
}
