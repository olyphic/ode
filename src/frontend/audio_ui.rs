//! Explicit, exact-target audio playback and acknowledgement-based A/V handoff.
use std::sync::atomic::{AtomicU64, Ordering};

use super::*;
use crate::backend::{attachments, audio};

static NEXT_OWNER: AtomicU64 = AtomicU64::new(1);
const MAX_REMEMBERED_AUDIO: usize = 32;
#[derive(Clone)]
pub(super) struct Session {
    pub(super) target: audio::Target,
    pub(super) audio: audio::AudioAttachment,
    position: u64,
    duration: Option<u64>,
    phase: AudioViewerState,
    muted: bool,
    retiring: bool,
    stopped: bool,
    error: Option<String>,
    inline: bool,
    restart_on_play: bool,
}
#[derive(Clone)]
enum Pending {
    Video {
        target: audio::Target,
        video: crate::backend::video::VideoAttachment,
    },
    External {
        target: audio::Target,
        attachment: attachments::Attachment,
    },
}
type InlineUpdate = Box<dyn Fn(&App, Option<&Session>)>;

struct Inline {
    target: audio::Target,
    attachment: audio::AudioAttachment,
    root: WeakWidget,
    #[cfg(test)]
    play_control: WeakWidget,
    #[cfg(test)]
    expand_control: WeakWidget,
    update: InlineUpdate,
}
fn same_target(left: &audio::Target, right: &audio::Target) -> bool {
    left.view == right.view && left.event == right.event && left.item == right.item
}
fn timestamp(milliseconds: u64) -> String {
    let seconds = milliseconds / 1000;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}
