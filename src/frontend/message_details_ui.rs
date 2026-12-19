//! Explicit message inspection, safe reply quotes, and identity-based reference navigation.
use super::*;

#[derive(Clone)]
pub(super) struct ReturnPoint {
    pub(super) target: message_interaction::Target,
    pub(super) offset: f64,
}

struct PendingFocus {
    request: u64,
    view: ViewKey,
    event: String,
    completed: bool,
    origin: Option<ReturnPoint>,
    returning: Option<ReturnPoint>,
    snapshot: Option<Snapshot>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(super) enum Page {
    #[default]
    Members,
    Message,
    Readers,
    Reactions,
}

struct MediaReturn {
    target: message_interaction::Target,
    index: usize,
    image: Option<media::ImageAttachment>,
    audio: Option<crate::backend::audio::AudioAttachment>,
    video: Option<crate::backend::video::VideoAttachment>,
    item: Option<usize>,
}

#[derive(Default)]
pub(super) struct State {
    pub(super) page: Page,
    pub(super) parent: Page,
    pub(super) participant_scroll: (f64, f64),
    message_scroll: (f64, f64),
    media_return: Option<MediaReturn>,
    pub(super) target: Option<message_interaction::Target>,
    pub(super) shown: bool,
    narrow: bool,
    expanded: bool,
    gallery_page: usize,
    technical: bool,
    return_focus: Option<WeakWidget>,
    return_message: Option<message_interaction::Target>,
    resolved: Option<(message_interaction::Target, ReplyContext)>,
    resolving: Option<(u64, message_interaction::Target, String)>,
    following: Option<message_interaction::Target>,
    next_request: u64,
    pub(super) history: VecDeque<ReturnPoint>,
    pending_focus: Option<PendingFocus>,
    notification_focus: Option<u64>,
    navigating: bool,
    panel_nodes: Vec<WeakWidget>,
    modal_nodes: Vec<WeakWidget>,
    controls: Vec<(String, WeakWidget)>,
}

fn availability_label(state: ReplyAvailability) -> &'static str {
    match state {
        ReplyAvailability::NotLoaded => "Original message not loaded",
        ReplyAvailability::Loading => "Loading original message…",
        ReplyAvailability::Ready => "Original message",
        ReplyAvailability::Redacted => "Message removed",
        ReplyAvailability::UnableToDecrypt => "Unable to decrypt original message",
        ReplyAvailability::Offline => "Original unavailable while offline",
        ReplyAvailability::Inaccessible => "Original message is not accessible",
        ReplyAvailability::Unavailable => "Original message unavailable",
        ReplyAvailability::Unsupported => "Original message type is not supported",
    }
}

impl ClientUi {
    pub(super) fn cancel_notification_focus(&self) {
        let mut state = self.message_details.borrow_mut();
        state.pending_focus = None;
        state.notification_focus = None;
        state.next_request = state.next_request.wrapping_add(1);
    }

    pub(super) fn start_notification_focus(&self, app: &App, view: ViewKey, event: String) {
        self.start_reference_focus(app, view, event, None, None);
        let request = self
            .message_details
            .borrow()
            .pending_focus
            .as_ref()
            .map(|pending| pending.request);
        self.message_details.borrow_mut().notification_focus = request;
        if request.is_some() {
            self.set_status("Loading notification message…");
        }
    }

    #[cfg(test)]
    pub(super) fn notification_focus_request(&self) -> Option<u64> {
        self.message_details
            .borrow()
            .pending_focus
            .as_ref()
            .map(|pending| pending.request)
    }
    pub(super) fn selected_message_target(&self) -> Option<message_interaction::Target> {
        let model = self.model.borrow();
        message_interaction::Target::new(
            model.view.as_ref()?,
            model.snapshot.messages.get(model.selected_message?)?,
        )
    }

    pub(super) fn inspect_selected_message(&self, app: &App) {
        if let Some(target) = self.selected_message_target() {
            self.inspect_message(app, target);
        }
    }

    pub(super) fn inspector_visible(&self) -> bool {
        let state = self.message_details.borrow();
        state.page == Page::Message && state.shown && state.target.is_some()
    }

    pub(super) fn reset_message_details(&self) {
        let participants =
            matches!(self.message_details.borrow().page, Page::Readers | Page::Reactions);
        self.clear_inspector_nodes(false);
        self.clear_inspector_nodes(true);
        {
            let mut model = self.model.borrow_mut();
            model.read_by_target = None;
            model.read_by_in_panel = false;
            model.reaction_info = None;
        }
        let mut state = self.message_details.borrow_mut();
        state.page = Page::Members;
        state.parent = Page::Members;
        state.participant_scroll = (0.0, 0.0);
        state.message_scroll = (0.0, 0.0);
        state.target = None;
        state.media_return = None;
        state.resolved = None;
        state.resolving = None;
        state.following = None;
        state.shown = false;
        if !state.navigating {
            state.pending_focus = None;
            // Explicit room navigation invalidates pending reference completions.
            state.history.clear();
        }
        drop(state);
        if participants {
            self.details_body.clear();
            if matches!(self.model.borrow().dialog, Some(Dialog::ReadBy | Dialog::ReactionInfo)) {
                self.modal_body.clear();
            }
        }
        self.read_by_filter.visible(false).set_value("");
    }

    pub(super) fn inspect_message(&self, app: &App, target: message_interaction::Target) {
        if self.resolve_message_target(&target).is_none() {
            return;
        }
        self.suspend_message_find();
        let changed = self.message_details.borrow().target.as_ref() != Some(&target);
        if changed {
            let mut state = self.message_details.borrow_mut();
            state.target = Some(target.clone());
            state.message_scroll = (0.0, 0.0);
            state.expanded = false;
            state.gallery_page = 0;
            state.technical = false;
            state.resolved = None;
            state.resolving = None;
            state.return_focus = app.focused().map(|control| control.downgrade());
            state.return_message = Some(target.clone());
        }
        self.message_details.borrow_mut().shown = true;
        self.message_details.borrow_mut().page = Page::Message;
        {
            let mut model = self.model.borrow_mut();
            model.read_by_in_panel = false;
            model.read_by_target = None;
            model.details_open = true;
        }
        self.read_by_header.visible(false);
        self.read_by_filter.visible(false);
        if app.size().0 < 100 {
            self.message_details.borrow_mut().narrow = true;
            self.open_dialog(app, Dialog::MessageDetails);
            let position = self.message_details.borrow().message_scroll;
            self.modal_body.scroll_to(position.0, position.1);
        } else {
            self.message_details.borrow_mut().narrow = false;
            self.responsive(app);
            self.render_message_inspector(app);
            self.focus_details(app);
            let position = self.message_details.borrow().message_scroll;
            self.details_body.scroll_to(position.0, position.1);
        }
        let reply = self.reply_context(&target);
        if reply
            .as_ref()
            .is_some_and(|reply| reply.availability == ReplyAvailability::NotLoaded)
        {
            self.resolve_original(app, &target);
        }
    }

