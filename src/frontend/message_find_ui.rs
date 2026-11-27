//! Loaded-window search previews never filter the real timeline or fetch history.
use super::*;

#[derive(Default)]
pub(super) struct State {
    pub(super) shown: bool,
    pub(super) previewing: bool,
    narrow: bool,
    targets: Vec<message_interaction::Target>,
    selected: Option<message_interaction::Target>,
    query: String,
    navigation_epoch: u64,
    origin: Option<message_details_ui::ReturnPoint>,
    return_focus: Option<WeakWidget>,
    return_target: Option<message_interaction::Target>,
    panel_nodes: Vec<WeakWidget>,
    modal_nodes: Vec<WeakWidget>,
}

impl State {
    pub(super) fn source_target(&self) -> Option<&message_interaction::Target> {
        self.origin.as_ref().map(|point| &point.target)
    }
}

impl ClientUi {
    fn find_body(&self, message: &MessageItem) -> String {
        let visible = self.visible_message(message).text;
        if visible.is_empty() {
            super::super::message_presentation::content_label(message)
                .unwrap_or("")
                .to_owned()
        } else {
            visible
        }
    }
    fn find_excerpt(&self, message: &MessageItem) -> String {
        self.find_body(message)
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .chars()
            .take(160)
            .collect()
    }

    pub(super) fn search_browsing(&self) -> bool {
        let state = self.finder.borrow();
        state.shown && state.previewing
    }

    pub(super) fn bind_message_find(&self) {
        let ui = self.clone();
        self.search.on_focus(move |cx, focused| {
            if focused {
                ui.finder.borrow_mut().previewing = true;
                ui.cancel_read_observation(cx);
            }
        });
        for body in [&self.details_body, &self.modal_body] {
            let ui = self.clone();
            body.on_focus(move |cx, focused| {
                if focused && ui.finder.borrow().shown {
                    ui.finder.borrow_mut().previewing = true;
                    ui.cancel_read_observation(cx);
                }
            });
        }
        let ui = self.clone();
        self.search.on_submit(move |cx, _| ui.jump_find_result(cx));
        let ui = self.clone();
        self.finder_results.on_focus(move |cx, focused| {
            if focused {
                ui.finder.borrow_mut().previewing = true;
                ui.cancel_read_observation(cx);
            }
        });
        let ui = self.clone();
        self.finder_results.on_change(move |cx, _, _| {
            let target = ui.finder.borrow().targets.get(ui.finder_results.selected()).cloned();
            ui.finder.borrow_mut().selected = target;
            if ui.search.is_focused() || ui.finder_results.is_focused() {
                ui.finder.borrow_mut().previewing = true;
                ui.cancel_read_observation(cx);
            }
            ui.render_find_preview(cx);
        });
        let ui = self.clone();
        self.finder_results.on_select(move |cx, _, _| ui.jump_find_result(cx));
    }

    pub(super) fn open_message_find(&self, app: &App) {
        if !self.finder.borrow().shown {
            let target = self.invoking_message_target(app).or_else(|| {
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
            });
            let mut state = self.finder.borrow_mut();
            state.return_focus = app.focused().map(|control| control.downgrade());
            state.return_target = self.invoking_message_target(app);
            state.origin = target.map(|target| self.capture_return_point(target));
            state.shown = true;
        }
        self.finder.borrow_mut().previewing = true;
        self.cancel_read_observation(app);
        self.model.borrow_mut().details_open = true;
        if app.size().0 < 100 {
            self.finder.borrow_mut().narrow = true;
            self.open_dialog(app, Dialog::MessageFind);
        } else {
            self.mount_message_find(false);
            self.responsive(app);
            self.render_message_find(app);
        }
        self.search.focus();
    }

    pub(super) fn mount_message_find(&self, modal: bool) {
        self.search.detach();
        self.finder_results.detach();
        self.finder_heading.detach();
        self.search.placeholder("Find loaded messages…").visible(true);
        self.finder_results.visible(true);
        if modal {
            self.finder_heading.visible(false);
            self.modal_input.visible(false);
            self.modal_input_row.add(&self.search.grow(1.0)).visible(true);
            self.modal_body.detach();
            self.modal_buttons.detach();
            self.modal
                .add(&self.finder_results)
                .add(&self.modal_body.visible(true))
                .add(&self.modal_buttons);
            *self.dialog_controls.borrow_mut() = vec![
                self.search.as_any(),
                self.finder_results.as_any(),
                self.modal_body.as_any(),
            ];
        } else {
            self.read_by_header.visible(false);
            self.read_by_filter.visible(false);
            self.details_body.detach();
            self.details
                .add(&self.finder_heading.visible(true))
                .add(&self.search)
                .add(&self.finder_results)
                .add(&self.details_body);
        }
    }