#[derive(Default)]
pub(super) struct AudioUi {
    pub(super) session: Option<Session>,
    pending: Option<Pending>,
    controls: Vec<Inline>,
    remembered: VecDeque<Session>,
    account: Option<String>,
}
impl ClientUi {
    fn ensure_audio_account(&self, app: &App) {
        let account = self.model.borrow().user_id.clone();
        let owner = {
            let mut state = self.audio.borrow_mut();
            if state.account.as_deref() == Some(account.as_str()) {
                return;
            }
            let owner = state
                .session
                .take()
                .filter(|session| !session.stopped)
                .map(|session| session.target.owner);
            state.remembered.clear();
            state.pending = None;
            state.account = Some(account);
            owner
        };
        if let Some(owner) = owner {
            self.emit(app, Intent::StopAudio { owner });
        }
    }
    pub(super) fn clear_audio_memory(&self, app: &App) {
        self.release_audio(app);
        self.audio.borrow_mut().remembered.clear();
    }
    fn remember_audio(&self) {
        let Some(mut session) = self.audio.borrow().session.clone() else {
            return;
        };
        if self.current_audio(&session.target).as_ref() != Some(&session.audio) {
            return;
        }
        if session.restart_on_play {
            session.position = 0;
        }
        session.stopped = true;
        session.retiring = false;
        session.phase = if session.phase == AudioViewerState::Failed {
            AudioViewerState::Failed
        } else if session.position > 0 {
            AudioViewerState::Paused
        } else {
            AudioViewerState::Stopped
        };
        let mut state = self.audio.borrow_mut();
        state.remembered.retain(|old| !same_target(&old.target, &session.target));
        state.remembered.push_back(session);
        while state.remembered.len() > MAX_REMEMBERED_AUDIO {
            state.remembered.pop_front();
        }
    }
    fn remembered_audio(
        &self,
        target: &audio::Target,
        attachment: &audio::AudioAttachment,
    ) -> Option<Session> {
        self.audio
            .borrow()
            .remembered
            .iter()
            .rev()
            .find(|session| same_target(&session.target, target) && session.audio == *attachment)
            .cloned()
    }
    fn prune_remembered_audio(&self) {
        let view = {
            let model = self.model.borrow();
            if model.view != model.snapshot.view {
                return;
            }
            model.view.clone()
        };
        let Some(view) = view else {
            return;
        };
        let stale: Vec<_> = self
            .audio
            .borrow()
            .remembered
            .iter()
            .filter(|session| session.target.view == view)
            .cloned()
            .collect();
        let stale: Vec<_> = stale
            .into_iter()
            .filter(|session| self.current_audio(&session.target).as_ref() != Some(&session.audio))
            .map(|session| session.target)
            .collect();
        self.audio
            .borrow_mut()
            .remembered
            .retain(|session| !stale.iter().any(|target| same_target(target, &session.target)));
    }
    fn with_audio_message<T>(
        &self,
        target: &audio::Target,
        project: impl FnOnce(&MessageItem) -> T,
    ) -> Option<T> {
        let model = self.model.borrow();
        if model.view.as_ref() != Some(&target.view) ||
            model.snapshot.view.as_ref() != Some(&target.view)
        {
            return None;
        }
        let message = model
            .snapshot
            .messages
            .iter()
            .find(|message| message.id.as_deref() == Some(&target.event))?;
        if message.pending ||
            message.send_queue.is_some() ||
            message.content_notice.is_some() ||
            (message.rich_body.as_ref().is_some_and(|rich| rich.has_spoilers()) &&
                !self.spoilers_revealed(message))
        {
            return None;
        }
        Some(project(message))
    }
    pub(super) fn audio_message(&self, target: &audio::Target) -> Option<MessageItem> {
        self.with_audio_message(target, Clone::clone)
    }
    pub(super) fn current_audio(&self, target: &audio::Target) -> Option<audio::AudioAttachment> {
        self.with_audio_message(target, |message| {
            match target.item {
                None => message.audio.clone(),
                Some(index) => {
                    message
                        .gallery
                        .iter()
                        .find(|item| item.index == index)
                        .and_then(|item| item.audio.clone())
                },
            }
        })
        .flatten()
    }
    pub(super) fn current_export(&self, target: &audio::Target) -> Option<attachments::Attachment> {
        self.with_audio_message(target, |message| {
            match target.item {
                None => message.export.clone(),
                Some(index) => {
                    message
                        .gallery
                        .iter()
                        .find(|item| item.index == index)
                        .and_then(|item| item.export.clone())
                },
            }
        })
        .flatten()
    }
    #[cfg(test)]
    pub(super) fn open_message_audio(
        &self,
        app: &App,
        view: &ViewKey,
        event: &str,
        item: Option<usize>,
    ) {
        self.start_audio(app, view, event, item, true, false);
    }
    fn start_audio(
        &self,
        app: &App,
        view: &ViewKey,
        event: &str,
        item: Option<usize>,
        expanded: bool,
        inline: bool,
    ) {
        self.ensure_audio_account(app);
        let target = audio::Target {
            view: view.clone(),
            event: event.into(),
            item,
            owner: NEXT_OWNER.fetch_add(1, Ordering::Relaxed),
        };
        let Some(attachment) = self.current_audio(&target) else {
            return;
        };
        self.remember_audio();
        let remembered = self.remembered_audio(&target, &attachment);
        let start_position_ms = remembered.as_ref().map_or(0, |session| session.position);
        let duration = remembered
            .as_ref()
            .map_or(attachment.duration_ms, |session| session.duration);
        self.release_videos(app);
        if !expanded && self.model.borrow().dialog == Some(Dialog::Audio) {
            self.close_dialog(app);
        }
        self.audio.borrow_mut().pending = None;
        self.audio.borrow_mut().session = Some(Session {
            target: target.clone(),
            audio: attachment.clone(),
            position: start_position_ms,
            duration,
            phase: AudioViewerState::Loading,
            muted: false,
            retiring: false,
            stopped: false,
            error: None,
            inline,
            restart_on_play: false,
        });
        if expanded {
            self.show_audio_panel(app);
        }
        self.refresh_inline_audio(app);
        self.emit(app, Intent::PlayAudio { target, audio: attachment, start_position_ms });
    }
    pub(super) fn play_inline_audio(
        &self,
        app: &App,
        view: &ViewKey,
        event: &str,
        item: Option<usize>,
    ) {
        self.ensure_audio_account(app);
        let probe = audio::Target {
            view: view.clone(),
            event: event.into(),
            item,
            owner: 0,
        };
        let Some(attachment) = self.current_audio(&probe) else {
            return;
        };
        let session = self.audio.borrow().session.clone();
        if let Some(session) = session &&
            same_target(&session.target, &probe) &&
            session.audio == attachment
        {
            if !session.retiring &&
                !matches!(session.phase, AudioViewerState::Loading | AudioViewerState::Seeking)
            {
                self.audio_action(app, AudioAction::Toggle);
            }
        } else {
            self.start_audio(app, view, event, item, false, true);
        }
    }
    pub(super) fn expand_audio(
        &self,
        app: &App,
        target: &audio::Target,
        expected: &audio::AudioAttachment,
    ) {
        self.ensure_audio_account(app);
        if self.current_audio(target).as_ref() != Some(expected) {
            return;
        }
        let matching = self.audio.borrow().session.as_ref().is_some_and(|session| {
            same_target(&session.target, target) && session.audio == *expected
        });
        if !matching {
            // Expansion alone is presentation; it never creates a sounding owner.
            // A different active track must be retired before replacing its control surface.
            if self
                .audio
                .borrow()
                .session
                .as_ref()
                .is_some_and(|session| !session.stopped)
            {
                self.set_status("Stop the current audio before expanding another track.");
                return;
            }
            let remembered = self.remembered_audio(target, expected);
            let mut target = target.clone();
            target.owner = NEXT_OWNER.fetch_add(1, Ordering::Relaxed);
            self.audio.borrow_mut().session = Some(Session {
                target,
                audio: expected.clone(),
                position: remembered.as_ref().map_or(0, |session| session.position),
                duration: remembered
                    .as_ref()
                    .map_or(expected.duration_ms, |session| session.duration),
                phase: AudioViewerState::Stopped,
                muted: false,
                retiring: false,
                stopped: true,
                error: None,
                inline: true,
                restart_on_play: false,
            });
        }
        if let Some(message) = self.audio_message(target) &&
            let Some(source) = message_interaction::Target::new(&target.view, &message)
        {
            self.remember_inspector_playback_return(
                &source,
                target.item,
                Some(expected.clone()),
                None,
            );
        }
        self.show_audio_panel(app);
    }
    fn show_audio_panel(&self, app: &App) {
        let Some(session) = self.audio.borrow().session.clone() else {
            return;
        };
        let Some(message) = self.audio_message(&session.target) else {
            return;
        };
        self.open_dialog(app, Dialog::Audio);
        if let Some(viewer) = self.audio_viewer.borrow().as_ref() {
            viewer.reset(app);
            let caption = self.visible_message(&message).text;
            viewer.set_caption(if caption.trim().is_empty() {
                if session.audio.voice {
                    "Voice message"
                } else {
                    "Audio"
                }
            } else {
                &caption
            });
            viewer.set_waveform(&session.audio.waveform);
            viewer.set_progress(session.position, session.duration);
            viewer.set_seek_enabled(app, session.duration.is_some() && !session.stopped);
            viewer.set_muted(app, session.muted);
            let export = self.current_export(&session.target);
            viewer.set_export_enabled(
                app,
                export.is_some(),
                export.as_ref().is_some_and(attachments::can_offer_open),
            );
            viewer.set_state(app, session.phase);
            viewer.set_close_label(if session.inline { "Collapse" } else { "Close" });
            if let Some(error) = &session.error {
                viewer.set_status(error);
            }
        }
    }
    pub(super) fn hide_audio_panel(&self, app: &App) {
        let inline = self.audio.borrow().session.as_ref().is_some_and(|session| session.inline);
        if !inline {
            self.reset_audio_viewer(app);
            return;
        }
        if let Some(viewer) = self.audio_viewer.borrow().as_ref() {
            viewer.root.visible(false);
            viewer.reset(app);
        }
    }
    pub(super) fn prune_inline_audio(&self, _app: &App) {
        self.audio
            .borrow_mut()
            .controls
            .retain(|control| control.root.upgrade().is_some());
    }
    pub(super) fn refresh_inline_audio(&self, app: &App) {
        self.ensure_audio_account(app);
        self.prune_inline_audio(app);
        let state = self.audio.borrow();
        for control in &state.controls {
            let current = state
                .session
                .as_ref()
                .filter(|session| {
                    same_target(&session.target, &control.target) &&
                        session.audio == control.attachment
                })
                .or_else(|| {
                    state.remembered.iter().rev().find(|session| {
                        same_target(&session.target, &control.target) &&
                            session.audio == control.attachment
                    })
                });
            (control.update)(app, current);
        }
    }
    pub(super) fn render_audio(&self, app: &App, card: &View, message: &MessageItem) {
        let Some(view) = self.model.borrow().view.clone() else {
            return;
        };
        let Some(event) = &message.id else {
            return;
        };
        if let Some(attachment) = &message.audio {
            self.render_inline_audio(
                app,
                card,
                &audio::Target {
                    view: view.clone(),
                    event: event.clone(),
                    item: None,
                    owner: 0,
                },
                attachment,
            );
        }
    }
    pub(super) fn render_inline_audio(
        &self,
        app: &App,
        card: &View,
        target: &audio::Target,
        attachment: &audio::AudioAttachment,
    ) -> Option<(Text, Text)> {
        if self.current_audio(target).as_ref() != Some(attachment) {
            return None;
        }
        let row = View::new(app)
            .row()
            .flex_wrap(Wrap::Wrap)
            .align_items(Align::Center)
            .gap(1)
            .shrink(0.0);
        let play = components::compact_action_label(app, "Play");
        let waveform = Text::new(app, "").height(1).shrink(0.0);
        let time = Text::new(app, "").fg(app.theme().muted).height(1).shrink(0.0);
        let expand = components::compact_action_label(app, "Expand");
        row.add(&play).add(&waveform).add(&time).add(&expand);
        card.add(&row);
        components::activate(&play, {
            let ui = self.clone();
            let target = target.clone();
            let expected = attachment.clone();
            let control = play.downgrade();
            move |cx| {
                if control
                    .upgrade()
                    .is_some_and(|control| control.is_shown() && dialog::is_attached(cx, &control)) &&
                    ui.current_audio(&target).as_ref() == Some(&expected)
                {
                    ui.play_inline_audio(cx, &target.view, &target.event, target.item);
                }
            }
        });
        components::activate(&expand, {
            let ui = self.clone();
            let target = target.clone();
            let expected = attachment.clone();
            let control = expand.downgrade();
            move |cx| {
                if control
                    .upgrade()
                    .is_some_and(|control| control.is_shown() && dialog::is_attached(cx, &control))
                {
                    ui.expand_audio(cx, &target, &expected);
                }
            }
        });
        let controls = (play.clone(), expand.clone());
        #[cfg(test)]
        let play_control = play.downgrade();
        #[cfg(test)]
        let expand_control = expand.downgrade();
        let play = play.downgrade_typed();
        let waveform = waveform.downgrade_typed();
        let time = time.downgrade_typed();
        let samples: Vec<_> = attachment.waveform.iter().copied().take(256).collect();
        let duration = attachment.duration_ms;
        self.prune_inline_audio(app);
        self.audio.borrow_mut().controls.push(Inline {
            target: target.clone(),
            attachment: attachment.clone(),
            root: row.downgrade(),
            #[cfg(test)]
            play_control,
            #[cfg(test)]
            expand_control,
            update: Box::new(move |app, session| {
                let (Some(play), Some(waveform), Some(time)) =
                    (play.upgrade(), waveform.upgrade(), time.upgrade())
                else {
                    return;
                };
                let phase = session.map_or(AudioViewerState::Stopped, |session| session.phase);
                let busy = session.is_some_and(|session| session.retiring) ||
                    matches!(phase, AudioViewerState::Loading | AudioViewerState::Seeking);
                let label = match phase {
                    AudioViewerState::Playing => "Pause",
                    AudioViewerState::Paused => "Resume",
                    AudioViewerState::Buffering => "Buffering",
                    AudioViewerState::Loading => "Loading",
                    AudioViewerState::Seeking => "Seeking",
                    AudioViewerState::Stopping => "Stopping",
                    AudioViewerState::Failed => "Retry",
                    _ => "Play",
                };
                play.set_text(label).mouse_pointer(if busy {
                    MousePointer::DEFAULT
                } else {
                    MousePointer::POINTER
                });
                components::restyle_compact_action(app, &play);
                let columns = if app.size().0 < 65 { 10 } else { 24 };
                let bars = if samples.is_empty() {
                    "─".repeat(columns)
                } else {
                    super::super::audio_viewer::waveform_text(&samples, columns)
                };
                let position = session.map_or(0, |session| session.position);
                let duration = session.map_or(duration, |session| session.duration);
                let head = duration.filter(|duration| *duration > 0).map(|duration| {
                    (((u128::from(position.min(duration)) * columns as u128) / u128::from(duration))
                        as usize)
                        .min(columns.saturating_sub(1))
                });
                let theme = app.theme();
                waveform.set_text(
                    bars.chars()
                        .enumerate()
                        .map(|(index, bar)| {
                            Span::styled(
                                if head == Some(index) { '┃' } else { bar }.to_string(),
                                Style::new().fg(if head.is_some_and(|head| index <= head) {
                                    theme.accent
                                } else {
                                    theme.muted
                                }),
                            )
                        })
                        .collect::<Vec<_>>(),
                );
                time.set_text(format!(
                    "{} / {}",
                    timestamp(position),
                    duration.map(timestamp).unwrap_or_else(|| "?".into())
                ))
                .fg(theme.muted);
            }),
        });
        self.refresh_inline_audio(app);
        Some(controls)
    }
    pub(super) fn release_audio(&self, app: &App) {
        self.remember_audio();
        let owner = {
            let mut state = self.audio.borrow_mut();
            let Some(session) = state.session.as_mut() else {
                return;
            };
            if session.retiring || session.stopped {
                return;
            }
            session.retiring = true;
            session.phase = AudioViewerState::Stopping;
            session.target.owner
        };
        if let Some(viewer) = self.audio_viewer.borrow().as_ref() {
            viewer.set_state(app, AudioViewerState::Stopping);
        }
        self.refresh_inline_audio(app);
        self.emit(app, Intent::StopAudio { owner });
    }
    pub(super) fn reset_audio_viewer(&self, app: &App) {
        self.audio.borrow_mut().pending = None;
        self.release_audio(app);
        if let Some(viewer) = self.audio_viewer.borrow().as_ref() {
            viewer.root.visible(false);
            viewer.reset(app);
        }
    }
    pub(super) fn defer_video_for_audio(
        &self,
        app: &App,
        target: audio::Target,
        video: crate::backend::video::VideoAttachment,
    ) -> bool {
        if self.audio.borrow().session.as_ref().is_none_or(|session| session.stopped) {
            return false;
        }
        self.audio.borrow_mut().pending = Some(Pending::Video { target, video });
        self.release_audio(app);
        true
    }
    pub(super) fn export_attachment(
        &self,
        app: &App,
        target: audio::Target,
        attachment: attachments::Attachment,
        open: bool,
    ) {
        if self.current_export(&target).as_ref() != Some(&attachment) {
            return;
        }
        if !open {
            self.emit(app, Intent::ExportAttachment { target, attachment, open: false });
            return;
        }
        if !attachments::can_offer_open(&attachment) {
            return;
        }
        // VideoView closes synchronously; audio's helper requires its definitive acknowledgement.
        self.reset_video_viewer(app);
        if self
            .audio
            .borrow()
            .session
            .as_ref()
            .is_some_and(|session| !session.stopped)
        {
            self.audio.borrow_mut().pending = Some(Pending::External { target, attachment });
            self.release_audio(app);
        } else {
            self.emit(app, Intent::ExportAttachment { target, attachment, open: true });
        }
    }

