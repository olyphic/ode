//! Matrix command runtime and projections, publishing through a renderer-neutral sink.
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use futures::{FutureExt, StreamExt};
use matrix_sdk::attachment::AttachmentConfig;
use matrix_sdk::encryption::verification::{Verification, VerificationRequestState};
use matrix_sdk::ruma::OwnedUserId;
use matrix_sdk::ruma::events::Mentions;
use matrix_sdk::ruma::events::key::verification::VerificationMethod;
use matrix_sdk::ruma::events::reaction::ReactionEventContent;
use matrix_sdk::ruma::events::relation::Annotation;
use matrix_sdk::ruma::events::room::member::MembershipState;
use matrix_sdk::ruma::events::room::message::{AddMentions, ForwardThread, ReplyWithinThread};
use matrix_sdk::ruma::events::tag::{TagInfo, TagName, Tags};
use matrix_sdk::ruma::room::RoomType;
use matrix_sdk_crypto::{SasState, format_emojis};
use tokio::sync::{Mutex, Semaphore, mpsc};
use tokio::task::{JoinHandle, JoinSet};

use super::model::*;
use super::publish::{PublishError, Publisher, deliver};
use crate::base::{ChatStore, VerifyAction};
use crate::message::{Message, MessageEvent, text_to_message};
use crate::prelude::{
    ApplicationSettings,
    AsyncProgramStore,
    Client,
    EventId,
    MatrixRoomState,
    MediaSource,
    OwnedEventId,
    OwnedRoomId,
    OwnedRoomOrAliasId,
    ProgramStore,
    ReceiptThread,
    RoomId,
};

#[path = "history_pins.rs"]
pub(crate) mod history_pins;
#[path = "reply_context.rs"]
mod reply_context;
#[path = "reply_resolution.rs"]
mod reply_resolution;

const PAGE_SIZE: usize = 200;
const METHODS: [VerificationMethod; 1] = [VerificationMethod::SasV1];
const MAX_COMMAND_TASKS: usize = 8;
const ORDERED_CAPACITY: usize = 32;
const UPLOAD_CAPACITY: usize = 4;
#[cfg(test)]
#[path = "command_limits_tests.rs"]
mod command_limits_tests;
#[cfg(test)]
#[path = "message_surfaces_tests.rs"]
mod message_surfaces_tests;
#[cfg(test)]
#[path = "projection_tests.rs"]
mod projection_tests;

#[cfg(test)]
#[path = "read_admission_tests.rs"]
mod read_admission_tests;
// A blocking read keeps this permit even if its async caller is cancelled. This prevents a new
// account/backend from starting another preparation while a cancelled read is still finishing.
static UPLOAD_PREPARATION: Semaphore = Semaphore::const_new(1);

#[cfg(test)]
#[path = "backend_baseline.rs"]
mod baseline;

/// Keeps tasks alive for exactly as long as the frontend. Dropping the UI stops polling and commands.
pub struct Backend {
    pub tx: super::command_queue::IntentSender,
    tasks: Vec<JoinHandle<()>>,
    command: Option<JoinHandle<()>>,
    shutdown: Option<tokio::sync::oneshot::Sender<()>>,
    #[cfg(test)]
    projection_builds: Arc<std::sync::atomic::AtomicUsize>,
}

impl Backend {
    /// Release account media before returning from the chat or shutting down its runtime.
    pub async fn shutdown(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        for task in &self.tasks {
            task.abort();
        }
        for task in self.tasks.drain(..) {
            let _ = task.await;
        }
        if let Some(command) = self.command.take() {
            let _ = command.await;
        }
    }
}

impl Drop for Backend {
    fn drop(&mut self) {
        if let Some(shutdown) = self.shutdown.take() {
            let _ = shutdown.send(());
        }
        for task in &self.tasks {
            task.abort();
        }
    }
}

#[derive(Default)]
struct Selection {
    view: Option<ViewKey>,
    limit: usize,
}

async fn session_expired(store: &AsyncProgramStore) -> bool {
    let worker = store.lock().await.application.worker.clone();
    *worker.connection_status.borrow() == crate::worker::SyncConnectionState::SessionExpired
}

async fn require_active_session(store: &AsyncProgramStore) -> Result<(), String> {
    if session_expired(store).await {
        Err(super::context::SESSION_EXPIRED.into())
    } else {
        Ok(())
    }
}

fn requires_active_session(intent: &Intent) -> bool {
    matches!(
        intent,
        Intent::Send { .. } |
            Intent::Upload { .. } |
            Intent::React { .. } |
            Intent::ToggleReaction { .. } |
            Intent::RetryQueued { .. } |
            Intent::Join(_) |
            Intent::StartDirectMessage { .. } |
            Intent::AcceptInvite(_) |
            Intent::Favorite { .. } |
            Intent::Verify { .. } |
            Intent::RequestVerification |
            Intent::RequestUserVerification(_) |
            Intent::Recover(_) |
            Intent::Typing(_)
    )
}

async fn wait_until(deadline: Option<tokio::time::Instant>) {
    if let Some(deadline) = deadline {
        tokio::time::sleep_until(deadline).await;
    } else {
        std::future::pending::<()>().await;
    }
}

fn typing_deadline(store: &ProgramStore, view: Option<&ViewKey>) -> Option<tokio::time::Instant> {
    if !store.application.settings.effective_tunables().typing_notice_display {
        return None;
    }
    let room: &RoomId = view?.room.as_str().try_into().ok()?;
    let (received, users) = store.application.rooms.get(room)?.users_typing.as_ref()?;
    let deadline = *received + Duration::from_secs(8);
    (deadline > Instant::now() &&
        users.iter().any(|user| user != &store.application.settings.user_id))
    .then(|| tokio::time::Instant::from_std(deadline))
}

#[derive(Default)]
struct ProjectionCache {
    rooms: HashMap<OwnedRoomId, CachedRoom>,
    member_room: Option<OwnedRoomId>,
    member_source: Vec<crate::base::MemberSummary>,
    members: Vec<String>,
    suggestions: Vec<MemberItem>,
}

enum SnapshotAttempt {
    Stale,
    Retry,
    Unchanged,
    Published,
    Closed,
}

async fn try_snapshot(
    store: &AsyncProgramStore,
    selection: &Mutex<Selection>,
    changes: &tokio::sync::watch::Receiver<u64>,
    proxy: &Publisher,
    snapshot: &Snapshot,
    limit: usize,
    unchanged: bool,
) -> SnapshotAttempt {
    // The store writer cannot commit between validity checking and the nonblocking send.
    // Selection uses try_lock: commands may acquire selection before store ownership, so
    // waiting for selection while holding the store would invert their lock order.
    let _locked = store.lock_quiet().await;
    if changes.has_changed().unwrap_or(true) {
        return SnapshotAttempt::Stale;
    }
    let Ok(selected) = selection.try_lock() else {
        return SnapshotAttempt::Retry;
    };
    if selected.view != snapshot.view || selected.limit != limit {
        return SnapshotAttempt::Stale;
    }
    if unchanged {
        return SnapshotAttempt::Unchanged;
    }
    match proxy.send(BackendEvent::Snapshot(snapshot.clone())) {
        Ok(()) => SnapshotAttempt::Published,
        Err(PublishError::Closed) => SnapshotAttempt::Closed,
        Err(PublishError::Full) => SnapshotAttempt::Retry,
    }
}

fn discard_projection(
    previous: &mut Option<Snapshot>,
    pending: &mut Option<Snapshot>,
    rich_cache: &mut super::formatted::Cache,
) {
    *previous = None;
    *pending = None;
    rich_cache.clear();
}

struct CachedRoom {
    updates: futures::stream::BoxStream<'static, ()>,
    domain_name: Option<String>,
    item: RoomItem,
}

impl ProjectionCache {
    fn members(
        &mut self,
        room: &RoomId,
        info: &crate::base::RoomInfo,
    ) -> (Vec<String>, Vec<MemberItem>) {
        let unchanged = self.member_room.as_deref() == Some(room) &&
            self.member_source.len() == info.memberships.len() &&
            self.member_source.iter().all(|old| {
                info.memberships.get(&old.user_id).is_some_and(|member| {
                    old.display_name == member.display_name &&
                        old.avatar_url == member.avatar_url &&
                        old.membership == member.membership
                })
            });
        if !unchanged {
            self.member_room = Some(room.to_owned());
            self.member_source = info.memberships.values().cloned().collect();
            self.members = self
                .member_source
                .iter()
                .filter(|member| member.membership == MembershipState::Join)
                .map(|member| format!("{}  {}", member.name(), member.user_id))
                .collect();
            self.members.sort_by_cached_key(|member| member.to_lowercase());
            self.suggestions = self
                .member_source
                .iter()
                .filter(|member| member.membership == MembershipState::Join)
                .map(|member| {
                    MemberItem {
                        user_id: member.user_id.to_string(),
                        display_name: member.name().to_owned(),
                        avatar_url: member.avatar_url.as_ref().map(ToString::to_string),
                    }
                })
                .collect();
            self.suggestions.sort_by_cached_key(|member| {
                (member.display_name.to_lowercase(), member.user_id.clone())
            });
        }
        (self.members.clone(), self.suggestions.clone())
    }
}

pub fn start(store: AsyncProgramStore, settings: ApplicationSettings, proxy: Publisher) -> Backend {
    let (tx, mut rx) = super::command_queue::channel();
    let (shutdown_tx, mut shutdown_rx) = tokio::sync::oneshot::channel();
    let selection = Arc::new(Mutex::new(Selection { limit: PAGE_SIZE, ..Default::default() }));
    let (context_view, context_selection) = tokio::sync::watch::channel(None);
    let context_task = super::context::start(store.clone(), proxy.clone(), context_selection);
    #[cfg(test)]
    let projection_builds = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let connection_task = tokio::spawn({
        let store = store.clone();
        let proxy = proxy.clone();
        async move {
            let worker = {
                let mut locked = store.lock().await;
                locked.application.notification_publisher = Some(proxy.clone());
                locked.application.worker.clone()
            };
            // Background requests belong to the accepted chat, never an abandoned sign-in screen.
            let _ = worker.activate();
            let status = worker.connection_status.clone();
            forward_connection(status, proxy).await;
        }
    });
    let snapshot_task = tokio::spawn({
        let store = store.clone();
        let selection = selection.clone();
        let proxy = proxy.clone();
        #[cfg(test)]
        let projection_builds = projection_builds.clone();
        async move {
            let mut changes = store.subscribe();
            let mut previous = None;
            let mut pending = None;
            let mut pending_limit = PAGE_SIZE;
            let mut rebuild = true;
            let mut typing_expiry = None;
            let mut cache = ProjectionCache::default();
            let mut rich_cache = super::formatted::Cache::default();
            loop {
                if rebuild {
                    // Consume the invalidation before reading: any writer committed during or
                    // after this read remains observable on the next wait.
                    changes.borrow_and_update();
                    let (view, limit) = {
                        let selection = selection.lock().await;
                        (selection.view.clone(), selection.limit)
                    };
                    let mut rich = PreparedRich::default();
                    let (snapshot, error, bell) = {
                        let mut locked = store.lock_quiet().await;
                        let error = locked.application.draw_error.take();
                        let bell = std::mem::take(&mut locked.application.ring_bell);
                        typing_expiry = typing_deadline(&locked, view.as_ref());
                        #[cfg(test)]
                        projection_builds.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        (snapshot_cached(&locked, view, limit, &mut cache, &mut rich), error, bell)
                    };
                    if bell {
                        let _ = proxy.bell();
                    }
                    if let Some(error) = error &&
                        !deliver(&proxy, BackendEvent::Notice(error)).await
                    {
                        return;
                    }
                    // Parsing owns bounded copied inputs and never runs under the store guard.
                    let snapshot = rich.finish(snapshot, &mut rich_cache);
                    let selected = selection.lock().await;
                    let stale = selected.view != snapshot.view || selected.limit != limit;
                    drop(selected);
                    if stale || changes.has_changed().unwrap_or(true) {
                        discard_projection(&mut previous, &mut pending, &mut rich_cache);
                        rebuild = true;
                        continue;
                    }
                    if previous.as_ref() != Some(&snapshot) {
                        // Do not retain an old edited/redacted payload in the equality baseline
                        // while the replacement snapshot waits for mailbox capacity.
                        previous = None;
                    }
                    pending_limit = limit;
                    pending = Some(snapshot);
                }
                let mut retry = None;
                if let Some(snapshot) = &pending {
                    match try_snapshot(
                        &store,
                        &selection,
                        &changes,
                        &proxy,
                        snapshot,
                        pending_limit,
                        previous.as_ref() == Some(snapshot),
                    )
                    .await
                    {
                        SnapshotAttempt::Stale => {
                            discard_projection(&mut previous, &mut pending, &mut rich_cache);
                            rebuild = true;
                            continue;
                        },
                        SnapshotAttempt::Unchanged => pending = None,
                        SnapshotAttempt::Published => previous = pending.take(),
                        SnapshotAttempt::Closed => return,
                        SnapshotAttempt::Retry => {
                            // Retry the owned parsed snapshot only while its store/view/limit
                            // evidence is still current, including if the timer beats the watch.
                            retry = Some(tokio::time::Instant::now() + Duration::from_millis(20));
                        },
                    }
                }
                tokio::select! {
                    changed = changes.changed() => {
                        if changed.is_err() { return; }
                        rebuild = true;
                    },
                    _ = wait_until(typing_expiry) => rebuild = true,
                    _ = wait_until(retry) => rebuild = false,
                }
            }
        }
    });
    let command_task = tokio::spawn(async move {
        let client = store.lock().await.application.worker.client.clone();
        let recovery = super::recovery_backend::Service::start(client.clone(), proxy.clone());
        let mut direct_messages =
            super::direct_messages::Service::start(client.clone(), proxy.clone());
        let media = super::media::Service::start(client.clone(), proxy.clone());
        let mut video = super::video::Service::start(client.clone(), proxy.clone());
        let audio_validator: super::audio::Validator = {
            let store = store.clone();
            let selection = selection.clone();
            Arc::new(move |target, attachment| {
                let store = store.clone();
                let selection = selection.clone();
                async move {
                    let selected = selection.lock().await;
                    let locked = store.lock().await;
                    validate_audio(&locked, selected.view.as_ref(), &target, &attachment).is_ok()
                }
                .boxed()
            })
        };
        let audio =
            super::audio::AudioService::start(client.clone(), proxy.clone(), audio_validator);
        let export_validator: super::attachments::Validator = {
            let store = store.clone();
            let selection = selection.clone();
            Arc::new(move |target, attachment| {
                let store = store.clone();
                let selection = selection.clone();
                async move {
                    let selected = selection.lock().await;
                    let locked = store.lock().await;
                    validate_export(&locked, selected.view.as_ref(), &target, &attachment).is_ok()
                }
                .boxed()
            })
        };
        let mut exports = super::attachments::Service::start(
            client.clone(),
            settings.dirs.downloads.clone(),
            proxy.clone(),
            export_validator,
        );
        let mut references = reply_resolution::Service::start(
            client.clone(),
            store.clone(),
            settings.clone(),
            selection.clone(),
            context_view.clone(),
            proxy.clone(),
        );
        let mut history_pins = history_pins::Service::start(client.clone(), &store, proxy.clone());
        let mut pending = JoinSet::new();
        let command_slots = Arc::new(Semaphore::new(MAX_COMMAND_TASKS));
        // Preserve click order even when consecutive tag requests have different network latency.
        let (favorite_tx, mut favorite_rx) = mpsc::channel::<(String, bool)>(ORDERED_CAPACITY);
        pending.spawn({
            let client = client.clone();
            let store = store.clone();
            let proxy = proxy.clone();
            async move {
                while let Some((id, value)) = favorite_rx.recv().await {
                    if let Err(error) = favorite(&client, &store, &id, value).await &&
                        !deliver(&proxy, BackendEvent::Notice(error)).await
                    {
                        break;
                    }
                }
            }
        });
        let (toggle_tx, mut toggle_rx) =
            mpsc::channel::<(ViewKey, String, String)>(ORDERED_CAPACITY);
        pending.spawn({
            let client = client.clone();
            let store = store.clone();
            let settings = settings.clone();
            let proxy = proxy.clone();
            async move {
                while let Some((view, event, emoji)) = toggle_rx.recv().await {
                    let result = std::panic::AssertUnwindSafe(toggle_reaction(
                        &client, &store, &settings, &view, &event, &emoji,
                    ))
                    .catch_unwind()
                    .await
                    .unwrap_or_else(|_| Err("Could not update this reaction. Try again.".into()));
                    if !deliver(&proxy, BackendEvent::ReactionToggled {
                        view,
                        event,
                        emoji,
                        result,
                    })
                    .await
                    {
                        break;
                    }
                }
            }
        });
        // Serialize file preparation without holding up sends, queue controls, or navigation.
        let (upload_tx, mut upload_rx) = mpsc::channel::<(ViewKey, String, u64)>(UPLOAD_CAPACITY);
        pending.spawn({
            let client = client.clone();
            let proxy = proxy.clone();
            let store = store.clone();
            async move {
                while let Some((view, path, owner)) = upload_rx.recv().await {
                    let result = std::panic::AssertUnwindSafe(upload(&client, &store, &view, path))
                        .catch_unwind()
                        .await
                        .unwrap_or_else(|_| {
                            Err("Could not prepare this attachment. Try again.".into())
                        });
                    if !deliver(&proxy, BackendEvent::UploadPrepared { owner, result }).await {
                        break;
                    }
                }
            }
        });
        let mut pending_sends = HashMap::new();
        let mut typing_sent = HashMap::<String, Instant>::new();
        {
            let commands = async {
                loop {
                    let intent = tokio::select! {
                        intent = rx.recv() => match intent { Some(intent) => intent, None => break },
                        result = pending.join_next_with_id(), if !pending.is_empty() => {
                            match result {
                                Some(Ok((id, ()))) => { pending_sends.remove(&id); },
                                Some(Err(error)) => {
                                    let message = format!("Matrix task failed: {error}");
                                    let event = if let Some(nonce) = pending_sends.remove(&error.id()) {
                                        BackendEvent::Sent { nonce, result: Err(message) }
                                    } else {
                                        BackendEvent::Notice(message)
                                    };
                                    if !deliver(&proxy, event).await { return; }
                                },
                                None => {},
                            }
                            continue;
                        },
                    };
                    if requires_active_session(&intent) && session_expired(&store).await {
                        if !deliver(
                            &proxy,
                            super::command_queue::rejection(
                                intent,
                                super::context::SESSION_EXPIRED,
                            ),
                        )
                        .await
                        {
                            return;
                        }
                        continue;
                    }
                    let immediate = match intent {
                        Intent::StartDirectMessage { user, request } => {
                            if !direct_messages.request(user.clone(), request) &&
                                !deliver(
                                    &proxy,
                                    super::command_queue::rejection(
                                        Intent::StartDirectMessage { user, request },
                                        super::command_queue::BUSY,
                                    ),
                                )
                                .await
                            {
                                return;
                            }
                            Some(Ok(()))
                        },
                        intent @ (Intent::ResolveReply { .. } | Intent::FocusEvent { .. }) => {
                            if !references.request(&intent) {
                                deliver(
                                    &proxy,
                                    super::command_queue::rejection(
                                        intent,
                                        super::command_queue::BUSY,
                                    ),
                                )
                                .await;
                            }
                            Some(Ok(()))
                        },
                        Intent::PlayAudio { target, audio: attachment, start_position_ms } => {
                            let result = {
                                let selected = selection.lock().await;
                                let locked = store.lock().await;
                                validate_audio(
                                    &locked,
                                    selected.view.as_ref(),
                                    &target,
                                    &attachment,
                                )
                                .and_then(|()| {
                                    audio.request_at(
                                        target.clone(),
                                        attachment.clone(),
                                        start_position_ms,
                                    )
                                })
                            };
                            if let Err(error) = result {
                                deliver(&proxy, BackendEvent::Audio {
                                    target: target.clone(),
                                    audio: attachment.clone(),
                                    update: super::audio::AudioUpdate::Failed(error),
                                })
                                .await;
                                deliver(&proxy, BackendEvent::Audio {
                                    target,
                                    audio: attachment,
                                    update: super::audio::AudioUpdate::Stopped,
                                })
                                .await;
                            }
                            Some(Ok(()))
                        },
                        Intent::ControlAudio { target, audio: attachment, control } => {
                            let result = {
                                let selected = selection.lock().await;
                                let locked = store.lock().await;
                                validate_audio(
                                    &locked,
                                    selected.view.as_ref(),
                                    &target,
                                    &attachment,
                                )
                                .and_then(|()| audio.control(target.clone(), control))
                            };
                            if let Err(error) = result {
                                audio.stop(target.owner);
                                deliver(&proxy, BackendEvent::Audio {
                                    target,
                                    audio: attachment,
                                    update: super::audio::AudioUpdate::Failed(error),
                                })
                                .await;
                            }
                            Some(Ok(()))
                        },
                        Intent::StopAudio { owner } => {
                            audio.stop(owner);
                            Some(Ok(()))
                        },
                        Intent::Download { view, event } => {
                            let target = super::audio::Target { view, event, item: None, owner: 0 };
                            let result = {
                                let selected = selection.lock().await;
                                let locked = store.lock().await;
                                current_export(&locked, &target).and_then(|attachment| {
                                    validate_export(
                                        &locked,
                                        selected.view.as_ref(),
                                        &target,
                                        &attachment,
                                    )?;
                                    exports.request(target.clone(), attachment, false)
                                })
                            };
                            Some(result)
                        },
                        Intent::ExportAttachment { target, attachment, open } => {
                            let result = {
                                let selected = selection.lock().await;
                                let locked = store.lock().await;
                                validate_export(
                                    &locked,
                                    selected.view.as_ref(),
                                    &target,
                                    &attachment,
                                )
                                .and_then(|()| {
                                    exports.request(target.clone(), attachment.clone(), open)
                                })
                            };
                            if let Err(error) = result {
                                deliver(&proxy, BackendEvent::AttachmentExported {
                                    target,
                                    attachment,
                                    open,
                                    result: Err(error),
                                })
                                .await;
                            }
                            Some(Ok(()))
                        },
                        Intent::LoadVideoPoster { target, video: attachment, allow_download } => {
                            let result = {
                                let selected = selection.lock().await;
                                let locked = store.lock().await;
                                validate_video(
                                    &locked,
                                    selected.view.as_ref(),
                                    &target,
                                    &attachment,
                                )
                                .and_then(|()| {
                                    video.request_poster_target(
                                        target.clone(),
                                        attachment.clone(),
                                        allow_download,
                                    )
                                })
                            };
                            if let Err(error) = result {
                                deliver(&proxy, BackendEvent::VideoPosterLoaded {
                                    target,
                                    video: attachment,
                                    result: Err(error),
                                })
                                .await;
                            }
                            Some(Ok(()))
                        },
                        Intent::LoadVideo { target, video: attachment } => {
                            let result = {
                                let selected = selection.lock().await;
                                let locked = store.lock().await;
                                validate_video(
                                    &locked,
                                    selected.view.as_ref(),
                                    &target,
                                    &attachment,
                                )
                                .and_then(|()| {
                                    video.request_target(target.clone(), attachment.clone())
                                })
                            };
                            if let Err(error) = result {
                                deliver(&proxy, BackendEvent::VideoLoaded {
                                    target,
                                    video: attachment,
                                    result: Err(error),
                                })
                                .await;
                            }
                            Some(Ok(()))
                        },
                        Intent::OpenVideoExternally { target, video: attachment, file, owner } => {
                            let result = {
                                let selected = selection.lock().await;
                                let locked = store.lock().await;
                                validate_video(
                                    &locked,
                                    selected.view.as_ref(),
                                    &target,
                                    &attachment,
                                )
                                .and_then(|()| {
                                    if file
                                        .as_ref()
                                        .is_some_and(|file| !file.matches_attachment(&attachment))
                                    {
                                        Err("The cached video no longer matches this attachment."
                                            .into())
                                    } else {
                                        Ok(())
                                    }
                                })
                                .and_then(|()| current_export(&locked, &target))
                                .and_then(|export| {
                                    exports.request_video(target.clone(), export, file, owner)
                                })
                            };
                            if let Err(error) = result {
                                deliver(&proxy, BackendEvent::VideoExternalOpened {
                                    target,
                                    owner,
                                    result: Err(error),
                                })
                                .await;
                            }
                            Some(Ok(()))
                        },
                        Intent::ToggleReaction { view, event, emoji } => {
                            if let Err(error) = toggle_tx.try_send((view, event, emoji)) {
                                let reason = if matches!(error, mpsc::error::TrySendError::Full(_))
                                {
                                    super::command_queue::BUSY
                                } else {
                                    super::command_queue::CLOSED
                                };
                                let (view, event, emoji) = error.into_inner();
                                deliver(&proxy, BackendEvent::ReactionToggled {
                                    view,
                                    event,
                                    emoji,
                                    result: Err(reason.into()),
                                })
                                .await;
                            }
                            Some(Ok(()))
                        },
                        Intent::Favorite { room, favorite } => {
                            Some(favorite_tx.try_send((room, favorite)).map_err(|error| {
                                if matches!(error, mpsc::error::TrySendError::Full(_)) {
                                    super::command_queue::BUSY.into()
                                } else {
                                    super::command_queue::CLOSED.into()
                                }
                            }))
                        },
                        Intent::Upload { view, path, owner } => {
                            if let Err(error) = upload_tx.try_send((view, path, owner)) {
                                let reason = if matches!(error, mpsc::error::TrySendError::Full(_))
                                {
                                    "Several attachments are waiting to be prepared. Try again in a moment."
                                } else {
                                    super::command_queue::CLOSED
                                };
                                deliver(&proxy, BackendEvent::UploadPrepared {
                                    owner,
                                    result: Err(reason.into()),
                                })
                                .await;
                            }
                            Some(Ok(()))
                        },
                        Intent::LoadImage { target, image } => {
                            if let Err(error) =
                                admit_image(&store, &selection, &media, &target, &image, false)
                                    .await
                            {
                                deliver(&proxy, BackendEvent::ImageLoaded {
                                    target,
                                    image,
                                    result: Err(error),
                                })
                                .await;
                            }
                            Some(Ok(()))
                        },
                        Intent::LoadAvatar { uri } => {
                            if let Err(error) = media.load_avatar(uri.clone()) {
                                deliver(&proxy, BackendEvent::AvatarLoaded {
                                    uri,
                                    result: Err(error),
                                })
                                .await;
                            }
                            Some(Ok(()))
                        },
                        Intent::LoadFullImage { target, image } => {
                            if let Err(error) =
                                admit_image(&store, &selection, &media, &target, &image, true).await
                            {
                                deliver(&proxy, BackendEvent::FullImageLoaded {
                                    target,
                                    image,
                                    result: Err(error),
                                })
                                .await;
                            }
                            Some(Ok(()))
                        },
                        Intent::View(view) => {
                            if selection.lock().await.view.as_ref() != Some(&view) {
                                audio.retire();
                            }
                            history_pins.clear();
                            references.select(Some(view.clone()));
                            let result = select_history_view(&store, &selection, &view).await;
                            if result.is_ok() {
                                context_view.send_replace(Some(view));
                            }
                            Some(result)
                        },
                        Intent::HistoryPins { view, request, events } => {
                            if selection.lock().await.view.as_ref() == Some(&view) {
                                history_pins.request(view, request, events);
                            } else if !deliver(&proxy, BackendEvent::HistoryPinsUpdated {
                                view,
                                request,
                                messages: Vec::new(),
                            })
                            .await
                            {
                                return;
                            }
                            Some(Ok(()))
                        },
                        Intent::HistoryEdge { request, view, direction, boundary } => {
                            let generation = history_edge_view(
                                &store,
                                &selection,
                                &view,
                                direction,
                                boundary.as_deref(),
                                request,
                            )
                            .await;
                            if generation.is_some() {
                                references.select(Some(view.clone()));
                            }
                            if !deliver(&proxy, BackendEvent::HistoryEdgeAcknowledged {
                                request,
                                view,
                                direction,
                                boundary,
                                generation,
                            })
                            .await
                            {
                                return;
                            }
                            Some(Ok(()))
                        },
                        Intent::LoadMore(view) => {
                            references.select(Some(view.clone()));
                            Some(older_history_view(&store, &selection, &view).await)
                        },
                        Intent::LoadNewer(view) => {
                            references.select(Some(view.clone()));
                            Some(move_history_view(&store, &selection, &view, false).await)
                        },
                        Intent::Latest(view) => {
                            references.select(Some(view.clone()));
                            Some(move_history_view(&store, &selection, &view, true).await)
                        },
                        Intent::RefreshPreferences => {
                            // A normal store guard publishes an invalidation after release.
                            drop(store.lock().await);
                            Some(Ok(()))
                        },
                        Intent::Focus(focused) => {
                            store.lock().await.application.focused = focused;
                            Some(Ok(()))
                        },
                        Intent::Read(observation) => {
                            let outcome = mark_read(&store, &settings, &observation).await;
                            if !deliver(&proxy, BackendEvent::ReadFinished { observation, outcome })
                                .await
                            {
                                return;
                            }
                            Some(Ok(()))
                        },
                        Intent::CheckRecovery => {
                            if recovery.check().is_err() {
                                deliver(
                            &proxy,
                            BackendEvent::RecoveryStatus(RecoveryStatus::Unavailable(
                                "Encryption recovery is unavailable. Reconnect and try again."
                                    .into(),
                            )),
                        )
                        .await;
                            }
                            Some(Ok(()))
                        },
                        Intent::Recover(key) => {
                            if recovery.recover(key).is_err() {
                                deliver(
                            &proxy,
                            BackendEvent::RecoveryFinished(Err(
                                "Encryption recovery is unavailable. Reconnect and try again."
                                    .into(),
                            )),
                        )
                        .await;
                            }
                            Some(Ok(()))
                        },
                        Intent::Typing(view) => {
                            if settings.effective_tunables().typing_notice_send &&
                                typing_sent
                                    .get(&view.room)
                                    .is_none_or(|last| last.elapsed() >= Duration::from_secs(3)) &&
                                let Ok(permit) = command_slots.clone().try_acquire_owned()
                            {
                                typing_sent
                                    .retain(|_, last| last.elapsed() < Duration::from_secs(3));
                                if typing_sent.len() >= ORDERED_CAPACITY &&
                                    let Some(oldest) = typing_sent
                                        .iter()
                                        .min_by_key(|(_, time)| *time)
                                        .map(|(id, _)| id.clone())
                                {
                                    typing_sent.remove(&oldest);
                                }
                                typing_sent.insert(view.room.clone(), Instant::now());
                                let client = client.clone();
                                pending.spawn(async move {
                                    let _permit = permit;
                                    if let Ok(room) = room(&client, &view.room) {
                                        let _ = room.typing_notice(true).await;
                                    }
                                });
                            }
                            Some(Ok(()))
                        },
                        intent => {
                            let Ok(permit) = command_slots.clone().try_acquire_owned() else {
                                if !deliver(
                                    &proxy,
                                    super::command_queue::rejection(
                                        intent,
                                        super::command_queue::BUSY,
                                    ),
                                )
                                .await
                                {
                                    return;
                                }
                                continue;
                            };
                            let nonce = match &intent {
                                Intent::Send { nonce, .. } => Some(*nonce),
                                _ => None,
                            };
                            let client = client.clone();
                            let store = store.clone();
                            let settings = settings.clone();
                            let proxy = proxy.clone();
                            let task = pending.spawn(async move {
                                let _permit = permit;
                                execute(intent, client, store, settings, proxy).await;
                            });
                            if let Some(nonce) = nonce {
                                pending_sends.insert(task.id(), nonce);
                            }
                            None
                        },
                    };
                    if let Some(Err(error)) = immediate &&
                        !deliver(&proxy, BackendEvent::Notice(error)).await
                    {
                        return;
                    }
                }
            };
            tokio::pin!(commands);
            tokio::select! {
                biased;
                _ = &mut shutdown_rx => {},
                _ = &mut commands => {},
            }
        }
        direct_messages.shutdown().await;
        history_pins.shutdown().await;
        references.select(None);
        references.shutdown().await;
        pending.abort_all();
        while pending.join_next().await.is_some() {}
        audio.shutdown().await;
        exports.shutdown().await;
        video.shutdown().await;
    });
    Backend {
        tx,
        tasks: vec![snapshot_task, connection_task, context_task],
        command: Some(command_task),
        shutdown: Some(shutdown_tx),
        #[cfg(test)]
        projection_builds,
    }
}