    pub(super) fn render_message_find(&self, app: &App) {
        let (panel_active, modal_active) = self.find_surface_activity();
        if !panel_active && !modal_active {
            self.clear_hidden_find_surfaces();
            return;
        }
        let query = self.search.value().trim().to_lowercase();
        let model = self.model.borrow();
        let Some(view) = model.view.as_ref() else {
            return;
        };
        let matches: Vec<_> = model
            .snapshot
            .messages
            .iter()
            .filter(|message| {
                !query.is_empty() &&
                    message_interaction::navigable(message) &&
                    (self.find_body(message).to_lowercase().contains(&query) ||
                        message.sender.to_lowercase().contains(&query) ||
                        message.sender_id.to_lowercase().contains(&query))
            })
            .filter_map(|message| {
                message_interaction::Target::new(view, message).map(|target| (target, message))
            })
            .collect();
        let previous = self.finder.borrow().selected.clone();
        let changed = self.finder.borrow().query != query;
        let found = previous
            .as_ref()
            .and_then(|target| matches.iter().position(|(candidate, _)| candidate == target));
        let index = found.unwrap_or(0);
        let invalidated = previous.is_some() && found.is_none() && !changed;
        {
            let mut state = self.finder.borrow_mut();
            state.targets = matches.iter().map(|(target, _)| target.clone()).collect();
            state.query = query.clone();
            state.selected = if invalidated {
                None
            } else {
                state.targets.get(index).cloned()
            };
        }
        self.finder_results
            .options(matches.iter().map(|(_, message)| {
                (format!("{} · {}", message.sender, message.time), self.find_excerpt(message))
            }))
            .select(index);
        drop(model);
        self.size_find_results(app);
        self.render_find_preview(app);
    }

    fn size_find_results(&self, app: &App) {
        let cap = usize::from(app.size().1.saturating_sub(12).clamp(2, 8));
        let rows = self.finder.borrow().targets.len().saturating_mul(2).min(cap) as u16;
        self.finder_results.height(rows).min_height(0).grow(0.0).shrink(0.0);
    }

    fn render_find_preview(&self, app: &App) {
        let (panel_active, modal_active) = self.find_surface_activity();
        if !panel_active && !modal_active {
            self.clear_hidden_find_surfaces();
            return;
        }
        let modal = self.model.borrow().dialog == Some(Dialog::MessageFind);
        let body = if modal {
            &self.modal_body
        } else {
            &self.details_body
        };
        body.clear().content_gap(1);
        body.add(&button(app, "Back to source", {
            let ui = self.clone();
            move |cx| ui.back_from_find(cx)
        }));
        body.add(&Text::new(app, "Loaded messages only").fg(app.theme().muted).shrink(0.0));
        let target = self.finder.borrow().selected.clone();
        if let Some((index, _)) =
            target.as_ref().and_then(|target| self.resolve_message_target(target))
        {
            body.add(&Text::new(app, "Context preview").bold().shrink(0.0));
            let model = self.model.borrow();
            for message in model
                .snapshot
                .messages
                .iter()
                .skip(index.saturating_sub(1))
                .take(if index == 0 { 2 } else { 3 })
            {
                body.add(
                    &Text::new(
                        app,
                        format!(
                            "{} · {}\n{}",
                            message.sender,
                            message.time,
                            self.find_excerpt(message)
                        ),
                    )
                    .wrap(WrapMode::Word)
                    .shrink(0.0),
                );
            }
        } else {
            body.add(
                &Text::new(
                    app,
                    if self.search.value().trim().is_empty() {
                        "Type to find a loaded message."
                    } else {
                        "No loaded messages match."
                    },
                )
                .wrap(WrapMode::Word)
                .shrink(0.0),
            );
        }
        let nodes = body.children().iter().map(|node| node.downgrade()).collect();
        if modal {
            self.finder.borrow_mut().modal_nodes = nodes;
            self.clear_find_nodes(false);
        } else {
            self.finder.borrow_mut().panel_nodes = nodes;
            self.clear_find_nodes(true);
        }
    }

    fn jump_find_result(&self, app: &App) {
        let (panel_active, modal_active) = self.find_surface_activity();
        if !panel_active && !modal_active {
            return;
        }
        let Some(target) = self.finder.borrow().selected.clone() else {
            return;
        };
        // Resolve identity again at activation; the projection may have changed since selection.
        if self.resolve_message_target(&target).is_none() {
            self.render_message_find(app);
            return;
        }
        self.finder.borrow_mut().previewing = false;
        self.finder.borrow_mut().navigation_epoch += 1;
        self.dismiss_find_dialog(app);
        self.focus_message_target(app, &target);
        self.finder.borrow_mut().return_target = Some(target.clone());
        self.finder.borrow_mut().return_focus = app.focused().map(|control| control.downgrade());
        if let Some(card) = self.message_cards.borrow().get(&target).and_then(WeakWidget::upgrade) {
            let viewport = self.timeline.rect();
            let rect = card.rect();
            let margin = (f64::from(viewport.height) - f64::from(rect.height)).max(0.0) / 2.0;
            self.message_paging.set(true);
            self.timeline.scroll_by(0.0, rect.screen_y - viewport.screen_y - margin);
        }
        self.mark_read(app);
    }