    pub(super) fn audio_action(&self, app: &App, action: AudioAction) {
        if action == AudioAction::Close {
            self.close_dialog(app);
            return;
        }
        let Some(session) = self.audio.borrow().session.clone() else {
            return;
        };
        if self.current_audio(&session.target).as_ref() != Some(&session.audio) {
            self.close_dialog(app);
            return;
        }
        if action == AudioAction::Save || action == AudioAction::External {
            let Some(attachment) = self.current_export(&session.target) else {
                return;
            };
            if action == AudioAction::External {
                if !attachments::can_offer_open(&attachment) {
                    return;
                }
                if session.stopped {
                    self.emit(app, Intent::ExportAttachment {
                        target: session.target,
                        attachment,
                        open: true,
                    });
                } else {
                    self.audio.borrow_mut().pending =
                        Some(Pending::External { target: session.target, attachment });
                    self.release_audio(app);
                }
            } else {
                self.emit(app, Intent::ExportAttachment {
                    target: session.target,
                    attachment,
                    open: false,
                });
            }
            return;
        }
        if session.retiring {
            return;
        }
        let control = match action {
            AudioAction::Toggle
                if session.stopped ||
                    matches!(
                        session.phase,
                        AudioViewerState::Failed | AudioViewerState::Stopped
                    ) =>
            {
                let expanded = self.model.borrow().dialog == Some(Dialog::Audio);
                self.start_audio(
                    app,
                    &session.target.view,
                    &session.target.event,
                    session.target.item,
                    expanded,
                    session.inline,
                );
                return;
            },
            AudioAction::Toggle
                if matches!(
                    session.phase,
                    AudioViewerState::Playing | AudioViewerState::Buffering
                ) =>
            {
                audio::AudioControl::Pause
            },
            AudioAction::Toggle => audio::AudioControl::Play,
            AudioAction::Stop => {
                if let Some(session) = self.audio.borrow_mut().session.as_mut() {
                    session.restart_on_play = true;
                }
                self.release_audio(app);
                return;
            },
            AudioAction::SeekBack => {
                audio::AudioControl::Seek {
                    position_ms: session.position.saturating_sub(10_000),
                }
            },
            AudioAction::SeekForward => {
                audio::AudioControl::Seek {
                    position_ms: session
                        .duration
                        .map_or(session.position.saturating_add(10_000), |duration| {
                            duration.min(session.position.saturating_add(10_000))
                        }),
                }
            },
            AudioAction::Start => audio::AudioControl::Seek { position_ms: 0 },
            AudioAction::Mute => audio::AudioControl::Mute { muted: !session.muted },
            _ => return,
        };
        self.emit(app, Intent::ControlAudio {
            target: session.target,
            audio: session.audio,
            control,
        });
    }
    pub(super) fn reconcile_audio_viewer(&self, app: &App) {
        self.ensure_audio_account(app);
        self.prune_remembered_audio();
        let session = self.audio.borrow().session.clone();
        if let Some(session) = session &&
            self.current_audio(&session.target).as_ref() != Some(&session.audio)
        {
            self.audio.borrow_mut().pending = None;
            self.reset_audio_viewer(app);
            self.prune_remembered_audio();
            if self.model.borrow().dialog == Some(Dialog::Audio) {
                self.close_dialog(app);
            }
        }
    }
    pub(super) fn receive_audio(
        &self,
        app: &App,
        target: audio::Target,
        attachment: audio::AudioAttachment,
        update: audio::AudioUpdate,
    ) {
        if !self
            .audio
            .borrow()
            .session
            .as_ref()
            .is_some_and(|session| session.target == target && session.audio == attachment)
        {
            return;
        }
        if matches!(update, audio::AudioUpdate::Stopped) {
            let pending = {
                let mut state = self.audio.borrow_mut();
                if let Some(session) = state.session.as_mut() {
                    session.stopped = true;
                    session.retiring = false;
                    if session.restart_on_play {
                        session.position = 0;
                    }
                    if session.phase != AudioViewerState::Failed {
                        session.phase = AudioViewerState::Stopped;
                    }
                }
                state.pending.take()
            };
            if let Some(viewer) = self.audio_viewer.borrow().as_ref() {
                let phase = self
                    .audio
                    .borrow()
                    .session
                    .as_ref()
                    .map_or(AudioViewerState::Stopped, |session| session.phase);
                viewer.set_state(app, phase);
                if let Some(session) = self.audio.borrow().session.as_ref() {
                    viewer.set_progress(session.position, session.duration);
                }
                if let Some(error) = self
                    .audio
                    .borrow()
                    .session
                    .as_ref()
                    .and_then(|session| session.error.clone())
                {
                    viewer.set_status(&error);
                }
            }
            self.refresh_inline_audio(app);
            match pending {
                Some(Pending::Video { target, video })
                    if self
                        .video_item_target(&target.view, &target.event, target.item)
                        .is_some_and(|current| current.video == video) =>
                {
                    self.open_gallery_video(app, &target.view, &target.event, target.item)
                },
                Some(Pending::External { target, attachment })
                    if self.current_export(&target).as_ref() == Some(&attachment) =>
                {
                    self.emit(app, Intent::ExportAttachment { target, attachment, open: true });
                },
                _ => {},
            }
            return;
        }
        if self
            .audio
            .borrow()
            .session
            .as_ref()
            .is_some_and(|session| session.retiring) &&
            !matches!(update, audio::AudioUpdate::Failed(_))
        {
            return;
        }
        let Some(viewer) = self.audio_viewer.borrow().clone() else {
            return;
        };
        let mut state = self.audio.borrow_mut();
        let session = state.session.as_mut().unwrap();
        match update {
            audio::AudioUpdate::Loading => session.phase = AudioViewerState::Loading,
            audio::AudioUpdate::Ready { duration_ms } => {
                session.duration = duration_ms;
                session.phase = AudioViewerState::Ready;
                viewer.set_seek_enabled(app, duration_ms.is_some());
            },
            audio::AudioUpdate::State { state, position_ms, duration_ms, muted } => {
                session.position = position_ms;
                session.duration = duration_ms;
                session.muted = muted;
                if state == audio::PlaybackState::Ended {
                    session.restart_on_play = true;
                } else if matches!(
                    state,
                    audio::PlaybackState::Playing | audio::PlaybackState::Seeking
                ) {
                    session.restart_on_play = false;
                }
                session.phase = match state {
                    audio::PlaybackState::Ready => AudioViewerState::Ready,
                    audio::PlaybackState::Playing => AudioViewerState::Playing,
                    audio::PlaybackState::Paused => AudioViewerState::Paused,
                    audio::PlaybackState::Seeking => AudioViewerState::Seeking,
                    audio::PlaybackState::Buffering => AudioViewerState::Buffering,
                    audio::PlaybackState::Ended => AudioViewerState::Ended,
                    audio::PlaybackState::Stopping => AudioViewerState::Stopping,
                    audio::PlaybackState::Stopped => AudioViewerState::Stopped,
                };
                viewer.set_muted(app, muted);
            },
            audio::AudioUpdate::Progress {
                position_ms,
                consumed_frames,
                buffered_frames,
                underflows,
            } => {
                session.position = position_ms;
                if consumed_frames > 0 &&
                    buffered_frames == 0 &&
                    underflows > 0 &&
                    session.phase == AudioViewerState::Playing
                {
                    session.phase = AudioViewerState::Buffering;
                } else if buffered_frames > 0 && session.phase == AudioViewerState::Buffering {
                    session.phase = AudioViewerState::Playing;
                }
            },
            audio::AudioUpdate::Failed(ref error) => {
                session.phase = AudioViewerState::Failed;
                session.error = Some(error.clone());
                let request_stop = !session.retiring;
                session.retiring = true;
                let owner = session.target.owner;
                viewer.set_state(app, AudioViewerState::Stopping);
                viewer.set_status(error);
                drop(state);
                self.refresh_inline_audio(app);
                if request_stop {
                    self.emit(app, Intent::StopAudio { owner });
                }
                return;
            },
            audio::AudioUpdate::Stopped => unreachable!(),
        }
        viewer.set_progress(session.position, session.duration);
        viewer.set_state(app, session.phase);
        drop(state);
        self.remember_audio();
        self.refresh_inline_audio(app);
    }
}

#[cfg(test)]
#[path = "audio_ui_tests.rs"]
mod tests;