async fn forward_connection(
    mut status: tokio::sync::watch::Receiver<crate::worker::SyncConnectionState>,
    proxy: Publisher,
) {
    loop {
        let current = match *status.borrow_and_update() {
            crate::worker::SyncConnectionState::Connecting => ConnectionStatus::Connecting,
            crate::worker::SyncConnectionState::Connected => ConnectionStatus::Connected,
            crate::worker::SyncConnectionState::Disconnected => ConnectionStatus::Disconnected,
            crate::worker::SyncConnectionState::SessionExpired => ConnectionStatus::SessionExpired,
        };
        if !deliver(&proxy, BackendEvent::ConnectionStatus(current)).await {
            return;
        }
        if status.changed().await.is_err() {
            let final_status = if current == ConnectionStatus::SessionExpired {
                current
            } else {
                ConnectionStatus::Disconnected
            };
            let _ = deliver(&proxy, BackendEvent::ConnectionStatus(final_status)).await;
            return;
        }
    }
}

async fn execute(
    intent: Intent,
    client: Client,
    store: AsyncProgramStore,
    settings: ApplicationSettings,
    proxy: Publisher,
) {
    let result = match intent {
        Intent::StartDirectMessage { .. } => unreachable!("handled by direct message service"),
        Intent::ResolveReply { .. } | Intent::FocusEvent { .. } => {
            unreachable!("handled by reference service")
        },
        Intent::CheckUploadLimit { owner } => {
            let result = super::upload_limits::maximum(&client).await;
            deliver(&proxy, BackendEvent::UploadLimit { owner, result }).await;
            return;
        },
        Intent::RetryQueued { view, transaction_id } => {
            let action = QueueAction::Retry;
            let result =
                queue_action(&client, &store, &settings, &view, &transaction_id, action).await;
            deliver(&proxy, BackendEvent::QueueActionFinished {
                view,
                transaction_id,
                action,
                result,
            })
            .await;
            return;
        },
        Intent::CancelQueued { view, transaction_id } => {
            let action = QueueAction::Cancel;
            let result =
                queue_action(&client, &store, &settings, &view, &transaction_id, action).await;
            deliver(&proxy, BackendEvent::QueueActionFinished {
                view,
                transaction_id,
                action,
                result,
            })
            .await;
            return;
        },
        Intent::Logout => {
            match super::logout_backend::logout(&store, &settings).await {
                Ok(()) => {
                    deliver(&proxy, BackendEvent::LoggedOut).await;
                },
                Err(_) => {
                    deliver(&proxy, BackendEvent::LogoutFailed).await;
                },
            }
            return;
        },
        Intent::Send { view, text, reply, edit, nonce } => {
            let result = send(&client, &store, &settings, &view, text, reply, edit).await;
            deliver(&proxy, BackendEvent::Sent { nonce, result }).await;
            return;
        },
        Intent::React { view, event, emoji } => {
            react(&client, &store, &settings, &view, event, emoji).await
        },
        Intent::Join(alias) => {
            match join(&client, &alias).await {
                Ok(room) => {
                    deliver(&proxy, BackendEvent::Joined(room)).await;
                    Ok(())
                },
                Err(error) => Err(error),
            }
        },
        Intent::AcceptInvite(id) => {
            match room(&client, &id).and_then(|room| {
                if room.state() == MatrixRoomState::Invited {
                    Ok(room)
                } else {
                    Err("This invitation is no longer pending".into())
                }
            }) {
                Ok(room) => {
                    match room.join().await {
                        Ok(()) => {
                            deliver(&proxy, BackendEvent::Joined(id)).await;
                            Ok(())
                        },
                        Err(error) => Err(error.to_string()),
                    }
                },
                Err(error) => Err(error),
            }
        },
        Intent::Upload { view, path, owner } => {
            let result = upload(&client, &store, &view, path).await;
            deliver(&proxy, BackendEvent::UploadPrepared { owner, result }).await;
            return;
        },
        Intent::Verify { id, action } => verify(&store, &id, action).await,
        Intent::RequestVerification => request_verification(&client, &store).await,
        Intent::RequestUserVerification(user) => {
            request_user_verification(&client, &store, &user).await
        },
        Intent::View(_) |
        Intent::ToggleReaction { .. } |
        Intent::Favorite { .. } |
        Intent::LoadImage { .. } |
        Intent::LoadAvatar { .. } |
        Intent::LoadFullImage { .. } |
        Intent::LoadVideo { .. } |
        Intent::LoadVideoPoster { .. } |
        Intent::OpenVideoExternally { .. } |
        Intent::Download { .. } |
        Intent::PlayAudio { .. } |
        Intent::ControlAudio { .. } |
        Intent::StopAudio { .. } |
        Intent::ExportAttachment { .. } |
        Intent::HistoryPins { .. } |
        Intent::HistoryEdge { .. } |
        Intent::LoadMore(_) |
        Intent::LoadNewer(_) |
        Intent::Latest(_) |
        Intent::RefreshPreferences |
        Intent::Focus(_) |
        Intent::Read(_) |
        Intent::Typing(_) |
        Intent::CheckRecovery |
        Intent::Recover(_) => unreachable!("handled by the coordinator"),
    };
    if let Err(error) = result {
        deliver(&proxy, BackendEvent::Notice(error)).await;
    }
}

fn room(client: &Client, id: &str) -> Result<matrix_sdk::Room, String> {
    let id: OwnedRoomId = id.try_into().map_err(|error| format!("Invalid room: {error}"))?;
    client
        .get_room(&id)
        .ok_or_else(|| "This room is no longer available".into())
}

fn favorite_tag(tags: Option<&Tags>) -> TagInfo {
    tags.and_then(|tags| tags.get(&TagName::Favorite))
        .cloned()
        .unwrap_or_default()
}

fn update_favorite(tags: &mut Option<Tags>, favorite: bool, info: TagInfo) {
    if favorite {
        tags.get_or_insert_with(Tags::new).insert(TagName::Favorite, info);
    } else if let Some(tags) = tags {
        tags.remove(&TagName::Favorite);
    }
}

async fn favorite(
    client: &Client,
    store: &AsyncProgramStore,
    id: &str,
    favorite: bool,
) -> Result<(), String> {
    require_active_session(store).await?;
    let room = room(client, id)?;
    let tag = {
        let locked = store.lock().await;
        favorite_tag(
            locked
                .application
                .rooms
                .get(room.room_id())
                .and_then(|info| info.tags.as_ref()),
        )
    };
    // set_is_favourite also removes m.low_priority; touching the one tag preserves all other tags.
    if favorite {
        room.set_tag(TagName::Favorite, tag.clone())
            .await
            .map_err(|error| error.to_string())?;
    } else {
        room.remove_tag(TagName::Favorite)
            .await
            .map_err(|error| error.to_string())?;
    }
    if let Some(info) = store.lock().await.application.rooms.get_mut(room.room_id()) {
        update_favorite(&mut info.tags, favorite, tag);
    }
    Ok(())
}

fn space_children(space: &crate::base::SpaceInfo, visible: &HashSet<String>) -> Vec<String> {
    let mut children: Vec<_> = space
        .children
        .iter()
        .filter(|(id, (child, _))| !child.via.is_empty() && visible.contains(id.as_str()))
        .collect();
    children.sort_by(|(a_id, (a, a_time)), (b_id, (b, b_time))| {
        match (a.order.as_ref(), b.order.as_ref()) {
            (Some(a), Some(b)) => a.cmp(b),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => std::cmp::Ordering::Equal,
        }
        .then_with(|| a_time.cmp(b_time))
        .then_with(|| a_id.cmp(b_id))
    });
    children.into_iter().map(|(id, _)| id.to_string()).collect()
}

fn history_keys(view: &ViewKey) -> Result<(OwnedRoomId, Option<OwnedEventId>), String> {
    let room = view
        .room
        .as_str()
        .try_into()
        .map_err(|error| format!("Invalid room: {error}"))?;
    let thread = view
        .thread
        .as_deref()
        .map(OwnedEventId::try_from)
        .transpose()
        .map_err(|error| format!("Invalid thread: {error}"))?;
    Ok((room, thread))
}

async fn select_history_view(
    store: &AsyncProgramStore,
    selection: &Mutex<Selection>,
    view: &ViewKey,
) -> Result<(), String> {
    let (room, thread) = history_keys(view)?;
    {
        let mut selected = selection.lock().await;
        selected.view = Some(view.clone());
        selected.limit = PAGE_SIZE;
    }
    store.lock().await.application.select_history_view(room, thread);
    store.invalidate();
    request_history(store, view, true).await
}

/// The automatic path is deliberately stricter than explicit retry commands.
/// A queued gesture may outlive its room or SDK corridor, and must not advance
/// a replacement view or repeatedly start the same failed/non-progressing edge.
async fn history_edge_view(
    store: &AsyncProgramStore,
    selection: &Mutex<Selection>,
    view: &ViewKey,
    direction: HistoryDirection,
    boundary: Option<&str>,
    request_token: u64,
) -> Option<u64> {
    let (room, thread) = history_keys(view).ok()?;
    let mut selected = selection.lock().await;
    if selected.view.as_ref() != Some(view) {
        return None;
    }
    let limit = selected.limit;
    let mut locked = store.lock().await;
    let app = &mut locked.application;
    if app
        .history
        .request
        .as_ref()
        .is_some_and(|request| request.view.room != room || request.view.thread != thread)
    {
        return None;
    }
    let info = app.rooms.get(&room)?;
    let current = projected_history_state(app, info, view);
    if current.loading || (current.failed && current.direction == Some(direction)) {
        return None;
    }
    let visible_limit = if info.history_is_historical {
        app.history_window_limit()
    } else {
        limit.min(app.history_window_limit())
    };
    let actual_boundary = match direction {
        HistoryDirection::Older => current.first_event.as_deref(),
        HistoryDirection::Newer | HistoryDirection::Latest => current.last_event.as_deref(),
    };
    if boundary != actual_boundary {
        return None;
    }
    let eligible = match direction {
        HistoryDirection::Older => {
            info.get_thread(thread.as_deref())
                .is_some_and(|messages| messages.len() > visible_limit) ||
                !info.reached_timeline_start
        },
        HistoryDirection::Newer => info.history_is_historical && info.history_has_newer,
        HistoryDirection::Latest => info.history_is_historical && !info.history_has_newer,
    };
    if !eligible {
        return None;
    }
    let action = match direction {
        HistoryDirection::Older => crate::base::HistoryAction::Older(None),
        HistoryDirection::Newer => crate::base::HistoryAction::Newer,
        HistoryDirection::Latest => crate::base::HistoryAction::Latest,
    };
    let boundary = boundary.map(OwnedEventId::try_from).transpose().ok()?;
    if app.history.automatic_edge.as_ref().is_some_and(
        |(view, previous_action, previous_boundary)| {
            view.room == room &&
                view.thread == thread &&
                *previous_action == action &&
                *previous_boundary == boundary
        },
    ) {
        return None;
    }
    // Unlike an explicit Latest jump, the first automatic live projection keeps
    // the full bounded overlap window rather than trimming it to PAGE_SIZE.
    let handoff_limit = app.history_window_limit();
    let older_anchor = (direction == HistoryDirection::Older)
        .then(|| older_history_anchor(info, thread.as_deref(), visible_limit))
        .flatten();
    match direction {
        HistoryDirection::Older => app.request_older_history(room, thread, older_anchor),
        HistoryDirection::Newer => app.request_newer_history(room, thread),
        HistoryDirection::Latest => {
            let anchor = boundary.clone()?;
            app.follow_history_tail(room, thread, anchor);
        },
    }
    app.history.automatic_edge = app
        .history
        .request
        .as_ref()
        .map(|request| (request.view.clone(), action, boundary));
    app.history.automatic_request = Some(request_token);
    if direction == HistoryDirection::Latest {
        selected.limit = handoff_limit;
    }
    Some(app.history.generation)
}

fn older_history_anchor(
    info: &crate::base::RoomInfo,
    thread: Option<&EventId>,
    limit: usize,
) -> Option<OwnedEventId> {
    info.get_thread(thread)
        .and_then(|messages| {
            messages
                .values()
                .rev()
                .take(limit)
                .filter_map(|message| message.event.event_id())
                .next_back()
        })
        .map(ToOwned::to_owned)
}

fn projected_history_state(
    app: &ChatStore,
    info: &crate::base::RoomInfo,
    view: &ViewKey,
) -> HistoryState {
    let thread = view.thread.as_deref().and_then(|event| <&EventId>::try_from(event).ok());
    let mut state = HistoryState {
        first_event: info.raw_history_anchor(thread, false).map(|id| id.to_string()),
        last_event: info.raw_history_anchor(thread, true).map(|id| id.to_string()),
        ..Default::default()
    };
    if let Some(request) = app.history.request.as_ref().filter(|request| {
        request.view.room.as_str() == view.room &&
            request.view.thread.as_ref().map(|id| id.as_str()) == view.thread.as_deref()
    }) {
        state.generation = request.generation;
        state.automatic_request = app.history.automatic_request;
        state.committed_generation = app.history.committed_generation;
        state.loading = app.history.is_loading();
        state.failed = app.history.failed_generation == Some(request.generation);
        state.direction = match request.action {
            crate::base::HistoryAction::Older(_) => Some(HistoryDirection::Older),
            crate::base::HistoryAction::Newer => Some(HistoryDirection::Newer),
            crate::base::HistoryAction::Latest | crate::base::HistoryAction::Follow(_) => {
                Some(HistoryDirection::Latest)
            },
            crate::base::HistoryAction::Focus(_) => None,
        };
    }
    state
}

async fn older_history_view(
    store: &AsyncProgramStore,
    selection: &Mutex<Selection>,
    view: &ViewKey,
) -> Result<(), String> {
    let (room, thread) = history_keys(view)?;
    let cap = store.lock().await.application.history_window_limit();
    let limit = {
        let selected = selection.lock().await;
        if selected.view.as_ref() != Some(view) {
            return Ok(());
        }
        // A pending history request must not enlarge the current live window. The
        // worker publishes the replacement and historical flags only after success.
        selected.limit
    };
    let mut locked = store.lock().await;
    let anchor = locked.application.rooms.get(&room).and_then(|info| {
        let visible_limit = if info.history_is_historical {
            cap
        } else {
            limit.min(cap)
        };
        older_history_anchor(info, thread.as_deref(), visible_limit)
    });
    locked.application.request_older_history(room, thread, anchor);
    Ok(())
}

async fn move_history_view(
    store: &AsyncProgramStore,
    selection: &Mutex<Selection>,
    view: &ViewKey,
    latest: bool,
) -> Result<(), String> {
    let (room, thread) = history_keys(view)?;
    let mut selected = selection.lock().await;
    if selected.view.as_ref() != Some(view) {
        return Ok(());
    }
    let mut locked = store.lock().await;
    if latest {
        selected.limit = PAGE_SIZE;
        locked.application.return_to_latest_history(room, thread);
    } else {
        let handoff_anchor = locked.application.rooms.get(&room).and_then(|info| {
            (info.history_is_historical && !info.history_has_newer)
                .then(|| info.raw_history_anchor(thread.as_deref(), true))
                .flatten()
        });
        if let Some(anchor) = handoff_anchor {
            selected.limit = locked.application.history_window_limit();
            locked.application.follow_history_tail(room, thread, anchor);
        } else {
            locked.application.request_newer_history(room, thread);
        }
    }
    Ok(())
}

async fn request_history(
    store: &AsyncProgramStore,
    view: &ViewKey,
    members: bool,
) -> Result<(), String> {
    let id: OwnedRoomId = view
        .room
        .as_str()
        .try_into()
        .map_err(|error| format!("Invalid room: {error}"))?;
    let mut locked = store.lock().await;
    let app = &mut locked.application;
    // Selection establishes visibility even for empty rooms with no read target.
    // A delayed request for an older selection must not reclaim notification focus.
    if members &&
        app.history.request.as_ref().is_some_and(|request| {
            request.view.room == id &&
                request.view.thread.as_ref().map(|event| event.as_str()) ==
                    view.thread.as_deref()
        })
    {
        let now = Instant::now();
        app.draw_curr = Some(now);
        app.rooms.entry(id.clone()).or_default().draw_last = Some(now);
    }
    if app
        .worker
        .client
        .get_room(&id)
        .is_none_or(|room| room.state() != MatrixRoomState::Joined)
    {
        return Ok(());
    }
    if members {
        app.need_load.need_members(id.clone());
    }
    app.need_load.need_messages(id.clone());
    if let Some(root) = &view.thread {
        let event: OwnedEventId = root
            .as_str()
            .try_into()
            .map_err(|error| format!("Invalid thread: {error}"))?;
        app.need_load.need_message(id, event);
    }
    Ok(())
}

/// Private preparation metadata; raw HTML is bounded, never published or logged.
struct PreparedRich {
    remaining: usize,
    messages: Vec<(usize, super::formatted::Source)>,
    replies: Vec<(usize, super::formatted::Source)>,
}
impl Default for PreparedRich {
    fn default() -> Self {
        Self {
            remaining: super::formatted::MAX_BATCH,
            messages: Vec::new(),
            replies: Vec::new(),
        }
    }
}
impl PreparedRich {
    fn collect_primary(&mut self, index: usize, message: &Message) {
        if let Some(source) = super::formatted::source(&message.event, &mut self.remaining) {
            self.messages.push((index, source));
        }
    }
    fn collect_reply(&mut self, index: usize, message: &Message, info: &crate::base::RoomInfo) {
        if let Some(target) = reply_context::target(&message.event) &&
            let Some(original) = info.get_event(&target) &&
            let Some(source) = super::formatted::source(&original.event, &mut self.remaining)
        {
            self.replies.push((index, source));
        }
    }
    fn collect_shown(&mut self, shown: &[&Message], info: &crate::base::RoomInfo) {
        // Primary visible content has priority over repeated quotes. On exceptionally large
        // windows, keep the newest primary bodies before spending the remaining quote budget.
        for (index, message) in shown.iter().enumerate().rev() {
            self.collect_primary(index, message);
        }
        for (index, message) in shown.iter().enumerate().rev() {
            self.collect_reply(index, message, info);
        }
    }
    #[cfg(test)]
    fn collect(&mut self, index: usize, message: &Message, info: &crate::base::RoomInfo) {
        self.collect_primary(index, message);
        self.collect_reply(index, message, info);
    }
    fn finish(self, mut snapshot: Snapshot, cache: &mut super::formatted::Cache) -> Snapshot {
        cache.select(snapshot.view.as_ref());
        let mut retained = HashSet::new();
        for (index, source) in self.messages {
            let Some(item) = snapshot.messages.get_mut(index) else {
                continue;
            };
            item.rich_body = cache.format(source);
            item.body = if let Some(body) = &item.rich_body {
                retained.insert(body.revision);
                body.visible(false).text
            } else {
                super::rich_text::FORMATTED_FALLBACK.into()
            };
            item.inspection_body = Some(item.body.clone());
        }
        for (index, source) in self.replies {
            let Some(reply) =
                snapshot.messages.get_mut(index).and_then(|message| message.reply.as_mut())
            else {
                continue;
            };
            if reply.availability != super::model::ReplyAvailability::Ready {
                continue;
            }
            let body = cache.format(source);
            let text = if let Some(body) = body {
                retained.insert(body.revision);
                body.visible(false).text
            } else {
                super::rich_text::FORMATTED_FALLBACK.into()
            };
            reply.body = reply_context::bounded(&text);
        }
        cache.retain(&retained);
        snapshot
    }
}

#[cfg(test)]
pub(crate) fn snapshot(store: &ProgramStore, view: Option<ViewKey>, limit: usize) -> Snapshot {
    let mut rich = PreparedRich::default();
    let snapshot = snapshot_cached(store, view, limit, &mut ProjectionCache::default(), &mut rich);
    rich.finish(snapshot, &mut super::formatted::Cache::default())
}