    fn dismiss_find_dialog(&self, _app: &App) {
        if self.model.borrow().dialog == Some(Dialog::MessageFind) {
            self.model.borrow_mut().dialog = None;
            self.modal.visible(false);
            self.backdrop.visible(false);
            self.finder_results.visible(false);
            self.search.visible(false);
            self.sync_inline_image_opacity();
            self.clear_hidden_find_surfaces();
        }
    }
    fn back_from_find(&self, app: &App) {
        self.finder.borrow_mut().previewing = false;
        self.dismiss_find_dialog(app);
        self.finder.borrow_mut().navigation_epoch += 1;
        let epoch = self.finder.borrow().navigation_epoch;
        let Some(point) = self.finder.borrow().origin.clone() else {
            self.set_status("The source message is no longer available.");
            return;
        };
        if !self.focus_message_target(app, &point.target) {
            self.set_status("The source message is no longer available.");
            return;
        }
        self.finder.borrow_mut().return_target = Some(point.target.clone());
        self.finder.borrow_mut().return_focus = app.focused().map(|control| control.downgrade());
        self.message_paging.set(true);
        if let Some(card) = self
            .message_cards
            .borrow()
            .get(&point.target)
            .and_then(WeakWidget::upgrade)
        {
            let (x, y) = self.timeline.scroll_position();
            let origin =
                self.timeline.content_view().rect().screen_y + y - self.timeline.rect().screen_y;
            self.timeline
                .scroll_to(x, f64::from(card.rect().top) + origin - point.offset);
            let ui = self.clone();
            let once = Cell::new(true);
            card.on_resize(move |_, rect| {
                if !once.replace(false) ||
                    ui.finder.borrow().navigation_epoch != epoch ||
                    ui.model.borrow().view.as_ref() != Some(&point.target.view)
                {
                    return;
                }
                let (x, y) = ui.timeline.scroll_position();
                let origin =
                    ui.timeline.content_view().rect().screen_y + y - ui.timeline.rect().screen_y;
                ui.message_paging.set(true);
                ui.timeline.scroll_to(x, f64::from(rect.top) + origin - point.offset);
            });
        }
        self.mark_read(app);
    }

    fn find_surface_activity(&self) -> (bool, bool) {
        let state = self.finder.borrow();
        let model = self.model.borrow();
        (
            state.shown && !state.narrow && model.details_open,
            state.shown && model.dialog == Some(Dialog::MessageFind),
        )
    }
    fn clear_find_nodes(&self, modal: bool) {
        let nodes = {
            let mut state = self.finder.borrow_mut();
            if modal {
                std::mem::take(&mut state.modal_nodes)
            } else {
                std::mem::take(&mut state.panel_nodes)
            }
        };
        for node in nodes.into_iter().filter_map(|node| node.upgrade()) {
            node.detach();
        }
    }
    pub(super) fn clear_hidden_find_surfaces(&self) {
        let (panel_active, modal_active) = self.find_surface_activity();
        if !panel_active {
            self.clear_find_nodes(false);
        }
        if !modal_active {
            self.clear_find_nodes(true);
        }
        if !panel_active && !modal_active {
            self.finder_results.options(Vec::<(String, String)>::new());
            self.finder.borrow_mut().targets.clear();
        }
    }