    pub(super) fn reconcile_inspector_message(&self) {
        let mut state = self.message_details.borrow_mut();
        // The backend owns bounded summary subscriptions and reuses the request ID for
        // invalidation. Prefer current loaded projection in reply_context; do not erase a
        // just-delivered off-window preview on an unrelated typing/receipt snapshot.
        let replacement = state.target.as_ref().and_then(|target| {
            let transaction = target.transaction_id.as_ref()?;
            let event = self
                .model
                .borrow()
                .snapshot
                .messages
                .iter()
                .find(|message| {
                    message.transaction_id.as_ref() == Some(transaction) && message.id.is_some()
                })
                .and_then(|message| message.id.clone())?;
            Some(message_interaction::Target {
                view: target.view.clone(),
                event,
                transaction_id: None,
            })
        });
        if let Some(replacement) = replacement {
            state.target = Some(replacement.clone());
            state.return_message = Some(replacement);
        }
        if let Some(target) = &state.target &&
            let Some((_, message)) = self.resolve_message_target(target) &&
            message.reply.as_ref().is_none_or(|reply| {
                !matches!(
                    reply.availability,
                    ReplyAvailability::NotLoaded | ReplyAvailability::Loading
                )
            })
        {
            // A loaded projection supersedes any fetched summary, including after redaction.
            state.resolved = None;
        }
    }

    fn reply_context(&self, target: &message_interaction::Target) -> Option<ReplyContext> {
        let (_, message) = self.resolve_message_target(target)?;
        let original = message.reply?;
        if !matches!(
            original.availability,
            ReplyAvailability::NotLoaded | ReplyAvailability::Loading
        ) {
            return Some(original);
        }
        self.message_details
            .borrow()
            .resolved
            .as_ref()
            .filter(|(source, resolved)| source == target && resolved.event == original.event)
            .map(|(_, reply)| reply.clone())
            .or(Some(original))
    }

    pub(super) fn add_reply_quote(
        &self,
        app: &App,
        card: &View,
        view: Option<&ViewKey>,
        message: &MessageItem,
    ) {
        let Some(target) = view.and_then(|view| message_interaction::Target::new(view, message))
        else {
            return;
        };
        let Some(reply) = self.reply_context(&target) else {
            return;
        };
        let description = if reply.availability == ReplyAvailability::Ready {
            format!(
                "{}: {}",
                reply.sender,
                reply.body.split_whitespace().collect::<Vec<_>>().join(" ")
            )
        } else {
            availability_label(reply.availability).into()
        };
        if !message_interaction::can_follow_original(message) {
            card.add(
                &Text::new(app, format!("↳ {description}"))
                    .height(1)
                    .min_width(0)
                    .wrap(WrapMode::None)
                    .truncate(true)
                    .fg(app.theme().muted)
                    .shrink(0.0),
            );
            return;
        }
        let ui = self.clone();
        let quote = components::action_text(
            app,
            &format!("↳ {description}"),
            ActionRole::Secondary,
            move |cx| {
                if cx.selected_text().is_none() {
                    ui.follow_original(cx, &target);
                }
            },
        )
        .height(1)
        .min_width(0)
        .wrap(WrapMode::None)
        .truncate(true)
        .fg(app.theme().muted)
        .shrink(0.0);
        card.add(&quote);
    }