fn snapshot_cached(
    store: &ProgramStore,
    view: Option<ViewKey>,
    limit: usize,
    cache: &mut ProjectionCache,
    rich: &mut PreparedRich,
) -> Snapshot {
    let app = &store.application;
    let dms: HashSet<_> = app.sync_info.dms().collect();
    let mut rooms: Vec<_> = app
        .worker
        .client
        .rooms()
        .into_iter()
        .filter(|room| matches!(room.state(), MatrixRoomState::Joined | MatrixRoomState::Invited))
        .map(|room| {
            let kind = if room.state() == MatrixRoomState::Invited {
                RoomKind::Invite
            } else if room.room_type() == Some(RoomType::Space) {
                RoomKind::Space
            } else if dms.contains(room.room_id()) {
                RoomKind::Direct
            } else {
                RoomKind::Room
            };
            let entry = cache.rooms.entry(room.room_id().to_owned()).or_insert_with(|| {
                CachedRoom {
                    updates: Box::pin(room.subscribe_info().map(|_| ())),
                    domain_name: None,
                    item: RoomItem::default(),
                }
            });
            let mut changed = entry.item.id.is_empty();
            while let Some(Some(())) = entry.updates.next().now_or_never() {
                changed = true;
            }
            let domain_name = app.rooms.get(room.room_id()).and_then(|info| info.name.as_deref());
            let favorite = app
                .rooms
                .get(room.room_id())
                .and_then(|info| info.tags.as_ref())
                .is_some_and(|tags| tags.contains_key(&TagName::Favorite));
            if changed ||
                entry.domain_name.as_deref() != domain_name ||
                entry.item.kind != kind ||
                entry.item.favorite != favorite
            {
                entry.domain_name = domain_name.map(ToOwned::to_owned);
                entry.item = RoomItem {
                    id: room.room_id().to_string(),
                    name: domain_name
                        .map(ToOwned::to_owned)
                        .or_else(|| room.cached_display_name().map(|name| name.to_string()))
                        .unwrap_or_else(|| room.room_id().to_string()),
                    kind,
                    avatar_url: if kind == RoomKind::Space {
                        room.avatar_url().map(|uri| uri.to_string())
                    } else {
                        None
                    },
                    unread: room.num_unread_messages(),
                    topic: room.topic().unwrap_or_default(),
                    members: room.joined_members_count(),
                    favorite,
                    space_children: Vec::new(),
                };
            }
            entry.item.clone()
        })
        .collect();
    let visible: HashSet<_> = rooms.iter().map(|room| room.id.clone()).collect();
    cache.rooms.retain(|id, _| visible.contains(id.as_str()));
    for room in &mut rooms {
        if let Some(space) = <&RoomId>::try_from(room.id.as_str())
            .ok()
            .and_then(|id| app.spaces.get(id))
        {
            room.space_children = space_children(space, &visible);
        }
    }
    rooms.sort_by_cached_key(|room| {
        (room_order(room.kind), room.name.to_lowercase(), room.id.clone())
    });
    let mut snapshot = Snapshot { rooms, view: view.clone(), ..Default::default() };
    snapshot.verifications = app.verifications.values().map(verification_item).collect();
    snapshot.verifications.sort_by(|a, b| a.id.cmp(&b.id));
    let Some(view) = view else { return snapshot };
    let Ok(id) = <&RoomId>::try_from(view.room.as_str()) else {
        return snapshot;
    };
    let Some(info) = app.rooms.get(id) else {
        return snapshot;
    };
    let thread = view.thread.as_deref().and_then(|id| <&EventId>::try_from(id).ok());
    snapshot.history = projected_history_state(app, info, &view);
    snapshot.content_warning = info.content_warning;
    snapshot.history_is_historical = info.history_is_historical;
    snapshot.history_has_newer = info.history_has_newer;
    let limit = if info.history_is_historical {
        app.history_window_limit()
    } else {
        limit.min(app.history_window_limit())
    };
    let mut selected_messages = Vec::new();
    if let Some(messages) = info.get_thread(thread) {
        let count = messages.len();
        selected_messages.extend(messages.values().skip(count.saturating_sub(limit)));
        snapshot.messages = selected_messages
            .iter()
            .map(|message| message_item(message, info, &app.settings))
            .collect();
        if !info.history_is_historical {
            let shown = || messages.values().skip(count.saturating_sub(limit));
            let local_event = shown().filter_map(|message| message.event.event_id()).next_back();
            if let Some(local_event) = local_event {
                let remote_event = shown()
                    .filter(|message| message.sender != app.settings.user_id)
                    .filter_map(|message| message.event.event_id())
                    .next_back()
                    .map(ToString::to_string);
                snapshot.read_target = Some(ReadTarget {
                    view: view.clone(),
                    local_event: local_event.to_string(),
                    remote_event,
                });
            }
        }
        snapshot.can_load_more = count > limit || !info.reached_timeline_start;
    } else {
        snapshot.can_load_more = !info.reached_timeline_start;
    }
    if let Some(root) = thread.and_then(|event| info.get_event(event)) {
        selected_messages.insert(0, root);
        snapshot.messages.insert(0, message_item(root, info, &app.settings));
    }
    rich.collect_shown(&selected_messages, info);
    if app.settings.effective_tunables().read_receipt_display {
        project_read_receipts(&mut snapshot.messages, info, thread, &app.settings.user_id);
    }
    (snapshot.members, snapshot.member_suggestions) = cache.members(id, info);
    if let Some((received, users)) = &info.users_typing &&
        app.settings.effective_tunables().typing_notice_display &&
        received.elapsed() < Duration::from_secs(8)
    {
        let names: Vec<_> = users
            .iter()
            .filter(|user| **user != app.settings.user_id)
            .map(|user| {
                info.memberships
                    .get(user)
                    .map(|member| member.name())
                    .unwrap_or_else(|| user.localpart())
            })
            .collect();
        if !names.is_empty() {
            snapshot.typing = format!(
                "{} {} typing…",
                names.join(", "),
                if names.len() == 1 { "is" } else { "are" }
            );
        }
    }
    snapshot
}

fn room_order(kind: RoomKind) -> u8 {
    match kind {
        RoomKind::Invite => 0,
        RoomKind::Direct => 1,
        RoomKind::Room => 2,
        RoomKind::Space => 3,
    }
}

/// Public receipts describe a read-up-to position, including known positions outside this page.
/// Known hidden events advance to the preceding visible event; unknown anchors provide no evidence.
fn project_read_receipts(
    items: &mut [MessageItem],
    info: &crate::base::RoomInfo,
    thread: Option<&EventId>,
    own_user: &matrix_sdk::ruma::UserId,
) {
    let eligible: Vec<_> = items
        .iter()
        .enumerate()
        .filter_map(|(rank, item)| {
            if item.pending {
                return None;
            }
            let id = item.id.as_deref()?;
            let id = <&EventId>::try_from(id).ok()?;
            let key = info.get_message_key(id)?;
            let crate::message::MessageId::Origin(id) = &key.id else {
                return None;
            };
            let id: &EventId = id;
            Some((rank, id, key))
        })
        .collect();
    let positions: HashMap<_, _> =
        eligible.iter().map(|(rank, id, _)| (id.as_str(), *rank)).collect();
    let mut chronological: Vec<_> = eligible.iter().map(|(rank, _, key)| (*key, *rank)).collect();
    chronological.sort_by_key(|(key, _)| *key);
    let mut farthest = 0;
    for (_, rank) in &mut chronological {
        farthest = farthest.max(*rank);
        *rank = farthest;
    }
    let scoped = thread.map_or(ReceiptThread::Main, |root| ReceiptThread::Thread(root.to_owned()));
    let mut anchors = HashMap::<&matrix_sdk::ruma::UserId, &crate::message::MessageKey>::new();
    for (category, receipts) in &info.user_receipts {
        if *category != scoped && *category != ReceiptThread::Unthreaded {
            continue;
        }
        for (user, anchor) in receipts {
            if user == own_user {
                continue;
            }
            let known_scope = *category == ReceiptThread::Unthreaded ||
                info.get_receipt_thread(anchor).is_some_and(|scope| scope == scoped) ||
                thread.is_some_and(|root| root == anchor);
            if known_scope && let Some(key) = info.get_message_key(anchor) {
                anchors.entry(user).and_modify(|old| *old = (*old).max(key)).or_insert(key);
            }
        }
    }
    let mut readers = Vec::with_capacity(anchors.len());
    let mut markers = HashMap::<usize, Vec<MemberItem>>::new();
    for (user, anchor) in anchors {
        let count = chronological.partition_point(|(key, _)| *key <= anchor);
        let Some(index) = count.checked_sub(1) else {
            continue;
        };
        let rank = chronological[index].1;
        let member = MemberItem {
            user_id: user.to_string(),
            display_name: info
                .display_names
                .get(user)
                .map(|name| name.into_owned())
                .or_else(|| info.memberships.get(user).map(|member| member.name().to_owned()))
                .unwrap_or_else(|| user.localpart().to_owned()),
            avatar_url: info
                .memberships
                .get(user)
                .and_then(|member| member.avatar_url.as_ref())
                .map(ToString::to_string),
        };
        // Find the true predecessor in all retained history, not merely in this displayed page.
        // A receipt beyond the page still covers its messages, but must not create a false badge.
        let mut predecessor = info.get_thread(thread).and_then(|messages| {
            messages
                .range(..=anchor.clone())
                .next_back()
                .and_then(|(key, message)| message.event.event_id().map(|id| (key, id)))
        });
        if let Some(root) = thread &&
            let Some(key) = info.get_message_key(root) &&
            key <= anchor &&
            predecessor.is_none_or(|(other, _)| key > other)
        {
            predecessor = Some((key, root));
        }
        if let Some(marker) = predecessor.and_then(|(_, id)| positions.get(id.as_str())).copied() {
            markers.entry(marker).or_default().push(member.clone());
        }
        readers.push(RankedReader { rank, member });
    }
    readers.sort_by_cached_key(|reader| {
        (reader.member.display_name.to_lowercase(), reader.member.user_id.clone())
    });
    for users in markers.values_mut() {
        users.sort_by_cached_key(|member| {
            (member.display_name.to_lowercase(), member.user_id.clone())
        });
    }
    let mut reader_ranks: Vec<_> = readers.iter().map(|reader| reader.rank).collect();
    reader_ranks.sort_unstable();
    let readers: Arc<[RankedReader]> = readers.into();
    for (rank, item) in items.iter_mut().enumerate() {
        item.read_markers.clear();
        item.read_by.clear();
        if item.pending || !item.id.as_deref().is_some_and(|id| positions.contains_key(id)) {
            continue;
        }
        let count = reader_ranks.len() - reader_ranks.partition_point(|position| *position < rank);
        item.read_by = ReadBy::shared(readers.clone(), rank, count);
        item.read_markers = markers.remove(&rank).unwrap_or_default();
    }
}

fn message_transaction_id(
    message: &Message,
    info: &crate::base::RoomInfo,
    settings: &ApplicationSettings,
) -> Option<String> {
    if let Some(transaction) = message.event.local_transaction_id() {
        return Some(transaction.to_string());
    }
    if message.sender != settings.user_id {
        return None;
    }
    let event_id = message.event.event_id()?;
    if let MessageEvent::Original(event, _) = &message.event &&
        let Some(transaction) = &event.unsigned.transaction_id
    {
        return Some(transaction.to_string());
    }
    info.echo_keys
        .iter()
        .filter(|(_, location)| {
            matches!(location, crate::base::EchoLocation::Replaced(event) if event == event_id)
        })
        .map(|(transaction, _)| transaction.to_string())
        .chain(info.acknowledged_echoes.iter()
            .filter(|(_, event)| *event == event_id)
            .map(|(transaction, _)| transaction.to_string()))
        .min()
}

fn message_item(
    message: &Message,
    info: &crate::base::RoomInfo,
    settings: &ApplicationSettings,
) -> MessageItem {
    let event = message.event.event_id();
    let mut reactions = BTreeMap::<String, BTreeMap<OwnedUserId, MemberItem>>::new();
    if let Some(items) = event.and_then(|event| info.reactions.get(event)) {
        for (emoji, user, _) in items.values() {
            let name = info
                .display_names
                .get(user)
                .map(|name| name.into_owned())
                .or_else(|| info.memberships.get(user).map(|member| member.name().to_owned()))
                .unwrap_or_else(|| user.localpart().to_owned());
            reactions
                .entry(emoji.clone())
                .or_default()
                .entry(user.clone())
                .or_insert_with(|| {
                    MemberItem {
                        user_id: user.to_string(),
                        display_name: name,
                        avatar_url: info
                            .memberships
                            .get(user)
                            .and_then(|member| member.avatar_url.as_ref())
                            .map(ToString::to_string),
                    }
                });
        }
    }
    let reaction_details: Vec<_> = reactions
        .into_iter()
        .map(|(emoji, users)| {
            let own = users.contains_key(&settings.user_id);
            let mut users: Vec<_> = users.into_values().collect();
            users.sort_by(|a, b| {
                a.display_name
                    .to_lowercase()
                    .cmp(&b.display_name.to_lowercase())
                    .then_with(|| a.user_id.cmp(&b.user_id))
            });
            ReactionItem { emoji, count: users.len(), own, users }
        })
        .collect();
    let content_notice = reply_context::content_notice(&message.event);
    let inspection_body = reply_context::inspection_body(&message.event);
    let can_edit = message.event.msgtype().is_some_and(|kind| {
        text_edit_supported(kind) && kind.body().len() <= super::formatted::MAX_INPUT
    });
    MessageItem {
        metadata: message_metadata(&message.event),
        rich_body: None,
        edit_body: (message.sender == settings.user_id && can_edit).then(|| {
            super::rich_text::EditBody::new(message.event.msgtype().unwrap().body().to_owned())
        }),
        id: event.map(ToString::to_string),
        transaction_id: message_transaction_id(message, info, settings),
        sender: info
            .display_names
            .get(&message.sender)
            .map(|name| name.into_owned())
            .unwrap_or_else(|| message.sender.localpart().to_owned()),
        sender_id: message.sender.to_string(),
        time: message.timestamp.show_datetime(),
        timestamp_ms: Some(i64::from(message.timestamp.0.0)),
        groupable: content_notice.is_none() &&
            matches!(&message.event, MessageEvent::Original(..) | MessageEvent::Local(..)),
        body: if content_notice.is_some() && inspection_body.is_some() {
            String::new()
        } else {
            message_body(&message.event)
        },
        inspection_body,
        content_notice,
        own: message.sender == settings.user_id,
        can_edit,
        reply: reply_context::projection(message, info),
        capabilities: Some(reply_context::capabilities(&message.event)),
        pending: matches!(message.event, MessageEvent::Local(..)),
        send_queue: if let Some(transaction) = message.event.local_transaction_id() {
            let state = info.local_send.get(transaction);
            Some(SendQueueItem {
                transaction_id: transaction.to_string(),
                error: state.and_then(|state| state.error.clone()),
                recoverable: state.is_none_or(|state| state.recoverable),
                upload: state.and_then(|state| state.upload.clone()),
            })
        } else {
            None
        },
        has_attachment: attachment(&message.event).is_some(),
        image: super::media::attachment(&message.event),
        full_image: super::media::original_attachment(&message.event),
        video: super::video::attachment(&message.event),
        audio: super::audio::attachment(&message.event),
        location: super::location::attachment(&message.event),
        export: super::attachments::current(&message.event, None),
        gallery: super::media::gallery(&message.event),
        reactions: reaction_details
            .iter()
            .map(|reaction| (reaction.emoji.clone(), reaction.count))
            .collect(),
        reaction_details,
        read_markers: Vec::new(),
        read_by: ReadBy::default(),
        replies: event.and_then(|event| info.get_thread(Some(event))).map_or(0, |messages| {
            messages
                .values()
                .filter(|message| message.event.event_id().is_some())
                .count()
        }),
    }
}

/// Retained callbacks cannot fetch changed or removed media under an old ordinal/source.
/// Selection precedes store ownership; snapshot publication only tries selection under
/// the store guard. Coordination contention must not become a permanent image error.
/// Validation and bounded enqueue remain synchronous under both guards.
async fn admit_image(
    store: &AsyncProgramStore,
    selection: &Mutex<Selection>,
    media: &super::media::Service,
    target: &ImageTarget,
    image: &super::media::ImageAttachment,
    full: bool,
) -> Result<(), String> {
    let selected = selection.lock().await;
    let locked = store.lock().await;
    validate_image(&locked, selected.view.as_ref(), target, image, full)?;
    if full {
        media.load_full(target.clone(), image.clone())
    } else {
        media.load(target.clone(), image.clone())
    }
}

fn validate_attachment_target(
    store: &ProgramStore,
    selected: Option<&ViewKey>,
    target: &super::audio::Target,
    expected: impl FnOnce(&MessageEvent) -> bool,
) -> Result<(), String> {
    const STALE: &str = "This attachment changed or is no longer available in this conversation.";
    if selected != Some(&target.view) {
        return Err(STALE.into());
    }
    let room: OwnedRoomId = target.view.room.as_str().try_into().map_err(|_| STALE)?;
    let event: OwnedEventId = target.event.as_str().try_into().map_err(|_| STALE)?;
    let info = store.application.rooms.get(&room).ok_or(STALE)?;
    let thread: Option<OwnedEventId> = target
        .view
        .thread
        .as_deref()
        .map(TryInto::try_into)
        .transpose()
        .map_err(|_| STALE)?;
    let message = info
        .get_event(&event)
        .filter(|_| {
            thread.as_ref() == Some(&event) ||
                match (thread.as_deref(), info.get_receipt_thread(&event)) {
                    (None, Some(ReceiptThread::Main)) => true,
                    (Some(root), Some(ReceiptThread::Thread(actual))) => {
                        root.as_str() == actual.as_str()
                    },
                    _ => false,
                }
        })
        .ok_or(STALE)?;
    if !expected(&message.event) {
        return Err(STALE.into());
    }
    Ok(())
}

pub(crate) fn validate_audio(
    store: &ProgramStore,
    selected: Option<&ViewKey>,
    target: &super::audio::Target,
    attachment: &super::audio::AudioAttachment,
) -> Result<(), String> {
    validate_attachment_target(store, selected, target, |event| {
        super::audio::current(event, target.item).as_ref() == Some(attachment)
    })
}
pub(crate) fn validate_video(
    store: &ProgramStore,
    selected: Option<&ViewKey>,
    target: &super::audio::Target,
    attachment: &super::video::VideoAttachment,
) -> Result<(), String> {
    validate_attachment_target(store, selected, target, |event| {
        super::video::current(event, target.item).as_ref() == Some(attachment)
    })
}
pub(crate) fn validate_export(
    store: &ProgramStore,
    selected: Option<&ViewKey>,
    target: &super::audio::Target,
    attachment: &super::attachments::Attachment,
) -> Result<(), String> {
    validate_attachment_target(store, selected, target, |event| {
        super::attachments::current(event, target.item).as_ref() == Some(attachment)
    })
}

fn current_export(
    store: &ProgramStore,
    target: &super::audio::Target,
) -> Result<super::attachments::Attachment, String> {
    let room: OwnedRoomId = target
        .view
        .room
        .as_str()
        .try_into()
        .map_err(|_| "Invalid attachment room")?;
    let event: OwnedEventId =
        target.event.as_str().try_into().map_err(|_| "Invalid attachment event")?;
    store
        .application
        .rooms
        .get(&room)
        .and_then(|info| info.get_event(&event))
        .and_then(|message| super::attachments::current(&message.event, target.item))
        .ok_or_else(|| "This message has no downloadable attachment.".into())
}

pub(crate) fn validate_image(
    store: &ProgramStore,
    view: Option<&ViewKey>,
    target: &ImageTarget,
    image: &super::media::ImageAttachment,
    full: bool,
) -> Result<(), String> {
    const STALE: &str = "This attachment changed or is no longer available in this conversation.";
    let view = view.filter(|view| view.room == target.room).ok_or(STALE)?;
    let room: OwnedRoomId = target.room.as_str().try_into().map_err(|_| STALE)?;
    let event: OwnedEventId = target.event.as_str().try_into().map_err(|_| STALE)?;
    let info = store.application.rooms.get(&room).ok_or(STALE)?;
    let thread: Option<OwnedEventId> = view
        .thread
        .as_deref()
        .map(TryInto::try_into)
        .transpose()
        .map_err(|_| STALE)?;
    let message = info
        .get_event(&event)
        .filter(|_| {
            thread.as_ref() == Some(&event) ||
                match (thread.as_deref(), info.get_receipt_thread(&event)) {
                    (None, Some(ReceiptThread::Main)) => true,
                    (Some(root), Some(ReceiptThread::Thread(actual))) => {
                        actual.as_str() == root.as_str()
                    },
                    _ => false,
                }
        })
        .ok_or(STALE)?;
    if super::media::current_image(&message.event, target.item, full).as_ref() != Some(image) {
        return Err(STALE.into());
    }
    Ok(())
}

fn message_metadata(event: &MessageEvent) -> MessageMetadata {
    let event_type = match event {
        MessageEvent::Original(..) | MessageEvent::Local(..) | MessageEvent::Redacted(..) => {
            "m.room.message".to_owned()
        },
        MessageEvent::EncryptedOriginal(..) | MessageEvent::EncryptedRedacted(..) => {
            "m.room.encrypted".to_owned()
        },
        MessageEvent::Sticker(..) => "m.sticker".to_owned(),
        MessageEvent::State(event) => event.event_type().to_string(),
        MessageEvent::Poll(..) => "m.poll.start".to_owned(),
        MessageEvent::UnstablePoll(..) => "org.matrix.msc3381.poll.start".to_owned(),
        MessageEvent::ContentFallback(event) => event.event_type.clone(),
    };
    MessageMetadata {
        edited: matches!(event, MessageEvent::Original(_, edits) if !edits.is_empty()),
        event_type: super::media::bounded_metadata(&event_type),
        message_type: event
            .msgtype()
            .map(|kind| super::media::bounded_metadata(kind.msgtype()))
            .or_else(|| {
                if let MessageEvent::ContentFallback(event) = event {
                    event.message_type.as_deref().map(super::media::bounded_metadata)
                } else {
                    None
                }
            }),
        media: super::media::facts(event),
    }
}

fn message_body(event: &MessageEvent) -> String {
    use matrix_sdk::ruma::events::room::message::MessageType;
    // ode's body() intentionally leaves media names to its HTML renderer. Native widgets need them here.
    let attachment = match event.msgtype() {
        Some(MessageType::Gallery(content)) if content.body.trim().is_empty() => {
            Some(format!("[Gallery: {} items]", content.itemtypes.len()))
        },
        Some(MessageType::Image(content)) => Some(format!("[Image: {}]", content.filename())),
        Some(MessageType::File(content)) => Some(format!("[File: {}]", content.filename())),
        Some(MessageType::Audio(content)) => Some(format!("[Audio: {}]", content.filename())),
        Some(MessageType::Video(content)) => Some(format!("[Video: {}]", content.filename())),
        _ => None,
    };
    let body = event.body();
    match attachment {
        Some(attachment) if body.is_empty() => attachment,
        Some(attachment) => format!("{body}\n{attachment}"),
        None => body.into_owned(),
    }
}

/// Copies media metadata out of the cache; the SDK owns encrypted media decryption.
fn attachment(event: &MessageEvent) -> Option<(MediaSource, String)> {
    use matrix_sdk::ruma::events::room::message::MessageType;
    if let MessageEvent::Sticker(event) = event {
        return Some((event.content.source.clone().into(), event.content.body.clone()));
    }
    let (source, filename) = match event.msgtype()? {
        MessageType::Audio(content) => (&content.source, content.filename()),
        MessageType::File(content) => (&content.source, content.filename()),
        MessageType::Image(content) => (&content.source, content.filename()),
        MessageType::Video(content) => (&content.source, content.filename()),
        _ => return None,
    };
    Some((source.clone(), filename.to_owned()))
}

fn safe_filename(name: &str) -> String {
    let mut safe = String::new();
    for character in name.chars() {
        let character = if character.is_control() || "/\\:*?\"<>|".contains(character) {
            '_'
        } else {
            character
        };
        if safe.len() + character.len_utf8() > 200 {
            break;
        }
        safe.push(character);
    }
    let safe = safe.trim().trim_end_matches('.');
    if safe.is_empty() {
        "attachment".into()
    } else {
        safe.to_owned()
    }
}

/// Reserve each destination atomically, so simultaneous downloads never overwrite each other.
pub(super) fn save_download(
    directory: &std::path::Path,
    filename: &str,
    bytes: &[u8],
) -> Result<std::path::PathBuf, String> {
    use std::io::Write;
    save_download_with(directory, filename, |file| file.write_all(bytes))
}

fn save_download_with(
    directory: &std::path::Path,
    filename: &str,
    write: impl FnOnce(&mut std::fs::File) -> std::io::Result<()>,
) -> Result<std::path::PathBuf, String> {
    use std::io::Write;
    std::fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    let directory = directory.canonicalize().map_err(|error| error.to_string())?;
    let filename = safe_filename(filename);
    let base = std::path::Path::new(&filename);
    let stem = base.file_stem().unwrap_or_default().to_string_lossy();
    let extension = base.extension().map(|extension| extension.to_string_lossy());
    for suffix in 0..=1000 {
        let name = if suffix == 0 {
            filename.clone()
        } else if let Some(extension) = &extension {
            format!("{stem}-{suffix}.{extension}")
        } else {
            format!("{stem}-{suffix}")
        };
        let destination = directory.join(name);
        match std::fs::OpenOptions::new().create_new(true).write(true).open(&destination) {
            Ok(mut file) => {
                if let Err(error) = write(&mut file).and_then(|_| file.flush()) {
                    drop(file);
                    let _ = std::fs::remove_file(&destination);
                    return Err(error.to_string());
                }
                return Ok(destination);
            },
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.to_string()),
        }
    }
    Err("Too many files share this attachment name; rename a downloaded copy first".into())
}

#[cfg(test)]
fn save_video_download(
    directory: &std::path::Path,
    filename: &str,
    video: &super::video::VideoFile,
) -> Result<std::path::PathBuf, String> {
    use std::io::Read;
    let mut source = std::fs::File::open(video.path()).map_err(|error| error.to_string())?;
    let metadata = source.metadata().map_err(|error| error.to_string())?;
    if !metadata.is_file() ||
        metadata.len() != video.len() as u64 ||
        metadata.len() > super::video::MAX_FILE_BYTES as u64
    {
        return Err(
            "This cached video is no longer available. Download the attachment instead.".into()
        );
    }
    save_download_with(directory, filename, |destination| {
        let copied = std::io::copy(
            &mut (&mut source).take(super::video::MAX_FILE_BYTES as u64 + 1),
            destination,
        )?;
        if copied != metadata.len() {
            return Err(std::io::Error::other("cached video changed while copying"));
        }
        Ok(())
    })
}

fn verification_item(
    request: &matrix_sdk::encryption::verification::VerificationRequest,
) -> VerificationItem {
    let mut item = VerificationItem {
        id: request.flow_id().to_owned(),
        label: format!("Verify {}", request.other_user_id()),
        detail: "Waiting for the other device…".into(),
        ..Default::default()
    };
    match request.state() {
        VerificationRequestState::Requested { .. } => {
            item.detail = "Another device wants to verify this session.".into();
            item.can_accept = true;
        },
        VerificationRequestState::Ready { .. } => {
            item.detail = "Ready to compare emoji with the other device.".into();
            item.can_accept = true;
        },
        VerificationRequestState::Transitioned { verification: Verification::SasV1(sas) } => {
            if let SasState::KeysExchanged { emojis: Some(emojis), .. } = sas.state() {
                item.detail = format!(
                    "Compare these emoji on both devices:\n\n{}",
                    format_emojis(emojis.emojis)
                );
                item.can_confirm = true;
            } else if sas.is_done() {
                item.detail = "Session verified.".into();
            } else if sas.is_cancelled() {
                item.detail = "Verification cancelled.".into();
            }
        },
        VerificationRequestState::Done => item.detail = "Session verified.".into(),
        VerificationRequestState::Cancelled(_) => item.detail = "Verification cancelled.".into(),
        _ => {},
    }
    item
}

/// The composer produces m.text. Other event types need a typed editor before replacement is safe.
fn text_edit_supported(msgtype: &matrix_sdk::ruma::events::room::message::MessageType) -> bool {
    matches!(msgtype, matrix_sdk::ruma::events::room::message::MessageType::Text(_))
}

