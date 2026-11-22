//! One attachment review flow for typed paths, pasted screenshots, and native selection.
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::super::attachment::{self, Inspection};
use super::*;

type Picker = Rc<dyn Fn(Option<&Path>) -> Result<Option<PathBuf>, String>>;

pub(super) struct AttachmentState {
    pub rows: u16,
    generation: u64,
    path: Option<PathBuf>,
    result: Option<Result<Inspection, String>>,
    feedback: Option<String>,
    picture: Option<ImageView>,
    pub(super) confirm_when_ready: bool,
    preparing: bool,
    limit_checked: bool,
    maximum: Option<u64>,
    view: Option<ViewKey>,
    last_directory: Option<PathBuf>,
    picker: Picker,
}

impl Default for AttachmentState {
    fn default() -> Self {
        Self {
            rows: 0,
            generation: 0,
            path: None,
            result: None,
            feedback: None,
            picture: None,
            confirm_when_ready: false,
            preparing: false,
            limit_checked: false,
            maximum: None,
            view: None,
            last_directory: None,
            picker: Rc::new(attachment::browse),
        }
    }
}

#[derive(Clone)]
struct Inspected {
    epoch: u64,
    generation: u64,
    path: PathBuf,
    result: Result<Inspection, String>,
}

fn publish_inspection(proxy: &AppProxy, message: Inspected) {
    loop {
        match proxy.send(message.clone()) {
            Ok(()) | Err(opentui::app::ProxyError::Closed) => return,
            Err(opentui::app::ProxyError::Full) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}

fn input_path(value: &str) -> Option<PathBuf> {
    let value = value.trim();
    (!value.is_empty()).then(|| PathBuf::from(shellexpand::tilde(value).as_ref()))
}

impl ClientUi {
    pub(super) fn attachment_target_problem(&self) -> Option<String> {
        if let Some(problem) = self.compose_problem() {
            return Some(problem);
        }
        let model = self.model.borrow();
        let Some(view) = model.view.as_ref() else {
            return Some("Choose a room before attaching a file.".into());
        };
        if view.thread.is_some() {
            return Some(
                "Attachments in threads are not supported yet. Open the main room to attach a file.".into(),
            );
        }
        model
            .snapshot
            .rooms
            .iter()
            .any(|room| {
                room.id == view.room && matches!(room.kind, RoomKind::Invite | RoomKind::Space)
            })
            .then(|| "Open a joined conversation to attach a file.".to_owned())
    }

    pub(super) fn bind_attachment(&self, app: &App) {
        let ui = self.clone();
        components::activate(&self.upload_browse, move |cx| ui.browse_attachment(cx));
        let ui = self.clone();
        app.on_message(move |cx, message: &Inspected| ui.attachment_inspected(cx, message.clone()));
    }

    pub(super) fn clear_attachment(&self) {
        self.modal_input.focusable(true);
        let mut state = self.attachment.borrow_mut();
        state.generation += 1;
        state.path = None;
        state.result = None;
        state.picture = None;
        state.feedback = None;
        state.confirm_when_ready = false;
        state.preparing = false;
        state.limit_checked = self.demo;
        state.maximum = None;
        state.view = None;
        state.rows = 0;
    }

    pub(super) fn open_attachment(&self, app: &App) {
        self.clear_attachment();
        self.attachment.borrow_mut().view = self.model.borrow().view.clone();
        self.modal_input.placeholder("Paste or type a file path");
        self.register_dialog_action(app, &self.upload_browse, ActionRole::Secondary);
        self.modal_buttons.add(&self.dialog_primary(app, "Attach", {
            let ui = self.clone();
            move |cx| ui.submit_attachment(cx)
        }));
        self.modal_buttons.add(&self.dialog_button(app, "Close · Esc", {
            let ui = self.clone();
            move |cx| ui.close_dialog(cx)
        }));
        self.render_attachment(app);
        if !self.demo {
            let owner = self.model.borrow().dialog_epoch;
            self.emit(app, Intent::CheckUploadLimit { owner });
        }
    }

    pub(super) fn receive_upload_limit(
        &self,
        app: &App,
        owner: u64,
        result: Result<Option<u64>, String>,
    ) {
        if self.model.borrow().dialog != Some(Dialog::Upload) ||
            self.model.borrow().dialog_epoch != owner
        {
            return;
        }
        {
            let mut state = self.attachment.borrow_mut();
            state.limit_checked = true;
            state.maximum = result.ok().flatten();
        }
        self.render_attachment(app);
        if self.attachment.borrow().confirm_when_ready {
            self.submit_attachment(app);
        }
    }

    pub(super) fn attachment_prepared(&self, app: &App, owner: u64, result: Result<(), String>) {
        let active = {
            let model = self.model.borrow();
            model.dialog == Some(Dialog::Upload) && model.dialog_epoch == owner
        };
        if !active {
            if let Err(error) = result {
                self.set_status(error);
            }
            return;
        }
        self.attachment.borrow_mut().preparing = false;
        match result {
            Ok(()) => {
                self.close_dialog(app);
                self.set_status("Attachment queued");
            },
            Err(error) => {
                self.attachment.borrow_mut().feedback = Some(error);
                self.render_attachment(app);
            },
        }
    }

    pub(super) fn browse_attachment(&self, app: &App) {
        if self.model.borrow().dialog != Some(Dialog::Upload) || self.attachment.borrow().preparing
        {
            return;
        }
        let (picker, last) = {
            let state = self.attachment.borrow();
            (state.picker.clone(), state.last_directory.clone())
        };
        let path = input_path(&self.modal_input.value());
        let initial = path
            .as_deref()
            .and_then(|path| {
                if path.is_dir() {
                    Some(path)
                } else {
                    path.parent().filter(|parent| parent.is_dir())
                }
            })
            .or(last.as_deref());
        // A terminal app has no Cocoa event loop: macOS requires the synchronous panel
        // on this main UI thread. Selection only returns a path; it never sends a file.
        match picker(initial) {
            Ok(Some(path)) => {
                let Some(value) = path.to_str() else {
                    self.attachment.borrow_mut().feedback =
                        Some("This file path cannot be displayed. Choose a UTF-8 path.".into());
                    self.render_attachment(app);
                    return;
                };
                self.attachment.borrow_mut().last_directory = path.parent().map(Path::to_path_buf);
                self.modal_input.set_value(value);
                self.attachment_path_changed(app);
            },
            Ok(None) => {}, // Cancelling preserves the existing path and preview.
            Err(error) => {
                self.attachment.borrow_mut().feedback = Some(error);
                self.render_attachment(app);
            },
        }
        self.modal_input.focus();
        app.request_redraw();
    }

    pub(super) fn attachment_path_changed(&self, app: &App) {
        if self.attachment.borrow().preparing {
            return;
        }
        let path = input_path(&self.modal_input.value());
        let generation = {
            let mut state = self.attachment.borrow_mut();
            state.generation += 1;
            state.path = path.clone();
            state.result = None;
            state.feedback = None;
            state.picture = None;
            state.confirm_when_ready = false;
            state.generation
        };
        self.modal_body.scroll_to(0.0, 0.0);
        self.render_attachment(app);
        let Some(path) = path else { return };
        let ui = self.clone();
        let epoch = self.model.borrow().dialog_epoch;
        // Debounce typing, including a whole bracketed paste, before touching the filesystem.
        app.set_timeout(Duration::from_millis(120), move |cx| {
            if ui.model.borrow().dialog != Some(Dialog::Upload) ||
                ui.model.borrow().dialog_epoch != epoch ||
                ui.attachment.borrow().generation != generation
            {
                return;
            }
            let proxy = cx.proxy();
            std::thread::spawn(move || {
                let result = attachment::inspect(&path);
                publish_inspection(&proxy, Inspected { epoch, generation, path, result });
            });
        });
    }

    fn attachment_inspected(&self, app: &App, message: Inspected) {
        if self.model.borrow().dialog != Some(Dialog::Upload) ||
            self.model.borrow().dialog_epoch != message.epoch ||
            self.attachment.borrow().generation != message.generation ||
            self.attachment.borrow().path.as_ref() != Some(&message.path)
        {
            return;
        }
        self.attachment.borrow_mut().result = Some(message.result);
        self.render_attachment(app);
        if self.attachment.borrow().confirm_when_ready {
            self.submit_attachment(app);
        }
    }

    pub(super) fn render_attachment(&self, app: &App) {
        if self.model.borrow().dialog != Some(Dialog::Upload) {
            return;
        }
        self.modal_body.clear().content_gap(1);
        let (result, path, feedback) = {
            let state = self.attachment.borrow();
            (state.result.clone(), state.path.clone(), state.feedback.clone())
        };
        let theme = app.theme();
        let mut rows = 0;
        let mut oversized = false;
        match result {
            Some(Ok(info)) => {
                self.modal_body
                    .add(&Text::new(app, &info.name).bold().height(1).shrink(0.0));
                let dimensions =
                    info.dimensions.map_or(String::new(), |(w, h)| format!(" · {w} × {h}"));
                self.modal_body.add(
                    &Text::new(
                        app,
                        format!(
                            "{} · {}{dimensions}",
                            humansize::format_size(info.size, humansize::DECIMAL),
                            info.mime
                        ),
                    )
                    .fg(theme.muted)
                    .wrap(WrapMode::Word)
                    .shrink(0.0),
                );
                rows = 3;
                if let Err(error) = super::super::upload_limits::check_attachment(
                    info.size,
                    self.attachment.borrow().maximum,
                ) {
                    self.modal_body.add(
                        &Text::new(app, error).fg(theme.error).wrap(WrapMode::Word).shrink(0.0),
                    );
                    rows += 3;
                    oversized = true;
                }
                if !self.attachment.borrow().limit_checked {
                    self.modal_body.add(
                        &Text::new(app, "Checking server upload limit…").fg(theme.muted).height(1),
                    );
                    rows += 2;
                }
                if let Some(bytes) = info.thumbnail {
                    let existing = self.attachment.borrow().picture.clone();
                    if let Some(picture) =
                        existing.or_else(|| media::preview(app, &bytes, 44, 8).ok())
                    {
                        self.modal_body.add(&picture);
                        self.attachment.borrow_mut().picture = Some(picture);
                        rows += 9;
                    }
                }
                if let Some(error) = info.preview_error {
                    self.modal_body.add(
                        &Text::new(app, error).fg(theme.muted).wrap(WrapMode::Word).shrink(0.0),
                    );
                    rows += 3;
                }
            },
            Some(Err(error)) => {
                self.modal_body
                    .add(&Text::new(app, error).fg(theme.error).wrap(WrapMode::Word).shrink(0.0));
                rows = 2;
            },
            None if path.is_some() => {
                self.modal_body
                    .add(&Text::new(app, "Loading preview…").fg(theme.muted).height(1));
                rows = 1;
            },
            None => {},
        }
        let preparing = self.attachment.borrow().preparing;
        let blocked = self.attachment_target_problem();
        if let Some(problem) = &blocked {
            self.modal_body
                .add(&Text::new(app, problem).fg(theme.error).wrap(WrapMode::Word));
            rows += 3;
        }
        if let Some(feedback) = feedback {
            self.modal_body.add(
                &Text::new(app, feedback)
                    .fg(if preparing { theme.muted } else { theme.error })
                    .wrap(WrapMode::Word)
                    .shrink(0.0),
            );
            rows += 3;
        }
        self.attachment.borrow_mut().rows = rows;
        self.modal_input.focusable(!preparing && blocked.is_none());
        components::set_action_enabled(
            app,
            &self.upload_browse,
            ActionRole::Secondary,
            !preparing && blocked.is_none(),
        );
        for (control, role, _) in self.dialog_actions.borrow().iter() {
            if *role == ActionRole::Primary {
                components::set_action_enabled(
                    app,
                    control,
                    *role,
                    !oversized && !preparing && blocked.is_none(),
                );
            }
        }
        self.modal_body.visible(rows > 0);
        self.responsive(app);
    }

    pub(super) fn resize_attachment_preview(&self, width: u16) {
        if let Some(picture) = self.attachment.borrow().picture.as_ref() {
            let modal_width = width
                .saturating_sub(if width >= 8 { 4 } else { 0 })
                .min(Dialog::Upload.max_width());
            let padding = if modal_width < 34 { 2 } else { 4 };
            picture.width(modal_width.saturating_sub(2 + padding).clamp(1, 44));
        }
    }

    pub(super) fn submit_attachment(&self, app: &App) {
        if self.attachment.borrow().preparing {
            return;
        }
        if self.model.borrow().dialog != Some(Dialog::Upload) {
            return;
        }
        if let Some(problem) = self.attachment_target_problem() {
            self.attachment.borrow_mut().feedback = Some(problem);
            self.attachment.borrow_mut().confirm_when_ready = false;
            self.render_attachment(app);
            return;
        }
        let Some(path) = input_path(&self.modal_input.value()) else {
            return;
        };
        if self.attachment.borrow().path.as_ref() != Some(&path) {
            self.attachment_path_changed(app);
        }
        let (view, result, checked, maximum) = {
            let state = self.attachment.borrow();
            (state.view.clone(), state.result.clone(), state.limit_checked, state.maximum)
        };
        let Some(view) = view else {
            self.attachment.borrow_mut().feedback =
                Some("Choose a room before attaching a file.".into());
            self.render_attachment(app);
            return;
        };
        match result {
            Some(Ok(info)) => {
                if super::super::upload_limits::check_attachment(info.size, maximum).is_err() {
                    self.attachment.borrow_mut().confirm_when_ready = false;
                    self.render_attachment(app);
                    self.modal_input.focus();
                    return;
                }
                if !checked {
                    self.attachment.borrow_mut().confirm_when_ready = true;
                    return;
                }
                let owner = self.model.borrow().dialog_epoch;
                self.attachment.borrow_mut().preparing = true;
                self.attachment.borrow_mut().feedback = Some("Preparing attachment…".into());
                self.render_attachment(app);
                self.emit(app, Intent::Upload {
                    view,
                    path: path.to_string_lossy().into_owned(),
                    owner,
                });
                if self.demo {
                    self.close_dialog(app);
                }
            },
            Some(Err(_)) => {
                self.attachment.borrow_mut().confirm_when_ready = false;
                self.modal_input.focus();
            },
            None => self.attachment.borrow_mut().confirm_when_ready = true,
        }
    }
}

#[cfg(test)]
#[path = "attachment_ui_tests.rs"]
mod tests;