    pub(super) fn render_message_inspector(&self, app: &App) {
        let (target, expanded, technical, narrow) = {
            let state = self.message_details.borrow();
            (state.target.clone(), state.expanded, state.technical, state.narrow)
        };
        let Some(target) = target else {
            return;
        };
        if narrow && self.model.borrow().dialog != Some(Dialog::MessageDetails) {
            self.clear_inspector_nodes(true);
            return;
        }
        self.clear_inspector_nodes(!narrow);
        let body = if narrow {
            &self.modal_body
        } else {
            &self.details_body
        };
        let position = body.scroll_position();
        // Child positions change when a notice, body expansion, or action disappears. Keep
        // focus by the control's meaning, and retain local keyboard ownership if it is gone.
        let focused_control =
            self.message_details.borrow().controls.iter().find_map(|(key, node)| {
                node.upgrade().filter(|node| node.is_focused()).map(|_| key.clone())
            });
        let had_focus = body.is_focused() || focused_control.is_some();
        self.message_details.borrow_mut().controls.clear();
        body.clear().content_gap(0);
        self.read_by_header.visible(false);
        self.read_by_filter.visible(false);
        if !narrow {
            body.add(&Text::new(app, "Message").bold().shrink(0.0));
        }
        let ui = self.clone();
        let members =
            self.inspector_control(app, "Members", move |cx| ui.show_inspector_members(cx));
        body.add(&members);
        if let Some((_, message)) = self.resolve_message_target(&target) {
            body.add(
                &Text::new(app, format!("{} · {}", message.sender, message.time))
                    .bold()
                    .wrap(WrapMode::Word)
                    .shrink(0.0),
            );
            if message.metadata.edited {
                body.add(&Text::new(app, "Edited").fg(app.theme().muted).shrink(0.0));
            }
            if message.replies > 0 {
                body.add(
                    &Text::new(app, format!("{} loaded replies", message.replies))
                        .fg(app.theme().muted)
                        .shrink(0.0),
                );
            }
            let media_exposed = message.rich_body.as_ref().is_none_or(|rich| !rich.has_spoilers()) ||
                self.spoilers_revealed(&message);
            if let Some(metadata) = &message.metadata.media &&
                media_exposed
            {
                self.add_media_metadata(app, body, metadata);
            }
            let location_body = View::new(app).shrink(0.0);
            self.render_location_details(app, &location_body, &message);
            body.add(&location_body);
            if let Some(audio) = &message.audio {
                let row = View::new(app).shrink(0.0);
                if let Some((play, expand)) = self.render_inline_audio(
                    app,
                    &row,
                    &crate::backend::audio::Target {
                        view: target.view.clone(),
                        event: target.event.clone(),
                        item: None,
                        owner: 0,
                    },
                    audio,
                ) {
                    for (operation, control) in [("play", play), ("expand", expand)] {
                        self.bind_details_control(&control);
                        self.message_details
                            .borrow_mut()
                            .controls
                            .push((format!("audio:main:{operation}"), control.downgrade()));
                    }
                }
                body.add(&row);
            }
            let export_target = crate::backend::audio::Target {
                view: target.view.clone(),
                event: target.event.clone(),
                item: None,
                owner: 0,
            };
            if let Some(attachment) = self.current_export(&export_target) {
                for (label, open) in [("Save attachment", false), ("Open externally", true)] {
                    if open && !crate::backend::attachments::can_offer_open(&attachment) {
                        continue;
                    }
                    let ui = self.clone();
                    let target = export_target.clone();
                    let attachment = attachment.clone();
                    body.add(&self.inspector_control(app, label, move |cx| {
                        ui.export_attachment(cx, target.clone(), attachment.clone(), open)
                    }));
                }
            }
            if !message.gallery.is_empty() && media_exposed {
                body.add(
                    &Text::new(app, format!("Attachments ({})", message.gallery.len()))
                        .bold()
                        .shrink(0.0),
                );
                let page = self
                    .message_details
                    .borrow()
                    .gallery_page
                    .min(message.gallery.len().saturating_sub(1) / 32);
                if message.gallery.len() > 32 {
                    body.add(
                        &Text::new(
                            app,
                            format!("Page {} of {}", page + 1, message.gallery.len().div_ceil(32)),
                        )
                        .fg(app.theme().muted)
                        .shrink(0.0),
                    );
                    for (label, next, enabled) in [
                        ("Previous attachments", page.saturating_sub(1), page > 0),
                        ("Next attachments", page + 1, (page + 1) * 32 < message.gallery.len()),
                    ] {
                        if enabled {
                            let ui = self.clone();
                            let expected = target.clone();
                            body.add(&self.inspector_control(app, label, move |cx| {
                                if ui.message_details.borrow().target.as_ref() == Some(&expected) &&
                                    ui.resolve_message_target(&expected).is_some()
                                {
                                    ui.message_details.borrow_mut().gallery_page = next;
                                    ui.render_message_inspector(cx);
                                }
                            }));
                        }
                    }
                }
                for item in message.gallery.iter().skip(page * 32).take(32) {
                    let number = item.index + 1;
                    let kind = item
                        .metadata
                        .as_ref()
                        .map(|metadata| media_kind_label(metadata.kind))
                        .unwrap_or("Other");
                    let heading = Text::new(app, format!("Attachment {number} · {kind}"))
                        .bold()
                        .wrap(WrapMode::Word)
                        .shrink(0.0)
                        .focusable(true);
                    self.bind_details_control(&heading);
                    self.message_details
                        .borrow_mut()
                        .controls
                        .push((format!("attachment:{number}"), heading.downgrade()));
                    body.add(&heading);
                    body.add(&Text::new(app, &item.label).wrap(WrapMode::Word).shrink(0.0));
                    if let Some(metadata) = &item.metadata {
                        self.add_media_metadata(app, body, metadata);
                    }
                    let probe = crate::backend::audio::Target {
                        view: target.view.clone(),
                        event: target.event.clone(),
                        item: Some(item.index),
                        owner: 0,
                    };
                    if let Some(audio) = &item.audio {
                        let row = View::new(app).shrink(0.0);
                        if let Some((play, expand)) =
                            self.render_inline_audio(app, &row, &probe, audio)
                        {
                            for (operation, control) in [("play", play), ("expand", expand)] {
                                self.bind_details_control(&control);
                                self.message_details.borrow_mut().controls.push((
                                    format!("audio:{}:{operation}", item.index),
                                    control.downgrade(),
                                ));
                            }
                        }
                        body.add(&row);
                    }
                    if let Some(expected) = item.video.clone() &&
                        self.video_item_target(&probe.view, &probe.event, probe.item)
                            .is_some_and(|target| target.video == expected)
                    {
                        let ui = self.clone();
                        let source = target.clone();
                        let probe = probe.clone();
                        body.add(&self.inspector_control(
                            app,
                            &format!("Play video {number}"),
                            move |cx| {
                                if ui
                                    .video_item_target(&probe.view, &probe.event, probe.item)
                                    .is_some_and(|target| target.video == expected)
                                {
                                    ui.remember_inspector_playback_return(
                                        &source,
                                        probe.item,
                                        None,
                                        Some(expected.clone()),
                                    );
                                    ui.open_gallery_video(
                                        cx,
                                        &probe.view,
                                        &probe.event,
                                        probe.item,
                                    );
                                }
                            },
                        ));
                    }
                    if let Some(expected) = item.export.clone() &&
                        self.current_export(&probe).as_ref() == Some(&expected)
                    {
                        for (label, open) in [
                            (format!("Save attachment {number}"), false),
                            (format!("Open attachment {number} externally"), true),
                        ] {
                            if open && !crate::backend::attachments::can_offer_open(&expected) {
                                continue;
                            }
                            let ui = self.clone();
                            let probe = probe.clone();
                            let expected = expected.clone();
                            body.add(&self.inspector_control(app, &label, move |cx| {
                                ui.export_attachment(cx, probe.clone(), expected.clone(), open)
                            }));
                        }
                    }
                    if let Some(image) = item.full_image.as_ref().or(item.image.as_ref()) {
                        let expected = image.clone();
                        let ui = self.clone();
                        let source = target.clone();
                        let index = item.index;
                        body.add(&self.inspector_control(
                            app,
                            &format!("View image {number}"),
                            move |cx| {
                                let current =
                                    ui.resolve_message_target(&source).and_then(|(_, message)| {
                                        message.original_image(Some(index)).cloned()
                                    });
                                if current.as_ref() == Some(&expected) {
                                    ui.remember_inspector_media_return(&source, index, &expected);
                                    ui.open_target_image(cx, &ImageTarget {
                                        room: source.view.room.clone(),
                                        event: source.event.clone(),
                                        item: Some(index),
                                    });
                                }
                            },
                        ));
                    }
                }
            }
            if let Some(explanation) =
                super::super::message_presentation::content_explanation(&message)
            {
                body.add(
                    &Text::new(app, explanation)
                        .fg(app.theme().muted)
                        .wrap(WrapMode::Word)
                        .shrink(0.0),
                );
            }
            if super::super::message_presentation::body_text(&message, true).is_some() {
                let visible = self.visible_message(&message);
                let body_text = visible.text.as_str();
                let text = Text::new(app, self.message_spans(&message, app.theme()))
                    .wrap(WrapMode::Word)
                    .selectable(true)
                    .shrink(0.0);
                if !expanded {
                    text.max_height(8);
                }
                body.add(&text);
                if expanded ||
                    body_text.lines().count() > 8 ||
                    unicode_width::UnicodeWidthStr::width(body_text) >
                        8 * body.rect().width.max(20.0) as usize
                {
                    let ui = self.clone();
                    body.add(&self.inspector_control(
                        app,
                        if expanded {
                            "Collapse message"
                        } else {
                            "Expand message"
                        },
                        move |cx| {
                            let expanded = ui.message_details.borrow().expanded;
                            ui.message_details.borrow_mut().expanded = !expanded;
                            ui.render_message_inspector(cx);
                        },
                    ));
                }
            }
            if let Some(rich) = message.rich_body.as_ref().filter(|rich| rich.has_spoilers()) {
                let ui = self.clone();
                let target = target.clone();
                let revision = rich.revision;
                let was_revealed = self.spoilers_revealed(&message);
                body.add(&self.inspector_control(
                    app,
                    if self.spoilers_revealed(&message) {
                        "Hide spoilers"
                    } else {
                        "Reveal spoilers"
                    },
                    move |cx| {
                        if ui.resolve_message_target(&target).is_some_and(|(_, message)| {
                            ui.spoilers_revealed(&message) == was_revealed
                        }) {
                            ui.toggle_spoilers(cx, &target, revision);
                        }
                    },
                ));
            }
            if let Some(reply) = self.reply_context(&target) {
                body.add(
                    &Text::new(
                        app,
                        if reply.sender.is_empty() {
                            "In reply to".into()
                        } else {
                            format!("In reply to {}", reply.sender)
                        },
                    )
                    .fg(app.theme().muted)
                    .shrink(0.0),
                );
                body.add(
                    &Text::new(
                        app,
                        if reply.availability == ReplyAvailability::Ready {
                            reply.body
                        } else {
                            availability_label(reply.availability).into()
                        },
                    )
                    .wrap(WrapMode::Word)
                    .shrink(0.0),
                );
                if message_interaction::can_follow_original(&message) &&
                    reply.availability != ReplyAvailability::Unsupported
                {
                    let ui = self.clone();
                    let original = target.clone();
                    let ready = matches!(
                        reply.availability,
                        ReplyAvailability::Ready |
                            ReplyAvailability::Redacted |
                            ReplyAvailability::UnableToDecrypt
                    );
                    body.add(&self.inspector_control(
                        app,
                        if ready {
                            "Jump to original"
                        } else {
                            "Load original"
                        },
                        move |cx| {
                            if ready {
                                ui.follow_original(cx, &original);
                            } else {
                                ui.resolve_original(cx, &original);
                            }
                        },
                    ));
                }
            }
            if message.id.is_some() && !message.pending {
                let ui = self.clone();
                let readers = target.clone();
                body.add(&self.inspector_control(app, "Readers", move |cx| {
                    ui.open_read_by(cx, readers.clone())
                }));
            }
            if !message.reactions.is_empty() || !message.reaction_details.is_empty() {
                let ui = self.clone();
                let reactions = target.clone();
                body.add(&self.inspector_control(app, "Reactions", move |cx| {
                    ui.open_reaction_info(cx, &reactions.view, &reactions.event, None);
                }));
            }
            let ui = self.clone();
            body.add(&self.inspector_control(app, "More details", move |cx| {
                let technical = ui.message_details.borrow().technical;
                ui.message_details.borrow_mut().technical = !technical;
                ui.render_message_inspector(cx);
            }));
            if technical {
                if !message.metadata.event_type.is_empty() {
                    body.add(
                        &Text::new(app, format!("Event type: {}", message.metadata.event_type))
                            .fg(app.theme().muted)
                            .wrap(WrapMode::Word)
                            .shrink(0.0),
                    );
                    if let Some(kind) = &message.metadata.message_type {
                        body.add(
                            &Text::new(app, format!("Message type: {kind}"))
                                .fg(app.theme().muted)
                                .wrap(WrapMode::Word)
                                .shrink(0.0),
                        );
                    }
                }
                if let Some(notice) = &message.content_notice {
                    body.add(
                        &Text::new(app, format!("Event type: {}", notice.event_type))
                            .fg(app.theme().muted)
                            .wrap(WrapMode::Word)
                            .shrink(0.0),
                    );
                    if let Some(message_type) = &notice.message_type {
                        body.add(
                            &Text::new(app, format!("Message type: {message_type}"))
                                .fg(app.theme().muted)
                                .wrap(WrapMode::Word)
                                .shrink(0.0),
                        );
                    }
                }
                body.add(
                    &Text::new(app, message.sender_id)
                        .fg(app.theme().muted)
                        .wrap(WrapMode::Word)
                        .shrink(0.0),
                );
                if let Some(event) = message.id {
                    body.add(
                        &Text::new(app, event.clone())
                            .fg(app.theme().muted)
                            .wrap(WrapMode::Word)
                            .shrink(0.0),
                    );
                    body.add(&self.inspector_control(app, "Copy event ID", move |cx| {
                        cx.copy_to_clipboard(&event);
                    }));
                }
            }
        } else {
            body.add(
                &Text::new(app, "This message is no longer available in the current history.")
                    .wrap(WrapMode::Word)
                    .fg(app.theme().muted),
            );
        }
        if narrow {
            let mut controls = vec![body.as_any()];
            controls.extend(self.inspector_focus_controls());
            controls.extend(
                self.modal_buttons
                    .children()
                    .into_iter()
                    .filter(|control| control.is_focusable()),
            );
            *self.dialog_controls.borrow_mut() = controls;
        }
        let nodes = body.children().iter().map(|node| node.downgrade()).collect();
        if narrow {
            self.message_details.borrow_mut().modal_nodes = nodes;
        } else {
            self.message_details.borrow_mut().panel_nodes = nodes;
        }
        body.scroll_to(position.0, position.1);
        if had_focus {
            let replacement = focused_control.and_then(|key| {
                self.message_details
                    .borrow()
                    .controls
                    .iter()
                    .find(|(candidate, _)| candidate == &key)
                    .and_then(|(_, node)| node.upgrade())
            });
            if let Some(control) = replacement {
                control.focus();
            } else {
                body.focus();
            }
        }
    }