    pub(super) fn close_message_find(&self, app: &App) {
        self.finder.borrow_mut().navigation_epoch += 1;
        self.finder.borrow_mut().shown = false;
        self.finder.borrow_mut().previewing = false;
        self.search.visible(false);
        self.finder_heading.visible(false);
        self.finder_results.visible(false);
        if self.model.borrow().dialog == Some(Dialog::MessageFind) {
            self.model.borrow_mut().dialog = None;
            self.modal.visible(false);
            self.backdrop.visible(false);
        }
        self.sync_inline_image_opacity();
        self.model.borrow_mut().details_open = false;
        self.clear_hidden_find_surfaces();
        let saved = self.finder.borrow().return_focus.clone();
        let exists = saved
            .as_ref()
            .and_then(WeakWidget::upgrade)
            .is_some_and(|control| control.is_shown() && dialog::is_attached(app, &control));
        dialog::restore_focus(app, saved, &self.composer);
        if !exists && let Some(target) = self.finder.borrow().return_target.clone() {
            self.focus_message_target(app, &target);
        }
        self.responsive(app);
        self.mark_read(app);
        let ui = self.clone();
        app.defer(move |cx| ui.mark_read(cx));
    }
    pub(super) fn suspend_message_find(&self) {
        self.finder.borrow_mut().shown = false;
        self.finder.borrow_mut().previewing = false;
        self.search.visible(false);
        self.finder_results.visible(false);
        self.finder_heading.visible(false);
        self.clear_hidden_find_surfaces();
    }
    pub(super) fn reset_message_find(&self, app: &App) {
        if self.finder.borrow().shown {
            self.close_message_find(app);
        }
        *self.finder.borrow_mut() = State::default();
        self.search.set_value("");
    }
    pub(super) fn reconcile_message_find_layout(&self, app: &App) {
        if !self.finder.borrow().shown {
            return;
        }
        self.size_find_results(app);
        let narrow = app.size().0 < 100;
        if narrow != self.finder.borrow().narrow {
            let focused = self.finder.borrow().previewing;
            self.finder.borrow_mut().narrow = narrow;
            if narrow {
                self.open_dialog(app, Dialog::MessageFind);
            } else {
                self.model.borrow_mut().dialog = None;
                self.modal.visible(false);
                self.backdrop.visible(false);
                self.mount_message_find(false);
                self.render_message_find(app);
            }
            if focused {
                self.search.focus();
            }
        }
    }
    pub(super) fn handle_message_find_key(&self, app: &App, key: &KeyEvent) -> bool {
        if !self.finder.borrow().shown ||
            self.model
                .borrow()
                .dialog
                .is_some_and(|dialog| dialog != Dialog::MessageFind)
        {
            return false;
        }
        let focused = self.search.is_focused() || self.finder_results.is_focused();
        let selected = self.navigation_action_with_argument(
            app,
            key,
            "conversation_search.controls",
            "conversation_search",
            super::keyboard_ui::navigation_defaults("conversation_search.controls"),
        );
        let operation = selected.as_ref().map(|(operation, _)| *operation);
        let next = operation == Some("search.next");
        let previous = operation == Some("search.previous");
        if next || previous {
            let input_focused = self.search.is_focused();
            if self.finder.borrow().narrow && self.model.borrow().dialog.is_none() {
                self.open_message_find(app);
            }
            let count = self.finder.borrow().targets.len();
            if count > 0 {
                let selected = self.finder_results.selected();
                let index = if previous {
                    (selected + count - 1) % count
                } else {
                    (selected + 1) % count
                };
                if !input_focused {
                    self.finder_results.focus();
                }
                self.finder_results.select(index);
                let target = self.finder.borrow().targets.get(index).cloned();
                self.finder.borrow_mut().selected = target;
                self.render_find_preview(app);
            }
            return true;
        }

        if operation == Some("search.source") &&
            (focused || self.details_focused(app) || self.invoking_message_target(app).is_some())
        {
            self.back_from_find(app);
            return true;
        }
        let panel_focus =
            self.details_focused(app) || self.model.borrow().dialog == Some(Dialog::MessageFind);
        if operation == Some("search.close") && (focused || panel_focus) {
            self.close_message_find(app);
            return true;
        }
        if (operation == Some("focus.next") || operation == Some("focus.previous")) &&
            (focused || panel_focus)
        {
            let body = if self.model.borrow().dialog == Some(Dialog::MessageFind) {
                &self.modal_body
            } else {
                &self.details_body
            };
            let mut controls = vec![
                self.search.as_any(),
                self.finder_results.as_any(),
                body.as_any(),
            ];
            controls.extend(body.children().into_iter().filter(|control| control.is_focusable()));
            if self.model.borrow().dialog != Some(Dialog::MessageFind) {
                controls.push(self.read_by_close.as_any());
            }
            let current = controls.iter().position(|control| control.is_focused()).unwrap_or(0);
            let next = if operation == Some("focus.previous") {
                (current + controls.len() - 1) % controls.len()
            } else {
                (current + 1) % controls.len()
            };
            controls[next].focus();
            return true;
        }
        if !focused {
            return false;
        }
        if operation == Some("search.close") {
            self.close_message_find(app);
            return true;
        }
        if operation == Some("selection.next") || operation == Some("selection.previous") {
            super::super::keyboard_surfaces::perform_select_navigation(
                &self.finder_results,
                if operation == Some("selection.next") {
                    SelectAction::MoveDown
                } else {
                    SelectAction::MoveUp
                },
                &selected.as_ref().unwrap().1,
            );
            return true;
        }
        if operation == Some("search.result.open") {
            self.jump_find_result(app);
            return true;
        }
        false
    }
}