async fn send(
    client: &Client,
    store: &AsyncProgramStore,
    settings: &ApplicationSettings,
    view: &ViewKey,
    text: String,
    reply: Option<String>,
    edit: Option<String>,
) -> Result<(), String> {
    require_active_session(store).await?;
    if text.trim().is_empty() {
        return Err("Write a message before sending".into());
    }
    let room = room(client, &view.room)?;
    super::context::require_composition(&room).await?;
    if room.state() != MatrixRoomState::Joined {
        return Err("Join this room before sending".into());
    }
    let mut content = text_to_message(text.into(), settings.effective_tunables().default_markup);
    // Copy relation events and joined IDs, then release the cache before parsing or sending.
    let (mut related, mut thread_last, member_ids) = {
        let locked = store.lock().await;
        let info = locked.application.rooms.get(room.room_id());
        let related_id = edit
            .as_ref()
            .or(reply.as_ref())
            .and_then(|id| <&EventId>::try_from(id.as_str()).ok());
        let target = info.and_then(|info| related_id.and_then(|id| info.get_event(id)));
        if edit.is_some() &&
            target
                .and_then(|message| message.event.msgtype())
                .is_some_and(|msgtype| !text_edit_supported(msgtype))
        {
            return Err(
                "Only text messages can be edited here. The original message was kept unchanged."
                    .into(),
            );
        }
        if reply.is_some() &&
            target.is_some_and(|message| !reply_context::capabilities(&message.event).reply)
        {
            return Err("This message does not support replies here".into());
        }
        let related = target.and_then(|message| {
            match &message.event {
                MessageEvent::Original(event, _) => Some(event.clone()),
                _ => None,
            }
        });
        let root = view
            .thread
            .as_deref()
            .and_then(|id| <&EventId>::try_from(id).ok())
            .map(ToOwned::to_owned);
        let thread_last = info
            .and_then(|info| root.as_ref().and_then(|root| info.get_thread_last(root)))
            .cloned();
        let member_ids = info
            .into_iter()
            .flat_map(|info| info.memberships.values())
            .filter(|member| member.membership == MembershipState::Join)
            .map(|member| member.user_id.clone())
            .collect();
        (related, thread_last, member_ids)
    };
    // Draft relations can outlive a bounded room/window projection. The SDK owns
    // durable events and decryption; never hold the UI store while loading one.
    if related.is_none() &&
        let Some(id) = edit.as_ref().or(reply.as_ref())
    {
        let id: &EventId = id.as_str().try_into().map_err(|_| "Invalid message target")?;
        related = load_relation_message(&room, id).await?;
    }
    if reply.is_some() &&
        related.as_ref().is_some_and(|event| {
            matches!(&event.content.msgtype, crate::prelude::MessageType::_Custom(_))
        })
    {
        return Err("This message does not support replies here".into());
    }
    if reply.is_some() && related.is_none() {
        return Err("The message to reply to is no longer available".into());
    }
    if view.thread.is_some() && related.is_none() && thread_last.is_none() {
        let root: &EventId =
            view.thread.as_deref().unwrap().try_into().map_err(|_| "Invalid thread")?;
        thread_last = load_relation_message(&room, root).await?.map(|event| *event);
    }
    let mentions = explicit_mentions(content.body(), &member_ids);
    content = content.add_mentions(Mentions::with_user_ids(mentions));
    if edit.is_some() {
        let original = related.ok_or("The message to edit is no longer available")?;
        if original.sender != settings.user_id {
            return Err("You can only edit your own messages".into());
        }
        if !text_edit_supported(&original.content.msgtype) {
            return Err(
                "Only text messages can be edited here. The original message was kept unchanged."
                    .into(),
            );
        }
        content = content.make_replacement(original.as_ref());
    } else if view.thread.is_some() {
        let original = related
            .as_deref()
            .or(thread_last.as_ref())
            .ok_or("Load the thread before replying")?;
        let root: &EventId =
            view.thread.as_deref().unwrap().try_into().map_err(|_| "Invalid thread")?;
        if original.event_id != root &&
            !matches!(
                &original.content.relates_to,
                Some(crate::prelude::Relation::Thread(thread)) if thread.event_id == root
            )
        {
            return Err("This message does not belong to the selected thread".into());
        }
        content = content.make_for_thread(
            original,
            if reply.is_some() {
                ReplyWithinThread::Yes
            } else {
                ReplyWithinThread::No
            },
            AddMentions::Yes,
        );
    } else if reply.is_some() {
        let original = related.ok_or("The message to reply to is no longer available")?;
        content = content.make_reply_to(original.as_ref(), ForwardThread::Yes, AddMentions::Yes);
    }
    require_active_session(store).await?;
    super::context::require_composition(&room).await?;
    room.send_queue()
        .send(content.into())
        .await
        .map_err(|error| error.to_string())?;
    Ok(())
}

async fn load_relation_message(
    room: &matrix_sdk::room::Room,
    id: &EventId,
) -> Result<Option<Box<crate::prelude::OriginalRoomMessageEvent>>, String> {
    use matrix_sdk::ruma::events::{AnyMessageLikeEvent, AnyTimelineEvent, MessageLikeEvent};
    let event = room
        .load_or_fetch_event(id, None)
        .await
        .map_err(|error| format!("Could not load the message target: {error}"))?;
    let event = event
        .into_raw()
        .deserialize()
        .map_err(|_| "This message target is not supported")?
        .into_full_event(room.room_id().to_owned());
    if let AnyTimelineEvent::MessageLike(AnyMessageLikeEvent::RoomMessage(
        MessageLikeEvent::Original(event),
    )) = event &&
        event.event_id == id
    {
        return Ok(Some(Box::new(event)));
    }
    Ok(None)
}

/// Only explicit complete IDs of joined members produce notifications. Markdown code and quotes
/// are examples or copied conversation, rather than an instruction to notify their subjects.
fn explicit_mentions(body: &str, members: &BTreeSet<OwnedUserId>) -> BTreeSet<OwnedUserId> {
    use comrak::nodes::NodeValue;
    use comrak::{Arena, Options, parse_document};
    let arena = Arena::new();
    let document = parse_document(&arena, body, &Options::default());
    let mut mentions = BTreeSet::new();
    for node in document.descendants() {
        if node.ancestors().any(|ancestor| {
            matches!(ancestor.data.borrow().value, NodeValue::BlockQuote | NodeValue::Image(_))
        }) {
            continue;
        }
        let data = node.data.borrow();
        let NodeValue::Text(text) = &data.value else {
            continue;
        };
        for (offset, _) in text.match_indices('@') {
            let previous = text[..offset].chars().next_back();
            if previous.is_some_and(|c| !c.is_whitespace() && !"([{\"'>".contains(c)) {
                continue;
            }
            let rest = &text[offset..];
            for user in members {
                let Some(after) = rest.strip_prefix(user.as_str()) else {
                    continue;
                };
                let mut following = after.chars();
                let boundary = match following.next() {
                    None => true,
                    Some(c) if c.is_whitespace() || ",;!?)]}\"'<>".contains(c) => true,
                    Some('.') => {
                        following
                            .next()
                            .is_none_or(|c| c.is_whitespace() || ",;!?)]}\"'<>".contains(c))
                    },
                    _ => false,
                };
                if boundary {
                    mentions.insert(user.clone());
                }
            }
        }
    }
    mentions
}

async fn react(
    client: &Client,
    store: &AsyncProgramStore,
    settings: &ApplicationSettings,
    view: &ViewKey,
    event: String,
    emoji: String,
) -> Result<(), String> {
    if emoji.trim().is_empty() {
        return Err("Choose a reaction".into());
    }
    let room = room(client, &view.room)?;
    let id: OwnedEventId = event.try_into().map_err(|error| format!("Invalid message: {error}"))?;
    let duplicate = {
        let locked = store.lock().await;
        let info = locked
            .application
            .rooms
            .get(room.room_id())
            .ok_or("This conversation is no longer available")?;
        let message = info.get_event(&id).ok_or("This message is no longer available")?;
        if !reply_context::capabilities(&message.event).react {
            return Err("This message does not support reactions here".into());
        }
        info.user_reactions_contains(&settings.user_id, &id, &emoji)
    };
    if duplicate {
        return Err("You have already added that reaction".into());
    }
    let content = ReactionEventContent::new(Annotation::new(id, emoji));
    require_active_session(store).await?;
    room.send_queue()
        .send(content.into())
        .await
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn own_reaction_ids(
    info: &crate::base::RoomInfo,
    target: &EventId,
    emoji: &str,
    own: &matrix_sdk::ruma::UserId,
) -> Vec<OwnedEventId> {
    let mut ids: Vec<_> = info
        .message_reactions(target)
        .into_iter()
        .flat_map(|items| items.iter())
        .filter(|(id, (key, user, _))| {
            id.as_str() != target.as_str() && key == emoji && user == own
        })
        .map(|(id, _)| id.clone())
        .collect();
    ids.sort();
    ids
}

/// The coordinator serializes toggles and applies each successful server mutation to the cache
/// before processing the next click. Nothing optimistic can be mistaken for a redactable event ID.
async fn toggle_reaction(
    client: &Client,
    store: &AsyncProgramStore,
    settings: &ApplicationSettings,
    view: &ViewKey,
    event: &str,
    emoji: &str,
) -> Result<bool, String> {
    require_active_session(store).await?;
    if emoji.trim().is_empty() {
        return Err("Choose a reaction".into());
    }
    if client.user_id() != Some(settings.user_id.as_ref()) {
        return Err("Reconnect this account before changing reactions".into());
    }
    let room = room(client, &view.room)?;
    if room.state() != MatrixRoomState::Joined {
        return Err("Join this room before reacting".into());
    }
    let id: OwnedEventId = event.try_into().map_err(|error| format!("Invalid message: {error}"))?;
    let own_ids = {
        let locked = store.lock().await;
        let info = locked
            .application
            .rooms
            .get(room.room_id())
            .ok_or("This conversation is no longer available")?;
        let message = info.get_event(&id).ok_or("This message is no longer available")?;
        if !reply_context::capabilities(&message.event).react {
            return Err("This message does not support reactions here".into());
        }
        own_reaction_ids(info, &id, emoji, &settings.user_id)
    };
    if own_ids.is_empty() {
        let content = ReactionEventContent::new(Annotation::new(id.clone(), emoji.to_owned()));
        let response = room.send(content).await.map_err(|error| error.to_string())?;
        if let Some(info) = store.lock().await.application.rooms.get_mut(room.room_id()) {
            if let Some(items) = info.message_reactions_mut(&id) {
                items.insert(
                    response.response.event_id.clone(),
                    (emoji.into(), settings.user_id.clone(), None),
                );
            }
            if matches!(info.keys.get(&id), Some(crate::base::EventLocation::Message(..))) {
                info.keys
                    .insert(response.response.event_id, crate::base::EventLocation::Reaction(id));
            }
        }
        Ok(true)
    } else {
        for own_id in own_ids {
            require_active_session(store).await?;
            // Only IDs collected from this account's reaction events are ever sent to redact.
            room.redact(&own_id, None, None).await.map_err(|error| error.to_string())?;
            if let Some(info) = store.lock().await.application.rooms.get_mut(room.room_id()) {
                if let Some(items) = info.message_reactions_mut(&id) {
                    items.remove(&own_id);
                }
                if info.reactions.get(&id).is_some_and(|items| items.is_empty()) {
                    info.reactions.remove(&id);
                }
                if matches!(info.keys.get(&own_id), Some(crate::base::EventLocation::Reaction(target)) if target == &id)
                {
                    info.keys.remove(&own_id);
                }
            }
        }
        Ok(false)
    }
}

async fn join(client: &Client, alias: &str) -> Result<String, String> {
    let alias: OwnedRoomOrAliasId = alias
        .trim()
        .try_into()
        .map_err(|error| format!("Enter a room ID or #alias:server: {error}"))?;
    client
        .join_room_by_id_or_alias(&alias, &[])
        .await
        .map(|room| room.room_id().to_string())
        .map_err(|error| error.to_string())
}

async fn upload(
    client: &Client,
    store: &AsyncProgramStore,
    view: &ViewKey,
    path: String,
) -> Result<(), String> {
    require_active_session(store).await?;
    let room = room(client, &view.room)?;
    super::context::require_composition(&room).await?;
    // Thread attachment relations need AttachmentConfig's reply metadata; do not silently post to the main room.
    if view.thread.is_some() {
        return Err("Attachments in threads are not supported yet; switch to the room first".into());
    }
    let path = shellexpand::tilde(path.trim()).into_owned();
    let maximum = super::upload_limits::maximum(client).await.ok().flatten();
    let preparation = Arc::new(
        UPLOAD_PREPARATION
            .acquire()
            .await
            .map_err(|_| "Attachments are unavailable")?,
    );
    let ((name, mime, bytes), preparation) = tokio::task::spawn_blocking(move || {
        read_attachment(std::path::Path::new(&path), maximum).map(|value| (value, preparation))
    })
    .await
    .map_err(|error| error.to_string())??;
    let info = attachment_info(&mime, bytes.len())?;
    let thumbnail = super::video_poster::upload_thumbnail(
        client,
        &bytes,
        &name,
        &mime,
        maximum,
        preparation.clone(),
    )
    .await;
    require_active_session(store).await?;
    super::context::require_composition(&room).await?;
    room.send_queue()
        .send_attachment(
            &name,
            mime,
            bytes,
            AttachmentConfig::new().info(info).thumbnail(thumbnail),
        )
        .await
        .map_err(|error| error.to_string())?;
    Ok(())
}

fn read_attachment(
    path: &std::path::Path,
    maximum: Option<u64>,
) -> Result<(String, mime::Mime, Vec<u8>), String> {
    use std::io::Read;

    let name = path.file_name().ok_or("Choose a file")?.to_string_lossy().into_owned();
    if !std::fs::metadata(path).map_err(|error| error.to_string())?.is_file() {
        return Err("Choose a regular file to attach.".into());
    }
    let mut options = std::fs::OpenOptions::new();
    options.read(true);
    // Refuse a replaced FIFO without blocking a worker indefinitely before its metadata check.
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NONBLOCK);
    }
    let mut file = options.open(path).map_err(|error| error.to_string())?;
    let metadata = file.metadata().map_err(|error| error.to_string())?;
    if !metadata.is_file() {
        return Err("Choose a regular file to attach.".into());
    }
    super::upload_limits::check_attachment(metadata.len(), maximum)?;
    // Allocate exactly the inspected size. A growing file cannot expand the allocation beyond the
    // local cap; reject a changed length and let the user review the attachment again.
    let mut bytes = vec![0; metadata.len() as usize];
    file.read_exact(&mut bytes)
        .map_err(|_| "The attachment changed or could not be read. Try again.")?;
    let mut extra = [0];
    if file.read(&mut extra).map_err(|error| error.to_string())? != 0 {
        return Err("The attachment changed while being read. Review it and try again.".into());
    }
    Ok((name, mime_guess::from_path(path).first_or_octet_stream(), bytes))
}

fn attachment_info(
    mime: &mime::Mime,
    bytes: usize,
) -> Result<matrix_sdk::attachment::AttachmentInfo, String> {
    use matrix_sdk::attachment::{
        AttachmentInfo,
        BaseAudioInfo,
        BaseFileInfo,
        BaseImageInfo,
        BaseVideoInfo,
    };
    let size = Some(
        matrix_sdk::ruma::UInt::new(
            u64::try_from(bytes).map_err(|_| "Attachment is too large.".to_owned())?,
        )
        .ok_or("Attachment is too large.")?,
    );
    Ok(match mime.type_() {
        mime::IMAGE => AttachmentInfo::Image(BaseImageInfo { size, ..Default::default() }),
        mime::VIDEO => AttachmentInfo::Video(BaseVideoInfo { size, ..Default::default() }),
        mime::AUDIO => AttachmentInfo::Audio(BaseAudioInfo { size, ..Default::default() }),
        _ => AttachmentInfo::File(BaseFileInfo { size }),
    })
}

async fn queue_action(
    client: &Client,
    store: &AsyncProgramStore,
    settings: &ApplicationSettings,
    view: &ViewKey,
    transaction: &str,
    action: QueueAction,
) -> Result<(), String> {
    if action == QueueAction::Retry {
        require_active_session(store).await?;
    }
    if client.user_id() != Some(settings.user_id.as_ref()) {
        return Err("Reconnect this account before changing queued sends.".into());
    }
    let room = room(client, &view.room)?;
    let transaction: matrix_sdk::ruma::OwnedTransactionId = transaction.into();
    let handle = {
        let locked = store.lock().await;
        let info = locked
            .application
            .rooms
            .get(room.room_id())
            .ok_or("This queued send is no longer available.")?;
        let Some(crate::base::EchoLocation::Message(thread, _)) = info.echo_keys.get(&transaction)
        else {
            return Err("This queued send is no longer available.".into());
        };
        if thread.as_ref().map(ToString::to_string) != view.thread ||
            info.local_send.get(&transaction).is_none_or(|state| state.error.is_none())
        {
            return Err("This send is no longer paused or failed.".into());
        }
        let Some(message) =
            info.get_message(&crate::message::MessageId::Local(transaction.clone()))
        else {
            return Err("This queued send is no longer available.".into());
        };
        message
            .event
            .local_send_handle()
            .ok_or("This message has already been sent.")?
            .clone()
    };
    match action {
        QueueAction::Retry => {
            handle
                .unwedge()
                .await
                .map_err(|_| "Could not retry this send. Try again.".to_owned())?;
            // RetryEvent/SendError are ordered by the SDK. A manual cache reset here can race
            // an immediate re-failure when a restored room queue was already enabled.
            room.send_queue().set_enabled(true);
        },
        QueueAction::Cancel => {
            if !handle
                .abort()
                .await
                .map_err(|_| "Could not cancel this send. Try again.".to_owned())?
            {
                return Err("This message has already been sent.".into());
            }
            if let Some(info) = store.lock().await.application.rooms.get_mut(room.room_id()) {
                info.remove_local_echo(&transaction);
            }
            room.send_queue().set_enabled(true);
        },
    }
    Ok(())
}

async fn mark_read(
    store: &AsyncProgramStore,
    settings: &ApplicationSettings,
    observation: &ReadObservation,
) -> ReadOutcome {
    if session_expired(store).await {
        return ReadOutcome::Closed;
    }
    let target = &observation.target;
    let Ok(room_id) = target.view.room.as_str().try_into() else {
        return ReadOutcome::Stale;
    };
    let room_id: OwnedRoomId = room_id;
    let Ok(local_event) = target.local_event.as_str().try_into() else {
        return ReadOutcome::Stale;
    };
    let remote_event = match &target.remote_event {
        Some(event) => {
            match event.as_str().try_into() {
                Ok(event) => Some(event),
                Err(_) => return ReadOutcome::Stale,
            }
        },
        None => None,
    };
    let thread = match &target.view.thread {
        Some(event) => {
            let Ok(event) = event.as_str().try_into() else {
                return ReadOutcome::Stale;
            };
            ReceiptThread::Thread(event)
        },
        None => ReceiptThread::Main,
    };
    let mut locked = store.lock().await;
    let selected = locked.application.history.request.as_ref().is_some_and(|request| {
        request.view.room == room_id &&
            request.view.thread.as_ref().map(|event| event.as_str()) ==
                target.view.thread.as_deref()
    });
    let ChatStore {
        rooms,
        worker,
        open_notifications,
        focused,
        draw_curr,
        ..
    } = &mut locked.application;
    if *focused && let Some(info) = rooms.get_mut(&room_id) {
        if selected {
            let now = Instant::now();
            *draw_curr = Some(now);
            info.draw_last = Some(now);
        }
        if !info.history_is_historical {
            return match info.fully_read(
                room_id,
                thread,
                crate::base::ReadPosition {
                    local_event,
                    remote_event,
                    sequence: observation.sequence,
                },
                worker,
                settings,
                open_notifications,
            ) {
                Ok(true) => ReadOutcome::Accepted,
                Ok(false) | Err(crate::worker::ReceiptError::Obsolete) => ReadOutcome::Stale,
                Err(crate::worker::ReceiptError::Full) => ReadOutcome::Full,
                Err(crate::worker::ReceiptError::Closed) => ReadOutcome::Closed,
            };
        }
    }
    ReadOutcome::Stale
}

async fn verify(store: &AsyncProgramStore, id: &str, action: VerifyAction) -> Result<(), String> {
    require_active_session(store).await?;
    let request = store
        .lock()
        .await
        .application
        .verifications
        .get(id)
        .cloned()
        .ok_or("Verification is no longer available")?;
    match action {
        VerifyAction::Accept => {
            request
                .accept_with_methods(METHODS.into())
                .await
                .map_err(|error| error.to_string())?;
            request.start_sas().await.map_err(|error| error.to_string())?;
        },
        VerifyAction::Emoji => {
            request.start_sas().await.map_err(|error| error.to_string())?;
        },
        VerifyAction::Cancel => request.cancel().await.map_err(|error| error.to_string())?,
        VerifyAction::Confirm | VerifyAction::Mismatch => {
            let VerificationRequestState::Transitioned { verification: Verification::SasV1(sas) } =
                request.state()
            else {
                return Err("Wait until the emoji are shown on both devices".into());
            };
            if !sas.can_be_presented() {
                return Err("Wait until the emoji are shown on both devices".into());
            }
            if action == VerifyAction::Confirm {
                sas.confirm().await.map_err(|error| error.to_string())?;
            } else {
                sas.mismatch().await.map_err(|error| error.to_string())?;
            }
        },
    }
    Ok(())
}

async fn request_verification(client: &Client, store: &AsyncProgramStore) -> Result<(), String> {
    let user = client.user_id().ok_or("Sign in before verifying")?;
    request_user_verification(client, store, user.as_str()).await
}