    pub(super) fn inspector_focus_controls(&self) -> Vec<AnyWidget> {
        self.message_details
            .borrow()
            .controls
            .iter()
            .filter_map(|(_, control)| control.upgrade())
            .filter(|control| control.is_shown() && control.is_focusable())
            .collect()
    }

    pub(super) fn inspector_control(
        &self,
        app: &App,
        label: &str,
        action: impl Fn(&mut Cx<'_>) + 'static,
    ) -> Text {
        let result = components::action_text(app, label, ActionRole::Secondary, action);
        self.bind_details_control(&result);
        self.message_details
            .borrow_mut()
            .controls
            .push((label.to_owned(), result.downgrade()));
        result
    }

    fn clear_inspector_nodes(&self, modal: bool) {
        let nodes = {
            let mut state = self.message_details.borrow_mut();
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

    /// Shared containers may now belong to Members, Readers, Help, or Find. Detach
    /// only nodes this inspector created; never clear another feature's children.
    pub(super) fn clear_hidden_message_surfaces(&self) {
        let (shown, narrow) = {
            let state = self.message_details.borrow();
            (state.page == Page::Message && state.shown && state.target.is_some(), state.narrow)
        };
        let model = self.model.borrow();
        let panel_active = shown &&
            !narrow &&
            model.details_open &&
            !model.read_by_in_panel &&
            !self.finder.borrow().shown;
        let modal_active = shown && model.dialog == Some(Dialog::MessageDetails);
        drop(model);
        if !panel_active {
            self.clear_inspector_nodes(false);
        }
        if !modal_active {
            self.clear_inspector_nodes(true);
        }
        self.clear_hidden_find_surfaces();
    }

    pub(super) fn refresh_message_details(&self, app: &App) {
        self.clear_hidden_message_surfaces();
        let narrow = self.message_details.borrow().narrow;
        if self.inspector_visible() &&
            !self.model.borrow().read_by_in_panel &&
            !self.finder.borrow().shown &&
            ((narrow && self.model.borrow().dialog == Some(Dialog::MessageDetails)) ||
                (!narrow && self.model.borrow().details_open))
        {
            self.render_message_inspector(app);
        }
    }

    fn remember_inspector_media_return(
        &self,
        target: &message_interaction::Target,
        index: usize,
        image: &media::ImageAttachment,
    ) {
        let narrow = self.message_details.borrow().narrow;
        let position = if narrow {
            self.modal_body.scroll_position()
        } else {
            self.details_body.scroll_position()
        };
        let mut state = self.message_details.borrow_mut();
        if state.page == Page::Message && state.shown && state.target.as_ref() == Some(target) {
            state.message_scroll = position;
            state.media_return = Some(MediaReturn {
                target: target.clone(),
                index,
                image: Some(image.clone()),
                audio: None,
                video: None,
                item: Some(index),
            });
        }
    }

    pub(super) fn remember_inspector_playback_return(
        &self,
        target: &message_interaction::Target,
        item: Option<usize>,
        audio: Option<crate::backend::audio::AudioAttachment>,
        video: Option<crate::backend::video::VideoAttachment>,
    ) {
        let position = if self.message_details.borrow().narrow {
            self.modal_body.scroll_position()
        } else {
            self.details_body.scroll_position()
        };
        let mut state = self.message_details.borrow_mut();
        if state.page == Page::Message && state.shown && state.target.as_ref() == Some(target) {
            state.message_scroll = position;
            state.media_return = Some(MediaReturn {
                target: target.clone(),
                index: item.unwrap_or(0),
                image: None,
                audio,
                video,
                item,
            });
        }
    }
    pub(super) fn cancel_inspector_media_return(&self) {
        self.message_details.borrow_mut().media_return = None;
    }

    pub(super) fn resume_inspector_after_media(&self, app: &App) {
        let returning = self.message_details.borrow_mut().media_return.take();
        let Some(returning) = returning else {
            return;
        };
        let same_page = {
            let state = self.message_details.borrow();
            state.page == Page::Message &&
                state.shown &&
                state.target.as_ref() == Some(&returning.target)
        };
        if !same_page {
            return;
        }
        let Some((_, current)) = self.resolve_message_target(&returning.target) else {
            return;
        };
        let same_image = returning.image.as_ref().is_some_and(|expected| {
            current.original_image(Some(returning.index)) == Some(expected)
        });
        let probe = crate::backend::audio::Target {
            view: returning.target.view.clone(),
            event: returning.target.event.clone(),
            item: returning.item,
            owner: 0,
        };
        let same_audio = returning
            .audio
            .as_ref()
            .is_some_and(|expected| self.current_audio(&probe).as_ref() == Some(expected));
        let same_video = returning.video.as_ref().is_some_and(|expected| {
            self.video_item_target(&probe.view, &probe.event, probe.item)
                .is_some_and(|target| target.video == *expected)
        });
        self.inspect_message(app, returning.target);
        let body = if self.message_details.borrow().narrow {
            &self.modal_body
        } else {
            &self.details_body
        };
        if same_image || same_audio || same_video {
            let label = if same_audio {
                returning
                    .item
                    .map_or("Play audio".into(), |index| format!("Play audio {}", index + 1))
            } else if same_video {
                returning
                    .item
                    .map_or("Play video".into(), |index| format!("Play video {}", index + 1))
            } else {
                format!("View image {}", returning.index + 1)
            };
            let control = self
                .message_details
                .borrow()
                .controls
                .iter()
                .find(|(key, _)| key == &label)
                .and_then(|(_, node)| node.upgrade());
            if let Some(control) = control {
                control.focus();
            }
        } else {
            body.focus();
        }
    }

    pub(super) fn close_message_inspector(&self, app: &App) {
        self.close_context_surface(app);
    }

    pub(super) fn close_context_surface(&self, app: &App) {
        let modal = matches!(
            self.model.borrow().dialog,
            Some(Dialog::MessageDetails | Dialog::ReadBy | Dialog::ReactionInfo)
        );
        if self.model.borrow().read_by_in_panel ||
            matches!(self.model.borrow().dialog, Some(Dialog::ReadBy | Dialog::ReactionInfo))
        {
            let body = if modal {
                &self.modal_body
            } else {
                &self.details_body
            };
            self.message_details.borrow_mut().participant_scroll = body.scroll_position();
        }
        if self.message_details.borrow().page == Page::Message {
            self.message_details.borrow_mut().message_scroll = if modal {
                self.modal_body.scroll_position()
            } else {
                self.details_body.scroll_position()
            };
        }
        self.message_details.borrow_mut().shown = false;
        self.model.borrow_mut().details_open = false;
        if modal {
            self.model.borrow_mut().dialog = None;
            self.model.borrow_mut().dialog_epoch += 1;
            self.modal.visible(false);
            self.backdrop.visible(false);
            self.modal_body.clear();
            self.dialog_controls.borrow_mut().clear();
            self.dialog_actions.borrow_mut().clear();
            self.sync_inline_image_opacity();
        }
        self.clear_hidden_message_surfaces();
        if matches!(self.message_details.borrow().page, Page::Readers | Page::Reactions) {
            self.details_body.clear();
        }
        let (saved, target) = {
            let state = self.message_details.borrow();
            (state.return_focus.clone(), state.return_message.clone())
        };
        if let Some(saved) = saved.and_then(|saved| saved.upgrade()).filter(|saved| {
            saved.is_shown() && saved.is_focusable() && dialog::is_attached(app, saved)
        }) {
            saved.focus();
        } else if target
            .as_ref()
            .is_some_and(|target| self.focus_message_target(app, target))
        {
            // A live rebuild replaced the invoker: recover its stable message identity.
        } else {
            self.composer.focus();
        }
        self.responsive(app);
    }

    pub(super) fn dismiss_unavailable_participants(&self, app: &App) {
        self.close_context_surface(app);
        {
            let mut model = self.model.borrow_mut();
            model.read_by_target = None;
            model.read_by_in_panel = false;
            model.reaction_info = None;
        }
        {
            let mut state = self.message_details.borrow_mut();
            state.page = Page::Members;
            state.parent = Page::Members;
            state.target = None;
            state.shown = false;
        }
        self.details_body.clear();
        self.read_by_filter.visible(false).set_value("");
        self.set_status("That message is no longer available.");
    }

    pub(super) fn begin_participant_page(
        &self,
        app: &App,
        page: Page,
        target: &message_interaction::Target,
    ) {
        let from_message = self.inspector_visible() &&
            self.message_details.borrow().page == Page::Message &&
            (self.details.is_shown() ||
                self.model.borrow().dialog == Some(Dialog::MessageDetails));
        let same = self.message_details.borrow().page == page &&
            self.model.borrow().read_by_target.as_ref() == Some(target);
        if !same {
            let position = if self.model.borrow().dialog == Some(Dialog::MessageDetails) {
                self.modal_body.scroll_position()
            } else {
                self.details_body.scroll_position()
            };
            let mut state = self.message_details.borrow_mut();
            if from_message {
                state.message_scroll = position;
            }
            state.parent = if from_message {
                Page::Message
            } else {
                Page::Members
            };
            state.page = page;
            state.shown = true;
            state.participant_scroll = (0.0, 0.0);
            if !from_message {
                state.return_focus = app.focused().map(|control| control.downgrade());
                state.return_message =
                    self.focused_message_target(app).or_else(|| self.focused_read_marker(app));
            }
        }
    }

    fn add_media_metadata(&self, app: &App, body: &ScrollBox, metadata: &MediaMetadata) {
        let mut facts = Vec::new();
        if let Some(mime) = &metadata.mime {
            facts.push(format!("Type: {mime}"));
        }
        if let Some(size) = metadata.size_bytes {
            facts.push(format!("Size: {size} bytes"));
        }
        if let (Some(width), Some(height)) = (metadata.width, metadata.height) {
            facts.push(format!("Dimensions: {width} × {height}"));
        }
        if let Some(duration) = metadata.duration_ms {
            facts.push(format!("Duration: {duration} ms"));
        }
        for fact in facts {
            body.add(&Text::new(app, fact).fg(app.theme().muted).wrap(WrapMode::Word).shrink(0.0));
        }
    }

    pub(super) fn return_from_readers(&self, app: &App) {
        let inspector = self.message_details.borrow().parent == Page::Message;
        self.message_details.borrow_mut().participant_scroll =
            if self.model.borrow().read_by_in_panel {
                self.details_body.scroll_position()
            } else {
                self.modal_body.scroll_position()
            };
        if matches!(self.model.borrow().dialog, Some(Dialog::ReadBy | Dialog::ReactionInfo)) {
            self.model.borrow_mut().dialog = None;
            self.modal.visible(false);
            self.backdrop.visible(false);
            self.modal_body.clear();
        }
        self.model.borrow_mut().reaction_info = None;
        {
            let mut model = self.model.borrow_mut();
            model.read_by_in_panel = false;
            model.read_by_target = None;
        }
        if inspector {
            self.message_details.borrow_mut().shown = true;
            self.message_details.borrow_mut().page = Page::Message;
            if app.size().0 < 100 {
                self.message_details.borrow_mut().narrow = true;
                self.open_dialog(app, Dialog::MessageDetails);
                let position = self.message_details.borrow().message_scroll;
                self.modal_body.scroll_to(position.0, position.1).focus();
            } else {
                self.message_details.borrow_mut().narrow = false;
                self.model.borrow_mut().details_open = true;
                self.render_message_inspector(app);
                let position = self.message_details.borrow().message_scroll;
                self.details_body.scroll_to(position.0, position.1).focus();
            }
        } else {
            self.show_inspector_members(app);
        }
    }

    fn show_inspector_members(&self, app: &App) {
        self.message_details.borrow_mut().target = None;
        self.message_details.borrow_mut().shown = false;
        self.message_details.borrow_mut().page = Page::Members;
        if self.model.borrow().dialog == Some(Dialog::MessageDetails) {
            self.close_dialog(app);
        }
        self.model.borrow_mut().read_by_in_panel = false;
        self.model.borrow_mut().read_by_target = None;
        self.model.borrow_mut().reaction_info = None;
        self.read_by_filter.visible(false);
        self.model.borrow_mut().details_open = app.size().0 >= 100;
        self.responsive(app);
        self.render_details(app);
        self.focus_details(app);
    }

    pub(super) fn reconcile_message_details_layout(&self, app: &App) {
        if self.finder.borrow().shown ||
            !self.inspector_visible() ||
            self.model.borrow().read_by_in_panel
        {
            return;
        }
        let narrow = self.message_details.borrow().narrow;
        if app.size().0 < 100 &&
            self.model.borrow().details_open &&
            self.model.borrow().dialog.is_none()
        {
            let position = self.details_body.scroll_position();
            self.message_details.borrow_mut().narrow = true;
            self.open_dialog(app, Dialog::MessageDetails);
            self.modal_body.scroll_to(position.0, position.1);
        } else if app.size().0 >= 100 &&
            narrow &&
            self.model.borrow().dialog == Some(Dialog::MessageDetails)
        {
            let position = self.modal_body.scroll_position();
            self.message_details.borrow_mut().narrow = false;
            self.model.borrow_mut().dialog = None;
            self.modal.visible(false);
            self.backdrop.visible(false);
            self.modal_body.clear();
            self.dialog_controls.borrow_mut().clear();
            self.dialog_actions.borrow_mut().clear();
            self.sync_inline_image_opacity();
            self.render_message_inspector(app);
            self.details_body.scroll_to(position.0, position.1).focusable(true).focus();
        } else if app.size().0 >= 100 && narrow {
            // Closing/replacing a compact dialog can leave only its identity.
            // Reopening the panel must render into the current wide surface.
            self.message_details.borrow_mut().narrow = false;
            if self.model.borrow().details_open {
                self.render_message_inspector(app);
            }
        }
    }

    pub(super) fn handle_message_details_key(&self, app: &App, key: &KeyEvent) -> bool {
        if self.finder.borrow().shown {
            return false;
        }
        let modal = self.model.borrow().dialog == Some(Dialog::MessageDetails);
        let readers_modal =
            matches!(self.model.borrow().dialog, Some(Dialog::ReadBy | Dialog::ReactionInfo));
        if (self.model.borrow().read_by_in_panel && self.details_focused(app)) || readers_modal {
            let operation = self.navigation_action(
                app,
                key,
                "context.readers",
                "readers",
                super::keyboard_ui::navigation_defaults("context.readers"),
            );
            if operation == Some("context.close") {
                self.close_context_surface(app);
                return true;
            }
            if operation == Some("context.leave") {
                if readers_modal {
                    self.close_context_surface(app);
                } else {
                    self.leave_details(app);
                }
                return true;
            }
            if matches!(operation, Some("focus.next" | "focus.previous")) {
                let focus_body = if readers_modal {
                    &self.modal_body
                } else {
                    &self.details_body
                };
                let controls: Vec<_> = if readers_modal {
                    self.dialog_controls
                        .borrow()
                        .iter()
                        .filter(|control| control.is_shown() && control.is_focusable())
                        .cloned()
                        .collect()
                } else {
                    let mut controls =
                        vec![self.read_by_filter.as_any(), self.details_body.as_any()];
                    controls.extend(
                        self.details_body
                            .children()
                            .into_iter()
                            .filter(|control| control.is_shown() && control.is_focusable()),
                    );
                    controls.push(self.read_by_close.as_any());
                    controls
                        .into_iter()
                        .filter(|control| control.is_shown() && control.is_focusable())
                        .collect()
                };
                if controls.is_empty() {
                    self.set_status("No controls are available in this surface.");
                    return true;
                }
                let current = controls.iter().position(|control| control.is_focused());
                let next = if operation == Some("focus.previous") {
                    current.map_or(controls.len() - 1, |index| {
                        (index + controls.len() - 1) % controls.len()
                    })
                } else {
                    current.map_or(0, |index| (index + 1) % controls.len())
                };
                controls[next].focus();
                if focus_body.children().iter().any(|child| child.id() == controls[next].id()) {
                    focus_body.scroll_into_view(&controls[next]);
                }
                return true;
            }
            let readers_body = if readers_modal {
                &self.modal_body
            } else {
                &self.details_body
            };
            if self.read_by_filter.is_focused() && operation == Some("context.filter.leave") {
                if self.read_by_filter.value().is_empty() {
                    readers_body.focus();
                } else {
                    self.read_by_filter.set_value("");
                    self.render_read_by(app);
                }
                return true;
            }
            if readers_body.is_focused() {
                if operation == Some("context.parent") {
                    self.return_from_readers(app);
                    return true;
                }
                if operation == Some("context.filter.focus") {
                    self.read_by_filter.focus();
                    return true;
                }
                let scroll = if operation == Some("scroll.row.down") {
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
                } else {
                    None
                };
                if let Some(scroll) = scroll {
                    readers_body.perform(scroll);
                    return true;
                }
            }
            return false;
        }
        let panel = self.inspector_visible() && self.details_focused(app);
        if (!modal && !panel) || app.selected_text().is_some() {
            return false;
        }
        let operation = self.navigation_action(
            app,
            key,
            "context.inspector",
            "message_details",
            super::keyboard_ui::navigation_defaults("context.inspector"),
        );
        if operation == Some("context.close") {
            self.close_message_inspector(app);
            return true;
        }
        let body = if modal {
            &self.modal_body
        } else {
            &self.details_body
        };
        if body.is_focused() {
            if operation == Some("context.parent") {
                self.show_inspector_members(app);
                return true;
            }
            if operation == Some("message.original") {
                let target = self.message_details.borrow().target.clone();
                if let Some(target) = target {
                    self.follow_original(app, &target);
                }
                return true;
            }
            let scroll = if operation == Some("scroll.row.down") {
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
            } else {
                None
            };
            if let Some(scroll) = scroll {
                body.perform(scroll);
                return true;
            }
        }
        false
    }

    fn resolve_original(&self, app: &App, target: &message_interaction::Target) {
        let Some(reply) = self.reply_context(target) else {
            return;
        };
        if target.event.is_empty() {
            return;
        }
        let request = {
            let mut state = self.message_details.borrow_mut();
            if state
                .resolving
                .as_ref()
                .is_some_and(|(_, source, event)| source == target && event == &reply.event) &&
                reply.availability == ReplyAvailability::Loading
            {
                return;
            }
            state.next_request = state.next_request.wrapping_add(1);
            let request = state.next_request;
            state.resolving = Some((request, target.clone(), reply.event.clone()));
            state.resolved = Some((target.clone(), ReplyContext {
                availability: ReplyAvailability::Loading,
                ..reply.clone()
            }));
            request
        };
        self.refresh_message_details(app);
        self.emit(app, Intent::ResolveReply {
            view: target.view.clone(),
            source: target.event.clone(),
            target: reply.event,
            request,
        });
    }

    pub(super) fn reply_resolved(
        &self,
        app: &App,
        view: ViewKey,
        source: String,
        request: u64,
        context: ReplyContext,
    ) {
        let valid = {
            let state = self.message_details.borrow();
            state.resolving.as_ref().is_some_and(|(pending, target, event)| {
                *pending == request &&
                    target.view == view &&
                    target.event == source &&
                    event == &context.event &&
                    self.model.borrow().view.as_ref() == Some(&view)
            })
        };
        if !valid {
            return;
        }
        let mut state = self.message_details.borrow_mut();
        let (_, target, _) = state.resolving.as_ref().unwrap().clone();
        let follow = state.following.take().filter(|source| source == &target);
        let available = matches!(
            context.availability,
            ReplyAvailability::Ready |
                ReplyAvailability::Redacted |
                ReplyAvailability::UnableToDecrypt
        );
        let failure = availability_label(context.availability);
        let needs_cached_context = self
            .resolve_message_target(&target)
            .and_then(|(_, message)| message.reply)
            .is_some_and(|reply| {
                matches!(
                    reply.availability,
                    ReplyAvailability::NotLoaded | ReplyAvailability::Loading
                )
            });
        state.resolved = needs_cached_context.then_some((target, context));
        drop(state);
        self.render_timeline(app);
        self.refresh_message_details(app);
        if let Some(source) = follow {
            if available {
                self.follow_original(app, &source);
            } else {
                self.set_status(failure);
            }
        }
    }

    pub(super) fn capture_return_point(&self, target: message_interaction::Target) -> ReturnPoint {
        let offset = self
            .message_cards
            .borrow()
            .get(&target)
            .and_then(WeakWidget::upgrade)
            .map(|card| card.rect().screen_y - self.timeline.rect().screen_y)
            .unwrap_or(0.0);
        ReturnPoint { target, offset }
    }

    pub(super) fn follow_original(&self, app: &App, source: &message_interaction::Target) {
        if self
            .resolve_message_target(source)
            .is_none_or(|(_, message)| !message_interaction::can_follow_original(&message))
        {
            self.set_status("This message has no original that can be followed here.");
            return;
        }
        let Some(reply) = self.reply_context(source) else {
            self.set_status("This message has no original to follow.");
            return;
        };
        if source.event == reply.event || reply.availability == ReplyAvailability::Unsupported {
            self.set_status("This original message cannot be followed here.");
            return;
        }
        if source.transaction_id.is_some() {
            self.set_status("Wait for this message to be sent before following its original.");
            return;
        }
        if !matches!(
            reply.availability,
            ReplyAvailability::Ready |
                ReplyAvailability::Redacted |
                ReplyAvailability::UnableToDecrypt
        ) {
            self.message_details.borrow_mut().following = Some(source.clone());
            self.resolve_original(app, source);
            return;
        }
        let view = ViewKey {
            room: source.view.room.clone(),
            thread: reply.thread.clone(),
        };
        let origin = self.capture_return_point(source.clone());
        self.start_reference_focus(app, view, reply.event, Some(origin), None);
    }

    pub(super) fn back_to_reference(&self, app: &App) {
        let point = self.message_details.borrow_mut().history.pop_back();
        let Some(point) = point else {
            self.set_status("No message jump to return from.");
            return;
        };
        self.start_reference_focus(
            app,
            point.target.view.clone(),
            point.target.event.clone(),
            None,
            Some(point),
        );
    }

    fn start_reference_focus(
        &self,
        app: &App,
        view: ViewKey,
        event: String,
        origin: Option<ReturnPoint>,
        returning: Option<ReturnPoint>,
    ) {
        self.message_details.borrow_mut().notification_focus = None;
        if self.model.borrow().dialog == Some(Dialog::MessageDetails) {
            self.close_message_inspector(app);
        }
        self.search.set_value("").visible(false);
        let request = {
            let mut state = self.message_details.borrow_mut();
            state.next_request = state.next_request.wrapping_add(1);
            state.next_request
        };
        let target = message_interaction::Target {
            view: view.clone(),
            event: event.clone(),
            transaction_id: None,
        };
        let loaded = self.resolve_message_target(&target).is_some();
        self.message_details.borrow_mut().pending_focus = Some(PendingFocus {
            request,
            view: view.clone(),
            event: event.clone(),
            completed: loaded,
            origin,
            returning,
            snapshot: None,
        });
        if loaded {
            self.finish_reference_focus(app);
        } else {
            self.set_status("Loading original message…");
            self.emit(app, Intent::FocusEvent { view, event, request });
        }
    }

    pub(super) fn event_focused(
        &self,
        app: &App,
        view: ViewKey,
        event: String,
        request: u64,
        result: Result<(), String>,
    ) {
        let valid = self
            .message_details
            .borrow()
            .pending_focus
            .as_ref()
            .is_some_and(|pending| {
                pending.request == request &&
                    pending.view == view &&
                    pending.event == event &&
                    self.model
                        .borrow()
                        .view
                        .as_ref()
                        .is_some_and(|current| current.room == view.room)
            });
        if !valid {
            return;
        }
        if let Err(error) = result {
            let failed = self.message_details.borrow_mut().pending_focus.take().unwrap();
            if let Some(point) = failed.returning {
                self.message_details.borrow_mut().history.push_back(point);
            }
            if self.message_details.borrow_mut().notification_focus.take() == Some(request) {
                self.set_status(
                    "Opened the conversation; the notification message could not be loaded.",
                );
            } else {
                self.set_status(error);
            }
            return;
        }
        let snapshot = {
            let mut state = self.message_details.borrow_mut();
            let pending = state.pending_focus.as_mut().unwrap();
            pending.completed = true;
            pending.snapshot.take()
        };
        if let Some(snapshot) = snapshot {
            self.receive(app, BackendEvent::Snapshot(snapshot));
        }
        self.finish_reference_focus(app);
    }

    pub(super) fn stage_reference_snapshot(&self, app: &App, snapshot: &Snapshot) -> bool {
        let destination = {
            let state = self.message_details.borrow();
            let Some(pending) = state.pending_focus.as_ref() else {
                return false;
            };
            if snapshot.view.as_ref() != Some(&pending.view) ||
                !snapshot
                    .messages
                    .iter()
                    .any(|message| message.id.as_deref() == Some(&pending.event)) ||
                self.model.borrow().view.as_ref() == Some(&pending.view)
            {
                return false;
            }
            (pending.view.clone(), pending.completed)
        };
        if !destination.1 {
            self.message_details.borrow_mut().pending_focus.as_mut().unwrap().snapshot =
                Some(snapshot.clone());
            return true;
        }
        self.cancel_read_observation(app);
        self.reset_history_scroll(app);
        {
            let mut model = self.model.borrow_mut();
            if let Some(old) = model.view.clone() {
                let draft = std::mem::take(&mut model.draft);
                if draft.is_empty() {
                    model.drafts.remove(&old);
                } else {
                    model.drafts.insert(old, draft);
                }
            }
            model.draft = model.drafts.remove(&destination.0).unwrap_or_default();
            model.view = Some(destination.0);
            model.selected_message = None;
        }
        {
            let mut state = self.message_details.borrow_mut();
            state.target = None;
            state.shown = false;
            state.resolving = None;
            state.resolved = None;
        }
        self.composer.set_text(&self.model.borrow().draft.text);
        self.render_context();
        false
    }

    pub(super) fn finish_reference_focus(&self, app: &App) {
        let target = {
            let state = self.message_details.borrow();
            let Some(pending) = state.pending_focus.as_ref().filter(|pending| pending.completed)
            else {
                return;
            };
            message_interaction::Target {
                view: pending.view.clone(),
                event: pending.event.clone(),
                transaction_id: None,
            }
        };
        if self.resolve_message_target(&target).is_none() {
            return;
        }
        let pending = self.message_details.borrow_mut().pending_focus.take().unwrap();
        if let Some(origin) = pending.origin {
            let mut state = self.message_details.borrow_mut();
            state.history.push_back(origin);
            if state.history.len() > 20 {
                state.history.pop_front();
            }
        }
        // Move the native focus anchor before rebuilding. Otherwise render_timeline
        // restores the source card and its queued focus event can override the jump.
        self.focus_message_target(app, &target);
        self.render_timeline(app);
        self.focus_message_target(app, &target);
        if let Some(point) = pending.returning {
            // A rebuilt card has no measured geometry until native layout. A deferred
            // task can run before that layout and turn a negative saved row into a
            // large positive offset. Restore from the new card's first real rectangle.
            self.message_paging.set(true);
            if let Some(card) = self
                .message_cards
                .borrow()
                .get(&point.target)
                .and_then(WeakWidget::upgrade)
            {
                let ui = self.clone();
                let once = Cell::new(true);
                let generation = self.message_details.borrow().next_request;
                card.on_resize(move |_, rect| {
                    if !once.replace(false) ||
                        ui.message_details.borrow().next_request != generation ||
                        ui.model.borrow().view.as_ref() != Some(&point.target.view)
                    {
                        return;
                    }
                    // A newly inserted child's screen_y is reported before its parent's
                    // translation is applied. Its parent-relative top is already solved.
                    // Compute the absolute scroll from that stable content coordinate,
                    // not the transient screen_y or a relative pending scroll request.
                    let (x, y) = ui.timeline.scroll_position();
                    let content_origin = ui.timeline.content_view().rect().screen_y + y -
                        ui.timeline.rect().screen_y;
                    let desired = f64::from(rect.top) + content_origin - point.offset;
                    ui.message_paging.set(true);
                    ui.timeline.scroll_to(x, desired);
                });
            }
        }
    }
}

fn media_kind_label(kind: MediaKind) -> &'static str {
    match kind {
        MediaKind::Image => "Image",
        MediaKind::Video => "Video",
        MediaKind::Audio => "Audio",
        MediaKind::File => "File",
        MediaKind::Other => "Other",
    }
}