async fn request_user_verification(
    client: &Client,
    store: &AsyncProgramStore,
    user: &str,
) -> Result<(), String> {
    require_active_session(store).await?;
    let user: &matrix_sdk::ruma::UserId = user.try_into().map_err(|_| "Invalid Matrix user ID")?;
    let identity = client
        .encryption()
        .get_user_identity(user)
        .await
        .map_err(|_| "Could not load this user's signing identity. Try again.")?
        .ok_or("No signing identity was found for this account")?;
    let request = identity
        .request_verification_with_methods(METHODS.into())
        .await
        .map_err(|_| "Could not start verification. Reconnect and try again.")?;
    store
        .lock()
        .await
        .application
        .verifications
        .insert(request.flow_id().to_owned(), request);
    Ok(())
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::tests::*;

    fn receipt_message(info: &mut crate::base::RoomInfo, id: &str, ts: u64, thread: Option<&str>) {
        use matrix_sdk::ruma::{MilliSecondsSinceUnixEpoch, UInt};

        use crate::message::{MessageKey, MessageTimeStamp};
        let event: OwnedEventId = id.try_into().unwrap();
        let thread = thread.map(|root| OwnedEventId::try_from(root).unwrap());
        let key = MessageKey {
            order: 0,
            ts: MessageTimeStamp(MilliSecondsSinceUnixEpoch(UInt::new(ts).unwrap())),
            id: event.clone().into(),
        };
        let message = mock_room1_message(
            matrix_sdk::ruma::events::room::message::RoomMessageEventContent::text_plain(id),
            TEST_USER1.clone(),
            key.clone(),
        );
        info.keys
            .insert(event, crate::base::EventLocation::Message(thread.clone(), key.clone()));
        info.get_thread_mut(thread).insert(key, message);
    }

    fn receipt_items(info: &crate::base::RoomInfo, thread: Option<&str>) -> Vec<MessageItem> {
        let settings = mock_settings();
        let thread = thread.map(|root| <&EventId>::try_from(root).unwrap());
        let mut items = Vec::new();
        if let Some(root) = thread.and_then(|root| info.get_event(root)) {
            items.push(message_item(root, info, &settings));
        }
        if let Some(messages) = info.get_thread(thread) {
            items.extend(messages.values().map(|message| message_item(message, info, &settings)));
        }
        project_read_receipts(&mut items, info, thread, &TEST_USER1);
        items
    }

    fn reader_ids<'a>(users: impl IntoIterator<Item = &'a MemberItem>) -> Vec<&'a str> {
        users.into_iter().map(|user| user.user_id.as_str()).collect()
    }

    #[test]
    fn public_receipts_move_deduplicate_scopes_exclude_self_and_sort_names() {
        let mut info = crate::base::RoomInfo::default();
        for (id, ts) in [("$early", 10), ("$middle", 20), ("$last", 30)] {
            receipt_message(&mut info, id, ts, None);
        }
        info.display_names.set(TEST_USER2.clone(), Some("Zoe".into()), true);
        info.display_names.set(TEST_USER3.clone(), Some("alex".into()), true);
        info.display_names.set(TEST_USER4.clone(), Some("Alex".into()), true);
        for (scope, user, event) in [
            (ReceiptThread::Main, TEST_USER2.clone(), "$early"),
            (ReceiptThread::Unthreaded, TEST_USER2.clone(), "$middle"),
            (ReceiptThread::Main, TEST_USER3.clone(), "$middle"),
            (ReceiptThread::Main, TEST_USER4.clone(), "$last"),
            (ReceiptThread::Main, TEST_USER1.clone(), "$last"),
        ] {
            info.set_receipt(scope, user, event.try_into().unwrap());
        }
        let items = receipt_items(&info, None);
        assert!(items[0].read_markers.is_empty());
        assert_eq!(reader_ids(&items[1].read_markers), [TEST_USER3.as_str(), TEST_USER2.as_str()]);
        assert_eq!(reader_ids(&items[2].read_markers), [TEST_USER4.as_str()]);
        assert_eq!(reader_ids(&items[0].read_by), [
            TEST_USER3.as_str(),
            TEST_USER4.as_str(),
            TEST_USER2.as_str()
        ]);
        info.set_receipt(ReceiptThread::Main, TEST_USER2.clone(), "$last".try_into().unwrap());
        let items = receipt_items(&info, None);
        assert_eq!(reader_ids(&items[1].read_markers), [TEST_USER3.as_str()]);
        assert_eq!(reader_ids(&items[2].read_markers), [TEST_USER4.as_str(), TEST_USER2.as_str()]);
        assert_eq!(items[2].read_by, items[2].read_markers);
    }

    #[test]
    fn thread_receipts_stay_scoped_but_unthreaded_covers_other_known_timelines() {
        let mut info = crate::base::RoomInfo::default();
        for (id, ts, thread) in [
            ("$root", 10, None),
            ("$reply", 20, Some("$root")),
            ("$other-root", 25, None),
            ("$other-reply", 30, Some("$other-root")),
            ("$last", 40, None),
        ] {
            receipt_message(&mut info, id, ts, thread);
        }
        for (scope, user, event) in [
            (ReceiptThread::Main, TEST_USER2.clone(), "$last"),
            (ReceiptThread::Thread("$root".try_into().unwrap()), TEST_USER3.clone(), "$reply"),
            (
                ReceiptThread::Thread("$other-root".try_into().unwrap()),
                TEST_USER4.clone(),
                "$other-reply",
            ),
            (ReceiptThread::Unthreaded, TEST_USER5.clone(), "$other-reply"),
        ] {
            info.set_receipt(scope, user, event.try_into().unwrap());
        }
        let thread = receipt_items(&info, Some("$root"));
        assert_eq!(reader_ids(&thread[1].read_markers), [TEST_USER3.as_str(), TEST_USER5.as_str()]);
        assert_eq!(thread[0].read_by, thread[1].read_by);
        let main = receipt_items(&info, None);
        assert_eq!(reader_ids(&main[1].read_markers), [TEST_USER5.as_str()]);
        assert_eq!(reader_ids(&main[2].read_markers), [TEST_USER2.as_str()]);
        assert!(
            main.iter()
                .all(|item| !reader_ids(&item.read_by).contains(&TEST_USER3.as_str()))
        );
    }

    #[test]
    fn unknown_or_mismatched_receipt_anchors_do_not_fabricate_readers() {
        let mut info = crate::base::RoomInfo::default();
        receipt_message(&mut info, "$root", 10, None);
        receipt_message(&mut info, "$reply", 20, Some("$root"));
        info.set_receipt(ReceiptThread::Main, TEST_USER2.clone(), "$unknown".try_into().unwrap());
        info.set_receipt(
            ReceiptThread::Unthreaded,
            TEST_USER3.clone(),
            "$unloaded".try_into().unwrap(),
        );
        info.set_receipt(ReceiptThread::Main, TEST_USER4.clone(), "$reply".try_into().unwrap());
        let items = receipt_items(&info, None);
        assert!(
            items
                .iter()
                .all(|item| item.read_by.is_empty() && item.read_markers.is_empty())
        );
        // A thread receipt is allowed to point at its root, even though the root is stored in main.
        info.set_receipt(
            ReceiptThread::Thread("$root".try_into().unwrap()),
            TEST_USER5.clone(),
            "$root".try_into().unwrap(),
        );
        let items = receipt_items(&info, Some("$root"));
        assert_eq!(reader_ids(&items[0].read_markers), [TEST_USER5.as_str()]);
        assert!(items[1].read_by.is_empty());
    }

    #[test]
    fn receipt_projection_uses_known_history_beyond_the_displayed_page_and_skips_pending() {
        let mut info = crate::base::RoomInfo::default();
        for (id, ts) in [("$early", 10), ("$middle", 20), ("$last", 30)] {
            receipt_message(&mut info, id, ts, None);
        }
        info.set_receipt(ReceiptThread::Main, TEST_USER2.clone(), "$last".try_into().unwrap());
        let mut items = vec![
            MessageItem { id: Some("$early".into()), ..Default::default() },
            MessageItem { pending: true, ..Default::default() },
        ];
        project_read_receipts(&mut items, &info, None, &TEST_USER1);
        assert_eq!(reader_ids(&items[0].read_by), [TEST_USER2.as_str()]);
        assert!(items[0].read_markers.is_empty());
        assert!(items[1].read_by.is_empty() && items[1].read_markers.is_empty());
    }

    #[tokio::test]
    async fn snapshots_respect_read_receipt_display_without_changing_stored_receipts() {
        let mut store = mock_store().await;
        let info = store.application.rooms.get_mut(&*TEST_ROOM1_ID).unwrap();
        info.set_receipt(ReceiptThread::Main, TEST_USER3.clone(), MSG1_EVID.clone());
        let view = Some(ViewKey { room: TEST_ROOM1_ID.to_string(), thread: None });
        store.application.settings.tunables.read_receipt_display = true;
        let visible = snapshot(&store, view.clone(), PAGE_SIZE);
        assert!(visible.messages.iter().any(|message| !message.read_markers.is_empty()));
        store.application.settings.tunables.read_receipt_display = false;
        let hidden = snapshot(&store, view, PAGE_SIZE);
        assert!(
            hidden
                .messages
                .iter()
                .all(|message| message.read_markers.is_empty() && message.read_by.is_empty())
        );
        assert_eq!(
            store.application.rooms.get(&*TEST_ROOM1_ID).unwrap().user_receipts
                [&ReceiptThread::Main][&*TEST_USER3],
            *MSG1_EVID
        );
    }

    #[test]
    fn public_reader_and_reaction_profiles_follow_the_latest_room_avatar() {
        let mut info = mock_room();
        let settings = mock_settings();
        info.set_receipt(ReceiptThread::Main, TEST_USER2.clone(), MSG1_EVID.clone());
        info.reactions.insert(
            MSG1_EVID.clone(),
            [("$reaction".try_into().unwrap(), ("👍".into(), TEST_USER2.clone(), None))]
                .into_iter()
                .collect(),
        );
        for avatar in [
            Some("mxc://example.org/first"),
            Some("mxc://example.org/changed"),
            None,
        ] {
            info.memberships.get_mut(&*TEST_USER2).unwrap().avatar_url = avatar.map(Into::into);
            let item = message_item(&mock_message1(), &info, &settings);
            assert_eq!(item.reaction_details[0].users[0].avatar_url.as_deref(), avatar);
            let items = receipt_items(&info, None);
            let reader = items
                .iter()
                .flat_map(|message| &message.read_markers)
                .find(|user| user.user_id == TEST_USER2.as_str())
                .unwrap();
            assert_eq!(reader.avatar_url.as_deref(), avatar);
        }
    }

    #[tokio::test]
    async fn connection_watch_forwards_current_state_changes_and_closed_worker() {
        use crate::worker::SyncConnectionState;
        let app = opentui::testing::TestApp::new(20, 3);
        let observed = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = observed.clone();
        app.on_message(move |_, event: &BackendEvent| {
            if let BackendEvent::ConnectionStatus(status) = event {
                seen.lock().unwrap().push(*status);
            }
        });
        let (status, receiver) = tokio::sync::watch::channel(SyncConnectionState::Connecting);
        let task = tokio::spawn(forward_connection(receiver, app.proxy().into()));
        for (next, expected) in [
            (None, ConnectionStatus::Connecting),
            (Some(SyncConnectionState::Connected), ConnectionStatus::Connected),
            (Some(SyncConnectionState::Disconnected), ConnectionStatus::Disconnected),
            (Some(SyncConnectionState::Connected), ConnectionStatus::Connected),
        ] {
            let length = observed.lock().unwrap().len();
            if let Some(next) = next {
                status.send_replace(next);
            }
            tokio::time::timeout(Duration::from_secs(1), async {
                loop {
                    app.advance(Duration::ZERO);
                    if observed.lock().unwrap().len() > length {
                        break;
                    }
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            assert_eq!(observed.lock().unwrap().last(), Some(&expected));
        }
        drop(status);
        task.await.unwrap();
        app.advance(Duration::ZERO);
        assert_eq!(observed.lock().unwrap().last(), Some(&ConnectionStatus::Disconnected));
    }

    #[tokio::test]
    async fn unsupported_fallback_actions_are_revalidated_before_network_mutation() {
        let fixture = reaction_fixture(false).await;
        let event = serde_json::json!({"type":"m.room.message","event_id":"$unsupported","room_id":TEST_ROOM1_ID.as_str(),"sender":fixture.settings.user_id,"origin_server_ts":1,"content":{"msgtype":"com.example.unsupported","body":"Readable fallback"}});
        fixture
            .store
            .lock()
            .await
            .application
            .get_room_info(TEST_ROOM1_ID.clone())
            .insert_message(serde_json::from_value(event).unwrap(), &fixture.settings);
        let view = ViewKey { room: TEST_ROOM1_ID.to_string(), thread: None };
        assert!(
            react(
                &fixture.client,
                &fixture.store,
                &fixture.settings,
                &view,
                "$unsupported".into(),
                "👍".into()
            )
            .await
            .unwrap_err()
            .contains("does not support reactions")
        );
        assert!(
            toggle_reaction(
                &fixture.client,
                &fixture.store,
                &fixture.settings,
                &view,
                "$unsupported",
                "👍"
            )
            .await
            .unwrap_err()
            .contains("does not support reactions")
        );
        assert!(
            send(
                &fixture.client,
                &fixture.store,
                &fixture.settings,
                &view,
                "Reply".into(),
                Some("$unsupported".into()),
                None
            )
            .await
            .unwrap_err()
            .contains("does not support replies")
        );
        assert!(
            !fixture
                .requests
                .lock()
                .unwrap()
                .iter()
                .any(|(path, _)| path.contains("/send/")),
            "stale unsupported actions must not enter the server send path"
        );
    }

    #[test]
    fn transaction_identity_uses_own_ack_evidence_and_rejects_other_sender_spoof() {
        let settings = mock_settings();
        let mut own = mock_message1();
        own.sender = settings.user_id.clone();
        let mut info = crate::base::RoomInfo::default();
        let event = own.event.event_id().unwrap().to_owned();
        info.echo_keys
            .insert("local-ack".into(), crate::base::EchoLocation::Replaced(event.clone()));
        assert_eq!(message_transaction_id(&own, &info, &settings).as_deref(), Some("local-ack"));
        let mut other = mock_message2();
        other.sender = TEST_USER2.clone();
        if let MessageEvent::Original(original, _) = &mut other.event {
            original.unsigned.transaction_id = Some("local-ack".into());
        }
        assert!(message_transaction_id(&other, &info, &settings).is_none());
    }

    #[test]
    fn reaction_details_deduplicate_users_and_keep_names_ids_and_ownership() {
        let mut info = mock_room();
        let mut settings = mock_settings();
        settings.user_id = TEST_USER1.clone();
        info.display_names.set(TEST_USER1.clone(), Some("Zoe".into()), true);
        info.display_names.set(TEST_USER3.clone(), Some("Alex".into()), true);
        info.reactions.insert(
            MSG1_EVID.clone(),
            [
                ("$own-a".try_into().unwrap(), ("🎉".into(), TEST_USER1.clone(), None)),
                ("$own-duplicate".try_into().unwrap(), ("🎉".into(), TEST_USER1.clone(), None)),
                ("$other".try_into().unwrap(), ("🎉".into(), TEST_USER2.clone(), None)),
                ("$heart".try_into().unwrap(), ("❤️".into(), TEST_USER3.clone(), None)),
            ]
            .into_iter()
            .collect(),
        );
        let item = message_item(&mock_message1(), &info, &settings);
        let party = item.reaction_details.iter().find(|item| item.emoji == "🎉").unwrap();
        assert_eq!(party.count, 2);
        assert!(party.own);
        assert_eq!(party.users, [
            MemberItem {
                user_id: TEST_USER2.to_string(),
                display_name: "User 2".into(),
                avatar_url: None
            },
            MemberItem {
                user_id: TEST_USER1.to_string(),
                display_name: "Zoe".into(),
                avatar_url: None
            },
        ]);
        let heart = item.reaction_details.iter().find(|item| item.emoji == "❤️").unwrap();
        assert!(!heart.own);
        assert_eq!(heart.users[0].display_name, "Alex");
        assert_eq!(heart.users[0].user_id, TEST_USER3.as_str());
        assert_eq!(item.reactions.iter().find(|(emoji, _)| emoji == "🎉").unwrap().1, 2);
    }

    #[test]
    fn a_message_id_can_never_be_selected_as_a_reaction_redaction_target() {
        let mut info = mock_room();
        info.reactions.insert(
            MSG1_EVID.clone(),
            [
                (MSG1_EVID.clone(), ("🎉".into(), TEST_USER1.clone(), None)),
                ("$own-valid".try_into().unwrap(), ("🎉".into(), TEST_USER1.clone(), None)),
                ("$other-user".try_into().unwrap(), ("🎉".into(), TEST_USER2.clone(), None)),
            ]
            .into_iter()
            .collect(),
        );
        assert_eq!(own_reaction_ids(&info, &MSG1_EVID, "🎉", &TEST_USER1), [
            OwnedEventId::try_from("$own-valid").unwrap()
        ]);
    }

    pub(crate) struct ReactionFixture {
        pub(crate) client: Client,
        pub(crate) store: AsyncProgramStore,
        pub(crate) settings: ApplicationSettings,
        pub(crate) requests: Arc<std::sync::Mutex<Vec<(String, serde_json::Value)>>>,
        server: JoinHandle<()>,
    }

    impl Drop for ReactionFixture {
        fn drop(&mut self) {
            self.server.abort();
        }
    }

    pub(crate) async fn reaction_fixture(reject_redactions: bool) -> ReactionFixture {
        reaction_fixture_options(reject_redactions, false, false).await
    }

    async fn reaction_fixture_options(
        reject_redactions: bool,
        accept_media: bool,
        encrypted_room: bool,
    ) -> ReactionFixture {
        reaction_fixture_extended(reject_redactions, accept_media, encrypted_room, None).await
    }

    pub(super) async fn reaction_fixture_with_event_gate(gate: Arc<Semaphore>) -> ReactionFixture {
        reaction_fixture_extended(false, false, false, Some(gate)).await
    }

    async fn reaction_fixture_extended(
        reject_redactions: bool,
        accept_media: bool,
        encrypted_room: bool,
        event_gate: Option<Arc<Semaphore>>,
    ) -> ReactionFixture {
        use matrix_sdk::authentication::matrix::MatrixSession;
        use matrix_sdk::config::{RequestConfig, SyncSettings};
        use matrix_sdk::ruma::api::MatrixVersion;
        use matrix_sdk::{SessionMeta, SessionTokens};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(std::sync::Mutex::new(Vec::new()));
        let recorded = requests.clone();
        let room_id = TEST_ROOM1_ID.to_string();
        let own = TEST_USER1.to_string();
        let server = tokio::spawn(async move {
            let mut sent = 0;
            let mut media_sent = 0;
            'connections: while let Ok((mut stream, _)) = listener.accept().await {
                let mut request = Vec::new();
                let mut buffer = [0_u8; 4096];
                let (header_end, length) = loop {
                    let count = stream.read(&mut buffer).await.unwrap_or_default();
                    if count == 0 {
                        continue 'connections;
                    }
                    request.extend_from_slice(&buffer[..count]);
                    if let Some(end) = request.windows(4).position(|part| part == b"\r\n\r\n") {
                        let headers = String::from_utf8_lossy(&request[..end]);
                        let length = headers
                            .lines()
                            .find_map(|line| {
                                line.to_ascii_lowercase()
                                    .strip_prefix("content-length:")
                                    .map(|length| length.trim().parse::<usize>().unwrap())
                            })
                            .unwrap_or(0);
                        break (end + 4, length);
                    }
                };
                let body_started = tokio::time::Instant::now();
                while request.len() < header_end + length {
                    let count = stream.read(&mut buffer).await.unwrap_or_default();
                    if count == 0 {
                        break;
                    }
                    request.extend_from_slice(&buffer[..count]);
                    if length >= 1024 * 1024 {
                        // Pace cumulative bytes rather than adding a short sleep for every
                        // socket read. Windows can round each sleep to a full timer tick.
                        let received = request.len().saturating_sub(header_end);
                        let elapsed =
                            Duration::from_secs_f64(received as f64 / (2 * 1024 * 1024) as f64);
                        tokio::time::sleep_until(body_started + elapsed).await;
                    }
                }
                let first = String::from_utf8_lossy(&request[..header_end])
                    .lines()
                    .next()
                    .unwrap()
                    .to_owned();
                let body = if accept_media &&
                    first.starts_with("POST ") &&
                    first.contains("/media/") &&
                    first.contains("/upload")
                {
                    let headers = String::from_utf8_lossy(&request[..header_end]);
                    let content_type = headers.lines().find_map(|line| {
                        let (name, value) = line.split_once(':')?;
                        name.eq_ignore_ascii_case("content-type").then(|| value.trim().to_owned())
                    });
                    serde_json::json!({"data":&request[header_end..],"content_type":content_type,"authenticated":headers.to_ascii_lowercase().contains("authorization: bearer synthetic-token")})
                } else {
                    serde_json::from_slice(&request[header_end..])
                        .unwrap_or(serde_json::Value::Null)
                };
                recorded.lock().unwrap().push((first.clone(), body));
                let (status, body) = if first.contains("/sync?") {
                    let mut joined = serde_json::Map::new();
                    let mut state = vec![
                        serde_json::json!({"type":"m.room.create","state_key":"","sender":own,"event_id":"$create","origin_server_ts":1,"content":{"creator":own,"room_version":"10"}}),
                        serde_json::json!({"type":"m.room.member","state_key":own,"sender":own,"event_id":"$self","origin_server_ts":2,"content":{"membership":"join"}}),
                    ];
                    if encrypted_room {
                        state.push(serde_json::json!({"type":"m.room.encryption","state_key":"","sender":own,"event_id":"$encryption","origin_server_ts":3,"content":{"algorithm":"m.megolm.v1.aes-sha2"}}));
                    }
                    joined.insert(
                        room_id.clone(),
                        serde_json::json!({
                            "state":{"events":state},"timeline":{"events":[],"limited":false}
                        }),
                    );
                    (
                        "200 OK",
                        serde_json::json!({"next_batch":"reaction-batch","rooms":{"join":joined}})
                            .to_string(),
                    )
                } else if first.contains("/event/") && first.contains("evicted-") {
                    let encoded =
                        first.split("/event/").nth(1).unwrap().split_whitespace().next().unwrap();
                    let id = percent_encoding::percent_decode_str(encoded).decode_utf8_lossy();
                    if id == "$evicted-held" &&
                        let Some(gate) = &event_gate
                    {
                        gate.acquire().await.unwrap().forget();
                    }
                    let sender = if id == "$evicted-own" {
                        own.as_str()
                    } else {
                        "@other:example.org"
                    };
                    let returned = if id == "$evicted-wrong-id" {
                        "$different-target"
                    } else {
                        id.as_ref()
                    };
                    let mut event = serde_json::json!({"type":"m.room.message","event_id":returned,
                        "room_id":room_id,"sender":sender,"origin_server_ts":1,
                        "content":{"msgtype":"m.text","body":"SDK target outside the UI window"}});
                    if id == "$evicted-redacted" {
                        event["content"] = serde_json::json!({});
                        event["unsigned"]["redacted_because"] = serde_json::json!({"type":"m.room.redaction","event_id":"$redact-target","sender":own,"origin_server_ts":2,"redacts":id,"content":{}});
                    }
                    ("200 OK", event.to_string())
                } else if first.starts_with("PUT ") && first.contains("/send/m.reaction/") {
                    sent += 1;
                    (
                        "200 OK",
                        serde_json::json!({"event_id":format!("$own-added-{sent}")}).to_string(),
                    )
                } else if first.starts_with("PUT ") && first.contains("/send/m.room.message/") {
                    ("200 OK", r#"{"event_id":"$queued-sent"}"#.into())
                } else if first.contains("/media/config ") {
                    ("200 OK", r#"{"m.upload.size":25165824}"#.into())
                } else if first.starts_with("POST ") &&
                    first.contains("/media/") &&
                    first.contains("/upload")
                {
                    if accept_media {
                        media_sent += 1;
                        ("200 OK",serde_json::json!({"content_uri":format!("mxc://example.org/upload-{media_sent}")}).to_string())
                    } else if length >= 1024 * 1024 {
                        // Keep the response pending after consuming the body, so the SDK reports
                        // complete transmitted bytes before the media server acknowledges them.
                        tokio::time::sleep(Duration::from_millis(250)).await;
                        (
                            "200 OK",
                            r#"{"content_uri":"mxc://example.org/uploaded-progress"}"#.into(),
                        )
                    } else {
                        ("429 Too Many Requests", r#"{"errcode":"M_LIMIT_EXCEEDED","error":"fixture retryable upload failure","retry_after_ms":0}"#.into())
                    }
                } else if first.starts_with("PUT ") && first.contains("/redact/") {
                    if reject_redactions {
                        (
                            "403 Forbidden",
                            r#"{"errcode":"M_FORBIDDEN","error":"fixture denied"}"#.into(),
                        )
                    } else {
                        ("200 OK", r#"{"event_id":"$redaction"}"#.into())
                    }
                } else if first.contains("/keys/upload") {
                    ("200 OK", r#"{"one_time_key_counts":{}}"#.into())
                } else if first.contains("/keys/query") {
                    ("200 OK", r#"{"device_keys":{},"failures":{}}"#.into())
                } else {
                    (
                        "404 Not Found",
                        r#"{"errcode":"M_NOT_FOUND","error":"fixture endpoint"}"#.into(),
                    )
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes()).await;
            }
        });
        let client = Client::builder()
            .homeserver_url(address)
            .server_versions([MatrixVersion::V1_11])
            .request_config(RequestConfig::new().retry_limit(0).timeout(Duration::from_secs(2)))
            .build()
            .await
            .unwrap();
        client
            .restore_session(MatrixSession {
                meta: SessionMeta {
                    user_id: TEST_USER1.clone(),
                    device_id: "REACTION_TEST".into(),
                },
                tokens: SessionTokens {
                    access_token: "synthetic-token".into(),
                    refresh_token: None,
                },
            })
            .await
            .unwrap();
        client
            .sync_once(SyncSettings::default().timeout(Duration::ZERO))
            .await
            .unwrap();
        let mut settings = mock_settings();
        settings.user_id = TEST_USER1.clone();
        let mut program = mock_store().await;
        program.application.worker.client = client.clone();
        program.application.settings = settings.clone();
        ReactionFixture {
            client,
            store: Arc::new(crate::store::StateStore::new(program)),
            settings,
            requests,
            server,
        }
    }

    #[tokio::test]
    async fn media_edits_are_rejected_before_queueing_without_changing_the_original() {
        use matrix_sdk::ruma::events::AnyMessageLikeEventContent;
        use matrix_sdk::ruma::events::room::message::RoomMessageEvent;
        use matrix_sdk::send_queue::LocalEchoContent;
        let fixture = reaction_fixture(false).await;
        let room = fixture.client.get_room(&TEST_ROOM1_ID).unwrap();
        room.send_queue().set_enabled(false);
        let view = ViewKey { room: TEST_ROOM1_ID.to_string(), thread: None };
        let contents = [
            serde_json::json!({"msgtype":"m.image","body":"photo.png","url":"mxc://example.org/photo"}),
            serde_json::json!({"msgtype":"m.video","body":"clip.mov","url":"mxc://example.org/clip"}),
            serde_json::json!({"msgtype":"dm.filament.gallery","body":"Photos","itemtypes":[
                {"itemtype":"m.image","body":"first.png","url":"mxc://example.org/first"},
                {"itemtype":"m.image","body":"second.png","url":"mxc://example.org/second"}
            ]}),
            serde_json::json!({"msgtype":"m.file","body":"notes.txt","url":"mxc://example.org/notes"}),
            serde_json::json!({"msgtype":"m.audio","body":"sound.ogg","url":"mxc://example.org/sound"}),
            serde_json::json!({"msgtype":"org.example.custom","body":"Unsupported event"}),
        ];
        for (index, content) in contents.into_iter().enumerate() {
            let id: OwnedEventId = format!("$edit-media-{index}").try_into().unwrap();
            let event: RoomMessageEvent = serde_json::from_value(serde_json::json!({
                "type":"m.room.message","room_id":TEST_ROOM1_ID.as_str(),"event_id":id,
                "sender":TEST_USER1.as_str(),"origin_server_ts":1700000000000u64+index as u64,"content":content
            })).unwrap();
            let before = {
                let mut store = fixture.store.lock().await;
                let info = store.application.rooms.entry(TEST_ROOM1_ID.clone()).or_default();
                info.insert_message(event, &fixture.settings);
                let projected = message_item(info.get_event(&id).unwrap(), info, &fixture.settings);
                assert!(projected.own);
                assert!(!projected.can_edit);
                projected
            };
            let error = send(
                &fixture.client,
                &fixture.store,
                &fixture.settings,
                &view,
                "A replacement caption".into(),
                None,
                Some(id.to_string()),
            )
            .await
            .unwrap_err();
            assert!(error.contains("Only text messages can be edited"), "{error}");
            let store = fixture.store.lock().await;
            let info = &store.application.rooms[&*TEST_ROOM1_ID];
            assert_eq!(
                message_item(info.get_event(&id).unwrap(), info, &fixture.settings),
                before,
                "failed edit must preserve the complete media source, gallery children and caption"
            );
        }
        // A stale composer action must also respect a newer media replacement,
        // even when the original event started as editable text.
        let changed_id: OwnedEventId = "$text-changed-to-gallery".try_into().unwrap();
        {
            let mut store = fixture.store.lock().await;
            let info = store.application.rooms.get_mut(&*TEST_ROOM1_ID).unwrap();
            for event in [
                serde_json::json!({
                    "type":"m.room.message","room_id":TEST_ROOM1_ID.as_str(),"event_id":changed_id,
                    "sender":TEST_USER1.as_str(),"origin_server_ts":1,
                    "content":{"msgtype":"m.text","body":"Originally text"}
                }),
                serde_json::json!({
                    "type":"m.room.message","room_id":TEST_ROOM1_ID.as_str(),"event_id":"$media-replacement",
                    "sender":TEST_USER1.as_str(),"origin_server_ts":2,
                    "content":{"msgtype":"m.text","body":"* Photos",
                        "m.relates_to":{"rel_type":"m.replace","event_id":changed_id},
                        "m.new_content":{"msgtype":"dm.filament.gallery","body":"Photos","itemtypes":[
                            {"itemtype":"m.image","body":"photo.png","url":"mxc://example.org/kept"}
                        ]}}
                }),
            ] {
                info.insert_message(serde_json::from_value(event).unwrap(), &fixture.settings);
            }
            assert!(
                !message_item(info.get_event(&changed_id).unwrap(), info, &fixture.settings)
                    .can_edit
            );
        }
        let error = send(
            &fixture.client,
            &fixture.store,
            &fixture.settings,
            &view,
            "Stale text edit".into(),
            None,
            Some(changed_id.to_string()),
        )
        .await
        .unwrap_err();
        assert!(error.contains("Only text messages can be edited"));
        assert!(
            fixture
                .client
                .send_queue()
                .local_echoes()
                .await
                .unwrap()
                .values()
                .all(Vec::is_empty),
            "unsupported edits must not enter the queue"
        );
        assert!(
            !fixture
                .requests
                .lock()
                .unwrap()
                .iter()
                .any(|(request, _)| request.contains("/send/"))
        );
        // The same guard must still admit an ordinary text edit.
        send(
            &fixture.client,
            &fixture.store,
            &fixture.settings,
            &view,
            "Safe text edit".into(),
            None,
            Some("$evicted-own".into()),
        )
        .await
        .unwrap();
        let echoes = fixture.client.send_queue().local_echoes().await.unwrap();
        assert_eq!(echoes[&*TEST_ROOM1_ID].len(), 1);
        let LocalEchoContent::Event { serialized_event, .. } = &echoes[&*TEST_ROOM1_ID][0].content
        else {
            panic!("expected text edit");
        };
        let AnyMessageLikeEventContent::RoomMessage(content) =
            serialized_event.deserialize().unwrap()
        else {
            panic!("expected room message");
        };
        let content = serde_json::to_value(content).unwrap();
        assert_eq!(content["m.new_content"]["msgtype"], "m.text");
        assert_eq!(content["m.relates_to"]["event_id"], "$evicted-own");
    }

    #[tokio::test]
    async fn evicted_draft_targets_load_through_the_sdk_without_weakening_relation_validation() {
        use matrix_sdk::ruma::events::AnyMessageLikeEventContent;
        use matrix_sdk::send_queue::LocalEchoContent;
        let fixture = reaction_fixture(false).await;
        let room = fixture.client.get_room(&TEST_ROOM1_ID).unwrap();
        room.send_queue().set_enabled(false);
        fixture.store.lock().await.application.rooms.clear();
        let view = ViewKey { room: TEST_ROOM1_ID.to_string(), thread: None };
        send(
            &fixture.client,
            &fixture.store,
            &fixture.settings,
            &view,
            "A reply after eviction".into(),
            Some("$evicted-other".into()),
            None,
        )
        .await
        .unwrap();
        send(
            &fixture.client,
            &fixture.store,
            &fixture.settings,
            &view,
            "An edit after eviction".into(),
            None,
            Some("$evicted-own".into()),
        )
        .await
        .unwrap();
        let thread = ViewKey {
            thread: Some("$evicted-root".into()),
            ..view.clone()
        };
        send(
            &fixture.client,
            &fixture.store,
            &fixture.settings,
            &thread,
            "A thread message after eviction".into(),
            None,
            None,
        )
        .await
        .unwrap();
        for (reply, edit, expected) in [
            (None, Some("$evicted-other"), "only edit your own"),
            (Some("$evicted-redacted"), None, "no longer available"),
            (Some("$evicted-wrong-id"), None, "no longer available"),
        ] {
            let error = send(
                &fixture.client,
                &fixture.store,
                &fixture.settings,
                &view,
                "Must not queue".into(),
                reply.map(str::to_owned),
                edit.map(str::to_owned),
            )
            .await
            .unwrap_err();
            assert!(error.contains(expected), "{error}");
        }
        let error = send(
            &fixture.client,
            &fixture.store,
            &fixture.settings,
            &thread,
            "Wrong thread target".into(),
            Some("$evicted-other".into()),
            None,
        )
        .await
        .unwrap_err();
        assert!(error.contains("does not belong"));
        let echoes = fixture.client.send_queue().local_echoes().await.unwrap();
        let events: Vec<_> = echoes[&*TEST_ROOM1_ID]
            .iter()
            .map(|echo| {
                let LocalEchoContent::Event { serialized_event, .. } = &echo.content else {
                    panic!("expected message echo")
                };
                let AnyMessageLikeEventContent::RoomMessage(content) =
                    serialized_event.deserialize().unwrap()
                else {
                    panic!("expected message content")
                };
                serde_json::to_value(content).unwrap()
            })
            .collect();
        assert_eq!(events.len(), 3, "invalid targets must never enter the send queue");
        assert_eq!(events[0]["m.relates_to"]["m.in_reply_to"]["event_id"], "$evicted-other");
        assert_eq!(events[1]["m.relates_to"]["rel_type"], "m.replace");
        assert_eq!(events[1]["m.relates_to"]["event_id"], "$evicted-own");
        assert_eq!(events[2]["m.relates_to"]["rel_type"], "m.thread");
        assert_eq!(events[2]["m.relates_to"]["event_id"], "$evicted-root");
        assert!(
            fixture.store.lock().await.application.rooms.is_empty(),
            "relation fallback must not rehydrate an unbounded domain room"
        );
        assert!(
            fixture
                .requests
                .lock()
                .unwrap()
                .iter()
                .filter(|(request, _)| request.contains("/event/"))
                .count() >=
                3,
            "explicit targets must use the actual SDK event loading route"
        );
    }

    fn redacted_ids(requests: &[(String, serde_json::Value)]) -> Vec<String> {
        requests
            .iter()
            .filter_map(|(line, _)| {
                let path = line.split_whitespace().nth(1)?;
                let target = path.split("/redact/").nth(1)?.split('/').next()?;
                Some(
                    percent_encoding::percent_decode_str(target)
                        .decode_utf8_lossy()
                        .into_owned(),
                )
            })
            .collect()
    }

    async fn failed_queue_fixture(
        media: bool,
    ) -> (ReactionFixture, matrix_sdk::ruma::OwnedTransactionId) {
        use matrix_sdk::ruma::events::room::message::RoomMessageEventContent;
        use matrix_sdk_base::store::QueueWedgeError;
        let fixture = reaction_fixture(false).await;
        let room = fixture.client.get_room(&TEST_ROOM1_ID).unwrap();
        let queue = room.send_queue();
        queue.set_enabled(false);
        if media {
            queue
                .send_attachment(
                    "fixture.mov",
                    "video/quicktime".parse().unwrap(),
                    b"fixture-video".to_vec(),
                    AttachmentConfig::new(),
                )
                .await
                .unwrap();
        } else {
            queue
                .send(RoomMessageEventContent::text_plain("isolated queued message").into())
                .await
                .unwrap();
        }
        let requests = fixture
            .client
            .state_store()
            .load_send_queue_requests(&TEST_ROOM1_ID)
            .await
            .unwrap();
        assert_eq!(requests.len(), 1);
        fixture.client.state_store().update_send_queue_request_status(
            &TEST_ROOM1_ID, &requests[0].transaction_id,
            Some(QueueWedgeError::GenericApiError { msg: "The provided media is too large to upload. Maximum upload length is 25165824 bytes, tried to upload 40473229 bytes".into() }),
        ).await.unwrap();
        crate::worker::restore_sendqueue_echoes(&fixture.client, &fixture.store).await;
        let transaction = fixture
            .store
            .lock()
            .await
            .application
            .rooms
            .get(&*TEST_ROOM1_ID)
            .unwrap()
            .local_send
            .keys()
            .next()
            .unwrap()
            .clone();
        (fixture, transaction)
    }

    async fn send_text_past_parked_uploads(fixture: &ReactionFixture) {
        use matrix_sdk::ruma::events::room::message::RoomMessageEventContent;
        use matrix_sdk::send_queue::RoomSendQueueUpdate;
        let mut updates = fixture.client.send_queue().subscribe();
        let room = fixture.client.get_room(&TEST_ROOM1_ID).unwrap();
        room.send_queue().set_enabled(true);
        room.send_queue()
            .send(RoomMessageEventContent::text_plain("message after failed upload").into())
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if matches!(
                    updates.recv().await.unwrap().update,
                    RoomSendQueueUpdate::SentEvent { .. }
                ) {
                    break;
                }
            }
        })
        .await
        .expect("a parked upload must not prevent the following text from sending");
    }

    fn text_send_count(fixture: &ReactionFixture) -> usize {
        fixture
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(request, _)| {
                request.starts_with("PUT ") && request.contains("/send/m.room.message/")
            })
            .count()
    }

    #[tokio::test]
    async fn a_retained_oversized_upload_does_not_block_the_following_text_or_lose_retry_dependencies()
     {
        let (fixture, transaction) = failed_queue_fixture(true).await;
        let before = fixture
            .client
            .state_store()
            .load_send_queue_requests(&TEST_ROOM1_ID)
            .await
            .unwrap();
        let dependents = fixture
            .client
            .state_store()
            .load_dependent_queued_requests(&TEST_ROOM1_ID)
            .await
            .unwrap();
        send_text_past_parked_uploads(&fixture).await;
        let after = fixture
            .client
            .state_store()
            .load_send_queue_requests(&TEST_ROOM1_ID)
            .await
            .unwrap();
        let after_dependents = fixture
            .client
            .state_store()
            .load_dependent_queued_requests(&TEST_ROOM1_ID)
            .await
            .unwrap();
        assert_eq!(text_send_count(&fixture), 1);
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].transaction_id, before[0].transaction_id);
        assert!(after[0].error.is_some());
        assert_eq!(after_dependents.len(), dependents.len());
        assert_eq!(after_dependents[0].own_transaction_id, dependents[0].own_transaction_id);
        let echoes = fixture.client.send_queue().local_echoes().await.unwrap();
        assert!(
            echoes[&*TEST_ROOM1_ID]
                .iter()
                .any(|echo| echo.transaction_id == transaction)
        );
        if let matrix_sdk_base::store::QueuedRequestKind::MediaUpload { cache_key, .. } =
            &after[0].kind
        {
            assert_eq!(
                fixture
                    .client
                    .media_store()
                    .lock()
                    .await
                    .unwrap()
                    .get_media_content(cache_key)
                    .await
                    .unwrap(),
                Some(b"fixture-video".to_vec())
            );
        } else {
            panic!("the failed original upload must remain an upload request");
        }
    }

    #[tokio::test]
    async fn several_independent_terminal_upload_failures_are_retained_while_later_text_sends() {
        use matrix_sdk_base::store::QueueWedgeError;
        let (fixture, _) = failed_queue_fixture(true).await;
        let room = fixture.client.get_room(&TEST_ROOM1_ID).unwrap();
        for (name, reason) in [
            ("missing.mov", QueueWedgeError::MissingMediaContent),
            ("invalid.mov", QueueWedgeError::InvalidMimeType {
                mime_type: "fixture-invalid".into(),
            }),
        ] {
            room.send_queue()
                .send_attachment(
                    name,
                    "video/quicktime".parse().unwrap(),
                    b"fixture-video".to_vec(),
                    AttachmentConfig::new(),
                )
                .await
                .unwrap();
            let requests = fixture
                .client
                .state_store()
                .load_send_queue_requests(&TEST_ROOM1_ID)
                .await
                .unwrap();
            let latest = requests.last().unwrap();
            fixture
                .client
                .state_store()
                .update_send_queue_request_status(
                    &TEST_ROOM1_ID,
                    &latest.transaction_id,
                    Some(reason),
                )
                .await
                .unwrap();
        }
        let before = fixture
            .client
            .state_store()
            .load_send_queue_requests(&TEST_ROOM1_ID)
            .await
            .unwrap();
        let before_ids: Vec<_> =
            before.iter().map(|request| request.transaction_id.clone()).collect();
        send_text_past_parked_uploads(&fixture).await;
        let after = fixture
            .client
            .state_store()
            .load_send_queue_requests(&TEST_ROOM1_ID)
            .await
            .unwrap();
        assert_eq!(
            after
                .iter()
                .map(|request| request.transaction_id.clone())
                .collect::<Vec<_>>(),
            before_ids
        );
        assert_eq!(after.len(), 3);
        assert!(after.iter().all(|request| request.error.is_some()));
        assert_eq!(
            fixture
                .client
                .state_store()
                .load_dependent_queued_requests(&TEST_ROOM1_ID)
                .await
                .unwrap()
                .len(),
            3
        );
        assert_eq!(text_send_count(&fixture), 1);
    }

    #[tokio::test]
    async fn an_ordinary_event_wedge_still_blocks_following_events_even_with_an_upload_error_message()
     {
        use matrix_sdk::ruma::events::room::message::RoomMessageEventContent;
        let (fixture, _) = failed_queue_fixture(false).await;
        let room = fixture.client.get_room(&TEST_ROOM1_ID).unwrap();
        room.send_queue().set_enabled(true);
        room.send_queue()
            .send(RoomMessageEventContent::text_plain("must stay behind failed event").into())
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(250)).await;
        let queued = fixture
            .client
            .state_store()
            .load_send_queue_requests(&TEST_ROOM1_ID)
            .await
            .unwrap();
        assert_eq!(queued.len(), 2);
        assert!(queued[0].error.is_some() && queued[1].error.is_none());
        assert_eq!(text_send_count(&fixture), 0);
    }

    #[tokio::test]
    async fn trust_and_unrecognized_generic_upload_errors_remain_ordering_barriers() {
        use matrix_sdk::ruma::events::room::message::RoomMessageEventContent;
        use matrix_sdk_base::store::QueueWedgeError;
        let (fixture, _) = failed_queue_fixture(true).await;
        let room = fixture.client.get_room(&TEST_ROOM1_ID).unwrap();
        let upload_id = fixture
            .client
            .state_store()
            .load_send_queue_requests(&TEST_ROOM1_ID)
            .await
            .unwrap()[0]
            .transaction_id
            .clone();
        fixture
            .client
            .state_store()
            .update_send_queue_request_status(
                &TEST_ROOM1_ID,
                &upload_id,
                Some(QueueWedgeError::CrossVerificationRequired),
            )
            .await
            .unwrap();
        room.send_queue().set_enabled(true);
        room.send_queue()
            .send(RoomMessageEventContent::text_plain("must wait for verification").into())
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert_eq!(text_send_count(&fixture), 0);
        fixture
            .client
            .state_store()
            .update_send_queue_request_status(
                &TEST_ROOM1_ID,
                &upload_id,
                Some(QueueWedgeError::GenericApiError {
                    msg: "authentication or encryption state is unknown".into(),
                }),
            )
            .await
            .unwrap();
        room.send_queue().set_enabled(true);
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert_eq!(text_send_count(&fixture), 0);
        assert_eq!(
            fixture
                .client
                .state_store()
                .load_send_queue_requests(&TEST_ROOM1_ID)
                .await
                .unwrap()
                .len(),
            2
        );
    }

    #[tokio::test]
    async fn a_real_recoverable_upload_failure_keeps_the_room_paused_for_later_text() {
        use matrix_sdk::ruma::events::room::message::RoomMessageEventContent;
        use matrix_sdk::send_queue::RoomSendQueueUpdate;
        let fixture = reaction_fixture(false).await;
        let room = fixture.client.get_room(&TEST_ROOM1_ID).unwrap();
        let mut updates = fixture.client.send_queue().subscribe();
        room.send_queue()
            .send_attachment(
                "rate-limited.mov",
                "video/quicktime".parse().unwrap(),
                b"fixture-video".to_vec(),
                AttachmentConfig::new(),
            )
            .await
            .unwrap();
        let recoverable = tokio::time::timeout(Duration::from_secs(15), async {
            loop {
                if let RoomSendQueueUpdate::SendError { is_recoverable, .. } =
                    updates.recv().await.unwrap().update
                {
                    break is_recoverable;
                }
            }
        })
        .await
        .expect("fixture rate-limit replies should exhaust the SDK's short retry policy");
        assert!(recoverable);
        assert!(!room.send_queue().is_enabled());
        room.send_queue()
            .send(RoomMessageEventContent::text_plain("wait for network recovery").into())
            .await
            .unwrap();
        tokio::time::sleep(Duration::from_millis(250)).await;
        assert!(!room.send_queue().is_enabled());
        assert_eq!(text_send_count(&fixture), 0);
        assert_eq!(
            fixture
                .client
                .state_store()
                .load_send_queue_requests(&TEST_ROOM1_ID)
                .await
                .unwrap()
                .len(),
            2
        );
    }

    #[tokio::test]
    async fn real_slow_upload_reports_zero_partial_waiting_media_accepted_and_final_event_delivery()
    {
        use matrix_sdk::send_queue::RoomSendQueueUpdate;
        let fixture = reaction_fixture(false).await;
        fixture.client.send_queue().enable_upload_progress(true);
        let room = fixture.client.get_room(&TEST_ROOM1_ID).unwrap();
        let mut updates = fixture.client.send_queue().subscribe();
        room.send_queue()
            .send_attachment(
                "slow-fixture.mov",
                "video/quicktime".parse().unwrap(),
                vec![0; 8 * 1024 * 1024],
                AttachmentConfig::new(),
            )
            .await
            .unwrap();
        let mut points = Vec::new();
        tokio::time::timeout(Duration::from_secs(20), async {
            loop {
                let update = updates.recv().await.unwrap().update;
                let done = matches!(&update, RoomSendQueueUpdate::SentEvent { .. });
                let transaction = match &update {
                    RoomSendQueueUpdate::MediaUpload { related_to, .. } => Some(related_to.clone()),
                    _ => None,
                };
                let mut locked = fixture.store.lock().await;
                let info = locked.application.rooms.get_mut(&*TEST_ROOM1_ID).unwrap();
                crate::worker::apply_sendqueue_update(&TEST_USER1, info, update);
                if let Some(transaction) = transaction {
                    let message = info
                        .get_message(&crate::message::MessageId::Local(transaction))
                        .expect("progress cannot precede its local echo");
                    let item = message_item(message, info, &fixture.settings);
                    assert!(
                        item.pending && item.id.is_none(),
                        "uploaded media is not a sent room event"
                    );
                    points.push(
                        item.send_queue
                            .unwrap()
                            .upload
                            .expect("global SDK progress must reach the snapshot DTO"),
                    );
                }
                if done {
                    break;
                }
            }
        })
        .await
        .expect("the throttled fixture upload should complete");
        assert!(points.iter().any(|point| point.current == 0));
        assert!(points.iter().any(|point| point.current > 0 && point.current < point.total));
        assert!(
            points
                .iter()
                .any(|point| point.total > 0 && point.current == point.total && !point.finished)
        );
        assert!(points.iter().any(|point| point.finished));
        assert_eq!(text_send_count(&fixture), 1);
        assert!(
            fixture
                .store
                .lock()
                .await
                .application
                .rooms
                .get(&*TEST_ROOM1_ID)
                .unwrap()
                .local_send
                .is_empty()
        );
        tokio::time::sleep(Duration::from_millis(250)).await;
        while let Ok(update) = updates.try_recv() {
            assert!(
                !matches!(update.update, RoomSendQueueUpdate::MediaUpload { .. }),
                "no detached progress may arrive after SentEvent"
            );
        }
    }

    #[tokio::test]
    async fn progress_waits_for_complete_thumbnail_and_file_and_never_resurrects_failed_or_removed_locals()
     {
        use matrix_sdk::send_queue::{AbstractProgress, RoomSendQueueUpdate};
        let (fixture, transaction) = failed_queue_fixture(false).await;
        let mut locked = fixture.store.lock().await;
        let info = locked.application.rooms.get_mut(&*TEST_ROOM1_ID).unwrap();
        let update = |current: usize, total: usize, accepted: bool| {
            RoomSendQueueUpdate::MediaUpload {
                related_to: transaction.clone(),
                file: accepted.then(|| MediaSource::Plain("mxc://example.org/uploaded".into())),
                index: 0,
                progress: AbstractProgress { current, total },
            }
        };
        crate::worker::apply_sendqueue_update(&TEST_USER1, info, RoomSendQueueUpdate::RetryEvent {
            transaction_id: transaction.clone(),
        });
        for (current, total, accepted, finished) in [
            (0, 100, false, false),
            (40, 100, true, false),
            (100, 100, false, false),
            (100, 100, true, true),
        ] {
            crate::worker::apply_sendqueue_update(
                &TEST_USER1,
                info,
                update(current, total, accepted),
            );
            assert_eq!(
                info.local_send[&transaction].upload,
                Some(crate::base::UploadProgress {
                    current: current as u64,
                    total: total as u64,
                    finished
                })
            );
        }
        crate::worker::apply_sendqueue_update(&TEST_USER1, info, RoomSendQueueUpdate::SendError {
            transaction_id: transaction.clone(),
            error: Arc::new(matrix_sdk::Error::Io(std::io::Error::other("fixture failure"))),
            is_recoverable: true,
        });
        crate::worker::apply_sendqueue_update(&TEST_USER1, info, update(100, 100, true));
        assert!(
            info.local_send[&transaction].error.is_some() &&
                info.local_send[&transaction].upload.is_none()
        );
        crate::worker::apply_sendqueue_update(&TEST_USER1, info, RoomSendQueueUpdate::RetryEvent {
            transaction_id: transaction.clone(),
        });
        assert!(info.local_send[&transaction].upload.is_none());
        crate::worker::apply_sendqueue_update(
            &TEST_USER1,
            info,
            RoomSendQueueUpdate::CancelledLocalEvent { transaction_id: transaction.clone() },
        );
        crate::worker::apply_sendqueue_update(&TEST_USER1, info, update(50, 100, false));
        assert!(!info.local_send.contains_key(&transaction));
    }

    #[tokio::test]
    async fn expired_sessions_reject_new_text_and_uploads_before_file_or_queue_work() {
        let fixture = reaction_fixture(false).await;
        fixture.store.lock().await.application.worker.connection_status =
            tokio::sync::watch::channel(crate::worker::SyncConnectionState::SessionExpired).1;
        let view = ViewKey { room: TEST_ROOM1_ID.to_string(), thread: None };
        let error = send(
            &fixture.client,
            &fixture.store,
            &fixture.settings,
            &view,
            "Keep my unsent text".into(),
            None,
            None,
        )
        .await
        .unwrap_err();
        assert_eq!(error, super::super::context::SESSION_EXPIRED);
        let error = upload(
            &fixture.client,
            &fixture.store,
            &view,
            "/a-missing-file-that-must-not-be-read.png".into(),
        )
        .await
        .unwrap_err();
        assert_eq!(error, super::super::context::SESSION_EXPIRED);
        assert!(
            fixture
                .client
                .state_store()
                .load_send_queue_requests(&TEST_ROOM1_ID)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            !fixture
                .requests
                .lock()
                .unwrap()
                .iter()
                .any(|(request, _)| request.contains("/send/") || request.contains("/media/"))
        );
    }

    #[tokio::test]
    async fn cached_power_changes_block_text_and_uploads_and_restore_composition() {
        use matrix_sdk::ruma::events::AnySyncStateEvent;
        use matrix_sdk::ruma::serde::Raw;
        use matrix_sdk_base::store::StateChanges;

        let fixture = reaction_fixture(false).await;
        let room = fixture.client.get_room(&TEST_ROOM1_ID).unwrap();
        room.send_queue().set_enabled(false);
        let view = ViewKey { room: TEST_ROOM1_ID.to_string(), thread: None };
        for required in [50, 0] {
            let raw: Raw<AnySyncStateEvent> = Raw::from_json(serde_json::value::to_raw_value(&serde_json::json!({
                "type":"m.room.power_levels","state_key":"","event_id":format!("$power-{required}"),
                "sender":TEST_USER1.as_str(),"origin_server_ts":5,
                "content":{"users":{TEST_USER1.as_str():0},"users_default":0,"events_default":required,"state_default":50}
            })).unwrap());
            let mut changes = StateChanges::default();
            changes.add_state_event(&TEST_ROOM1_ID, raw.deserialize().unwrap(), raw);
            fixture.client.state_store().save_changes(&changes).await.unwrap();
            let permission = super::super::context::compose_permission(&room).await;
            assert_eq!(permission.reason().is_some(), required != 0);
            if required != 0 {
                assert!(
                    send(
                        &fixture.client,
                        &fixture.store,
                        &fixture.settings,
                        &view,
                        "Not permitted".into(),
                        None,
                        None
                    )
                    .await
                    .is_err()
                );
                let error = upload(
                    &fixture.client,
                    &fixture.store,
                    &view,
                    "/a-file-that-must-not-be-opened.png".into(),
                )
                .await
                .unwrap_err();
                assert!(error.contains("permission"));
                assert!(
                    fixture
                        .client
                        .state_store()
                        .load_send_queue_requests(&TEST_ROOM1_ID)
                        .await
                        .unwrap()
                        .is_empty()
                );
                assert!(!fixture.requests.lock().unwrap().iter().any(|(request, _)| {
                    request.contains("/send/") || request.contains("/media/")
                }));
            } else {
                send(
                    &fixture.client,
                    &fixture.store,
                    &fixture.settings,
                    &view,
                    "Allowed again".into(),
                    None,
                    None,
                )
                .await
                .unwrap();
                assert_eq!(
                    fixture
                        .client
                        .state_store()
                        .load_send_queue_requests(&TEST_ROOM1_ID)
                        .await
                        .unwrap()
                        .len(),
                    1
                );
            }
        }
    }

    #[test]
    fn expired_admission_keeps_local_cancel_navigation_and_download_available() {
        let view = ViewKey { room: TEST_ROOM1_ID.to_string(), thread: None };
        assert!(!requires_active_session(&Intent::CancelQueued {
            view: view.clone(),
            transaction_id: "local".into()
        }));
        assert!(!requires_active_session(&Intent::Download {
            view: view.clone(),
            event: MSG1_EVID.to_string()
        }));
        assert!(!requires_active_session(&Intent::View(view.clone())));
        assert!(!requires_active_session(&Intent::Logout));
        assert!(requires_active_session(&Intent::RetryQueued {
            view,
            transaction_id: "local".into()
        }));
        assert!(requires_active_session(&Intent::RequestUserVerification(TEST_USER2.to_string())));
    }

    #[tokio::test]
    async fn upload_preflight_rejects_an_oversized_file_before_enqueuing_or_uploading_it() {
        let fixture = reaction_fixture(false).await;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("too-large.mov");
        std::fs::File::create(&path).unwrap().set_len(40_473_229).unwrap();
        let view = ViewKey { room: TEST_ROOM1_ID.to_string(), thread: None };
        let error =
            upload(&fixture.client, &fixture.store, &view, path.to_string_lossy().into_owned())
                .await
                .unwrap_err();
        assert!(error.contains("24 MiB") && error.contains("38.6 MiB"));
        assert!(
            fixture
                .client
                .state_store()
                .load_send_queue_requests(&TEST_ROOM1_ID)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            fixture
                .client
                .state_store()
                .load_dependent_queued_requests(&TEST_ROOM1_ID)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(!fixture.requests.lock().unwrap().iter().any(|(request, _)| {
            request.starts_with("POST ") &&
                request.contains("/media/") &&
                request.contains("/upload")
        }));
    }

    #[tokio::test]
    async fn queued_uploads_include_actual_size_in_matching_video_image_audio_and_file_metadata() {
        use matrix_sdk::ruma::events::AnyMessageLikeEventContent;
        use matrix_sdk::send_queue::LocalEchoContent;
        let fixture = reaction_fixture(false).await;
        let room = fixture.client.get_room(&TEST_ROOM1_ID).unwrap();
        room.send_queue().set_enabled(false);
        let directory = tempfile::tempdir().unwrap();
        let view = ViewKey { room: TEST_ROOM1_ID.to_string(), thread: None };
        let mut expected = HashMap::new();
        for (name, bytes) in [
            ("fixture.mov", b"video fixture".as_slice()),
            ("fixture.png", b"image fixture".as_slice()),
            ("fixture.mp3", b"audio fixture".as_slice()),
            ("fixture.bin", b"file fixture".as_slice()),
        ] {
            let path = directory.path().join(name);
            std::fs::write(&path, bytes).unwrap();
            upload(&fixture.client, &fixture.store, &view, path.to_string_lossy().into_owned())
                .await
                .unwrap();
            expected.insert(name, bytes.len() as u64);
        }
        let echoes = fixture.client.send_queue().local_echoes().await.unwrap();
        assert_eq!(echoes[&*TEST_ROOM1_ID].len(), 4);
        for echo in &echoes[&*TEST_ROOM1_ID] {
            let LocalEchoContent::Event { serialized_event, .. } = &echo.content else {
                panic!("expected attachment echo")
            };
            let AnyMessageLikeEventContent::RoomMessage(content) =
                serialized_event.deserialize().unwrap()
            else {
                panic!("expected message content")
            };
            let wire = serde_json::to_value(content).unwrap();
            let name = wire["body"].as_str().unwrap();
            assert_eq!(
                wire["info"]["size"].as_u64(),
                expected.get(name).copied(),
                "size must survive the SDK's type-specific metadata conversion"
            );
            if name.ends_with(".mov") {
                assert_eq!(wire["msgtype"], "m.video");
            }
        }
        assert!(!fixture.requests.lock().unwrap().iter().any(|(request, _)| {
            request.starts_with("POST ") &&
                request.contains("/media/") &&
                request.contains("/upload")
        }));
    }

    fn uploaded_fixture_payloads(fixture: &ReactionFixture) -> Vec<serde_json::Value> {
        fixture
            .requests
            .lock()
            .unwrap()
            .iter()
            .filter(|(request, _)| {
                request.starts_with("POST ") &&
                    request.contains("/media/") &&
                    request.contains("/upload")
            })
            .map(|(_, body)| body.clone())
            .collect()
    }

    fn fixture_payload(payloads: &[serde_json::Value], uri: &str) -> Vec<u8> {
        let index: usize = uri.rsplit('-').next().unwrap().parse().unwrap();
        payloads[index - 1]["data"]
            .as_array()
            .unwrap()
            .iter()
            .map(|byte| byte.as_u64().unwrap() as u8)
            .collect()
    }

    #[tokio::test]
    async fn video_upload_sends_original_and_png_through_sdk_and_publishes_standard_thumbnail_metadata()
     {
        use matrix_sdk::send_queue::RoomSendQueueUpdate;
        if !super::super::video_poster::extractor_available() {
            return;
        }
        let fixture = reaction_fixture_options(false, true, false).await;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("with-thumbnail.mov");
        let original = include_bytes!("../../scripts/fixtures/video-smoke.mov");
        std::fs::write(&path, original).unwrap();
        let mut updates = fixture.client.send_queue().subscribe();
        upload(
            &fixture.client,
            &fixture.store,
            &ViewKey { room: TEST_ROOM1_ID.to_string(), thread: None },
            path.to_string_lossy().into_owned(),
        )
        .await
        .unwrap();
        tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if matches!(
                    updates.recv().await.unwrap().update,
                    RoomSendQueueUpdate::SentEvent { .. }
                ) {
                    break;
                }
            }
        })
        .await
        .expect("both media objects and the room event should send successfully");
        let payloads = uploaded_fixture_payloads(&fixture);
        assert_eq!(payloads.len(), 2);
        assert!(payloads.iter().all(|payload| payload["authenticated"] == true));
        let event = fixture
            .requests
            .lock()
            .unwrap()
            .iter()
            .find(|(request, _)| request.contains("/send/m.room.message/"))
            .unwrap()
            .1
            .clone();
        assert_eq!(event["msgtype"], "m.video");
        assert_eq!(event["info"]["size"].as_u64(), Some(original.len() as u64));
        assert_eq!(fixture_payload(&payloads, event["url"].as_str().unwrap()), original);
        let poster = fixture_payload(&payloads, event["info"]["thumbnail_url"].as_str().unwrap());
        let image = image::load_from_memory(&poster).unwrap();
        assert_eq!((image.width(), image.height()), (64, 32));
        assert_eq!(event["info"]["thumbnail_info"]["w"], 64);
        assert_eq!(event["info"]["thumbnail_info"]["h"], 32);
        assert_eq!(event["info"]["thumbnail_info"]["size"].as_u64(), Some(poster.len() as u64));
        assert_eq!(event["info"]["thumbnail_info"]["mimetype"], "image/png");
        assert!(payloads.iter().any(|payload| payload["content_type"] == "image/png"));
    }

    #[tokio::test]
    async fn encrypted_video_upload_preserves_thumbnail_file_metadata_and_both_payloads_decrypt() {
        use std::io::Read;

        use matrix_sdk::ruma::events::AnyMessageLikeEventContent;
        use matrix_sdk::ruma::events::room::EncryptedFile;
        use matrix_sdk::send_queue::RoomSendQueueUpdate;
        use matrix_sdk_crypto::AttachmentDecryptor;
        if !super::super::video_poster::extractor_available() {
            return;
        }
        let fixture = reaction_fixture_options(false, true, true).await;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("encrypted-thumbnail.mov");
        let original = include_bytes!("../../scripts/fixtures/video-smoke.mov");
        std::fs::write(&path, original).unwrap();
        let mut updates = fixture.client.send_queue().subscribe();
        upload(
            &fixture.client,
            &fixture.store,
            &ViewKey { room: TEST_ROOM1_ID.to_string(), thread: None },
            path.to_string_lossy().into_owned(),
        )
        .await
        .unwrap();
        let event = tokio::time::timeout(Duration::from_secs(10), async {
            loop {
                if let RoomSendQueueUpdate::ReplacedLocalEvent { new_content, .. } =
                    updates.recv().await.unwrap().update
                {
                    let AnyMessageLikeEventContent::RoomMessage(content) =
                        new_content.deserialize().unwrap()
                    else {
                        continue;
                    };
                    let wire = serde_json::to_value(content).unwrap();
                    if wire["info"].get("thumbnail_file").is_some() {
                        break wire;
                    }
                }
            }
        })
        .await
        .expect(
            "SDK encrypted uploads should populate thumbnail_file before room-event encryption",
        );
        let payloads = uploaded_fixture_payloads(&fixture);
        assert_eq!(payloads.len(), 2);
        assert!(payloads.iter().all(|payload| payload["authenticated"] == true));
        assert!(event.get("url").is_none());
        assert!(event["info"].get("thumbnail_url").is_none());
        let decrypt = |node: &serde_json::Value| {
            let file: EncryptedFile = serde_json::from_value(node.clone()).unwrap();
            let bytes = fixture_payload(&payloads, file.url.as_str());
            let mut input = std::io::Cursor::new(bytes);
            let mut reader = AttachmentDecryptor::new(&mut input, file.into()).unwrap();
            let mut plaintext = Vec::new();
            reader.read_to_end(&mut plaintext).unwrap();
            plaintext
        };
        assert_eq!(decrypt(&event["file"]), original);
        let poster = decrypt(&event["info"]["thumbnail_file"]);
        assert_eq!(event["info"]["thumbnail_info"]["size"].as_u64(), Some(poster.len() as u64));
        assert_eq!(event["info"]["thumbnail_info"]["mimetype"], "image/png");
        assert_eq!(event["info"]["size"].as_u64(), Some(original.len() as u64));
        assert_eq!(
            (
                image::load_from_memory(&poster).unwrap().width(),
                image::load_from_memory(&poster).unwrap().height()
            ),
            (64, 32)
        );
    }

    #[tokio::test]
    async fn failed_generated_thumbnail_can_retry_and_cancel_its_original_and_event_dependencies() {
        use matrix_sdk::send_queue::RoomSendQueueUpdate;
        if !super::super::video_poster::extractor_available() {
            return;
        }
        let fixture = reaction_fixture(false).await;
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("thumbnail-retry.mov");
        std::fs::write(&path, include_bytes!("../../scripts/fixtures/video-smoke.mov")).unwrap();
        let mut updates = fixture.client.send_queue().subscribe();
        let view = ViewKey { room: TEST_ROOM1_ID.to_string(), thread: None };
        upload(&fixture.client, &fixture.store, &view, path.to_string_lossy().into_owned())
            .await
            .unwrap();
        let mut transaction: Option<matrix_sdk::ruma::OwnedTransactionId> = None;
        for retry in [false, true] {
            if retry {
                queue_action(
                    &fixture.client,
                    &fixture.store,
                    &fixture.settings,
                    &view,
                    transaction.as_ref().unwrap().as_str(),
                    QueueAction::Retry,
                )
                .await
                .unwrap();
            }
            let failed = tokio::time::timeout(Duration::from_secs(15), async {
                loop {
                    let update = updates.recv().await.unwrap().update;
                    let failed = match &update {
                        RoomSendQueueUpdate::SendError { transaction_id, .. } => {
                            Some(transaction_id.clone())
                        },
                        _ => None,
                    };
                    crate::worker::apply_sendqueue_update(
                        &TEST_USER1,
                        fixture
                            .store
                            .lock()
                            .await
                            .application
                            .rooms
                            .get_mut(&*TEST_ROOM1_ID)
                            .unwrap(),
                        update,
                    );
                    if let Some(failed) = failed {
                        break failed;
                    }
                }
            })
            .await
            .unwrap();
            if let Some(transaction) = &transaction {
                assert_eq!(transaction, &failed);
            }
            transaction = Some(failed);
            let requests = fixture
                .client
                .state_store()
                .load_send_queue_requests(&TEST_ROOM1_ID)
                .await
                .unwrap();
            assert_eq!(requests.len(), 1);
            assert!(
                matches!(&requests[0].kind,matrix_sdk_base::store::QueuedRequestKind::MediaUpload {content_type,..} if content_type=="image/png")
            );
            assert_eq!(
                fixture
                    .client
                    .state_store()
                    .load_dependent_queued_requests(&TEST_ROOM1_ID)
                    .await
                    .unwrap()
                    .len(),
                2,
                "original upload and final event must remain dependent on the thumbnail"
            );
        }
        queue_action(
            &fixture.client,
            &fixture.store,
            &fixture.settings,
            &view,
            transaction.as_ref().unwrap().as_str(),
            QueueAction::Cancel,
        )
        .await
        .unwrap();
        assert!(
            fixture
                .client
                .state_store()
                .load_send_queue_requests(&TEST_ROOM1_ID)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            fixture
                .client
                .state_store()
                .load_dependent_queued_requests(&TEST_ROOM1_ID)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            fixture
                .store
                .lock()
                .await
                .application
                .rooms
                .get(&*TEST_ROOM1_ID)
                .unwrap()
                .local_send
                .is_empty()
        );
    }

    #[tokio::test]
    async fn a_recoverably_paused_room_is_restored_with_a_retryable_head_when_its_error_update_was_missed()
     {
        use matrix_sdk::ruma::events::room::message::RoomMessageEventContent;
        let fixture = reaction_fixture(false).await;
        let room = fixture.client.get_room(&TEST_ROOM1_ID).unwrap();
        room.send_queue().set_enabled(false);
        for body in ["first queued message", "second queued message"] {
            room.send_queue()
                .send(RoomMessageEventContent::text_plain(body).into())
                .await
                .unwrap();
        }
        crate::worker::restore_sendqueue_echoes(&fixture.client, &fixture.store).await;
        let locked = fixture.store.lock().await;
        let info = locked.application.rooms.get(&*TEST_ROOM1_ID).unwrap();
        assert_eq!(info.local_send.len(), 2);
        let failed: Vec<_> =
            info.local_send.values().filter(|state| state.error.is_some()).collect();
        assert_eq!(failed.len(), 1);
        assert!(failed[0].recoverable);
        assert!(failed[0].error.as_ref().unwrap().contains("paused"));
    }

    #[tokio::test]
    async fn restored_failed_media_echo_exposes_failure_and_cancel_removes_sdk_upload_and_dependents()
     {
        let (fixture, transaction) = failed_queue_fixture(true).await;
        let local = crate::message::MessageId::Local(transaction.clone());
        {
            let locked = fixture.store.lock().await;
            let info = locked.application.rooms.get(&*TEST_ROOM1_ID).unwrap();
            let item = message_item(info.get_message(&local).unwrap(), info, &fixture.settings);
            assert!(item.id.is_none() && item.pending);
            let queued = item.send_queue.unwrap();
            assert_eq!(queued.transaction_id, transaction.as_str());
            assert!(!queued.recoverable);
            assert!(queued.error.unwrap().contains("upload limit"));
        }
        assert!(
            !fixture
                .client
                .state_store()
                .load_dependent_queued_requests(&TEST_ROOM1_ID)
                .await
                .unwrap()
                .is_empty()
        );
        let view = ViewKey { room: TEST_ROOM1_ID.to_string(), thread: None };
        queue_action(
            &fixture.client,
            &fixture.store,
            &fixture.settings,
            &view,
            transaction.as_str(),
            QueueAction::Cancel,
        )
        .await
        .unwrap();
        assert!(
            fixture
                .client
                .state_store()
                .load_send_queue_requests(&TEST_ROOM1_ID)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            fixture
                .client
                .state_store()
                .load_dependent_queued_requests(&TEST_ROOM1_ID)
                .await
                .unwrap()
                .is_empty()
        );
        let locked = fixture.store.lock().await;
        let info = locked.application.rooms.get(&*TEST_ROOM1_ID).unwrap();
        assert!(info.get_message(&local).is_none());
        assert!(
            !info.echo_keys.contains_key(&transaction) &&
                !info.local_send.contains_key(&transaction)
        );
        assert!(fixture.client.get_room(&TEST_ROOM1_ID).unwrap().send_queue().is_enabled());
        assert!(
            redacted_ids(&fixture.requests.lock().unwrap()).is_empty(),
            "a failed paused local must not send a server redaction"
        );
    }

    #[tokio::test]
    async fn explicit_retry_keeps_acknowledged_local_visible_until_remote_cache_reconciliation() {
        use matrix_sdk::send_queue::RoomSendQueueUpdate;
        let (fixture, transaction) = failed_queue_fixture(false).await;
        let mut updates = fixture.client.send_queue().subscribe();
        let view = ViewKey { room: TEST_ROOM1_ID.to_string(), thread: None };
        queue_action(
            &fixture.client,
            &fixture.store,
            &fixture.settings,
            &view,
            transaction.as_str(),
            QueueAction::Retry,
        )
        .await
        .unwrap();
        assert!(fixture.client.get_room(&TEST_ROOM1_ID).unwrap().send_queue().is_enabled());
        let sent=tokio::time::timeout(Duration::from_secs(5),async {
            loop {
                let update=updates.recv().await.unwrap();
                if matches!(&update.update,RoomSendQueueUpdate::SentEvent {transaction_id,..} if transaction_id==&transaction) { break update.update; }
            }
        }).await.unwrap();
        let mut locked = fixture.store.lock().await;
        let info = locked.application.rooms.get_mut(&*TEST_ROOM1_ID).unwrap();
        crate::worker::apply_sendqueue_update(&TEST_USER1, info, sent);
        assert!(!info.local_send.contains_key(&transaction));
        assert!(matches!(
            info.echo_keys.get(&transaction),
            Some(crate::base::EchoLocation::Message(..))
        ));
        assert_eq!(info.acknowledged_echoes[&transaction], "$queued-sent");
        let remote: matrix_sdk::ruma::events::room::message::RoomMessageEvent = serde_json::from_value(serde_json::json!({
            "type":"m.room.message","room_id":TEST_ROOM1_ID.as_str(),"event_id":"$queued-sent","sender":TEST_USER1.as_str(),"origin_server_ts":1,
            "content":{"msgtype":"m.text","body":"remote confirmed send"}
        })).unwrap();
        info.insert_message(remote, &fixture.settings);
        assert!(
            matches!(info.echo_keys.get(&transaction),Some(crate::base::EchoLocation::Replaced(event)) if event.as_str()=="$queued-sent")
        );
        assert!(!info.acknowledged_echoes.contains_key(&transaction));
        assert!(
            fixture
                .client
                .state_store()
                .load_send_queue_requests(&TEST_ROOM1_ID)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn queue_error_retry_cancel_and_own_sync_echo_update_only_the_matching_local_transaction()
    {
        use matrix_sdk::send_queue::RoomSendQueueUpdate;
        let (fixture, transaction) = failed_queue_fixture(false).await;
        let mut locked = fixture.store.lock().await;
        let info = locked.application.rooms.get_mut(&*TEST_ROOM1_ID).unwrap();
        crate::worker::apply_sendqueue_update(&TEST_USER1, info, RoomSendQueueUpdate::RetryEvent {
            transaction_id: transaction.clone(),
        });
        assert!(info.local_send[&transaction].error.is_none());
        let notice = crate::worker::apply_sendqueue_update(
            &TEST_USER1,
            info,
            RoomSendQueueUpdate::SendError {
                transaction_id: transaction.clone(),
                error: Arc::new(matrix_sdk::Error::Io(std::io::Error::other(
                    "fixture-private-error",
                ))),
                is_recoverable: true,
            },
        )
        .unwrap();
        assert!(info.local_send[&transaction].recoverable);
        assert!(!notice.contains("fixture-private-error"));
        let remote = serde_json::from_value(serde_json::json!({
            "type":"m.room.message","room_id":TEST_ROOM1_ID.as_str(),"event_id":"$sync-echo",
            "sender":TEST_USER1.as_str(),"origin_server_ts":1700000000000u64,
            "unsigned":{"transaction_id":transaction.as_str()},"content":{"msgtype":"m.text","body":"isolated queued message"}
        })).unwrap();
        info.insert_message(remote, &fixture.settings);
        assert!(!info.local_send.contains_key(&transaction));
        assert!(
            matches!(info.echo_keys.get(&transaction),Some(crate::base::EchoLocation::Replaced(event)) if event.as_str()=="$sync-echo")
        );
        assert!(info.get_event("$sync-echo".try_into().unwrap()).is_some());
    }

    #[tokio::test]
    async fn toggle_redacts_only_own_reaction_events_and_preserves_other_users_and_other_emoji() {
        let fixture = reaction_fixture(false).await;
        {
            let mut locked = fixture.store.lock().await;
            locked
                .application
                .rooms
                .get_mut(&*TEST_ROOM1_ID)
                .unwrap()
                .reactions
                .insert(
                    MSG1_EVID.clone(),
                    [
                        ("$own-a".try_into().unwrap(), ("🎉".into(), TEST_USER1.clone(), None)),
                        ("$own-b".try_into().unwrap(), ("🎉".into(), TEST_USER1.clone(), None)),
                        ("$other-a".try_into().unwrap(), ("🎉".into(), TEST_USER2.clone(), None)),
                        ("$own-heart".try_into().unwrap(), ("❤️".into(), TEST_USER1.clone(), None)),
                    ]
                    .into_iter()
                    .collect(),
                );
        }
        let view = ViewKey { room: TEST_ROOM1_ID.to_string(), thread: None };
        assert!(
            !toggle_reaction(
                &fixture.client,
                &fixture.store,
                &fixture.settings,
                &view,
                MSG1_EVID.as_str(),
                "🎉"
            )
            .await
            .unwrap()
        );
        let requests = fixture.requests.lock().unwrap().clone();
        assert_eq!(redacted_ids(&requests), ["$own-a", "$own-b"]);
        assert!(!requests.iter().any(|(path, _)| path.contains("/send/m.reaction/")));
        let locked = fixture.store.lock().await;
        let info = locked.application.rooms.get(&*TEST_ROOM1_ID).unwrap();
        let item = message_item(&mock_message1(), info, &fixture.settings);
        let party = item.reaction_details.iter().find(|item| item.emoji == "🎉").unwrap();
        assert_eq!(party.count, 1);
        assert!(!party.own);
        assert_eq!(party.users[0].user_id, TEST_USER2.as_str());
        assert!(item.reaction_details.iter().find(|item| item.emoji == "❤️").unwrap().own);
    }

    #[tokio::test]
    async fn toggle_adds_a_new_reaction_with_annotation_json_and_a_real_acknowledged_event_id() {
        let fixture = reaction_fixture(false).await;
        let view = ViewKey { room: TEST_ROOM1_ID.to_string(), thread: None };
        assert!(
            toggle_reaction(
                &fixture.client,
                &fixture.store,
                &fixture.settings,
                &view,
                MSG1_EVID.as_str(),
                "🚀"
            )
            .await
            .unwrap()
        );
        let requests = fixture.requests.lock().unwrap().clone();
        let (_, body) = requests
            .iter()
            .find(|(path, _)| path.contains("/send/m.reaction/"))
            .unwrap();
        assert_eq!(body["m.relates_to"]["rel_type"], "m.annotation");
        assert_eq!(body["m.relates_to"]["event_id"], MSG1_EVID.as_str());
        assert_eq!(body["m.relates_to"]["key"], "🚀");
        assert!(redacted_ids(&requests).is_empty());
        let locked = fixture.store.lock().await;
        let info = locked.application.rooms.get(&*TEST_ROOM1_ID).unwrap();
        assert_eq!(own_reaction_ids(info, &MSG1_EVID, "🚀", &TEST_USER1), [
            OwnedEventId::try_from("$own-added-1").unwrap()
        ]);
    }

    #[tokio::test]
    async fn failed_toggle_redaction_keeps_ownership_for_retry() {
        let fixture = reaction_fixture(true).await;
        fixture
            .store
            .lock()
            .await
            .application
            .rooms
            .get_mut(&*TEST_ROOM1_ID)
            .unwrap()
            .reactions
            .insert(
                MSG1_EVID.clone(),
                [("$own-a".try_into().unwrap(), ("🎉".into(), TEST_USER1.clone(), None))]
                    .into_iter()
                    .collect(),
            );
        let view = ViewKey { room: TEST_ROOM1_ID.to_string(), thread: None };
        assert!(
            toggle_reaction(
                &fixture.client,
                &fixture.store,
                &fixture.settings,
                &view,
                MSG1_EVID.as_str(),
                "🎉"
            )
            .await
            .is_err()
        );
        assert!(
            fixture
                .store
                .lock()
                .await
                .application
                .rooms
                .get(&*TEST_ROOM1_ID)
                .unwrap()
                .user_reactions_contains(&TEST_USER1, &MSG1_EVID, "🎉")
        );
        assert_eq!(redacted_ids(&fixture.requests.lock().unwrap()), ["$own-a"]);
    }

    #[tokio::test]
    async fn rapid_toggle_commands_are_ordered_add_then_remove_without_waiting_for_sync() {
        let fixture = reaction_fixture(false).await;
        let app = opentui::testing::TestApp::new(20, 3);
        let outcomes = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = outcomes.clone();
        app.on_message(move |_, event: &BackendEvent| {
            if let BackendEvent::ReactionToggled { result, .. } = event {
                seen.lock().unwrap().push(result.clone());
            }
        });
        let backend = start(fixture.store.clone(), fixture.settings.clone(), app.proxy().into());
        let view = ViewKey { room: TEST_ROOM1_ID.to_string(), thread: None };
        for _ in 0..2 {
            backend
                .tx
                .send(Intent::ToggleReaction {
                    view: view.clone(),
                    event: MSG1_EVID.to_string(),
                    emoji: "🚀".into(),
                })
                .unwrap();
        }
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                app.advance(Duration::ZERO);
                if outcomes.lock().unwrap().len() == 2 {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        assert_eq!(*outcomes.lock().unwrap(), [Ok(true), Ok(false)]);
        assert_eq!(redacted_ids(&fixture.requests.lock().unwrap()), ["$own-added-1"]);
    }

    #[tokio::test]
    async fn sdk_sync_messages_reach_an_already_selected_room_without_reopening_it() {
        live_sync_case(false).await;
    }

    #[tokio::test]
    async fn sdk_late_room_key_replaces_a_visible_encrypted_placeholder_without_reopening() {
        live_sync_case(true).await;
    }

    async fn live_sync_case(encrypted: bool) {
        use matrix_sdk::authentication::matrix::MatrixSession;
        use matrix_sdk::config::SyncSettings;
        use matrix_sdk::ruma::api::MatrixVersion;
        use matrix_sdk::{SessionMeta, SessionTokens};
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let (ciphertext, keys) = if encrypted {
            use matrix_sdk::ruma::{device_id, room_id, user_id};
            let source = matrix_sdk_crypto::OlmMachine::new(
                user_id!("@remote:example.org"),
                device_id!("SOURCE"),
            )
            .await;
            let room = room_id!("!live:example.org");
            source
                .share_room_key(
                    room,
                    std::iter::empty(),
                    matrix_sdk_crypto::EncryptionSettings::default(),
                )
                .await
                .unwrap();
            let plaintext = matrix_sdk::ruma::serde::Raw::from_json(
                serde_json::value::to_raw_value(
                    &serde_json::json!({"msgtype":"m.text","body":"new live message"}),
                )
                .unwrap(),
            );
            let ciphertext = source
                .encrypt_room_event_raw(room, "m.room.message", &plaintext)
                .await
                .unwrap();
            let keys = source.store().export_room_keys(|_| true).await.unwrap();
            (Some(serde_json::to_value(ciphertext.content).unwrap()), keys)
        } else {
            (None, Vec::new())
        };
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let server = tokio::spawn(async move {
            let mut sync = 0;
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut bytes = [0_u8; 8192];
                let count = stream.read(&mut bytes).await.unwrap_or_default();
                let request = String::from_utf8_lossy(&bytes[..count]);
                let (status, body) = if request
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .contains("/sync?")
                {
                    sync += 1;
                    let first = sync == 1;
                    let mut state = if first {
                        serde_json::json!([
                            {"type":"m.room.create","state_key":"","sender":"@local:example.org","event_id":"$create","origin_server_ts":1,"content":{"creator":"@local:example.org","room_version":"10"}},
                            {"type":"m.room.member","state_key":"@local:example.org","sender":"@local:example.org","event_id":"$self","origin_server_ts":2,"content":{"membership":"join"}},
                            {"type":"m.room.member","state_key":"@remote:example.org","sender":"@remote:example.org","event_id":"$remote","origin_server_ts":3,"content":{"membership":"join"}}
                        ])
                    } else {
                        serde_json::json!([])
                    };
                    if first && encrypted {
                        state.as_array_mut().unwrap().push(serde_json::json!({"type":"m.room.encryption","state_key":"","event_id":"$encryption","sender":"@local:example.org","origin_server_ts":4,"content":{"algorithm":"m.megolm.v1.aes-sha2"}}));
                    }
                    let mut event = serde_json::json!({
                        "type":"m.room.message", "event_id": if first {"$initial"} else {"$live"},
                        "sender":"@remote:example.org","origin_server_ts": if first {10} else {20},
                        "content":{"msgtype":"m.text","body":if first {"initial message"} else {"new live message"}}
                    });
                    if !first && let Some(ciphertext) = &ciphertext {
                        event["type"] = serde_json::json!("m.room.encrypted");
                        event["content"] = ciphertext.clone();
                    }
                    ("200 OK", serde_json::json!({"next_batch":format!("batch{sync}"), "rooms":{"join":{"!live:example.org":{
                        "state":{"events":state},"timeline":{"events":[event],"limited":false,"prev_batch":"previous"},
                        "unread_notifications":{"notification_count":1,"highlight_count":0}
                    }}}}).to_string())
                } else if request.contains("/keys/query") {
                    ("200 OK", r#"{"device_keys":{},"master_keys":{},"self_signing_keys":{},"user_signing_keys":{},"failures":{}}"#.into())
                } else if request.contains("/keys/upload") {
                    ("200 OK", r#"{"one_time_key_counts":{}}"#.into())
                } else {
                    (
                        "404 Not Found",
                        r#"{"errcode":"M_NOT_FOUND","error":"fixture endpoint"}"#.into(),
                    )
                };
                let response = format!(
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes()).await;
            }
        });
        let client = Client::builder()
            .homeserver_url(&url)
            .server_versions([MatrixVersion::V1_11])
            .build()
            .await
            .unwrap();
        client
            .restore_session(MatrixSession {
                meta: SessionMeta {
                    user_id: "@local:example.org".try_into().unwrap(),
                    device_id: "LIVE_TEST".into(),
                },
                tokens: SessionTokens {
                    access_token: "synthetic-access-token".into(),
                    refresh_token: None,
                },
            })
            .await
            .unwrap();
        client.event_cache().subscribe().unwrap();
        let updates = client.event_cache().subscribe_to_room_generic_updates();
        let mut program = mock_store().await;
        program.application.worker.client = client.clone();
        let store = Arc::new(crate::store::StateStore::new(program));
        let bridge = tokio::spawn({
            let client = client.clone();
            let store = store.clone();
            async move { crate::worker::subscribe_event_cache_forever(&client, &store, updates).await }
        });
        let app = opentui::testing::TestApp::new(30, 10);
        let observed = Arc::new(std::sync::Mutex::new(Snapshot::default()));
        let seen = observed.clone();
        app.on_message(move |_, event: &BackendEvent| {
            if let BackendEvent::Snapshot(snapshot) = event {
                *seen.lock().unwrap() = snapshot.clone();
            }
        });
        let mut backend = start(store, mock_settings(), app.proxy().into());
        backend.tasks.extend([bridge, server]);
        client
            .sync_once(SyncSettings::default().timeout(Duration::ZERO))
            .await
            .unwrap();
        let view = ViewKey { room: "!live:example.org".into(), thread: None };
        backend.tx.send(Intent::View(view.clone())).unwrap();
        let stages = if encrypted {
            vec![
                "initial message",
                "[Unable to decrypt message]",
                "new live message",
            ]
        } else {
            vec!["initial message", "new live message"]
        };
        for (stage, expected) in stages.into_iter().enumerate() {
            if stage == 1 {
                client
                    .sync_once(SyncSettings::default().token("batch1").timeout(Duration::ZERO))
                    .await
                    .unwrap();
            }
            if encrypted && stage == 2 {
                let path = std::env::temp_dir().join(format!(
                    "ode-synthetic-room-key-{}-{}.txt",
                    std::process::id(),
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap()
                        .as_nanos()
                ));
                let export = matrix_sdk_crypto::encrypt_room_key_export(
                    &keys,
                    "synthetic fixture passphrase",
                    1,
                )
                .unwrap();
                std::fs::write(&path, export).unwrap();
                let result = client
                    .encryption()
                    .import_room_keys(path.clone(), "synthetic fixture passphrase")
                    .await;
                let _ = std::fs::remove_file(path);
                assert_eq!(result.unwrap().imported_count, 1);
            }
            tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    app.advance(Duration::ZERO);
                    let ready = {
                        let snapshot = observed.lock().unwrap();
                        snapshot.view.as_ref() == Some(&view) &&
                            snapshot.messages.iter().any(|message| message.body == expected)
                    };
                    if ready {
                        break;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .expect(
                "new SDK sync content must reach the selected view without a second View request",
            );
        }
    }

    #[test]
    fn favorite_changes_preserve_other_tags_and_existing_order() {
        let mut favorite = TagInfo::new();
        favorite.order = Some(0.25);
        let other = TagInfo::new();
        let mut tags = Some(
            [
                (TagName::Favorite, favorite.clone()),
                (TagName::LowPriority, other.clone()),
                (TagName::from("u.custom".to_owned()), other.clone()),
            ]
            .into_iter()
            .collect(),
        );
        assert_eq!(favorite_tag(tags.as_ref()).order, Some(0.25));
        update_favorite(&mut tags, true, favorite.clone());
        assert_eq!(tags.as_ref().unwrap().get(&TagName::Favorite), Some(&favorite));
        update_favorite(&mut tags, false, favorite);
        let tags = tags.unwrap();
        assert_eq!(tags.len(), 2);
        assert_eq!(tags.get(&TagName::LowPriority), Some(&other));
        assert!(tags.contains_key(&TagName::from("u.custom".to_owned())));
    }

    #[test]
    fn space_children_are_live_visible_and_stably_ordered_including_nested_spaces() {
        use matrix_sdk::ruma::events::space::child::SpaceChildEventContent;
        use matrix_sdk::ruma::{MilliSecondsSinceUnixEpoch, server_name};
        let mut space = crate::base::SpaceInfo::default();
        let entries = [
            ("!last:example.org", None, 9_u32, true),
            ("!nested:example.org", Some("a"), 4, true),
            ("!first:example.org", Some("a"), 3, true),
            ("!removed:example.org", Some("0"), 0, false),
            ("!notjoined:example.org", Some("0"), 0, true),
            ("!tie:example.org", None, 9, true),
        ];
        for (id, order, timestamp, live) in entries {
            let mut child = SpaceChildEventContent::new(if live {
                vec![server_name!("example.org").to_owned()]
            } else {
                vec![]
            });
            child.order = order.map(|order| order.try_into().unwrap());
            space.children.insert(
                id.try_into().unwrap(),
                (child, MilliSecondsSinceUnixEpoch(timestamp.into())),
            );
        }
        let visible = [
            "!last:example.org",
            "!nested:example.org",
            "!first:example.org",
            "!removed:example.org",
            "!tie:example.org",
        ]
        .into_iter()
        .map(str::to_owned)
        .collect();
        assert_eq!(space_children(&space, &visible), [
            "!first:example.org",
            "!nested:example.org",
            "!last:example.org",
            "!tie:example.org"
        ]);
    }

    #[tokio::test]
    async fn sdk_space_avatars_hydrate_change_and_clear_without_losing_children() {
        use matrix_sdk::authentication::matrix::MatrixSession;
        use matrix_sdk::config::{RequestConfig, SyncSettings};
        use matrix_sdk::deserialized_responses::RawSyncOrStrippedState;
        use matrix_sdk::ruma::api::MatrixVersion;
        use matrix_sdk::ruma::events::SyncStateEvent;
        use matrix_sdk::ruma::events::space::child::SpaceChildEventContent;
        use matrix_sdk::ruma::{room_id, user_id};
        use matrix_sdk::{SessionMeta, SessionTokens};
        use serde_json::json;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        async fn projected(client: &Client) -> Snapshot {
            let mut program = mock_store().await;
            program.application.worker.client = client.clone();
            let room = client.get_room(room_id!("!space:example.org")).unwrap();
            let space = program.application.spaces.entry(room.room_id().to_owned()).or_default();
            // Hydrate the same cached child state used by the worker after account restoration.
            for state in room.get_state_events_static::<SpaceChildEventContent>().await.unwrap() {
                if let RawSyncOrStrippedState::Sync(raw) = state &&
                    let SyncStateEvent::Original(event) = raw.deserialize().unwrap()
                {
                    space
                        .children
                        .insert(event.state_key, (event.content, event.origin_server_ts));
                }
            }
            snapshot(&program, None, PAGE_SIZE)
        }

        let directory = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let media_requests = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let recorded = media_requests.clone();
        let server = tokio::spawn(async move {
            let mut phase = 0;
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut bytes = [0; 16384];
                let size = socket.read(&mut bytes).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&bytes[..size]);
                if request.contains("/media/") {
                    recorded.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                }
                let body = if request.starts_with("GET /_matrix/client/v3/sync?") {
                    let mut space_state = vec![json!({
                        "type":"m.room.avatar","state_key":"","sender":"@user:example.org",
                        "event_id":format!("$avatar-{phase}"),"origin_server_ts":10 + phase,
                        "content":match phase { 0 => json!({"url":"mxc://example.org/space-first"}), 1 => json!({"url":"mxc://example.org/space-changed"}), _ => json!({}) }
                    })];
                    let child = if phase == 0 {
                        space_state.extend([
                            json!({"type":"m.room.create","state_key":"","event_id":"$space-create","sender":"@user:example.org","origin_server_ts":1,"content":{"creator":"@user:example.org","room_version":"10","type":"m.space"}}),
                            json!({"type":"m.room.member","state_key":"@user:example.org","event_id":"$space-self","sender":"@user:example.org","origin_server_ts":2,"content":{"membership":"join"}}),
                            json!({"type":"m.space.child","state_key":"!child:example.org","event_id":"$space-child","sender":"@user:example.org","origin_server_ts":3,"content":{"via":["example.org"],"order":"a"}}),
                        ]);
                        json!({"state":{"events":[
                            {"type":"m.room.create","state_key":"","event_id":"$child-create","sender":"@user:example.org","origin_server_ts":1,"content":{"creator":"@user:example.org","room_version":"10"}},
                            {"type":"m.room.member","state_key":"@user:example.org","event_id":"$child-self","sender":"@user:example.org","origin_server_ts":2,"content":{"membership":"join"}},
                            {"type":"m.room.avatar","state_key":"","event_id":"$child-avatar","sender":"@user:example.org","origin_server_ts":3,"content":{"url":"mxc://example.org/ordinary-room"}}
                        ]},"timeline":{"events":[],"limited":false}})
                    } else {
                        json!({"timeline":{"events":[],"limited":false}})
                    };
                    phase += 1;
                    json!({"next_batch":format!("space-{phase}"),"rooms":{"join":{
                        "!space:example.org":{"state":{"events":space_state},"timeline":{"events":[],"limited":false}},
                        "!child:example.org":child
                    }}}).to_string()
                } else if request.contains("/keys/upload") {
                    r#"{"one_time_key_counts":{}}"#.into()
                } else if request.contains("/keys/query") {
                    r#"{"device_keys":{},"failures":{}}"#.into()
                } else {
                    "{}".into()
                };
                let reply = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = socket.write_all(reply.as_bytes()).await;
            }
        });
        let build_client = || {
            Client::builder()
                .homeserver_url(&url)
                .server_versions([MatrixVersion::V1_11])
                .request_config(RequestConfig::new().retry_limit(0))
                .sqlite_store_with_cache_path(
                    directory.path().join("state"),
                    directory.path().join("media"),
                    None,
                )
                .build()
        };
        let session = MatrixSession {
            meta: SessionMeta {
                user_id: user_id!("@user:example.org").to_owned(),
                device_id: "SPACE_AVATAR".into(),
            },
            tokens: SessionTokens {
                access_token: "synthetic-space-token".into(),
                refresh_token: None,
            },
        };
        let client = build_client().await.unwrap();
        client.restore_session(session.clone()).await.unwrap();
        for expected in [
            "mxc://example.org/space-first",
            "mxc://example.org/space-changed",
        ] {
            client.sync_once(SyncSettings::default()).await.unwrap();
            let snapshot = projected(&client).await;
            let space = snapshot.rooms.iter().find(|room| room.id == "!space:example.org").unwrap();
            assert_eq!(space.kind, RoomKind::Space);
            assert_eq!(space.avatar_url.as_deref(), Some(expected));
            assert_eq!(space.space_children, ["!child:example.org"]);
            let child = snapshot.rooms.iter().find(|room| room.id == "!child:example.org").unwrap();
            assert_eq!(child.kind, RoomKind::Room);
            assert!(child.avatar_url.is_none(), "ordinary room rows stay text-only");
        }
        client.media_store().close().await.unwrap();
        drop(client);
        let client = build_client().await.unwrap();
        client.restore_session(session).await.unwrap();
        let restored = projected(&client).await;
        let space = restored.rooms.iter().find(|room| room.kind == RoomKind::Space).unwrap();
        assert_eq!(space.avatar_url.as_deref(), Some("mxc://example.org/space-changed"));
        assert_eq!(space.space_children, ["!child:example.org"]);
        client.sync_once(SyncSettings::default()).await.unwrap();
        let cleared = projected(&client).await;
        let space = cleared.rooms.iter().find(|room| room.kind == RoomKind::Space).unwrap();
        assert!(space.avatar_url.is_none());
        assert_eq!(space.space_children, ["!child:example.org"]);
        assert_eq!(media_requests.load(std::sync::atomic::Ordering::Relaxed), 0);
        client.media_store().close().await.unwrap();
        server.abort();
        let _ = server.await;
    }

    #[test]
    fn explicit_mentions_require_complete_joined_ids_and_ignore_code_and_quotes() {
        let alice: OwnedUserId = "@alice:example.org".try_into().unwrap();
        let bob: OwnedUserId = "@bob:example.org".try_into().unwrap();
        let members = [alice.clone(), bob].into_iter().collect();
        let body = "Hello (@alice:example.org), again @alice:example.org.\n\n\
            email@bob:example.org @bob:example.org.uk /@bob:example.org\n\n\
            `@bob:example.org`\n\n```text\n@bob:example.org\n```\n\n\
            > @bob:example.org\n\n@unknown:example.org";
        assert_eq!(explicit_mentions(body, &members), [alice].into_iter().collect());
        assert!(explicit_mentions("@alice:example.org:8448", &members).is_empty());
    }

    #[test]
    fn explicit_mentions_survive_reply_thread_and_edit_relations() {
        use matrix_sdk::ruma::events::room::message::RoomMessageEventContent;
        let explicit: OwnedUserId = "@notify:example.org".try_into().unwrap();
        let message = mock_message1();
        let MessageEvent::Original(original, _) = message.event else {
            panic!("original fixture")
        };
        let content = RoomMessageEventContent::text_plain("Hi @notify:example.org")
            .add_mentions(Mentions::with_user_ids([explicit.clone()]));
        let reply =
            content
                .clone()
                .make_reply_to(original.as_ref(), ForwardThread::Yes, AddMentions::Yes);
        assert!(reply.mentions.as_ref().unwrap().user_ids.contains(&explicit));
        assert!(reply.mentions.as_ref().unwrap().user_ids.contains(&original.sender));
        let thread = content.clone().make_for_thread(
            original.as_ref(),
            ReplyWithinThread::No,
            AddMentions::Yes,
        );
        assert!(thread.mentions.as_ref().unwrap().user_ids.contains(&explicit));
        let edit = content.make_replacement(original.as_ref());
        let json = serde_json::to_value(edit).unwrap();
        assert_eq!(json["m.new_content"]["m.mentions"]["user_ids"][0], explicit.as_str());
    }

    #[test]
    fn edited_text_and_aggregated_reactions_reach_the_widget_model() {
        let mut settings = mock_settings();
        settings.user_id = TEST_USER1.clone();
        let mut info = mock_room();
        let mut message = mock_message1();
        if let MessageEvent::Original(_, edits) = &mut message.event {
            edits.insert(
                MSG5_KEY.clone(),
                serde_json::from_value(serde_json::json!({
                    "msgtype": "m.text", "body": "Updated **message**"
                }))
                .unwrap(),
            );
        }
        info.reactions.insert(
            MSG1_EVID.clone(),
            [
                (MSG2_EVID.clone(), ("👍".into(), TEST_USER2.clone(), None)),
                (MSG3_EVID.clone(), ("👍".into(), TEST_USER3.clone(), None)),
                (MSG4_EVID.clone(), ("🎉".into(), TEST_USER4.clone(), None)),
            ]
            .into_iter()
            .collect(),
        );
        let item = message_item(&message, &info, &settings);
        assert_eq!(item.body, "Updated **message**");
        assert!(item.own);
        assert!(!item.pending);
        assert_eq!(item.reactions.iter().find(|(emoji, _)| emoji == "👍").unwrap().1, 2);
        assert_eq!(item.reactions.len(), 2);
    }

    #[test]
    fn gallery_projection_preserves_order_caption_parent_identity_and_distinct_descriptors() {
        for caption in ["", "Holiday photos"] {
            let content = serde_json::from_value(serde_json::json!({
                "msgtype":"dm.filament.gallery", "body":caption,
                "itemtypes":[
                    {"itemtype":"m.image","body":"first.jpg","url":"mxc://example.org/original","info":{
                        "w":1600,"h":1200,"size":9000,"mimetype":"image/jpeg",
                        "thumbnail_url":"mxc://example.org/thumbnail","thumbnail_info":{"w":160,"h":120,"size":900,"mimetype":"image/png"}}},
                    {"itemtype":"m.file","body":"notes.txt","url":"mxc://example.org/notes"},
                    {"itemtype":"m.image","body":"second.png","url":"mxc://example.org/second"},
                    {"itemtype":"org.example.unknown","body":"unknown"}
                ]
            })).unwrap();
            let message = mock_room1_message(content, TEST_USER1.clone(), MSG1_KEY.clone());
            let item = message_item(&message, &mock_room(), &mock_settings());
            assert_eq!(item.id.as_deref(), Some(MSG1_EVID.as_str()));
            assert_eq!(
                item.body,
                if caption.is_empty() {
                    "[Gallery: 4 items]"
                } else {
                    caption
                }
            );
            assert!(!item.has_attachment, "a gallery is not one downloadable attachment");
            assert_eq!(item.gallery.iter().map(|item| item.index).collect::<Vec<_>>(), [
                0, 1, 2, 3
            ]);
            assert!(item.gallery[1].label.contains("notes.txt"));
            assert!(item.gallery[1].image.is_none());
            assert!(item.gallery[3].label.contains("org.example.unknown"));
            assert_eq!(item.gallery[0].image.as_ref().unwrap().width, Some(160));
            assert_eq!(item.gallery[0].full_image.as_ref().unwrap().width, Some(1600));
            assert_ne!(item.gallery[0].image, item.gallery[2].image);
            let mut reordered = item.clone();
            reordered.gallery.swap(0, 2);
            assert!(!messages_equal(std::slice::from_ref(&item), &[reordered]));
            let mut redacted = item.clone();
            redacted.gallery.clear();
            assert!(!messages_equal(&[item], &[redacted]));
        }
    }

    #[test]
    fn empty_gallery_has_a_visible_fallback() {
        let content = serde_json::from_value(
            serde_json::json!({"msgtype":"dm.filament.gallery","body":"","itemtypes":[]}),
        )
        .unwrap();
        let message = mock_room1_message(content, TEST_USER1.clone(), MSG1_KEY.clone());
        assert_eq!(message_body(&message.event), "[Gallery: 0 items]");
    }

    #[test]
    fn an_attachment_without_a_caption_still_has_visible_content() {
        let content = serde_json::from_value(serde_json::json!({
            "msgtype": "m.image", "body": "screenshot.png", "url": "mxc://example.org/image"
        }))
        .unwrap();
        let message = mock_room1_message(content, TEST_USER1.clone(), MSG1_KEY.clone());
        // The original body helper is empty for this case because its old HTML renderer supplied the label.
        assert!(message.event.body().is_empty());
        assert_eq!(message_body(&message.event), "[Image: screenshot.png]");
        assert!(message_item(&message, &mock_room(), &mock_settings()).has_attachment);
    }

    #[test]
    fn full_image_descriptor_keeps_the_original_source_and_geometry() {
        let content = serde_json::from_value(serde_json::json!({
            "msgtype":"m.image", "body":"landscape.jpg", "url":"mxc://example.org/original",
            "info":{
                "w":4000, "h":3000, "mimetype":"image/jpeg", "size":500000,
                "thumbnail_url":"mxc://example.org/thumbnail",
                "thumbnail_info":{"w":320,"h":240,"mimetype":"image/png","size":9000}
            }
        }))
        .unwrap();
        let message = mock_room1_message(content, TEST_USER1.clone(), MSG1_KEY.clone());
        let item = message_item(&message, &mock_room(), &mock_settings());
        let inline = item.image.expect("inline image descriptor");
        let full = item.full_image.expect("full image descriptor");
        assert_eq!(inline.width, Some(320));
        assert_eq!(inline.height, Some(240));
        assert_eq!(full.width, Some(4000));
        assert_eq!(full.height, Some(3000));
        assert_eq!(full.mime.as_deref(), Some("image/jpeg"));
        assert_eq!(full.size, Some(500000));
        assert!(
            matches!(&inline.source, MediaSource::Plain(uri) if uri.as_str() == "mxc://example.org/thumbnail")
        );
        assert!(
            matches!(&full.source, MediaSource::Plain(uri) if uri.as_str() == "mxc://example.org/original")
        );
    }

    #[test]
    fn external_video_copy_is_stable_collision_safe_and_independent_of_temporary_leases() {
        let directory = tempfile::tempdir().unwrap();
        let video =
            super::super::video::VideoFile::from_bytes(b"cached video bytes".to_vec(), "clip.mov")
                .unwrap();
        let temporary = video.path().to_owned();
        let first = save_video_download(directory.path(), "../../clip.mov", &video).unwrap();
        let second = save_video_download(directory.path(), "../../clip.mov", &video).unwrap();
        assert_ne!(first, second);
        assert_eq!(first.parent(), Some(directory.path().canonicalize().unwrap().as_path()));
        assert_eq!(std::fs::read(&first).unwrap(), b"cached video bytes");
        drop(video);
        assert!(!temporary.exists());
        assert_eq!(std::fs::read(&first).unwrap(), b"cached video bytes");
        assert_eq!(std::fs::read(&second).unwrap(), b"cached video bytes");
    }

    #[tokio::test]
    async fn backend_shutdown_drains_command_ownership_even_when_the_ui_queue_is_full() {
        let store = Arc::new(crate::store::StateStore::new(mock_store().await));
        let settings = mock_settings();
        let app = opentui::testing::TestApp::new(20, 3);
        for _ in 0..opentui::app::PROXY_CAPACITY {
            app.proxy().post(|_| {}).unwrap();
        }
        let mut backend = start(store, settings, app.proxy().into());
        let content = serde_json::from_value(serde_json::json!({
            "msgtype":"m.video", "body":"clip.mov", "url":"mxc://example.org/video"
        }))
        .unwrap();
        let message = mock_room1_message(content, TEST_USER1.clone(), MSG1_KEY.clone());
        let video = super::super::video::attachment(&message.event).unwrap();
        let file =
            super::super::video::VideoFile::from_bytes(b"fixture-video".to_vec(), "clip.mov")
                .unwrap();
        let path = file.path().to_owned();
        backend
            .tx
            .send(Intent::OpenVideoExternally {
                target: super::super::audio::Target {
                    view: ViewKey { room: TEST_ROOM1_ID.to_string(), thread: None },
                    event: MSG1_EVID.to_string(),
                    item: None,
                    owner: 3,
                },
                video,
                file: Some(file),
                owner: 3,
            })
            .unwrap();
        tokio::time::timeout(Duration::from_secs(1), backend.shutdown())
            .await
            .unwrap();
        assert!(!path.exists());
        assert!(backend.tasks.is_empty() && backend.command.is_none());
    }

    #[test]
    fn a_failed_download_copy_removes_its_partial_destination_without_overwriting_collisions() {
        use std::io::Write;
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("clip.mov"), b"existing copy").unwrap();
        let result = save_download_with(directory.path(), "clip.mov", |destination| {
            destination.write_all(b"partial copy")?;
            Err(std::io::Error::other("fixture copy failure"))
        });
        assert!(result.is_err());
        assert!(!directory.path().join("clip-1.mov").exists());
        assert_eq!(std::fs::read(directory.path().join("clip.mov")).unwrap(), b"existing copy");
    }

    #[test]
    fn download_names_stay_inside_the_directory_and_existing_files_are_preserved() {
        let directory = std::env::temp_dir().join(format!(
            "ode-download-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let first = save_download(&directory, "../../screenshot.png", b"first").unwrap();
        let second = save_download(&directory, "../../screenshot.png", b"second").unwrap();
        assert_eq!(first.parent(), Some(directory.canonicalize().unwrap().as_path()));
        assert_eq!(first.parent(), second.parent());
        assert_ne!(first, second);
        assert_eq!(std::fs::read(first).unwrap(), b"first");
        assert_eq!(std::fs::read(second).unwrap(), b"second");
        assert_eq!(safe_filename(".."), "attachment");
        assert_eq!(safe_filename(""), "attachment");
        assert!(safe_filename("emoji-🎉.png").contains('🎉'));
        assert!(safe_filename(&"🎉".repeat(100)).len() <= 200);
        std::fs::remove_dir_all(directory).unwrap();
    }

    #[tokio::test]
    async fn a_send_result_survives_a_full_ui_queue() {
        use opentui::app::PROXY_CAPACITY;
        use opentui::testing::TestApp;
        let app = TestApp::new(20, 3);
        let observed = Arc::new(std::sync::Mutex::new(None));
        let seen = observed.clone();
        app.on_message(move |_, event: &BackendEvent| {
            if let BackendEvent::Sent { nonce, result } = event {
                *seen.lock().unwrap() = Some((*nonce, result.clone()));
            }
        });
        let proxy = app.proxy();
        for _ in 0..PROXY_CAPACITY {
            proxy.post(|_| {}).unwrap();
        }
        let proxy = proxy.into();
        let task = tokio::spawn(async move {
            deliver(&proxy, BackendEvent::Sent { nonce: 42, result: Err("retry me".into()) }).await
        });
        tokio::time::sleep(Duration::from_millis(25)).await;
        assert!(!task.is_finished(), "the full queue must not silently discard a send outcome");
        app.advance(Duration::ZERO);
        assert!(task.await.unwrap());
        app.advance(Duration::ZERO);
        assert_eq!(*observed.lock().unwrap(), Some((42, Err("retry me".into()))));
    }

    #[tokio::test]
    async fn delivery_stops_when_the_frontend_closes() {
        let app = opentui::testing::TestApp::new(20, 3);
        let proxy = app.proxy();
        drop(app);
        assert!(!deliver(&proxy.into(), BackendEvent::Notice("closed".into())).await);
    }

    #[tokio::test]
    async fn selected_thread_contains_its_root_and_only_its_own_replies() {
        let mut store = mock_store().await;
        let info = store.application.rooms.get_mut(&*TEST_ROOM1_ID).unwrap();
        info.get_thread_mut(Some(MSG1_EVID.clone()))
            .insert(MSG3_KEY.clone(), mock_message3());
        let view = ViewKey {
            room: TEST_ROOM1_ID.to_string(),
            thread: Some(MSG1_EVID.to_string()),
        };
        let snapshot = snapshot(&store, Some(view.clone()), PAGE_SIZE);
        assert_eq!(snapshot.view, Some(view));
        assert_eq!(snapshot.messages.len(), 2);
        assert_eq!(snapshot.messages[0].id.as_deref(), Some(MSG1_EVID.as_str()));
        assert_eq!(snapshot.messages[1].body, "this\nis\na\nmultiline\nmessage");
        assert!(!snapshot.messages.iter().any(|message| message.body == "helium"));
    }

    #[tokio::test]
    async fn history_window_expands_without_reordering_messages() {
        let store = mock_store().await;
        let view = ViewKey { room: TEST_ROOM1_ID.to_string(), thread: None };
        let small = snapshot(&store, Some(view.clone()), 2);
        let expanded = snapshot(&store, Some(view), PAGE_SIZE);
        assert_eq!(small.messages.len(), 2);
        assert!(small.can_load_more);
        assert!(expanded.messages.len() > small.messages.len());
        assert_eq!(small.messages, expanded.messages[expanded.messages.len() - 2..]);
    }
    #[tokio::test]
    async fn decoded_rich_messages_project_concealed_body_raw_own_edit_and_safe_loaded_quotes() {
        use matrix_sdk::deserialized_responses::TimelineEvent;
        use matrix_sdk::ruma::serde::Raw;
        use serde_json::json;
        let fixture = reaction_fixture(false).await;
        let room = fixture.client.get_room(&TEST_ROOM1_ID).unwrap();
        let event = |id: &str, content: serde_json::Value| {
            TimelineEvent::from_plaintext(Raw::from_json(serde_json::value::to_raw_value(&json!({"type":"m.room.message","event_id":id,"sender":fixture.settings.user_id,"origin_server_ts":1,"content":content})).unwrap()))
        };
        crate::worker::project_cached_timeline(&room, &fixture.store, vec![
            event("$rich-target", json!({"msgtype":"m.text","body":"PRIVATE_OWN_EDIT","format":"org.matrix.custom.html","formatted_body":"Public <span data-mx-spoiler><b>PRIVATE_RICH</b><a href='https://private.example'>hidden link</a></span>"})),
            event("$rich-reply", json!({"msgtype":"m.text","body":"Answer","m.relates_to":{"m.in_reply_to":{"event_id":"$rich-target"}}})),
            event("$filename-only", json!({"msgtype":"m.file","body":"report.txt","url":"mxc://example/report","format":"com.example.unknown","formatted_body":"PRIVATE_IGNORED_NONCAPTION"})),
            event("$caption", json!({"msgtype":"m.file","body":"Plain caption","filename":"report.txt","url":"mxc://example/report","format":"org.matrix.custom.html","formatted_body":"<b>Rich caption</b>"})),
        ]).await;
        let mut prepared = PreparedRich::default();
        let draft = {
            let locked = fixture.store.lock().await;
            snapshot_cached(
                &locked,
                Some(ViewKey { room: room.room_id().to_string(), thread: None }),
                PAGE_SIZE,
                &mut ProjectionCache::default(),
                &mut prepared,
            )
        };
        let mut cache = super::super::formatted::Cache::default();
        let projected = prepared.finish(draft, &mut cache);
        let target = &projected.messages[0];
        assert_eq!(target.body, "Public [Spoiler]");
        assert_eq!(target.inspection_body.as_deref(), Some("Public [Spoiler]"));
        assert_eq!(target.edit_body.as_deref(), Some("PRIVATE_OWN_EDIT"));
        assert!(target.can_edit);
        let body = target.rich_body.as_ref().unwrap();
        assert!(body.visible(true).text.contains("PRIVATE_RICH"));
        assert!(body.visible(false).links.is_empty());
        assert_eq!(projected.messages[1].reply.as_ref().unwrap().body, "Public [Spoiler]");
        assert_eq!(projected.messages[2].body, "[File: report.txt]");
        assert!(projected.messages[2].inspection_body.is_none());
        assert!(projected.messages[2].rich_body.is_none());
        assert_eq!(projected.messages[3].body, "Rich caption\n[File: report.txt]");
        assert!(!format!("{projected:?}").contains("PRIVATE_"));

        let weak = Arc::downgrade(body);
        drop(projected);
        {
            let mut locked = fixture.store.lock().await;
            locked.application.get_room_info(TEST_ROOM1_ID.clone()).redact(serde_json::from_value(json!({"type":"m.room.redaction","event_id":"$redact-rich","sender":fixture.settings.user_id,"origin_server_ts":2,"redacts":"$rich-target","content":{}})).unwrap());
        }
        let mut prepared = PreparedRich::default();
        let draft = {
            let locked = fixture.store.lock().await;
            snapshot_cached(
                &locked,
                Some(ViewKey { room: room.room_id().to_string(), thread: None }),
                PAGE_SIZE,
                &mut ProjectionCache::default(),
                &mut prepared,
            )
        };
        let redacted = prepared.finish(draft, &mut cache);
        assert!(redacted.messages[0].rich_body.is_none());
        assert!(redacted.messages[0].edit_body.is_none());
        assert!(weak.upgrade().is_none(), "redaction must retire all formatting-cache references");
    }

    #[test]
    fn oversized_own_edit_sources_cannot_edit_a_controlled_formatted_placeholder() {
        let settings = mock_settings();
        let message = Message::from(serde_json::from_value::<crate::prelude::OriginalRoomMessageEvent>(serde_json::json!({"type":"m.room.message","event_id":"$large-rich","room_id":TEST_ROOM1_ID.as_str(),"sender":settings.user_id,"origin_server_ts":1,"content":{"msgtype":"m.text","body":"x".repeat(super::super::formatted::MAX_INPUT+1),"format":"org.matrix.custom.html","formatted_body":"<b>formatted</b>"}})).unwrap());
        let item = message_item(&message, &crate::base::RoomInfo::default(), &settings);
        assert!(!item.can_edit);
        assert!(item.edit_body.is_none());
        let mut prepared = PreparedRich::default();
        prepared.collect(0, &message, &crate::base::RoomInfo::default());
        let projected = prepared.finish(
            Snapshot { messages: vec![item], ..Default::default() },
            &mut super::super::formatted::Cache::default(),
        );
        assert_eq!(projected.messages[0].body, super::super::rich_text::FORMATTED_FALLBACK);
        assert!(projected.messages[0].rich_body.is_none());
    }
}
