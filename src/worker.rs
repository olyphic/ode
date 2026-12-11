// Modified for ode in 2026; derived from iamb. See NOTICE for attribution.
//! # Async Matrix Client Worker
//!
//! The worker thread handles asynchronous work, and can receive messages from the main thread that
//! block on a reply from the async worker.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::fmt::{Debug, Formatter};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};

use eyeball_im::VectorDiff;
use futures::stream::FuturesUnordered;
use futures::{FutureExt as _, StreamExt};
#[cfg(test)]
use matrix_sdk::authentication::matrix::MatrixSession;
use matrix_sdk::config::{RequestConfig, SyncSettings};
use matrix_sdk::deserialized_responses::{
    RawSyncOrStrippedState,
    TimelineEvent,
    TimelineEventKind,
};
use matrix_sdk::encryption::{BackupDownloadStrategy, EncryptionSettings};
use matrix_sdk::event_cache::{
    DecryptionRetryRequest,
    PaginationStatus,
    RoomEventCacheGenericUpdate,
    RoomEventCacheUpdate,
};
#[cfg(test)]
use matrix_sdk::event_cache::{RoomEventCache, Subscriber};
use matrix_sdk::event_handler::{Ctx, EventHandlerContext, EventHandlerData};
use matrix_sdk::notification_settings::{
    IsEncrypted,
    IsOneToOne,
    NotificationSettings,
    RoomNotificationMode,
};
use matrix_sdk::room::RoomMember;
use matrix_sdk::ruma::api::client::filter::{
    FilterDefinition,
    LazyLoadOptions,
    RoomEventFilter,
    RoomFilter,
};
use matrix_sdk::ruma::api::client::receipt::create_receipt::v3::ReceiptType as CreateReceiptType;
use matrix_sdk::ruma::events::key::verification::ready::{
    OriginalSyncKeyVerificationReadyEvent,
    ToDeviceKeyVerificationReadyEvent,
};
use matrix_sdk::ruma::events::key::verification::request::ToDeviceKeyVerificationRequestEvent;
use matrix_sdk::ruma::events::key::verification::start::{
    OriginalSyncKeyVerificationStartEvent,
    ToDeviceKeyVerificationStartEvent,
};
use matrix_sdk::ruma::events::poll::unstable_start::UnstablePollStartEventContent;
use matrix_sdk::ruma::events::presence::PresenceEvent;
use matrix_sdk::ruma::events::receipt::{ReceiptEventContent, ReceiptType};
use matrix_sdk::ruma::events::room::member::{MembershipState, OriginalSyncRoomMemberEvent};
use matrix_sdk::ruma::events::room::name::RoomNameEventContent;
use matrix_sdk::ruma::events::room::pinned_events::SyncRoomPinnedEventsEvent;
use matrix_sdk::ruma::events::room::redaction::RoomRedactionEvent;
use matrix_sdk::ruma::events::space::child::SpaceChildEventContent;
use matrix_sdk::ruma::events::typing::SyncTypingEvent;
use matrix_sdk::ruma::events::{
    AnyMessageLikeEvent,
    AnyMessageLikeEventContent,
    AnyTimelineEvent,
    MessageLikeEvent,
    SyncEphemeralRoomEvent,
    SyncMessageLikeEvent,
    SyncStateEvent,
};
use matrix_sdk::ruma::presence::PresenceState;
use matrix_sdk::send_queue::{LocalEcho, LocalEchoContent, RoomSendQueueUpdate, SendQueueUpdate};
use matrix_sdk::{
    AuthApi,
    ClientBuildError,
    Error as MatrixError,
    RoomDisplayName,
    RoomMemberships,
    reqwest,
};
use matrix_sdk_base::RoomStateFilter;
use matrix_sdk_base::store::QueueWedgeError;
#[cfg(test)]
use tokio::sync::Semaphore;
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::sync::watch;
use tokio::task::JoinHandle;
use tracing::{Instrument as _, warn};

use crate::base::{EchoLocation, MessageNeed};
use crate::config::ProxyUrl;
use crate::notifications::register_notifications;
use crate::prelude::*;
use crate::verifications;

const DEFAULT_ENCRYPTION_SETTINGS: EncryptionSettings = EncryptionSettings {
    auto_enable_cross_signing: true,
    auto_enable_backups: true,
    backup_download_strategy: BackupDownloadStrategy::AfterDecryptionFailure,
};

const ODE_USER_AGENT: &str = "ode";
const MIN_MSG_LOAD: u16 = 50;

/// How long to wait before retrying receipts that we failed to send.
const RECEIPT_RETRY_INTERVAL: Duration = Duration::from_secs(2);

/// Status of the owned background sync loop; cached room data and unrelated task errors do not
/// imply connectivity. This backend type is independent of either terminal frontend.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SyncConnectionState {
    #[default]
    Connecting,
    Connected,
    Disconnected,
    SessionExpired,
}

fn publish_connection(status: &watch::Sender<SyncConnectionState>, state: SyncConnectionState) {
    status.send_if_modified(|previous| {
        // A final SDK authentication failure requires reauthentication. In-flight successes or
        // shutdown must not turn that account back into an ordinary offline/connected session.
        if *previous == SyncConnectionState::SessionExpired {
            return false;
        }
        if *previous == state {
            return false;
        }
        *previous = state;
        true
    });
}

/// Cooperative worker cancellation. Idle waits and the SDK's explicit sync transport seam may
/// stop promptly; state/crypto processing and issued writes retain their credential owner.
#[derive(Clone)]
struct WorkerStop(
    watch::Sender<bool>,
    Arc<std::sync::Mutex<Option<crate::desktop_notifications::Producer>>>,
);

impl Default for WorkerStop {
    fn default() -> Self {
        Self(watch::channel(false).0, Default::default())
    }
}

impl WorkerStop {
    fn stop(&self) {
        if let Some(producer) = self.1.lock().expect("notification producer").as_ref() {
            producer.retire();
        }
        self.0.send_replace(true);
    }

    fn stopped(&self) -> bool {
        *self.0.borrow()
    }

    async fn cancelled(&self) {
        let mut receiver = self.0.subscribe();
        while !*receiver.borrow_and_update() {
            if receiver.changed().await.is_err() {
                return;
            }
        }
    }

    async fn idle<T>(&self, future: impl std::future::Future<Output = T>) -> Option<T> {
        tokio::select! {
            biased;
            _ = self.cancelled() => None,
            value = future => Some(value),
        }
    }
}

async fn sync_forever(
    client: Client,
    status: watch::Sender<SyncConnectionState>,
    retry_delay: Duration,
    stop: WorkerStop,
    receipts: Option<ReceiptSender>,
) {
    let mut settings = SyncSettings::default();
    let mut last_sync_time: Option<Instant> = None;
    while !stop.stopped() && *status.borrow() != SyncConnectionState::SessionExpired {
        // Cancel only the long-poll transport through the SDK's typed seam. Its outgoing crypto
        // and response processing still settle normally. Any admitted token rotation survives
        // cancellation and remains covered by settle_worker's refresh barrier and profile lease.
        let result = match client.sync_once_with_cancelled(settings.clone(), stop.cancelled()).await
        {
            Ok(Some(response)) => Ok(response),
            Ok(None) => break,
            Err(error) => Err(error),
        };
        if result.as_ref().is_err_and(is_expired_session_error) {
            if let Some(receipts) = &receipts {
                receipts.close(CloseReason::SessionExpired);
            }
            publish_connection(&status, SyncConnectionState::SessionExpired);
            return;
        }
        publish_connection(
            &status,
            if result.is_ok() {
                SyncConnectionState::Connected
            } else {
                SyncConnectionState::Disconnected
            },
        );
        if let Ok(response) = result {
            settings = settings.token(response.next_batch);
            // Match Client::delay_sync: suppress tight polling when a server ignores long-poll
            // timeouts, while making the idle delay cooperative.
            let now = Instant::now();
            if last_sync_time
                .is_some_and(|previous| now.duration_since(previous) <= Duration::from_secs(1)) &&
                stop.idle(tokio::time::sleep(Duration::from_secs(1))).await.is_none()
            {
                break;
            }
            last_sync_time = Some(now);
        } else {
            last_sync_time = None;
            if stop.idle(tokio::time::sleep(retry_delay)).await.is_none() {
                break;
            }
        }
    }
    publish_connection(&status, SyncConnectionState::Disconnected);
}

fn is_expired_session_error(error: &matrix_sdk::Error) -> bool {
    fn http(error: &matrix_sdk::HttpError) -> bool {
        if matches!(
            error.client_api_error_kind(),
            Some(matrix_sdk::ruma::api::error::ErrorKind::UnknownToken { .. })
        ) {
            return true;
        }
        match error {
            matrix_sdk::HttpError::RefreshToken(matrix_sdk::RefreshTokenError::MatrixAuth(
                error,
            )) |
            matrix_sdk::HttpError::Cached(error) => http(error),
            matrix_sdk::HttpError::RefreshToken(
                matrix_sdk::RefreshTokenError::RefreshTokenRequired,
            ) => true,
            _ => false,
        }
    }
    matches!(error, matrix_sdk::Error::Http(error) if http(error))
}

type ReceiptKey = (OwnedRoomId, ReceiptThread, ReceiptType);
type ReceiptUpdate = (OwnedRoomId, ReceiptThread, ReceiptType, OwnedEventId);

#[path = "receipt_delivery.rs"]
pub(crate) mod receipt_delivery;
use receipt_delivery::{CloseReason, ReceiptReceiver};
pub use receipt_delivery::{ReceiptAdmission, ReceiptError, ReceiptSender};

#[derive(Clone, Copy, Default)]
struct EventProvenance {
    was_encrypted: bool,
    sender_can_redact: bool,
}

impl From<bool> for EventProvenance {
    fn from(was_encrypted: bool) -> Self {
        Self { was_encrypted, sender_can_redact: false }
    }
}

type MessageAndReceipts = (AnyTimelineEvent, Vec<(ReceiptThread, OwnedUserId)>, EventProvenance);
type MessageFetchResult = OdeResult<bool>;

/// Application decode results preserve SDK identity without inventing a Matrix event type.
enum DecodedTimelineEntry {
    Event(Box<AnyTimelineEvent>),
    Fallback {
        message: Message,
        hidden: bool,
        thread: Option<OwnedEventId>,
        is_state: bool,
    },
    InvalidEnvelope,
}

impl DecodedTimelineEntry {
    fn event(&self) -> Option<&AnyTimelineEvent> {
        match self {
            Self::Event(event) => Some(event),
            _ => None,
        }
    }
    fn event_id(&self) -> Option<&EventId> {
        match self {
            Self::Event(event) => Some(event.event_id()),
            Self::Fallback { message, .. } => message.event.event_id(),
            Self::InvalidEnvelope => None,
        }
    }
    fn sender(&self) -> Option<&UserId> {
        match self {
            Self::Event(event) => Some(event.sender()),
            Self::Fallback { message, .. } => Some(&message.sender),
            Self::InvalidEnvelope => None,
        }
    }
}

type DecodedAndReceipts =
    (DecodedTimelineEntry, Vec<(ReceiptThread, OwnedUserId)>, EventProvenance);

#[derive(serde::Deserialize)]
struct FallbackEnvelope {
    #[serde(rename = "type")]
    event_type: String,
    event_id: OwnedEventId,
    sender: OwnedUserId,
    origin_server_ts: MilliSecondsSinceUnixEpoch,
    room_id: Option<OwnedRoomId>,
}

fn fallback_entry(room: &MatrixRoom, event: &TimelineEvent, invalid: bool) -> DecodedTimelineEntry {
    use crate::backend::event_policy::{Disposition, classify_type, technical_type};
    let Ok(envelope) = serde_json::from_str::<FallbackEnvelope>(event.raw().json().get()) else {
        return DecodedTimelineEntry::InvalidEnvelope;
    };
    if envelope.room_id.as_deref().is_some_and(|id| id != room.room_id()) ||
        envelope.event_type.is_empty()
    {
        return DecodedTimelineEntry::InvalidEnvelope;
    }
    let content = event.raw().get_field::<serde_json::Value>("content").ok().flatten();
    let relation = content.as_ref().and_then(|content| content.get("m.relates_to"));
    let rel_type = relation
        .and_then(|relation| relation.get("rel_type"))
        .and_then(serde_json::Value::as_str);
    let policy = classify_type(&envelope.event_type);
    let hidden = matches!(policy, Disposition::HiddenControl | Disposition::Relation) ||
        (rel_type == Some("m.replace") &&
            matches!(
                envelope.event_type.as_str(),
                "m.room.message" | "m.poll.start" | "org.matrix.msc3381.poll.start"
            ));
    let thread = matrix_sdk::event_cache::retained_relation(event)
        .filter(|relation| relation.relation_type == "m.thread")
        .map(|relation| relation.target)
        .or_else(|| {
            (rel_type == Some("m.thread"))
                .then(|| relation?.get("event_id")?.as_str()?.try_into().ok())
                .flatten()
        });
    let is_state = event
        .raw()
        .get_field::<serde_json::Value>("state_key")
        .ok()
        .flatten()
        .is_some();
    let redacted = event
        .raw()
        .get_field::<serde_json::Value>("unsigned")
        .ok()
        .flatten()
        .is_some_and(|unsigned| unsigned.get("redacted_because").is_some());
    let event = if redacted {
        MessageEvent::Redacted(envelope.event_id, None)
    } else {
        MessageEvent::ContentFallback(Box::new(crate::message::ContentFallback {
            event_id: envelope.event_id,
            event_type: technical_type(&envelope.event_type),
            message_type: content
                .as_ref()
                .and_then(|content| content.get("msgtype"))
                .and_then(serde_json::Value::as_str)
                .map(technical_type),
            invalid,
        }))
    };
    DecodedTimelineEntry::Fallback {
        message: Message::new(event, envelope.sender, envelope.origin_server_ts.into()),
        hidden,
        thread,
        is_state,
    }
}

fn any_timeline_event_thread(item: &AnyTimelineEvent) -> Option<OwnedEventId> {
    let AnyTimelineEvent::MessageLike(item) = item else {
        return None;
    };
    let relation = match item {
        AnyMessageLikeEvent::RoomEncrypted(MessageLikeEvent::Original(ev)) => {
            ev.content.relates_to.clone()?
        },
        AnyMessageLikeEvent::Location(MessageLikeEvent::Original(ev)) => {
            ev.content.relates_to.clone()?.into()
        },
        AnyMessageLikeEvent::Message(MessageLikeEvent::Original(ev)) => {
            ev.content.relates_to.clone()?.into()
        },
        AnyMessageLikeEvent::PollStart(MessageLikeEvent::Original(ev)) => {
            ev.content.relates_to.clone()?.into()
        },
        AnyMessageLikeEvent::UnstablePollStart(MessageLikeEvent::Original(ev)) => {
            match &ev.content {
                UnstablePollStartEventContent::New(ev) => ev.relates_to.clone()?.into(),
                _ => return None,
            }
        },
        AnyMessageLikeEvent::RoomMessage(MessageLikeEvent::Original(ev)) => {
            ev.content.relates_to.clone()?.into()
        },
        AnyMessageLikeEvent::Sticker(MessageLikeEvent::Original(ev)) => {
            ev.content.relates_to.clone()?.into()
        },
        _ => return None,
    };

    match relation {
        EncryptedRelation::Thread(thread) => Some(thread.event_id),
        _ => None,
    }
}

/// Restore both public receipt categories. A thread's root lives in the main timeline, but can
/// itself anchor a receipt for that thread, so include that category when loading main events.
async fn load_public_event_receipts(
    room: &MatrixRoom,
    event_id: &EventId,
    thread: ReceiptThread,
) -> Vec<(ReceiptThread, OwnedUserId)> {
    let mut categories = vec![thread.clone(), ReceiptThread::Unthreaded];
    if thread == ReceiptThread::Main {
        categories.push(ReceiptThread::Thread(event_id.to_owned()));
    }
    let mut result = Vec::new();
    for category in categories {
        match room.load_event_receipts(ReceiptType::Read, &category, event_id).await {
            Ok(receipts) => {
                result.extend(receipts.into_iter().map(|(user, _)| (category.clone(), user)));
            },
            Err(error) => tracing::warn!(?event_id, "failed to get public event receipts: {error}"),
        }
    }
    result
}

#[derive(Debug)]
enum Plan {
    Messages(OwnedRoomId, Vec<MessageNeed>),
    Members(OwnedRoomId),
    Pinned(OwnedRoomId, Vec<OwnedEventId>),
}

async fn load_plans(store: &AsyncProgramStore) -> Vec<Plan> {
    let mut locked = store.lock().await;
    let ChatStore { need_load, rooms, .. } = &mut locked.application;
    let mut plan = Vec::with_capacity(need_load.rooms() * 2);

    for (room_id, need) in need_load.room_needs() {
        if need.pinned {
            let missing = rooms.get_or_default(room_id.clone()).missing_pinned();

            if !missing.is_empty() {
                plan.push(Plan::Pinned(room_id.to_owned(), missing));
            }
        }
        if let Some(message_need) = need.messages {
            let info = rooms.get_or_default(room_id.clone());

            if !info.recently_fetched() && !info.fetching {
                if info.reached_timeline_start {
                    continue;
                }

                info.fetch_last = Instant::now().into();
                info.fetching = true;

                plan.push(Plan::Messages(room_id.to_owned(), message_need));
            } else {
                need_load.need_messages_all(room_id.clone(), message_need);
            }
        }
        if need.members {
            plan.push(Plan::Members(room_id.to_owned()));
        }
    }

    return plan;
}

fn history_room_retained(app: &ChatStore, room: &RoomId) -> bool {
    app.history.recent.iter().any(|retained| retained == room)
}

async fn run_plan(client: &Client, store: &AsyncProgramStore, plan: Plan, stop: &WorkerStop) {
    if stop.stopped() {
        return;
    }
    let planned_room = match &plan {
        Plan::Messages(room, _) | Plan::Members(room) | Plan::Pinned(room, _) => room,
    };
    if !history_room_retained(&store.lock().await.application, planned_room) {
        return;
    }
    match plan {
        Plan::Messages(room_id, message_need) => {
            let Some(room) = client.get_room(&room_id) else {
                warn!(room_id = room_id.as_str(), "Room not found in cache");
                store
                    .lock()
                    .await
                    .application
                    .need_load
                    .need_messages_all(room_id, message_need);
                return;
            };

            let res = load_older_one(&room, stop).await;
            let mut locked = store.lock().await;
            load_insert(room_id, res, locked.deref_mut(), message_need);
        },
        Plan::Members(room_id) => {
            let res = members_load(client, &room_id).await;
            let users = res
                .as_ref()
                .map(|members| {
                    members.iter().map(|member| member.user_id.clone()).collect::<Vec<_>>()
                })
                .unwrap_or_default();
            let presences =
                client.state_store().get_presence_events(&users).await.unwrap_or_default();
            let mut locked = store.lock().await;
            if !history_room_retained(&locked.application, &room_id) {
                return;
            }
            members_insert(room_id, res, locked.deref_mut());
            for presence in presences.into_iter().filter_map(|event| event.deserialize().ok()) {
                if locked.application.presences.get(&presence.sender) !=
                    Some(&presence.content.presence)
                {
                    locked
                        .application
                        .presences
                        .insert(presence.sender, presence.content.presence);
                }
            }
        },
        Plan::Pinned(room_id, event_ids) => {
            let msgs = pinned_load(client, &room_id, event_ids, stop).await;
            let mut locked = store.lock().await;
            if !history_room_retained(&locked.application, &room_id) {
                return;
            }
            let info = locked.application.get_room_info(room_id);

            for (event_id, msg) in msgs {
                info.insert_pinned(event_id, msg);
            }
        },
    }
}

async fn pinned_load(
    client: &Client,
    room_id: &RoomId,
    event_ids: Vec<OwnedEventId>,
    stop: &WorkerStop,
) -> Vec<(OwnedEventId, Option<Message>)> {
    let Some(room) = client.get_room(room_id) else {
        return vec![];
    };

    let mut msgs = vec![];

    for event_id in event_ids {
        if stop.stopped() {
            break;
        }
        let msg = pinned_load_one(&room, room_id, &event_id).await;
        msgs.push((event_id, msg));
    }

    msgs
}

async fn pinned_load_one(
    room: &MatrixRoom,
    room_id: &RoomId,
    event_id: &EventId,
) -> Option<Message> {
    let ev = room
        .load_or_fetch_event(event_id, None)
        .await
        .inspect_err(|e| warn!(?event_id, "failed to fetch pinned event: {e}"))
        .ok()?;

    let msg = match ev.into_raw().deserialize().ok()?.into_full_event(room_id.to_owned()) {
        AnyTimelineEvent::MessageLike(AnyMessageLikeEvent::RoomMessage(ev)) => ev.into(),
        AnyTimelineEvent::MessageLike(AnyMessageLikeEvent::RoomEncrypted(ev)) => ev.into(),
        AnyTimelineEvent::MessageLike(AnyMessageLikeEvent::Sticker(ev)) => ev.into(),
        AnyTimelineEvent::MessageLike(_) => return None,
        AnyTimelineEvent::State(ev) => Message::from(AnySyncStateEvent::from(ev)),
    };

    Some(msg)
}

/// Build an isolated projection of explicitly requested context without making it a timeline
/// position or read observation. Reuses normal validation/edits/decryption semantics.
pub(crate) fn reply_context_projection(
    room: &MatrixRoom,
    events: Vec<TimelineEvent>,
    settings: &ApplicationSettings,
) -> RoomInfo {
    let scopes = raw_thread_scopes(&events);
    let hidden = raw_hidden_relations(&events);
    let order = events
        .iter()
        .filter_map(|event| event.event_id().map(ToOwned::to_owned))
        .collect();
    let messages = decode_timeline_events(room, events)
        .into_iter()
        .map(|(event, encrypted)| {
            (event, Vec::new(), EventProvenance {
                was_encrypted: encrypted,
                sender_can_redact: false,
            })
        })
        .collect();
    let mut info = RoomInfo::default();
    info.reset_remote_timeline(order);
    info.timeline_scopes = scopes;
    info.hidden_relations = hidden;
    let mut settings = settings.clone();
    settings.tunables.state_event_display = true;
    insert_decoded_msgs_and_receipts(messages, &mut info, &mut BTreeMap::new(), &settings);
    info
}

fn decode_timeline_events(
    room: &MatrixRoom,
    events: Vec<TimelineEvent>,
) -> Vec<(DecodedTimelineEntry, bool)> {
    let mut msgs = Vec::with_capacity(events.len());
    let mut redecryption_requests = BTreeSet::new();
    for event in events {
        let was_encrypted = matches!(&event.kind, TimelineEventKind::Decrypted(_));
        if let TimelineEventKind::UnableToDecrypt { utd_info, .. } = &event.kind &&
            let Some(session_id) = &utd_info.session_id
        {
            redecryption_requests.insert(session_id.to_owned());
        }
        let decoded = match &event.kind {
            TimelineEventKind::Decrypted(decrypted) => decrypted.event.deserialize(),
            TimelineEventKind::UnableToDecrypt { event, .. } |
            TimelineEventKind::PlainText { event } => {
                event
                    .deserialize()
                    .map(|event| event.into_full_event(room.room_id().to_owned()))
            },
        };
        let entry = match decoded {
            Ok(decoded)
                if crate::backend::event_policy::classify(&decoded, true) ==
                    crate::backend::event_policy::Disposition::UnsupportedContent &&
                    !matches!(
                        &decoded,
                        AnyTimelineEvent::MessageLike(AnyMessageLikeEvent::RoomMessage(_))
                    ) =>
            {
                fallback_entry(room, &event, false)
            },
            Ok(decoded) => DecodedTimelineEntry::Event(Box::new(decoded)),
            Err(_) => {
                warn!(
                    disposition = ?crate::backend::event_policy::Disposition::Invalid,
                    room_id = room.room_id().as_str(),
                    "Received a Matrix event with invalid content"
                );
                fallback_entry(room, &event, true)
            },
        };
        msgs.push((entry, was_encrypted));
    }
    if !redecryption_requests.is_empty() {
        room.client().event_cache().request_decryption(DecryptionRetryRequest {
            room_id: room.room_id().to_owned(),
            utd_session_ids: redecryption_requests,
            refresh_info_session_ids: Default::default(),
        });
    }
    msgs
}

/// A relation inherits the receipt scope of its target, rather than the relation event ID.
fn timeline_relation_target(event: &AnyTimelineEvent) -> Option<&EventId> {
    match event {
        AnyTimelineEvent::MessageLike(AnyMessageLikeEvent::Reaction(
            MessageLikeEvent::Original(event),
        )) => Some(&event.content.relates_to.event_id),
        AnyTimelineEvent::MessageLike(AnyMessageLikeEvent::RoomMessage(
            MessageLikeEvent::Original(event),
        )) => {
            match event.content.relates_to.as_ref() {
                Some(Relation::Replacement(replacement)) => Some(&replacement.event_id),
                _ => None,
            }
        },
        _ => None,
    }
}

/// Resolve relation chains before receipt lookups. Targets may occur later in a cache snapshot;
/// a bounded iterative walk with memoization avoids recursion and repeated history traversal.
fn resolve_timeline_scopes<'a>(
    events: impl IntoIterator<Item = &'a AnyTimelineEvent>,
    scopes: &mut HashMap<OwnedEventId, ReceiptThread>,
) {
    let mut targets = HashMap::new();
    for event in events {
        let id = event.event_id().to_owned();
        if let Some(root) = any_timeline_event_thread(event) {
            scopes.insert(id, ReceiptThread::Thread(root));
        } else if let Some(target) = timeline_relation_target(event) {
            targets.insert(id, target.to_owned());
        } else if matches!(event, AnyTimelineEvent::MessageLike(event) if event.is_redacted()) {
            scopes.entry(id).or_insert(ReceiptThread::Main);
        } else {
            scopes.insert(id, ReceiptThread::Main);
        }
    }
    let mut resolved = HashSet::new();
    for id in targets.keys() {
        let mut path = Vec::new();
        let mut visiting = HashSet::new();
        let mut cursor = id;
        let scope = loop {
            if resolved.contains(cursor) || !targets.contains_key(cursor) {
                break scopes.get(cursor).cloned();
            }
            if !visiting.insert(cursor.clone()) {
                break None;
            }
            path.push(cursor.clone());
            cursor = &targets[cursor];
        }
        .or_else(|| scopes.get(id).cloned())
        .unwrap_or(ReceiptThread::Main);
        for id in path {
            scopes.insert(id.clone(), scope.clone());
            resolved.insert(id);
        }
    }
}

async fn hydrate_timeline_receipts(
    room: &MatrixRoom,
    events: Vec<(DecodedTimelineEntry, bool)>,
    scopes: &mut HashMap<OwnedEventId, ReceiptThread>,
) -> Vec<DecodedAndReceipts> {
    for (entry, _) in &events {
        if let DecodedTimelineEntry::Fallback { message, thread, .. } = entry &&
            let Some(event) = message.event.event_id()
        {
            scopes.entry(event.to_owned()).or_insert_with(|| {
                thread.clone().map_or(ReceiptThread::Main, ReceiptThread::Thread)
            });
        }
    }
    resolve_timeline_scopes(events.iter().filter_map(|(entry, _)| entry.event()), scopes);
    let has_poll_end = events.iter().filter_map(|(entry, _)| entry.event()).any(|event| {
        matches!(
            event,
            AnyTimelineEvent::MessageLike(
                AnyMessageLikeEvent::PollEnd(_) | AnyMessageLikeEvent::UnstablePollEnd(_)
            )
        )
    });
    let power_levels = if has_poll_end {
        room.power_levels().await.ok()
    } else {
        None
    };
    let mut messages = Vec::with_capacity(events.len());
    for (entry, was_encrypted) in events {
        let receipts = if let Some(id) = entry.event_id() {
            load_public_event_receipts(
                room,
                id,
                scopes.get(id).cloned().unwrap_or(ReceiptThread::Main),
            )
            .await
        } else {
            Vec::new()
        };
        let sender_can_redact = entry.sender().is_some_and(|sender| {
            power_levels
                .as_ref()
                .is_some_and(|levels| levels.user_can_redact_event_of_other(sender))
        });
        messages.push((entry, receipts, EventProvenance { was_encrypted, sender_can_redact }));
    }
    messages
}

#[cfg(test)]
async fn get_receipts_for_timeline_events(
    room: &MatrixRoom,
    events: Vec<TimelineEvent>,
) -> Vec<MessageAndReceipts> {
    let mut scopes = raw_thread_scopes(&events);
    hydrate_timeline_receipts(room, decode_timeline_events(room, events), &mut scopes)
        .await
        .into_iter()
        .filter_map(|(entry, receipts, provenance)| {
            match entry {
                DecodedTimelineEntry::Event(event) => Some((*event, receipts, provenance)),
                _ => None,
            }
        })
        .collect()
}

async fn load_older_one(room: &MatrixRoom, stop: &WorkerStop) -> MessageFetchResult {
    if stop.stopped() {
        return Ok(false);
    }
    // Update cached encryption state. This is a noop if the state is already cached.
    let _ = room.request_encryption_state().await;
    if stop.stopped() {
        return Ok(false);
    }

    let (cache, _drop_handle) = room.event_cache().await.map_err(OdeError::from)?;
    // Keep one subscriber alive until every admitted page settles. Dropping the last UI observer
    // on shutdown otherwise auto-shrinks the cache mid-request, making the SDK retry a reset page.
    let (_, _pagination_pin) = cache.subscribe().await.map_err(OdeError::from)?;
    let mut event_count = 0usize;
    let mut reached_start = false;
    // SDK run_backwards_until loops internally, including on an empty/nonprogressing page.
    // Own each page so shutdown can stop before another authenticated request. A bounded pass
    // also prevents a broken/filtered history endpoint from monopolizing background loading.
    const MAX_PAGINATION_BATCHES_PER_LOAD: usize = 16;
    for _ in 0..MAX_PAGINATION_BATCHES_PER_LOAD {
        if stop.stopped() {
            break;
        }
        let outcome = cache
            .pagination()
            .run_backwards_once(MIN_MSG_LOAD)
            .await
            .map_err(OdeError::from)?;
        reached_start = outcome.reached_start;
        event_count += outcome.events.len();
        if reached_start || event_count >= MIN_MSG_LOAD as usize {
            break;
        }
    }
    // Received pages remain in the SDK cache; its subscriber is the only projection writer.
    Ok(reached_start)
}

fn insert_decoded_msgs_and_receipts(
    entries: Vec<DecodedAndReceipts>,
    info: &mut RoomInfo,
    presences: &mut BTreeMap<OwnedUserId, PresenceState>,
    settings: &ApplicationSettings,
) {
    for (entry, receipts, provenance) in entries {
        match entry {
            DecodedTimelineEntry::Event(event) => {
                insert_typed_message((*event, receipts, provenance), info, presences, settings)
            },
            DecodedTimelineEntry::InvalidEnvelope => info.content_warning = true,
            DecodedTimelineEntry::Fallback { mut message, hidden, thread, is_state } => {
                let event_id =
                    message.event.event_id().expect("validated fallback identity").to_owned();
                let thread = thread.or_else(|| {
                    info.get_receipt_thread(&event_id).and_then(|scope| {
                        if let ReceiptThread::Thread(root) = scope {
                            Some(root)
                        } else {
                            None
                        }
                    })
                });
                info.timeline_scopes.entry(event_id.clone()).or_insert_with(|| {
                    thread.clone().map_or(ReceiptThread::Main, ReceiptThread::Thread)
                });
                if hidden {
                    info.hidden_relations.insert(event_id.clone());
                } else if !is_state || settings.tunables.state_event_display {
                    presences.entry(message.sender.clone()).or_default();
                    message.was_encrypted = provenance.was_encrypted;
                    info.insert_content_fallback(message, thread);
                }
                for (scope, sender) in receipts {
                    info.set_receipt(scope, sender, event_id.clone());
                }
            },
        }
    }
}

#[cfg(test)]
fn insert_msgs_and_receipts(
    msgs: Vec<MessageAndReceipts>,
    info: &mut RoomInfo,
    presences: &mut BTreeMap<OwnedUserId, PresenceState>,
    settings: &ApplicationSettings,
) {
    for message in msgs {
        insert_typed_message(message, info, presences, settings);
    }
}

fn insert_typed_message(
    message: MessageAndReceipts,
    info: &mut RoomInfo,
    presences: &mut BTreeMap<OwnedUserId, PresenceState>,
    settings: &ApplicationSettings,
) {
    let (msg, receipts, provenance) = message;
    let disposition =
        crate::backend::event_policy::classify(&msg, settings.tunables.state_event_display);
    let was_encrypted = provenance.was_encrypted;
    let event_id = msg.event_id().to_owned();
    let sender = msg.sender().to_owned();
    let _ = presences.get_or_default(sender);
    let target = timeline_relation_target(&msg);
    let scope = any_timeline_event_thread(&msg)
        .map(ReceiptThread::Thread)
        .or_else(|| target.and_then(|id| info.get_receipt_thread(id)))
        .or_else(|| {
            let redacted = match &msg {
                AnyTimelineEvent::MessageLike(event) => event.is_redacted(),
                _ => false,
            };
            redacted.then(|| info.timeline_scopes.get(&event_id).cloned()).flatten()
        })
        .unwrap_or(ReceiptThread::Main);
    info.timeline_scopes.insert(event_id.clone(), scope);

    let hidden_redaction = info.hidden_relations.contains(&event_id) &&
        matches!(&msg, AnyTimelineEvent::MessageLike(event) if event.is_redacted());
    if !hidden_redaction {
        match msg {
            AnyTimelineEvent::MessageLike(AnyMessageLikeEvent::RoomEncrypted(msg)) => {
                info.insert_encrypted(msg);
            },
            AnyTimelineEvent::MessageLike(AnyMessageLikeEvent::RoomMessage(msg)) => {
                info.insert_message_with_encryption(msg, settings, was_encrypted);
            },
            AnyTimelineEvent::MessageLike(AnyMessageLikeEvent::Reaction(ev)) => {
                info.insert_reaction(ev);
            },
            AnyTimelineEvent::MessageLike(AnyMessageLikeEvent::Sticker(ev)) => {
                info.insert_sticker(ev);
            },
            AnyTimelineEvent::MessageLike(AnyMessageLikeEvent::RoomRedaction(
                RoomRedactionEvent::Original(ev),
            )) => {
                info.redact(ev.into());
            },
            AnyTimelineEvent::MessageLike(AnyMessageLikeEvent::PollStart(ev)) => {
                info.insert_poll_start_with_encryption(ev, &settings.user_id, was_encrypted);
            },
            AnyTimelineEvent::MessageLike(AnyMessageLikeEvent::UnstablePollStart(ev)) => {
                info.insert_unstable_poll_start_with_encryption(
                    ev,
                    &settings.user_id,
                    was_encrypted,
                );
            },
            AnyTimelineEvent::MessageLike(AnyMessageLikeEvent::PollResponse(ev)) => {
                if let MessageLikeEvent::Original(ev) = ev {
                    info.insert_poll_relation_with_provenance(
                        ev.into(),
                        was_encrypted,
                        provenance.sender_can_redact,
                    );
                }
            },
            AnyTimelineEvent::MessageLike(AnyMessageLikeEvent::UnstablePollResponse(ev)) => {
                if let MessageLikeEvent::Original(ev) = ev {
                    info.insert_unstable_poll_relation_with_provenance(
                        ev.into(),
                        was_encrypted,
                        provenance.sender_can_redact,
                    );
                }
            },
            AnyTimelineEvent::MessageLike(AnyMessageLikeEvent::PollEnd(ev)) => {
                if let MessageLikeEvent::Original(ev) = ev {
                    info.insert_poll_relation_with_provenance(
                        ev.into(),
                        was_encrypted,
                        provenance.sender_can_redact,
                    );
                }
            },
            AnyTimelineEvent::MessageLike(AnyMessageLikeEvent::UnstablePollEnd(ev)) => {
                if let MessageLikeEvent::Original(ev) = ev {
                    info.insert_unstable_poll_relation_with_provenance(
                        ev.into(),
                        was_encrypted,
                        provenance.sender_can_redact,
                    );
                }
            },
            AnyTimelineEvent::MessageLike(ev) => {
                tracing::trace!(
                    event_id = ev.event_id().as_str(),
                    ?disposition,
                    event_type = %crate::backend::event_policy::technical_type(&ev.event_type().to_string()),
                    "Ignoring protocol event"
                );
            },
            AnyTimelineEvent::State(msg) => {
                if settings.tunables.state_event_display {
                    info.insert_any_state(msg.into());
                }
            },
        }
    }
    if info
        .keys
        .get(&event_id)
        .is_some_and(|location| !matches!(location, crate::base::EventLocation::Message(..)))
    {
        info.hidden_relations.insert(event_id.clone());
    }
    // Explicit persisted receipts take precedence over the insertion's implicit sender receipt.
    for (thread, user_id) in receipts {
        info.set_receipt(thread, user_id, event_id.clone());
    }
}

fn load_insert(
    room_id: OwnedRoomId,
    res: MessageFetchResult,
    locked: &mut ProgramStore,
    message_needs: Vec<MessageNeed>,
) {
    let ChatStore { rooms, .. } = &mut locked.application;
    let info = rooms.get_or_default(room_id.clone());
    info.fetching = false;

    match res {
        Ok(_) => {
            // Pagination status is published only by the cache observer. A completed page can
            // predate a limited-sync reset and must not overwrite that newer status.
            // check if more are needed
            let needs: Vec<_> = message_needs
                .into_iter()
                .filter(|need| !info.keys.contains_key(&need.event_id) && need.ttl > 0)
                .map(|mut need| {
                    need.ttl -= 1;
                    need
                })
                .collect();
            if !needs.is_empty() {
                locked.application.need_load.need_messages_all(room_id, needs);
            }
        },
        Err(e) => {
            warn!(room_id = room_id.as_str(), err = e.to_string(), "Failed to load older messages");

            // Wait and try again.
            locked.application.need_load.need_messages_all(room_id, message_needs);
        },
    }
}

async fn load_older(client: &Client, store: &AsyncProgramStore, stop: &WorkerStop) -> usize {
    let plans = load_plans(store).await;

    futures::stream::iter(plans)
        .map(|plan| run_plan(client, store, plan, stop))
        .buffer_unordered(4)
        .count()
        .await
}

fn member_summary(member: &RoomMember) -> MemberSummary {
    MemberSummary {
        user_id: member.user_id().to_owned(),
        display_name: member.display_name().map(ToOwned::to_owned),
        avatar_url: member.avatar_url().map(ToOwned::to_owned),
        membership: member.membership().clone(),
    }
}

/// Fetch all known members of the room regardless of current `MembershipState`.
async fn members_load(client: &Client, room_id: &RoomId) -> OdeResult<Vec<MemberSummary>> {
    let Some(room) = client.get_room(room_id) else {
        return Err(OdeError::UnknownRoom(room_id.to_owned()));
    };

    let members = room
        .members(RoomMemberships::all())
        .await
        .map_err(OdeError::from)?
        .iter()
        .map(member_summary)
        .collect();

    Ok(members)
}

fn member_active(state: &MembershipState) -> bool {
    matches!(state, MembershipState::Invite | MembershipState::Join)
}

fn members_insert(
    room_id: OwnedRoomId,
    res: OdeResult<Vec<MemberSummary>>,
    store: &mut ProgramStore,
) {
    if let Ok(members) = res {
        let ChatStore { rooms, .. } = &mut store.application;
        let info = rooms.get_or_default(room_id);

        for member in members {
            info.display_names.set(
                member.user_id.clone(),
                member.display_name.clone(),
                member.is_active(),
            );
            info.memberships.insert(member.user_id.clone(), member);
        }
    }
    // else ???
}

/// Recover relation metadata before typed redacted contents discard it.
fn raw_thread_scopes(events: &[TimelineEvent]) -> HashMap<OwnedEventId, ReceiptThread> {
    events
        .iter()
        .filter_map(|event| {
            if let Some(relation) = matrix_sdk::event_cache::retained_relation(event) &&
                relation.relation_type == "m.thread"
            {
                return Some((
                    event.event_id()?.to_owned(),
                    ReceiptThread::Thread(relation.target),
                ));
            }
            let content = event.raw().get_field::<serde_json::Value>("content").ok().flatten()?;
            let relation = content.get("m.relates_to")?;
            if relation.get("rel_type")?.as_str()? != "m.thread" {
                return None;
            }
            let root: OwnedEventId = relation.get("event_id")?.as_str()?.try_into().ok()?;
            Some((event.event_id()?.to_owned(), ReceiptThread::Thread(root)))
        })
        .collect()
}

fn raw_hidden_relations(events: &[TimelineEvent]) -> HashSet<OwnedEventId> {
    events
        .iter()
        .filter_map(|event| {
            if let Some(relation) = matrix_sdk::event_cache::retained_relation(event) &&
                matches!(relation.relation_type.as_str(), "m.replace" | "m.annotation")
            {
                return event.event_id().map(ToOwned::to_owned);
            }
            let content = event.raw().get_field::<serde_json::Value>("content").ok().flatten()?;
            let relation = content.get("m.relates_to")?;
            matches!(relation.get("rel_type")?.as_str()?, "m.replace" | "m.annotation")
                .then(|| event.event_id().map(ToOwned::to_owned))
                .flatten()
        })
        .collect()
}

/// Replace the remote projection atomically from the ordered SDK cache. SDK store reads and
/// receipt hydration happen before taking the UI store lock. Pending local echoes survive resets.
#[cfg(test)]
pub(crate) async fn project_cached_timeline(
    room: &MatrixRoom,
    store: &AsyncProgramStore,
    events: Vec<TimelineEvent>,
) {
    project_cached_timeline_generation(room, store, events, None, None, None).await;
}

#[cfg(test)]
async fn project_cached_timeline_generation(
    room: &MatrixRoom,
    store: &AsyncProgramStore,
    events: Vec<TimelineEvent>,
    generation: Option<u64>,
    window: Option<(bool, bool, bool)>,
    thread_scope: Option<OwnedEventId>,
) {
    project_cached_timeline_generation_with_overlay(
        room,
        store,
        events,
        generation,
        window,
        thread_scope,
        Vec::new(),
    )
    .await;
}

async fn project_cached_timeline_generation_with_overlay(
    room: &MatrixRoom,
    store: &AsyncProgramStore,
    mut events: Vec<TimelineEvent>,
    generation: Option<u64>,
    window: Option<(bool, bool, bool)>,
    thread_scope: Option<OwnedEventId>,
    overlay: Vec<TimelineEvent>,
) {
    let order = events
        .iter()
        .filter_map(|event| event.event_id().map(ToOwned::to_owned))
        .collect();
    // Live relations affect the selected originals but are not corridor
    // positions for Older/Newer navigation or automatically read historical tails.
    events.extend(overlay);
    let represented = events
        .iter()
        .filter_map(|event| event.event_id().map(ToOwned::to_owned))
        .collect::<HashSet<_>>();
    let (settings, baseline_receipts, mut scopes, mut hidden) = {
        let locked = store.lock().await;
        let info = locked.application.rooms.get(room.room_id());
        (
            locked.application.settings.clone(),
            info.map(|info| info.user_receipts.clone()).unwrap_or_default(),
            info.map(|info| info.timeline_scopes.clone()).unwrap_or_default(),
            info.map(|info| info.hidden_relations.clone()).unwrap_or_default(),
        )
    };
    scopes.extend(raw_thread_scopes(&events));
    if let Some(root) = thread_scope {
        for event in &events {
            if let Some(id) = event.event_id() &&
                id != root
            {
                scopes.insert(id.to_owned(), ReceiptThread::Thread(root.clone()));
            }
        }
    }
    hidden.extend(raw_hidden_relations(&events));
    let messages =
        hydrate_timeline_receipts(room, decode_timeline_events(room, events), &mut scopes).await;
    let mut remote = RoomInfo::default();
    let mut senders = BTreeMap::new();
    remote.reset_remote_timeline(order);
    remote.timeline_scopes = scopes
        .into_iter()
        .filter(|(event, _)| represented.contains(event))
        .collect();
    remote.hidden_relations =
        hidden.into_iter().filter(|event| represented.contains(event)).collect();
    insert_decoded_msgs_and_receipts(messages, &mut remote, &mut senders, &settings);
    let mut locked = store.lock().await;
    if generation.is_some_and(|generation| {
        !history_room_retained(&locked.application, room.room_id()) ||
            (locked.application.history.committed_generation != Some(generation) &&
                locked
                    .application
                    .history
                    .request
                    .as_ref()
                    .is_none_or(|request| request.generation != generation))
    }) {
        return;
    }
    if let Some(generation) = generation {
        locked.application.history.committed_generation = Some(generation);
    }
    let ChatStore { presences, rooms, .. } = &mut locked.application;
    for sender in senders.into_keys() {
        presences.entry(sender).or_default();
    }
    let info = rooms.get_or_default(room.room_id().to_owned());
    info.install_remote_timeline(remote, &baseline_receipts);
    if let Some((historical, has_newer, reached_start)) = window {
        info.history_is_historical = historical;
        info.history_has_newer = has_newer;
        info.reached_timeline_start = reached_start;
        info.fetching = false;
    }
}

/// Ordinary appended batches only hydrate and insert new events; resets/replacements use the
/// full prepared projection so removed relations cannot survive a cache reset.
#[cfg(test)]
async fn append_cached_timeline(
    room: &MatrixRoom,
    store: &AsyncProgramStore,
    events: Vec<TimelineEvent>,
) -> bool {
    append_cached_timeline_generation(room, store, events, None, None).await
}

async fn append_cached_timeline_generation(
    room: &MatrixRoom,
    store: &AsyncProgramStore,
    events: Vec<TimelineEvent>,
    generation: Option<u64>,
    thread_scope: Option<&EventId>,
) -> bool {
    if events.is_empty() {
        return true;
    }
    let order: Vec<_> = events
        .iter()
        .filter_map(|event| event.event_id().map(ToOwned::to_owned))
        .collect();
    let mut scopes = raw_thread_scopes(&events);
    if let Some(root) = thread_scope {
        for event in &events {
            if let Some(id) = event.event_id() &&
                id != root
            {
                scopes.insert(id.to_owned(), ReceiptThread::Thread(root.to_owned()));
            }
        }
    }
    let hidden = raw_hidden_relations(&events);
    let decoded = decode_timeline_events(room, events);
    {
        let locked = store.lock().await;
        if let Some(info) = locked.application.rooms.get(room.room_id()) {
            for (event, _) in &decoded {
                for id in [
                    event.event_id(),
                    event.event().and_then(timeline_relation_target),
                ]
                .into_iter()
                .flatten()
                {
                    if let Some(scope) = info.get_receipt_thread(id) {
                        scopes.entry(id.to_owned()).or_insert(scope);
                    }
                }
            }
        }
    }
    let messages = hydrate_timeline_receipts(room, decoded, &mut scopes).await;
    let mut locked = store.lock().await;
    if generation.is_some_and(|generation| {
        !history_room_retained(&locked.application, room.room_id()) ||
            (locked.application.history.committed_generation != Some(generation) &&
                locked
                    .application
                    .history
                    .request
                    .as_ref()
                    .is_none_or(|request| request.generation != generation))
    }) {
        return false;
    }
    if locked
        .application
        .rooms
        .get(room.room_id())
        .is_some_and(|info| order.iter().any(|event| info.timeline_positions.contains_key(event)))
    {
        return false;
    }
    let ChatStore { presences, rooms, settings, .. } = &mut locked.application;
    let info = rooms.get_or_default(room.room_id().to_owned());
    info.append_timeline_order(order);
    info.timeline_scopes.extend(scopes);
    info.hidden_relations.extend(hidden);
    insert_decoded_msgs_and_receipts(messages, info, presences, settings);
    true
}

/// Reduce an SDK batch and report whether it consists only of append operations.
fn apply_timeline_diffs(
    events: &mut eyeball_im::Vector<TimelineEvent>,
    diffs: Vec<VectorDiff<TimelineEvent>>,
) -> Option<Vec<TimelineEvent>> {
    let mut appended = Some(Vec::new());
    for diff in diffs {
        match (&diff, &mut appended) {
            (VectorDiff::Append { values }, Some(appended)) => {
                appended.extend(values.iter().cloned())
            },
            (VectorDiff::PushBack { value }, Some(appended)) => appended.push(value.clone()),
            _ => appended = None,
        }
        diff.apply(events);
    }
    appended
}

#[cfg(test)]
async fn publish_cache_pagination(
    room: &MatrixRoom,
    store: &AsyncProgramStore,
    status: PaginationStatus,
) {
    let mut locked = store.lock().await;
    let reached = matches!(status, PaginationStatus::Idle { hit_timeline_start: true });
    if locked
        .application
        .rooms
        .get(room.room_id())
        .is_some_and(|info| info.reached_timeline_start == reached)
    {
        return;
    }
    locked
        .application
        .rooms
        .get_or_default(room.room_id().to_owned())
        .reached_timeline_start = reached;
}

/// Drive one room's atomic snapshot/subscription pair. Ordered SDK diffs, including resets,
/// pagination and delayed decryption, are the only source of remote timeline changes.
#[cfg(test)]
async fn drive_room_cache(
    room: MatrixRoom,
    cache: RoomEventCache,
    mut subscriber: Subscriber<RoomEventCacheUpdate>,
    initial: Vec<TimelineEvent>,
    store: AsyncProgramStore,
    stop: WorkerStop,
) {
    let mut events: eyeball_im::Vector<TimelineEvent> = initial.into_iter().collect();
    project_cached_timeline(&room, &store, events.iter().cloned().collect()).await;
    let mut pagination_status = cache.pagination().status();
    publish_cache_pagination(&room, &store, pagination_status.get()).await;
    loop {
        let update = tokio::select! {
            update = stop.idle(subscriber.recv()) => update,
            status = pagination_status.next() => {
                let Some(status) = status else { return; };
                publish_cache_pagination(&room, &store, status).await;
                continue;
            },
        };
        let Some(update) = update else {
            return;
        };
        match update {
            Ok(RoomEventCacheUpdate::UpdateTimelineEvents(update)) => {
                let appended = apply_timeline_diffs(&mut events, update.diffs);
                let handled = match appended {
                    Some(appended) => append_cached_timeline(&room, &store, appended).await,
                    None => false,
                };
                if !handled {
                    project_cached_timeline(&room, &store, events.iter().cloned().collect()).await;
                }
            },
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                // Resubscribe atomically: reading events separately would race queued diffs.
                match cache.subscribe().await {
                    Ok((snapshot, replacement)) => {
                        subscriber = replacement;
                        events = snapshot.into_iter().collect();
                        project_cached_timeline(&room, &store, events.iter().cloned().collect())
                            .await;
                    },
                    Err(error) => {
                        tracing::warn!(room_id = %room.room_id(), %error, "failed to recover room timeline");
                        return;
                    },
                }
            },
            Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            // Metadata and receipts have their own handlers; they don't rebuild message state.
            Ok(_) => {},
        }
    }
}

#[cfg(test)]
pub(crate) async fn subscribe_event_cache_forever(
    client: &Client,
    store: &AsyncProgramStore,
    updates: tokio::sync::broadcast::Receiver<RoomEventCacheGenericUpdate>,
) {
    subscribe_event_cache_until_stopped(client, store, updates, &WorkerStop::default()).await;
}

#[cfg(test)]
async fn subscribe_event_cache_until_stopped(
    client: &Client,
    store: &AsyncProgramStore,
    mut updates: tokio::sync::broadcast::Receiver<RoomEventCacheGenericUpdate>,
    stop: &WorkerStop,
) {
    let mut subscribed = BTreeSet::new();
    let mut rooms = FuturesUnordered::new();
    loop {
        for room in client.joined_rooms().into_iter().filter(|room| !room.is_space()) {
            if stop.stopped() {
                return;
            }
            if subscribed.contains(room.room_id()) {
                continue;
            }
            match room.event_cache().await {
                Ok((cache, keep_alive)) => {
                    match cache.subscribe().await {
                        Ok((events, subscriber)) => {
                            let room_id = room.room_id().to_owned();
                            subscribed.insert(room_id.clone());
                            let store = store.clone();
                            let stop = stop.clone();
                            rooms.push(async move {
                                let _keep_alive = keep_alive;
                                drive_room_cache(room, cache, subscriber, events, store, stop)
                                    .await;
                                room_id
                            });
                        },
                        Err(error) => {
                            tracing::warn!(room_id = %room.room_id(), %error, "failed to subscribe room timeline")
                        },
                    }
                },
                Err(error) => {
                    tracing::warn!(room_id = %room.room_id(), %error, "failed to open room timeline")
                },
            }
        }
        tokio::select! {
            _ = stop.cancelled() => return,
            room_id = rooms.next(), if !rooms.is_empty() => {
                if let Some(room_id) = room_id { subscribed.remove(&room_id); }
            },
            update = updates.recv() => match update {
                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {},
                Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
            },
        }
    }
}

async fn load_older_forever(client: &Client, store: &AsyncProgramStore, stop: &WorkerStop) {
    // Load any pending older messages or members every 2 seconds.
    let mut interval = tokio::time::interval(Duration::from_secs(2));

    let notifier = store.lock().await.application.need_load.notifier();

    let mut notified = notifier.notified();
    loop {
        if stop.idle(notified).await.is_none() {
            return;
        }

        // get the next `Notified` future here to make sure we get notified about changes happening
        // while `load_older` runs
        notified = notifier.notified();

        if stop.stopped() {
            return;
        }
        load_older(client, store, stop).await;
        if stop.idle(interval.tick()).await.is_none() {
            return;
        }
    }
}

/// One housekeeping pass shares the account's push rules instead of rebuilding their SDK
/// reader and event handler for every room. Never retain this across passes or accounts.
#[derive(Default)]
struct RoomNotificationModes {
    settings: Option<NotificationSettings>,
}

impl RoomNotificationModes {
    async fn for_room(&mut self, room: &MatrixRoom) -> Option<RoomNotificationMode> {
        if room.state() != MatrixRoomState::Joined {
            return None;
        }
        if self.settings.is_none() {
            self.settings = Some(room.client().notification_settings().await);
        }
        let settings = self.settings.as_ref()?;
        // Keep the pinned SDK's Room::notification_mode semantics. The dedicated tests compare
        // this path with that public API so SDK upgrades cannot silently change the contract.
        if let Some(mode) = settings.get_user_defined_room_notification_mode(room.room_id()).await {
            return Some(mode);
        }
        let encrypted = room.latest_encryption_state().await.ok()?.is_encrypted();
        Some(
            settings
                .get_default_room_notification_mode(
                    IsEncrypted::from(encrypted),
                    IsOneToOne::from(room.active_members_count() == 2),
                )
                .await,
        )
    }
}

async fn refresh_rooms(
    client: &Client,
    store: &AsyncProgramStore,
    first_sync: bool,
    stop: &WorkerStop,
) {
    let mut pinned = vec![];
    let mut names_and_tags = vec![];

    let mut spaces = vec![];
    let mut rooms = vec![];
    let mut dms = vec![];
    let mut notification_modes = RoomNotificationModes::default();

    let iter = client.rooms_filtered(
        RoomStateFilter::JOINED | RoomStateFilter::INVITED | RoomStateFilter::KNOCKED,
    );

    for room in iter {
        if stop.stopped() {
            return;
        }
        let display = if let Some(name) = room.cached_display_name() {
            name
        } else if !first_sync && let Ok(name) = room.display_name().await {
            // If we are not trying to fill out the SyncInfo during startup,
            // then we can take our time here and force room information
            // to be loaded.
            name
        } else {
            RoomDisplayName::Empty
        };

        let name = display.to_string();
        let tags = room.tags().await.unwrap_or_default();
        let mut aliases = room.alt_aliases();
        aliases.extend(room.canonical_alias());

        let mut flags = RoomInfoFlags::NONE;

        match notification_modes.for_room(&room).await {
            Some(RoomNotificationMode::MentionsAndKeywordsOnly) => flags |= RoomInfoFlags::CALMED,
            Some(RoomNotificationMode::Mute) => flags |= RoomInfoFlags::MUTED,
            _ => (),
        }

        pinned.push((room.room_id().to_owned(), room.pinned_event_ids().unwrap_or_default()));
        names_and_tags.push((room.clone(), name, tags, aliases, flags));

        if room.is_direct().await.unwrap_or_default() {
            dms.push(room);
        } else if room.is_space() {
            spaces.push(room);
        } else {
            rooms.push(room);
        }
    }

    // SDK room iteration order is unspecified. Stable identity order keeps housekeeping
    // from publishing a new application revision on an otherwise idle connection.
    spaces.sort_by(|a, b| a.room_id().cmp(b.room_id()));
    rooms.sort_by(|a, b| a.room_id().cmp(b.room_id()));
    dms.sort_by(|a, b| a.room_id().cmp(b.room_id()));
    let mut locked = store.lock().await;
    let same_rooms = |old: &[MatrixRoom], new: &[MatrixRoom]| {
        old.iter().map(|r| r.room_id()).eq(new.iter().map(|r| r.room_id()))
    };
    if !same_rooms(&locked.application.sync_info.spaces, &spaces) ||
        !same_rooms(&locked.application.sync_info.rooms, &rooms) ||
        !same_rooms(&locked.application.sync_info.dms, &dms)
    {
        locked.application.sync_info.spaces = spaces;
        locked.application.sync_info.rooms = rooms;
        locked.application.sync_info.dms = dms;
    }

    for (room, mut name, tags, aliases, flags) in names_and_tags {
        let room_id = room.room_id().to_owned();
        let overrides = &locked.application.settings.tunables.rooms;
        let room_override = overrides
            .rooms
            .get(&room_id)
            .or_else(|| aliases.iter().find_map(|alias| overrides.aliases.get(alias)));
        if let Some(value) = room_override.and_then(|v| v.name.as_ref()) {
            name.clone_from(value);
        }
        for (user, value) in &overrides.dms {
            if let Some(value) = &value.name &&
                client.get_dm_room(user).is_some_and(|r| r.room_id() == room_id)
            {
                name.clone_from(value);
            }
        }
        let changed = locked.application.rooms.get(&room_id).is_none_or(|info| {
            info.name.as_ref() != Some(&name) || info.flags != flags || info.tags != tags
        }) || aliases
            .iter()
            .any(|alias| locked.application.aliases.get(alias) != Some(&room_id));
        if changed {
            locked.application.set_room_info(room_id, name, tags, aliases, flags);
        }
    }
    for (room_id, pinned_events) in pinned {
        if locked
            .application
            .rooms
            .get(&room_id)
            .is_none_or(|info| info.pinned_events != pinned_events)
        {
            locked.application.get_room_info(room_id).pinned_events = pinned_events;
        }
    }
}

async fn refresh_rooms_forever(client: &Client, store: &AsyncProgramStore, stop: &WorkerStop) {
    let mut interval = tokio::time::interval(Duration::from_secs(5));

    loop {
        if stop.stopped() {
            return;
        }
        refresh_rooms(client, store, false, stop).await;
        if stop.idle(interval.tick()).await.is_none() {
            return;
        }
    }
}

fn convert_receipt_type(value: ReceiptType) -> CreateReceiptType {
    match value {
        ReceiptType::Read => CreateReceiptType::Read,
        ReceiptType::ReadPrivate => CreateReceiptType::ReadPrivate,
        _ => CreateReceiptType::from(value.as_str()),
    }
}

#[derive(Clone, Copy)]
enum ReceiptOutcome {
    Sent,
    Retry,
    SessionExpired,
}

/// Issued SDK operations are never dropped when retirement or expiry arrives.
async fn send_single_receipt(
    client: &Client,
    room_id: &RoomId,
    thread: ReceiptThread,
    receipt_type: ReceiptType,
    event_id: OwnedEventId,
    stop: &WorkerStop,
    receipts: &ReceiptSender,
) -> ReceiptOutcome {
    if stop.stopped() || receipts.is_closed() {
        return ReceiptOutcome::Retry;
    }
    let Some(room) = client.get_room(room_id) else {
        tracing::warn!(?room_id, "trying to send receipt to unknown room");
        return ReceiptOutcome::Retry;
    };
    if (ReceiptThread::Main == thread || ReceiptThread::Unthreaded == thread) &&
        let Err(error) = room.set_unread_flag(false).await
    {
        tracing::warn!(?room_id, "Failed to clear unread flag: {error}");
        if is_expired_session_error(&error) {
            return ReceiptOutcome::SessionExpired;
        }
    }
    // The first finite operation may have refreshed credentials. It has settled; stop
    // before issuing a second operation if admission was sealed while it was in flight.
    if stop.stopped() || receipts.is_closed() {
        return ReceiptOutcome::Retry;
    }
    match room
        .send_single_receipt(convert_receipt_type(receipt_type), thread, event_id)
        .await
    {
        Ok(()) => ReceiptOutcome::Sent,
        Err(error) => {
            tracing::warn!(?room_id, "Failed to send read receipt: {error}");
            if is_expired_session_error(&error) {
                ReceiptOutcome::SessionExpired
            } else {
                ReceiptOutcome::Retry
            }
        },
    }
}

/// Bounded admission remains available while one immutable request settles. A stop/expiry
/// signal seals future work immediately but never cancels a refresh-capable SDK future.
async fn send_receipts_forever(
    client: &Client,
    mut receiver: ReceiptReceiver,
    receipts: ReceiptSender,
    status: watch::Sender<SyncConnectionState>,
    stop: &WorkerStop,
) {
    let mut changes = status.subscribe();
    let mut status_open = true;
    loop {
        if stop.stopped() {
            receipts.close(CloseReason::Retired);
            return;
        }
        if *changes.borrow() == SyncConnectionState::SessionExpired {
            receipts.close(CloseReason::SessionExpired);
            return;
        }
        let request = tokio::select! {
            biased;
            _ = stop.cancelled() => {
                receipts.close(CloseReason::Retired);
                return;
            },
            changed = changes.changed(), if status_open => {
                if changed.is_err() { status_open = false; }
                continue;
            },
            request = receiver.next() => {
                let Some(request) = request else { return };
                request
            },
        };
        let (room, thread, receipt_type, event) = &request.update;
        let operation = send_single_receipt(
            client,
            room,
            thread.clone(),
            receipt_type.clone(),
            event.clone(),
            stop,
            &receipts,
        );
        tokio::pin!(operation);
        let mut sealed = false;
        let result = loop {
            tokio::select! {
                biased;
                _ = stop.cancelled(), if !sealed => {
                    receipts.close(CloseReason::Retired);
                    sealed = true;
                },
                changed = changes.changed(), if status_open && !sealed => {
                    if changed.is_err() {
                        status_open = false;
                    } else if *changes.borrow_and_update() == SyncConnectionState::SessionExpired {
                        receipts.close(CloseReason::SessionExpired);
                        sealed = true;
                    }
                },
                result = &mut operation => break result,
            }
        };
        if matches!(result, ReceiptOutcome::SessionExpired) {
            receipts.close(CloseReason::SessionExpired);
            publish_connection(&status, SyncConnectionState::SessionExpired);
        }
        receiver.complete(&request, matches!(result, ReceiptOutcome::Sent));
        if sealed || receipts.is_closed() {
            return;
        }
    }
}

fn insert_local_echo(
    own_user_id: OwnedUserId,
    info: &mut RoomInfo,
    echo: LocalEcho,
) -> Result<(), serde_json::Error> {
    let LocalEcho { transaction_id, content } = echo;
    if matches!(info.echo_keys.get(&transaction_id), Some(EchoLocation::Replaced(_))) {
        return Ok(());
    }

    match content {
        LocalEchoContent::Event { serialized_event, send_handle, send_error } => {
            let content = serialized_event.deserialize()?;
            let AnyMessageLikeEventContent::RoomMessage(msg) = content else {
                // XXX: Handle other event types
                return Ok(());
            };

            let thread = match msg.relates_to.as_ref() {
                Some(Relation::Replacement(..)) => {
                    // XXX: Show echo on edited message
                    return Ok(());
                },
                Some(Relation::Thread(Thread { event_id, .. })) => Some(event_id.to_owned()),
                _ => None,
            };

            let ts = send_handle.created_at.into();
            let key = MessageKey {
                order: i64::MAX,
                ts,
                id: MessageId::Local(transaction_id.clone()),
            };
            let msg = MessageEvent::Local(transaction_id.clone(), send_handle, msg.into());
            let msg = Message::new(msg, own_user_id, ts);

            if let Some(error) = send_error {
                info.local_send
                    .insert(transaction_id.clone(), crate::base::LocalSendState {
                        error: Some(queue_error_message(&error)),
                        recoverable: false,
                        upload: None,
                    });
            } else {
                info.local_send.entry(transaction_id.clone()).or_default();
            }

            info.echo_keys
                .insert(transaction_id, EchoLocation::Message(thread.clone(), key.clone()));

            let thread = info.get_thread_mut(thread);
            thread.insert(key, msg);
        },
        LocalEchoContent::Redaction { .. } => {
            // Don't show anything locally for the redaction until the server actually does it.
        },
        LocalEchoContent::React { .. } => {
            // XXX: Handle reactions to local echos
        },
    }
    Ok(())
}

fn queue_error_message(error: &QueueWedgeError) -> String {
    match error {
        QueueWedgeError::MissingMediaContent => {
            "The queued attachment is no longer available. Cancel it and attach the file again."
        },
        QueueWedgeError::InvalidMimeType { .. } => {
            "This attachment has an unsupported media type. Cancel it and choose another file."
        },
        QueueWedgeError::CrossVerificationRequired => {
            "Verify this session before retrying this send."
        },
        QueueWedgeError::InsecureDevices { .. } | QueueWedgeError::IdentityViolations { .. } => {
            "Verify room members' devices before retrying this send."
        },
        QueueWedgeError::GenericApiError { msg }
            if msg.to_ascii_lowercase().contains("too large") ||
                msg.to_ascii_lowercase().contains("maximum upload length") =>
        {
            "Attachment exceeds the homeserver's upload limit. Cancel it and choose a smaller file."
        },
        _ => "This message could not be sent. Retry it or cancel this send.",
    }
    .to_owned()
}

pub(crate) async fn restore_sendqueue_echoes(client: &Client, store: &AsyncProgramStore) {
    let Some(own_user_id) = client.user_id() else {
        return;
    };
    let Ok(room_echoes) = client.send_queue().local_echoes().await else {
        return;
    };
    let paused_heads: HashMap<_, _> = room_echoes
        .iter()
        .filter_map(|(room, echoes)| {
            if client.get_room(room).is_none_or(|room| room.send_queue().is_enabled()) ||
                echoes.iter().any(|echo| {
                    matches!(
                        &echo.content,
                        LocalEchoContent::Event { send_error: Some(_), .. } |
                            LocalEchoContent::Redaction { send_error: Some(_), .. }
                    )
                })
            {
                return None;
            }
            let first = echoes
                .iter()
                .filter_map(|echo| {
                    match &echo.content {
                        LocalEchoContent::Event { send_handle, serialized_event, .. }
                            if matches!(
                                serialized_event.deserialize(),
                                Ok(AnyMessageLikeEventContent::RoomMessage(_))
                            ) =>
                        {
                            Some((send_handle.created_at, echo.transaction_id.clone()))
                        },
                        _ => None,
                    }
                })
                .min_by_key(|(created, _)| *created)?
                .1;
            Some((room.clone(), first))
        })
        .collect();
    let mut locked = store.lock().await;
    // A lagged notification can have contained Sent or Cancelled. Reconcile missing locals rather
    // than leave their old cards indefinitely, while retaining mappings to already-sent events.
    let room_ids: Vec<_> = locked.application.rooms.keys().cloned().collect();
    for room in room_ids {
        let Some(info) = locked.application.rooms.get_mut(&room) else {
            continue;
        };
        let active: std::collections::HashSet<_> = room_echoes
            .get(&room)
            .into_iter()
            .flatten()
            .map(|echo| echo.transaction_id.clone())
            .collect();
        let stale: Vec<_> = info
            .echo_keys
            .iter()
            .filter_map(|(id, location)| {
                matches!(location, EchoLocation::Message(..))
                    .then_some(id)
                    .filter(|id| {
                        !active.contains(*id) && !info.acknowledged_echoes.contains_key(*id)
                    })
                    .cloned()
            })
            .collect();
        for transaction in stale {
            info.remove_local_echo(&transaction);
        }
    }
    for (room, echoes) in room_echoes {
        let paused = paused_heads.get(&room);
        let info = locked.application.get_room_info(room);
        for echo in echoes {
            let _ = insert_local_echo(own_user_id.to_owned(), info, echo);
        }
        if info.local_send.values().all(|state| state.error.is_none()) &&
            let Some(transaction) = paused
        {
            info.local_send.insert(transaction.clone(), crate::base::LocalSendState {
                error: Some("This room's sending queue is paused. Retry when ready.".into()),
                recoverable: true,
                upload: None,
            });
        }
    }
}

#[cfg(test)]
pub(crate) fn apply_sendqueue_update(
    own_user_id: &UserId,
    info: &mut RoomInfo,
    update: RoomSendQueueUpdate,
) -> Option<String> {
    apply_sendqueue_update_with_remote(own_user_id, info, update, false)
}

fn apply_sendqueue_update_with_remote(
    own_user_id: &UserId,
    info: &mut RoomInfo,
    update: RoomSendQueueUpdate,
    durable_remote: bool,
) -> Option<String> {
    match update {
        RoomSendQueueUpdate::NewLocalEvent(echo) => {
            let _ = insert_local_echo(own_user_id.to_owned(), info, echo);
        },
        RoomSendQueueUpdate::ReplacedLocalEvent { transaction_id, new_content } => {
            let Some(EchoLocation::Message(thread, key)) =
                info.echo_keys.get(&transaction_id).cloned()
            else {
                return None;
            };
            let Ok(AnyMessageLikeEventContent::RoomMessage(new_content)) =
                new_content.deserialize()
            else {
                return None;
            };
            let msg = info.get_thread_mut(thread).get_mut(&key)?;
            if let MessageEvent::Local(_, _, content) = &mut msg.event {
                *content = new_content.into();
            }
        },
        RoomSendQueueUpdate::SendError { transaction_id, error, is_recoverable } => {
            let message = if is_recoverable {
                "Sending paused after a connection or server error. Retry when ready.".to_owned()
            } else {
                queue_error_message(&QueueWedgeError::from(error.as_ref()))
            };
            info.local_send.insert(transaction_id, crate::base::LocalSendState {
                error: Some(message.clone()),
                recoverable: is_recoverable,
                upload: None,
            });
            return Some(message);
        },
        RoomSendQueueUpdate::CancelledLocalEvent { transaction_id } => {
            info.remove_local_echo(&transaction_id)
        },
        RoomSendQueueUpdate::SentEvent { transaction_id, event_id } => {
            let known = info.echo_keys.contains_key(&transaction_id);
            let loaded = info.get_event(&event_id).is_some();
            if loaded || durable_remote {
                info.remove_local_echo(&transaction_id);
                if known && loaded {
                    info.echo_keys.insert(transaction_id, EchoLocation::Replaced(event_id));
                }
            } else if known {
                info.local_send.remove(&transaction_id);
                info.acknowledged_echoes.insert(transaction_id, event_id);
            }
        },
        RoomSendQueueUpdate::RetryEvent { transaction_id } => {
            info.local_send.insert(transaction_id, Default::default());
        },
        RoomSendQueueUpdate::MediaUpload { related_to, progress, file, .. } => {
            if matches!(info.echo_keys.get(&related_to), Some(EchoLocation::Message(..))) &&
                let Some(state) = info.local_send.get_mut(&related_to) &&
                state.error.is_none()
            {
                let current = progress.current as u64;
                let total = progress.total as u64;
                state.upload = Some(crate::base::UploadProgress {
                    current: if total > 0 {
                        current.min(total)
                    } else {
                        current
                    },
                    total,
                    finished: file.is_some() && (total == 0 || current >= total),
                });
            }
        },
    }
    None
}

/// Read SDK memory/disk only. Missing/failed evidence keeps the local acknowledgement.
async fn durable_remote_exists(client: &Client, room_id: &RoomId, event: &EventId) -> bool {
    let Some(room) = client.get_room(room_id) else {
        return false;
    };
    let Ok((cache, _)) = room.event_cache().await else {
        return false;
    };
    cache.find_event(event).await.ok().flatten().is_some()
}

async fn process_sendqueue_update(
    client: &Client,
    store: &AsyncProgramStore,
    own_user_id: &UserId,
    room_id: OwnedRoomId,
    update: RoomSendQueueUpdate,
) {
    let durable_remote = if let RoomSendQueueUpdate::SentEvent { event_id, .. } = &update {
        durable_remote_exists(client, &room_id, event_id).await
    } else {
        false
    };
    let mut locked = store.lock().await;
    let info = locked.application.get_room_info(room_id);
    if let Some(message) =
        apply_sendqueue_update_with_remote(own_user_id, info, update, durable_remote)
    {
        locked.application.draw_error = Some(message);
    }
}

/// Finish acknowledged offscreen sends when their SDK echo arrives, without
/// loading a dormant room's timeline into the application model.
async fn reconcile_acknowledged_room(client: &Client, store: &AsyncProgramStore, room_id: &RoomId) {
    let acknowledged = store
        .lock()
        .await
        .application
        .rooms
        .get(room_id)
        .map(|info| {
            info.acknowledged_echoes
                .iter()
                .map(|(transaction, event)| (transaction.clone(), event.clone()))
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let mut resolved = Vec::new();
    for (transaction, event) in acknowledged {
        if durable_remote_exists(client, room_id, &event).await {
            resolved.push((transaction, event));
        }
    }
    if resolved.is_empty() {
        return;
    }
    let mut locked = store.lock().await;
    for (transaction, event) in resolved {
        if locked
            .application
            .rooms
            .get(room_id)
            .is_none_or(|info| info.acknowledged_echoes.get(&transaction) != Some(&event))
        {
            continue;
        }
        let info = locked.application.rooms.get_mut(room_id).unwrap();
        let loaded = info.get_event(&event).is_some();
        info.remove_local_echo(&transaction);
        if loaded {
            info.echo_keys.insert(transaction, EchoLocation::Replaced(event));
        }
    }
}

async fn subscribe_sendqueue_forever(
    client: &Client,
    store: &AsyncProgramStore,
    stop: &WorkerStop,
) {
    if stop.stopped() {
        return;
    }
    let Some(own_user_id) = client.user_id() else {
        return;
    };
    let mut receiver = client.send_queue().subscribe();
    // Subscribe before waking persisted sends, so their first progress/completion cannot be lost.
    client.send_queue().respawn_tasks_for_rooms_with_unsent_requests().await;
    restore_sendqueue_echoes(client, store).await;
    loop {
        let Some(update) = stop.idle(receiver.recv()).await else {
            return;
        };
        let SendQueueUpdate { room_id, update } = match update {
            Ok(update) => update,
            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                restore_sendqueue_echoes(client, store).await;
                continue;
            },
            Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
        };
        process_sendqueue_update(client, store, own_user_id, room_id, update).await;
    }
}

#[tracing::instrument(skip_all)]
/// Apply a space update only when its visible hierarchy actually changes.
fn apply_space_child(
    locked: &mut crate::store::StateGuard<'_, ProgramStore>,
    room_id: OwnedRoomId,
    event: SyncStateEvent<SpaceChildEventContent>,
) {
    match event {
        SyncStateEvent::Original(event) => {
            let next = (event.content, event.origin_server_ts);
            if locked
                .application
                .spaces
                .get(&room_id)
                .and_then(|info| info.children.get(&event.state_key))
                .is_none_or(|old| {
                    old.1 != next.1 ||
                        old.0.via != next.0.via ||
                        old.0.order != next.0.order ||
                        old.0.suggested != next.0.suggested
                })
            {
                locked
                    .application
                    .spaces
                    .entry(room_id)
                    .or_default()
                    .children
                    .insert(event.state_key, next);
            }
        },
        SyncStateEvent::Redacted(event) => {
            if locked
                .application
                .spaces
                .get(&room_id)
                .is_some_and(|info| info.children.contains_key(&event.state_key))
            {
                locked
                    .application
                    .spaces
                    .get_mut(&room_id)
                    .unwrap()
                    .children
                    .remove(&event.state_key);
            }
        },
    }
}

/// SDK-owned metadata can change without an active room timeline (including local read
/// markers). Observe the SDK streams independently; an empty sync is not a UI revision.
async fn observe_room_metadata_forever(
    client: &Client,
    store: &AsyncProgramStore,
    stop: &WorkerStop,
) {
    let mut notable = client.room_info_notable_update_receiver();
    let mut updates = client.subscribe_to_all_room_updates();
    let fingerprint = || {
        client
            .rooms()
            .into_iter()
            .map(|room| {
                (
                    room.room_id().to_owned(),
                    (
                        room.state(),
                        room.room_type(),
                        room.num_unread_messages(),
                        room.topic(),
                        room.joined_members_count(),
                        room.avatar_url(),
                        room.cached_display_name().map(|name| name.to_string()),
                    ),
                )
            })
            .collect::<BTreeMap<_, _>>()
    };
    let mut previous = fingerprint();
    loop {
        let Some(open) = stop.idle(async {
            tokio::select! {
                event = notable.recv() => !matches!(event, Err(tokio::sync::broadcast::error::RecvError::Closed)),
                event = updates.recv() => !matches!(event, Err(tokio::sync::broadcast::error::RecvError::Closed)),
            }
        }).await else { return; };
        if !open {
            return;
        }
        let next = fingerprint();
        if next != previous {
            previous = next;
            store.invalidate();
        }
    }
}

async fn load_space_children(client: &Client, store: &AsyncProgramStore) {
    let spaces = client.joined_space_rooms();
    let results: Vec<_> = spaces
        .iter()
        .map(|room| {
            room.get_state_events_static::<SpaceChildEventContent>()
                .map(move |res| (res, room))
        })
        .collect::<FuturesUnordered<_>>()
        .collect()
        .await;

    let mut all_events = vec![];
    for (res, room) in results {
        let events = match res {
            Ok(events) => events,
            Err(e) => {
                tracing::warn!(room_id=?room.room_id(), "Unable to load space children: {e}");
                continue;
            },
        };
        for ev in events {
            let RawSyncOrStrippedState::Sync(ev) = ev else {
                // this case should not happen because we only loaded joined rooms
                continue;
            };

            let ev = match ev.deserialize() {
                Ok(ev) => ev,
                Err(e) => {
                    // A child that has been removed will have an invalid `m.space.child` event
                    // (without a `via` field).
                    tracing::trace!(room_id=?room.room_id(), "Unable to deserialize space child event: {e}");
                    continue;
                },
            };

            all_events.push((room, ev));
        }
    }

    let mut locked = store.lock().await;
    for (room, event) in all_events {
        apply_space_child(&mut locked, room.room_id().to_owned(), event);
    }
}

async fn load_space_children_forever(
    client: &Client,
    store: &AsyncProgramStore,
    stop: &WorkerStop,
) {
    let mut interval = tokio::time::interval(Duration::from_secs(15));

    loop {
        if stop.stopped() {
            return;
        }
        load_space_children(client, store).await;
        if stop.idle(interval.tick()).await.is_none() {
            return;
        }
    }
}

async fn first_sync(client: &Client, store: &AsyncProgramStore) -> Result<(), MatrixError> {
    // Perform an initial, lazily-loaded sync.
    let mut room = RoomEventFilter::default();
    room.lazy_load_options = LazyLoadOptions::Enabled { include_redundant_members: false };

    let mut room_ev = RoomFilter::default();
    room_ev.state = room;

    let mut filter = FilterDefinition::default();
    filter.room = room_ev;

    let settings = SyncSettings::new().filter(filter.into()).timeout(Duration::from_secs(0));

    client.sync_once(settings).await?;

    // Populate sync_info with our initial set of rooms/dms/spaces.
    refresh_rooms(client, store, true, &WorkerStop::default()).await;

    Ok(())
}

pub struct ClientResponse<T>(Receiver<T>);
pub struct ClientReply<T>(SyncSender<T>);

impl<T> ClientResponse<T> {
    fn recv(self) -> T {
        self.0.recv().expect("failed to receive response from client thread")
    }
}

impl<T> ClientReply<T> {
    fn send(self, t: T) {
        let _ = self.0.send(t);
    }
}

fn oneshot<T>() -> (ClientReply<T>, ClientResponse<T>) {
    let (tx, rx) = sync_channel(1);
    let reply = ClientReply(tx);
    let response = ClientResponse(rx);

    return (reply, response);
}

pub enum WorkerTask {
    Activate,
    Logout(String, ClientReply<OdeResult<Option<String>>>),
    SaveTokens,
}
impl Debug for WorkerTask {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            Self::Activate => f.write_str("Activate"),
            Self::Logout(user, _) => f.debug_tuple("Logout").field(user).finish(),
            Self::SaveTokens => f.write_str("SaveTokens"),
        }
    }
}

/// Persist the client's current session after changes, including changes lost by a lagging receiver.
/// The worker serializes these requests with logout and reads the latest tokens when saving.
async fn forward_session_changes(
    mut changes: tokio::sync::broadcast::Receiver<matrix_sdk::SessionChange>,
    tx: UnboundedSender<WorkerTask>,
    status: watch::Sender<SyncConnectionState>,
    sdk_unknown_token_is_final: bool,
    receipts: Option<ReceiptSender>,
) {
    loop {
        let change = tokio::select! {
            biased;
            _ = tx.closed() => return,
            change = changes.recv() => change,
        };
        match change {
            Ok(matrix_sdk::SessionChange::UnknownToken(unknown_token)) => {
                if sdk_unknown_token_is_final {
                    if let Some(receipts) = &receipts {
                        receipts.close(CloseReason::SessionExpired);
                    }
                    publish_connection(&status, SyncConnectionState::SessionExpired);
                }
                tracing::warn!(
                    "client encountered an unknown token: soft logout = {}",
                    unknown_token.soft_logout
                );
                continue;
            },
            Ok(matrix_sdk::SessionChange::TokensRefreshed) => {},
            Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                // Notifications carry no token data. Saving the current SDK session repairs
                // missed refreshes without replaying credentials or replacing the listener.
                tracing::warn!(
                    skipped,
                    "session change listener lagged; saving current credentials"
                );
            },
            Err(tokio::sync::broadcast::error::RecvError::Closed) => return,
        }
        if tx.send(WorkerTask::SaveTokens).is_err() {
            return;
        }
    }
}

async fn create_client_inner(
    homeserver: &Option<Url>,
    settings: &ApplicationSettings,
    stores: Option<matrix_sdk::config::StoreConfig>,
) -> Result<Client, ClientBuildError> {
    let req_timeout = Duration::from_secs(settings.tunables.request_timeout);

    // Set up the HTTP client.
    let mut builder = reqwest::Client::builder()
        .user_agent(ODE_USER_AGENT)
        .timeout(req_timeout)
        .pool_idle_timeout(Duration::from_secs(60))
        .pool_max_idle_per_host(10)
        .tcp_keepalive(Duration::from_secs(10))
        .danger_accept_invalid_certs(!settings.tunables.ssl_verify);

    // Configure the HTTP client to use any provided proxy settings:
    let proxy_config = &settings.tunables.proxy;

    match &proxy_config.url {
        ProxyUrl::Disabled => builder = builder.no_proxy(),
        ProxyUrl::Endpoint(url) => {
            let mut proxy =
                reqwest::Proxy::all(url.clone()).map_err(matrix_sdk::HttpError::Reqwest)?;

            if !proxy_config.headers.is_empty() {
                proxy = proxy.headers(proxy_config.headers.clone());
            }

            if let Some(auth) = proxy_config.auth.clone() {
                proxy = proxy.custom_http_auth(auth);
            }

            builder = builder.proxy(proxy)
        },
        ProxyUrl::System => {
            // `reqwest` will use the *_PROXY environment variables from the
            // system by default (through `hyper_util::client::proxy`), so do
            // nothing and let it just figure things out for us.
        },
    }

    let http = builder.build().map_err(matrix_sdk::HttpError::Reqwest)?;

    let req_config = RequestConfig::new()
        .timeout(req_timeout)
        .max_retry_time(req_timeout)
        .retry_limit(8);

    // Set up the Matrix client for the selected profile.
    let builder = Client::builder()
        .http_client(http)
        .handle_refresh_tokens()
        .request_config(req_config)
        .with_threading_support(matrix_sdk::ThreadingSupport::Enabled {
            with_subscriptions: false,
        });
    let builder = if let Some(stores) = stores {
        builder
            .store_config(stores)
            .with_encryption_settings(DEFAULT_ENCRYPTION_SETTINGS)
    } else {
        // A browser may choose another account. Never open a profile's stores or upload
        // newly generated temporary device keys until its identity has been checked.
        builder.with_encryption_settings(EncryptionSettings::default())
    };

    let builder = if let Some(url) = homeserver {
        // Use the explicitly specified homeserver.
        builder.homeserver_url(url.as_str())
    } else {
        // Try to discover the homeserver from the user ID.
        builder.server_name(settings.user_id.server_name())
    };

    builder.build().await
}

pub async fn try_create_client(settings: &ApplicationSettings) -> Result<Client, String> {
    try_client(settings, true).await
}

pub async fn try_create_auth_client(settings: &ApplicationSettings) -> Result<Client, String> {
    try_client(settings, false).await
}

async fn try_client(settings: &ApplicationSettings, persistent: bool) -> Result<Client, String> {
    let stores = if persistent {
        let owner = settings.unlocked_account().map_err(|error| error.to_string())?.clone();
        let key = owner.sdk_key();
        let paths = crate::secure_store::StorePaths {
            user_id: settings.user_id.clone(),
            sqlite_dir: settings.sqlite_dir.clone(),
            sqlite_cache_dir: settings.sqlite_cache_dir.clone(),
        };
        Some(crate::secure_store::open_with_owner(&paths, &key, owner).await?)
    } else {
        None
    };
    let account = &settings.profile;
    let res = match create_client_inner(&account.url, settings, stores.clone()).await {
        Err(ClientBuildError::AutoDiscovery(_)) => {
            let url = format!("https://{}/", settings.user_id.server_name().as_str());
            let url = Url::parse(&url).unwrap();
            create_client_inner(&Some(url), settings, stores).await
        },
        res => res,
    };

    let client = res.map_err(|error| error.to_string())?;

    client
        .media()
        .set_media_retention_policy(settings.tunables.cache_policy)
        .await
        .map_err(|error| error.to_string())?;

    Ok(client)
}

#[derive(Clone)]
pub struct Requester {
    pub client: Client,
    pub tx: UnboundedSender<WorkerTask>,
    pub receipts: ReceiptSender,
    pub connection_status: watch::Receiver<SyncConnectionState>,
}

impl Requester {
    /// Activate account background work only after the frontend accepts the connection.
    pub fn activate(&self) -> OdeResult<()> {
        self.tx
            .send(WorkerTask::Activate)
            .map_err(|_| OdeError::Custom("Account worker is no longer running".into()))
    }
    pub fn send_receipt(
        &self,
        room: OwnedRoomId,
        thread: ReceiptThread,
        event: OwnedEventId,
        settings: &ApplicationSettings,
        sequence: u64,
    ) -> Result<ReceiptAdmission, ReceiptError> {
        if *self.connection_status.borrow() == SyncConnectionState::SessionExpired {
            self.receipts.close(CloseReason::SessionExpired);
            return Err(ReceiptError::Closed);
        }
        let receipt_type = if settings.effective_tunables().read_receipt_send {
            ReceiptType::Read
        } else {
            ReceiptType::ReadPrivate
        };
        self.receipts.try_send((room, thread, receipt_type, event), sequence)
    }
    pub fn logout(&self, user_id: String) -> OdeResult<Option<String>> {
        let (reply, response) = oneshot();
        self.tx
            .send(WorkerTask::Logout(user_id, reply))
            .map_err(|_| OdeError::Custom("Account worker is no longer running".into()))?;
        response.recv()
    }
}

// Contexts hold only a weak store so a disconnected account can release its client and SQLite stores.
struct WorkerStore(AsyncProgramStore);

impl Deref for WorkerStore {
    type Target = AsyncProgramStore;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}

impl EventHandlerContext for WorkerStore {
    fn from_data(data: &EventHandlerData<'_>) -> Option<Self> {
        Ctx::<std::sync::Weak<crate::store::StateStore<ProgramStore>>>::from_data(data)?
            .0
            .upgrade()
            .map(Self)
    }
}

pub struct ClientWorker {
    lifetime_stop: WorkerStop,
    stop: WorkerStop,
    initialized: bool,
    signed_out: bool,
    credentials_dirty: bool,
    settings: ApplicationSettings,
    client: Client,
    connection_status: watch::Sender<SyncConnectionState>,
    receipt_sender: ReceiptSender,
    load_handle: Option<JoinHandle<()>>,
    sync_handle: Option<JoinHandle<()>>,
    token_handle: Option<JoinHandle<()>>,
    background_start: Option<tokio::sync::oneshot::Sender<()>>,

    /// this will be removed after login
    unspawned_receipt_stream: Option<ReceiptReceiver>,

    /// Take care when locking since worker commands are sent with the lock already held
    store: Option<AsyncProgramStore>,
}

/// Finish already issued work before dropping the credential generation and its profile lock.
async fn settle_worker(
    client: Client,
    settings: ApplicationSettings,
    signed_out: bool,
    requests: Vec<JoinHandle<()>>,
    listener: Option<JoinHandle<()>>,
) {
    client.send_queue().disable_and_wait().await;
    for request in requests {
        let _ = request.await;
    }
    client.encryption().wait_for_e2ee_initialization_tasks().await;
    client.close_refresh_admission().await;
    if !signed_out &&
        let Some(persistence) = &settings.persistence &&
        persistence.checkpoint(&client).is_err()
    {
        // The controller owns retries and its lease independently of this worker.
        tracing::warn!("Could not checkpoint credentials while finishing account requests");
    }
    if let Some(listener) = listener {
        listener.abort();
        let _ = listener.await;
    }
}

fn supervise_worker(
    settings: &ApplicationSettings,
    future: impl std::future::Future<Output = ()> + Send + 'static,
) {
    if let Some(persistence) = &settings.persistence {
        persistence.supervise(future);
    } else if let Ok(runtime) = tokio::runtime::Handle::try_current() {
        // Only uncredentialled test workers omit the application's persistence controller.
        runtime.spawn(future);
    } else {
        // Synchronous test fixtures may outlive their already stopped runtime. They have no
        // persisted credential generation to drain. Production uses the captured owner above.
        drop(future);
    }
}

impl Drop for ClientWorker {
    fn drop(&mut self) {
        self.receipt_sender.close(CloseReason::Retired);
        self.stop.stop();
        publish_connection(&self.connection_status, SyncConnectionState::Disconnected);
        let requests = [self.load_handle.take(), self.sync_handle.take()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
        let listener = self.token_handle.take();
        if requests.is_empty() && listener.is_none() {
            return;
        }
        let settings = self.settings.clone();
        supervise_worker(
            &settings,
            settle_worker(
                self.client.clone(),
                settings.clone(),
                self.signed_out,
                requests,
                listener,
            ),
        );
    }
}

/// Signals background retirement immediately, including while a worker command settles.
/// The app supervisor retains issued writes, crypto processing, and refresh ownership until
/// final checkpoint and lease release; only the typed sync transport seam may stop early.
pub struct WorkerGuard {
    stop: WorkerStop,
    background_stop: WorkerStop,
    receipts: ReceiptSender,
    worker: Option<JoinHandle<()>>,
    settings: ApplicationSettings,
}

impl WorkerGuard {
    fn spawn(mut worker: ClientWorker, rx: UnboundedReceiver<WorkerTask>) -> Self {
        let stop = worker.lifetime_stop.clone();
        let background_stop = worker.stop.clone();
        let settings = worker.settings.clone();
        let receipts = worker.receipt_sender.clone();
        let worker = tokio::spawn(async move {
            worker.work(rx).await;
        });
        Self {
            stop,
            background_stop,
            receipts,
            worker: Some(worker),
            settings,
        }
    }
}

impl Drop for WorkerGuard {
    fn drop(&mut self) {
        self.receipts.close(CloseReason::Retired);
        self.background_stop.stop();
        self.stop.stop();
        if let Some(worker) = self.worker.take() {
            supervise_worker(&self.settings, async move {
                let _ = worker.await;
            });
        }
    }
}

/// Test listeners do not perform authenticated account work and may be aborted directly.
#[cfg(test)]
struct TestTask(JoinHandle<()>);

#[cfg(test)]
impl Drop for TestTask {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl ClientWorker {
    /// Register handlers and perform one finite startup sync under the auth supervisor.
    /// Normal background work stays dormant until the accepted frontend requests activation.
    pub async fn spawn_authenticated(
        client: Client,
        settings: ApplicationSettings,
    ) -> OdeResult<(AsyncProgramStore, WorkerGuard)> {
        client.send_queue().enable_upload_progress(true);
        let (tx, rx) = unbounded_channel();
        let (receipts, receipt_rx) = receipt_delivery::channel();
        let (connection_tx, connection_rx) = watch::channel(SyncConnectionState::Connecting);
        let requester = Requester {
            client: client.clone(),
            tx,
            receipts: receipts.clone(),
            connection_status: connection_rx,
        };
        let chat = ChatStore::new(requester.clone(), settings.clone())?;
        let program = ProgramStore::new(chat);
        let store = Arc::new(crate::store::StateStore::new(program));
        let mut worker = ClientWorker {
            lifetime_stop: WorkerStop::default(),
            stop: WorkerStop::default(),
            initialized: false,
            signed_out: false,
            credentials_dirty: false,
            settings,
            client: client.clone(),
            connection_status: connection_tx,
            receipt_sender: receipts,
            load_handle: None,
            sync_handle: None,
            token_handle: None,
            background_start: None,
            unspawned_receipt_stream: Some(receipt_rx),
            store: None,
        };
        // Initial/background requests can refresh tokens, so subscribe before starting any of them.
        worker.setup_persistent_tokens(requester.tx.clone());
        client.event_cache().subscribe().map_err(OdeError::from)?;
        worker.init(store.clone()).await;
        // The auth supervisor owns this finite startup request. No independent sync/history/send
        // jobs may refresh credentials until the frontend has accepted this connection.
        first_sync(&client, &store).await.map_err(OdeError::from)?;
        Ok((store, WorkerGuard::spawn(worker, rx)))
    }

    async fn work(&mut self, mut rx: UnboundedReceiver<WorkerTask>) {
        let mut retry = tokio::time::interval(Duration::from_secs(5));
        retry.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
        retry.tick().await;
        loop {
            tokio::select! {
                biased;
                _ = self.lifetime_stop.cancelled() => break,
                task = rx.recv() => match task {
                    Some(task) => self.run(task).await,
                    None => break,
                },
                _ = retry.tick(), if self.credentials_dirty => self.save_tokens().await,
            }
        }
        self.receipt_sender.close(CloseReason::Retired);
        self.stop.stop();
        let requests = [self.load_handle.take(), self.sync_handle.take()]
            .into_iter()
            .flatten()
            .collect::<Vec<_>>();
        settle_worker(
            self.client.clone(),
            self.settings.clone(),
            self.signed_out,
            requests,
            self.token_handle.take(),
        )
        .await;
    }

    async fn run(&mut self, task: WorkerTask) {
        match task {
            WorkerTask::Activate => self.activate().await,
            WorkerTask::Logout(user_id, reply) => {
                assert!(self.initialized);
                reply.send(self.logout(user_id).await)
            },
            WorkerTask::SaveTokens => self.save_tokens().await,
        }
    }

    async fn init(&mut self, store: AsyncProgramStore) {
        self.client.add_event_handler_context(Arc::downgrade(&store));

        let _ = self.client.add_event_handler(
            |ev: SyncTypingEvent, room: MatrixRoom, store: WorkerStore| {
                async move {
                    let room_id = room.room_id().to_owned();
                    let mut locked = store.lock().await;
                    if !history_room_retained(&locked.application, &room_id) {
                        return;
                    }

                    let users = ev
                        .content
                        .user_ids
                        .into_iter()
                        .filter(|u| u != &locked.application.settings.user_id)
                        .collect();

                    locked.application.get_room_info(room_id).set_typing(users);
                }
            },
        );

        let _ = self.client.add_event_handler(|ev: PresenceEvent, store: WorkerStore| {
            async move {
                let mut locked = store.lock().await;
                let retained_user = locked.application.history.recent.iter().any(|room| {
                    locked.application.rooms.get(room).is_some_and(|info| {
                        info.memberships.contains_key(&ev.sender) ||
                            info.display_names.get(&ev.sender).is_some()
                    })
                });
                if !retained_user && !locked.application.presences.contains_key(&ev.sender) {
                    return;
                }
                if locked.application.presences.get(&ev.sender) != Some(&ev.content.presence) {
                    locked.application.presences.insert(ev.sender, ev.content.presence);
                }
            }
        });

        let _ = self.client.add_event_handler(
            |ev: SyncStateEvent<RoomNameEventContent>, room: MatrixRoom, store: WorkerStore| {
                async move {
                    if let SyncStateEvent::Original(ev) = ev {
                        let room_id = room.room_id().to_owned();
                        let room_name = Some(ev.content.name);
                        let mut locked = store.lock().await;
                        if locked
                            .application
                            .rooms
                            .get(&room_id)
                            .is_none_or(|info| info.name != room_name)
                        {
                            locked.application.rooms.get_or_default(room_id).name = room_name;
                        }
                    }
                }
            },
        );

        let _ = self.client.add_event_handler(
            |ev: SyncStateEvent<SpaceChildEventContent>, room: MatrixRoom, store: WorkerStore| {
                async move {
                    let room_id = room.room_id().to_owned();
                    let mut locked = store.lock().await;
                    apply_space_child(&mut locked, room_id, ev);
                }
            },
        );

        let _ = self.client.add_event_handler(
            |ev: SyncMessageLikeEvent<RoomMessageEventContent>,
             client: Client,
             store: WorkerStore| {
                async move {
                    if let Some(msg) = ev.as_original() &&
                        let MessageType::VerificationRequest(content) = &msg.content.msgtype
                    {
                        verifications::handle_request(
                            ev.event_id().into(),
                            ev.sender().into(),
                            content.from_device.clone(),
                            client.clone(),
                            Arc::clone(&store.0),
                        )
                        .await
                    }
                }
            },
        );

        let _ = self.client.add_event_handler(
            |ev: SyncEphemeralRoomEvent<ReceiptEventContent>,
             room: MatrixRoom,
             store: WorkerStore| {
                async move {
                    let room_id = room.room_id();

                    let mut locked = store.lock().await;
                    if !history_room_retained(&locked.application, room_id) {
                        return;
                    }

                    for (event_id, receipts) in ev.content.0.into_iter() {
                        let Some(receipts) = receipts.get(&ReceiptType::Read) else {
                            continue;
                        };
                        for (user_id, rcpt) in receipts.iter() {
                            if locked.application.rooms.get(room_id).is_none_or(|info| {
                                info.receipt_would_change(&rcpt.thread, user_id, &event_id)
                            }) {
                                locked.application.get_room_info(room_id.to_owned()).set_receipt(
                                    rcpt.thread.clone(),
                                    user_id.to_owned(),
                                    event_id.clone(),
                                );
                            }
                        }
                    }
                }
            },
        );

        let _ = self.client.add_event_handler(
            |_: SyncRoomPinnedEventsEvent, room: MatrixRoom, store: WorkerStore| {
                async move {
                    // The SDK has already applied the event to its room state by the time
                    // handlers run, and it also copes with redacted pin lists.
                    let pinned = room.pinned_event_ids().unwrap_or_default();

                    let mut locked = store.lock().await;
                    if locked
                        .application
                        .rooms
                        .get(room.room_id())
                        .is_none_or(|info| info.pinned_events != pinned)
                    {
                        locked.application.get_room_info(room.room_id().to_owned()).pinned_events =
                            pinned;
                    }
                }
            },
        );

        let _ = self.client.add_event_handler(
            |ev: OriginalSyncRoomMemberEvent, room: MatrixRoom, store: WorkerStore| {
                async move {
                    let room_id = room.room_id();
                    if !history_room_retained(&store.lock().await.application, room_id) {
                        return;
                    }
                    let user_id = ev.state_key;
                    // The SDK has already applied this sync's member state. This is a local store read.
                    let summary = room.get_member_no_sync(&user_id).await.ok().flatten();
                    let summary = summary.as_ref().map(member_summary).unwrap_or_else(|| {
                        MemberSummary {
                            user_id: user_id.clone(),
                            display_name: ev.content.displayname.clone(),
                            avatar_url: ev.content.avatar_url.clone(),
                            membership: ev.content.membership.clone(),
                        }
                    });

                    let mut locked = store.lock().await;
                    if !history_room_retained(&locked.application, room_id) {
                        return;
                    }
                    if locked
                        .application
                        .rooms
                        .get(room_id)
                        .and_then(|info| info.memberships.get(&user_id)) !=
                        Some(&summary)
                    {
                        let info = locked.application.get_room_info(room_id.to_owned());
                        let is_active = member_active(&ev.content.membership);
                        info.display_names.set(user_id.clone(), ev.content.displayname, is_active);
                        info.memberships.insert(user_id, summary);
                    }
                }
            },
        );

        let _ = self.client.add_event_handler(
            |ev: ToDeviceKeyVerificationRequestEvent, client: Client, store: WorkerStore| {
                let span = tracing::info_span!(
                    "to_device_verify_request",
                    other_user_id = ?ev.sender,
                    other_device_id = ?ev.content.from_device,
                    flow_id = ?ev.content.transaction_id,
                );
                verifications::handle_request(
                    ev.content.transaction_id.into(),
                    ev.sender,
                    ev.content.from_device,
                    client,
                    store.0,
                )
                .instrument(span)
            },
        );

        let _ = self.client.add_event_handler(
            |ev: ToDeviceKeyVerificationReadyEvent, client: Client, store: WorkerStore| {
                let span = tracing::info_span!(
                    "to_device_verify_ready",
                    other_user_id = ?ev.sender,
                    other_device_id = ?ev.content.from_device,
                    flow_id = ?ev.content.transaction_id,
                );
                verifications::handle_ready(
                    ev.content.transaction_id.into(),
                    ev.sender,
                    client,
                    store.0,
                )
                .instrument(span)
            },
        );

        let _ = self.client.add_event_handler(
            |ev: OriginalSyncKeyVerificationReadyEvent, client: Client, store: WorkerStore| {
                let span = tracing::info_span!(
                    "room_verify_ready",
                    other_user_id = ?ev.sender,
                    other_device_id = ?ev.content.from_device,
                    flow_id = ?ev.content.relates_to.event_id,
                );
                verifications::handle_ready(
                    ev.content.relates_to.event_id.into(),
                    ev.sender,
                    client,
                    store.0,
                )
                .instrument(span)
            },
        );

        let _ = self.client.add_event_handler(
            |ev: ToDeviceKeyVerificationStartEvent, client: Client| {
                let span = tracing::info_span!(
                    "to_device_verify_start",
                    other_user_id = ?ev.sender,
                    other_device_id = ?ev.content.from_device,
                    flow_id = ?ev.content.transaction_id,
                );
                verifications::handle_start(ev.content.transaction_id.into(), ev.sender, client)
                    .instrument(span)
            },
        );

        let _ = self.client.add_event_handler(
            |ev: OriginalSyncKeyVerificationStartEvent, client: Client| {
                let span = tracing::info_span!(
                    "room_verify_start",
                    other_user_id = ?ev.sender,
                    other_device_id = ?ev.content.from_device,
                    flow_id = ?ev.content.relates_to.event_id
                );
                verifications::handle_start(
                    ev.content.relates_to.event_id.into(),
                    ev.sender,
                    client,
                )
                .instrument(span)
            },
        );

        self.store = Some(store.clone());
        store.lock().await.application.notification_producer = self.stop.1.clone();

        // Subscribe before sync begins, so initial and early delayed-decryption updates are queued.
        let cache_updates = self.client.event_cache().subscribe_to_room_generic_updates();

        let unspawned_receipt_stream = self
            .unspawned_receipt_stream
            .take()
            .expect("client was started multiple times");
        let (background_start, started) = tokio::sync::oneshot::channel();
        self.background_start = Some(background_start);
        self.load_handle = tokio::spawn({
            let client = self.client.clone();
            let settings = self.settings.clone();
            let stop = self.stop.clone();
            let receipts = self.receipt_sender.clone();
            let connection_status = self.connection_status.clone();

            async move {
                let Some(started) = stop.idle(started).await else {
                    return;
                };
                if started.is_err() {
                    return;
                }

                let load = load_older_forever(&client, &store, &stop);
                let rcpt = send_receipts_forever(
                    &client,
                    unspawned_receipt_stream,
                    receipts,
                    connection_status,
                    &stop,
                );
                let room = refresh_rooms_forever(&client, &store, &stop);
                let notifications = register_notifications(&client, &settings, &store);
                let sendqueue = subscribe_sendqueue_forever(&client, &store, &stop);
                let spaces = load_space_children_forever(&client, &store, &stop);
                let timeline = retention_worker::run(&client, &store, cache_updates, &stop);
                let metadata = observe_room_metadata_forever(&client, &store, &stop);
                let ((), (), (), (), (), (), (), ()) = tokio::join!(
                    load,
                    room,
                    rcpt,
                    notifications,
                    sendqueue,
                    spaces,
                    timeline,
                    metadata
                );
            }
        })
        .into();

        self.initialized = true;
    }

    async fn activate(&mut self) {
        if self.signed_out || self.stop.stopped() {
            return;
        }
        let Some(start) = self.background_start.take() else {
            return;
        };
        let _ = start.send(());
        self.start_sync();
    }

    async fn logout(&mut self, user_id: String) -> OdeResult<Option<String>> {
        // Verify that the user is logging out of the correct profile.
        let curr = self.settings.user_id.as_str();

        if user_id != curr {
            let msg = format!("Incorrect user ID (currently logged in as {curr})");
            let err = OdeError::Custom(msg);

            return Err(err);
        }

        // Remote revocation may have succeeded before local deletion failed. Retrying cleanup
        // must not authenticate again with the revoked token or reopen this generation.
        if self.signed_out {
            self.settings.clear_session()?;
            return Ok(Some("Successfully logged out".into()));
        }

        let client_id = self.client.oauth().client_id().cloned();

        // Capture the device ID before logging out, while the session is
        // still active. The next login reuses it, which keeps the existing
        // SDK store valid: the store is keyed by user and device ID, and a
        // freshly issued device ID would no longer match it.
        if let Some(device_id) = self.client.device_id() {
            self.settings.write_saved_device(device_id, client_id)?;
        }

        // Send the logout request.
        if let Err(e) = self.client.logout().await &&
            !matches!(
                e.client_api_error_kind(),
                Some(matrix_sdk::ruma::api::error::ErrorKind::UnknownToken { .. })
            )
        {
            let msg = format!("Failed to logout: {e}");
            let err = OdeError::Custom(msg);

            return Err(err);
        }

        // Stop token refresh persistence before removing session files. A queued
        // SaveTokens task must not restore a token after a successful logout.
        if let Some(handle) = self.token_handle.take() {
            handle.abort();
        }
        self.signed_out = true;
        if let Some(producer) = self.stop.1.lock().expect("notification producer").as_ref() {
            crate::desktop_notifications::service().invalidate_account(producer.account());
        }
        self.receipt_sender.close(CloseReason::LoggedOut);
        self.stop.stop();
        publish_connection(&self.connection_status, SyncConnectionState::Disconnected);
        self.credentials_dirty = false;
        let cleanup = self.settings.clear_session();
        self.client.send_queue().set_enabled(false).await;
        cleanup?;

        Ok(Some("Successfully logged out".into()))
    }

    fn start_sync(&mut self) {
        if self.stop.stopped() || self.sync_handle.is_some() {
            return;
        }
        publish_connection(&self.connection_status, SyncConnectionState::Connecting);
        let sync_delay = Duration::from_millis(self.settings.tunables.sync_retry_delay_ms);
        self.sync_handle = Some(tokio::spawn(sync_forever(
            self.client.clone(),
            self.connection_status.clone(),
            sync_delay,
            self.stop.clone(),
            Some(self.receipt_sender.clone()),
        )));
    }

    fn setup_persistent_tokens(&mut self, tx: UnboundedSender<WorkerTask>) {
        if let Some(previous) = self.token_handle.take() {
            previous.abort();
        }
        // Subscribe before spawning so an immediate refresh cannot fall into a startup gap.
        let changes = self.client.subscribe_to_session_changes();
        // The SDK broadcasts OAuth invalid_grant only after refresh is definitively rejected,
        // but its native Matrix refresh path also broadcasts transient refresh errors. Those
        // require the typed sync-error classifier above, rather than blindly expiring a session.
        let sdk_unknown_token_is_final = match self.client.auth_api() {
            Some(AuthApi::OAuth(_)) => true,
            Some(AuthApi::Matrix(auth)) => {
                auth.session()
                    .is_some_and(|session| session.tokens.refresh_token.is_none())
            },
            _ => false,
        };
        self.token_handle = Some(tokio::spawn(forward_session_changes(
            changes,
            tx,
            self.connection_status.clone(),
            sdk_unknown_token_is_final,
            Some(self.receipt_sender.clone()),
        )));
    }

    async fn save_tokens(&mut self) {
        if self.signed_out {
            self.credentials_dirty = false;
            return;
        }
        let result = if let Some(persistence) = &self.settings.persistence {
            persistence.checkpoint(&self.client)
        } else {
            let session: Option<crate::config::Session> = match self.client.auth_api() {
                Some(AuthApi::OAuth(oauth)) => oauth.full_session().map(Into::into),
                Some(AuthApi::Matrix(matrix)) => matrix.session().map(Into::into),
                _ => None,
            };
            session
                .ok_or_else(|| OdeError::Custom("This account has no active session.".into()))
                .and_then(|session| self.settings.write_session(session))
        };
        let previously_dirty = self.credentials_dirty;
        self.credentials_dirty = result.is_err();
        if result.is_err() {
            tracing::warn!("Could not securely persist session credentials; retrying");
            if self.settings.persistence.is_none() &&
                !previously_dirty &&
                let Some(store) = &self.store
            {
                store.lock().await.application.draw_error = Some(
                    "Could not securely save refreshed credentials. Retrying; keep ode open until storage is available.".into());
            }
        }
    }
}

#[cfg(test)]
#[path = "worker_startup_tests.rs"]
mod startup_tests;

#[cfg(test)]
#[path = "worker_teardown_tests.rs"]
mod teardown_tests;

#[cfg(test)]
#[path = "retirement_responsiveness_tests.rs"]
mod retirement_responsiveness_tests;

#[cfg(test)]
#[path = "room_notification_mode_tests.rs"]
mod room_notification_mode_tests;

#[cfg(test)]
mod native_lifetime_tests {
    use matrix_sdk::ruma::serde::Raw;

    use super::*;

    #[tokio::test]
    async fn public_receipts_update_without_messages_and_hydrate_all_scopes_after_restart() {
        use matrix_sdk::ruma::{event_id, room_id, user_id};
        use serde_json::json;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let directory = tempfile::tempdir().unwrap();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (responses, receiver) = unbounded_channel::<String>();
        let receiver = Arc::new(tokio::sync::Mutex::new(receiver));
        let _server = TestTask(tokio::spawn(async move {
            let mut requests = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let Ok((mut socket, _)) = accepted else { break };
                        let receiver = receiver.clone();
                        requests.spawn(async move {
                            let mut bytes = [0u8; 8192];
                            let size = socket.read(&mut bytes).await.unwrap_or(0);
                            let request = String::from_utf8_lossy(&bytes[..size]);
                            let body = if request.starts_with("GET /_matrix/client/v3/sync?") {
                                let Some(body) = receiver.lock().await.recv().await else { return };
                                body
                            } else if request.contains("/keys/upload") {
                                r#"{"one_time_key_counts":{}}"#.into()
                            } else if request.contains("/keys/query") {
                                r#"{"device_keys":{},"failures":{}}"#.into()
                            } else {
                                "{}".into()
                            };
                            let reply = format!(
                                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()
                            );
                            let _ = socket.write_all(reply.as_bytes()).await;
                        });
                    },
                    _ = requests.join_next(), if !requests.is_empty() => {},
                }
            }
        }));
        let build_client = || {
            Client::builder()
                .homeserver_url(&url)
                .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11])
                .request_config(RequestConfig::new().retry_limit(0))
                .sqlite_store_with_cache_path(
                    directory.path().join("state"),
                    directory.path().join("media"),
                    None,
                )
                .build()
        };
        let session = MatrixSession {
            meta: matrix_sdk::SessionMeta {
                user_id: user_id!("@user:example.com").to_owned(),
                device_id: "RECEIPTS".into(),
            },
            tokens: matrix_sdk::SessionTokens {
                access_token: "synthetic-receipt-token".into(),
                refresh_token: None,
            },
        };
        let client = build_client().await.unwrap();
        client.restore_session(session.clone()).await.unwrap();
        client.event_cache().subscribe().unwrap();
        let mut program = crate::tests::mock_store().await;
        program.application.worker.client = client.clone();
        program.application.settings.tunables.state_event_display = false;
        program
            .application
            .select_history_view(room_id!("!receipts:example.com").to_owned(), None);
        let store = Arc::new(crate::store::StateStore::new(program));
        let (_receipt_tx, receipt_rx) = receipt_delivery::channel();
        let mut worker_settings = crate::tests::mock_settings();
        worker_settings.tunables.state_event_display = false;
        let mut worker = ClientWorker {
            lifetime_stop: WorkerStop::default(),
            stop: WorkerStop::default(),
            initialized: false,
            signed_out: false,
            credentials_dirty: false,
            settings: worker_settings,
            client: client.clone(),
            connection_status: watch::channel(SyncConnectionState::Connecting).0,
            receipt_sender: _receipt_tx.clone(),
            load_handle: None,
            sync_handle: None,
            token_handle: None,
            unspawned_receipt_stream: Some(receipt_rx),
            background_start: None,
            store: None,
        };
        worker.init(store.clone()).await;
        // Keep the real event handlers, without starting unrelated background history requests.
        if let Some(load) = worker.load_handle.take() {
            load.abort();
            let _ = load.await;
        }
        let events = json!([
            {"type":"m.room.message","event_id":"$root","sender":"@sender:example.com","origin_server_ts":10,"content":{"msgtype":"m.text","body":"root"}},
            {"type":"m.room.message","event_id":"$second","sender":"@sender:example.com","origin_server_ts":20,"content":{"msgtype":"m.text","body":"second"}},
            {"type":"m.room.message","event_id":"$reply","sender":"@thread-sender:example.com","origin_server_ts":30,"content":{"msgtype":"m.text","body":"reply","m.relates_to":{"rel_type":"m.thread","event_id":"$root","is_falling_back":true}}},
            {"type":"m.room.message","event_id":"$reply-edit","sender":"@thread-sender:example.com","origin_server_ts":40,"content":{"msgtype":"m.text","body":"* revised","m.new_content":{"msgtype":"m.text","body":"revised"},"m.relates_to":{"rel_type":"m.replace","event_id":"$reply"}}},
            {"type":"m.reaction","event_id":"$reply-reaction","sender":"@thread-sender:example.com","origin_server_ts":50,"content":{"m.relates_to":{"rel_type":"m.annotation","event_id":"$reply","key":"👍"}}}
        ]);
        responses.send(json!({
            "next_batch":"first", "rooms":{"join":{"!receipts:example.com":{
                "state":{"events":[
                    {"type":"m.room.create","state_key":"","event_id":"$create","sender":"@user:example.com","origin_server_ts":1,"content":{"creator":"@user:example.com","room_version":"10"}},
                    {"type":"m.room.member","state_key":"@user:example.com","event_id":"$member","sender":"@user:example.com","origin_server_ts":2,"content":{"membership":"join"}},
                    {"type":"m.room.member","state_key":"@bob:example.com","event_id":"$bob","sender":"@bob:example.com","origin_server_ts":3,"content":{"membership":"join","displayname":"Bob","avatar_url":"mxc://example.com/first-avatar"}}
                ]},
                "timeline":{"events":events,"limited":false},
                "ephemeral":{"events":[{"type":"m.receipt","content":{"$root":{"m.read":{
                    "@bob:example.com":{"ts":10,"thread_id":"main"},
                    "@carol:example.com":{"ts":10},
                    "@dave:example.com":{"ts":10,"thread_id":"$root"}
                },"m.read.private":{"@private:example.com":{"ts":10}}},
                    "$reply-edit":{"m.read":{"@edit-reader:example.com":{"ts":40,"thread_id":"$root"}}},
                    "$reply-reaction":{"m.read":{"@reaction-reader:example.com":{"ts":50,"thread_id":"$root"}}}
                }}]}
            }}}
        }).to_string()).unwrap();
        client.sync_once(SyncSettings::default()).await.unwrap();
        let room_id = room_id!("!receipts:example.com");
        let room = client.get_room(room_id).unwrap();
        let (cache, _keep_alive) = room.event_cache().await.unwrap();
        project_cached_timeline(&room, &store, cache.events().await.unwrap()).await;
        {
            let locked = store.lock().await;
            let info = locked.application.rooms.get(room_id).unwrap();
            assert_eq!(info.get_thread(None).unwrap().len(), 2);
            assert_eq!(
                info.memberships[user_id!("@bob:example.com")]
                    .avatar_url
                    .as_deref()
                    .map(|uri| uri.as_str()),
                Some("mxc://example.com/first-avatar")
            );
            assert_eq!(
                info.user_receipts[&ReceiptThread::Main][user_id!("@bob:example.com")],
                "$root"
            );
            assert_eq!(
                info.user_receipts[&ReceiptThread::Unthreaded][user_id!("@carol:example.com")],
                "$root"
            );
            assert!(
                info.user_receipts
                    .values()
                    .all(|users| !users.contains_key(user_id!("@private:example.com")))
            );
        }
        // Receipt-only sync updates must move readers while the message set remains unchanged.
        responses
            .send(
                json!({"next_batch":"second","rooms":{"join":{"!receipts:example.com":{
                    "timeline":{"events":[],"limited":false},
                    "state":{"events":[{"type":"m.room.member","state_key":"@bob:example.com","event_id":"$bob-updated","sender":"@bob:example.com","origin_server_ts":21,"content":{"membership":"join","displayname":"Bobby","avatar_url":"mxc://example.com/new-avatar"}}]},
                    "ephemeral":{"events":[{"type":"m.receipt","content":{"$second":{"m.read":{
                        "@bob:example.com":{"ts":20,"thread_id":"main"},
                        "@carol:example.com":{"ts":20},
                        "@sender:example.com":{"ts":20}
                    }}}}]}
                }}}})
                .to_string(),
            )
            .unwrap();
        client
            .sync_once(SyncSettings::default().token("first".to_owned()))
            .await
            .unwrap();
        {
            let locked = store.lock().await;
            let info = locked.application.rooms.get(room_id).unwrap();
            assert_eq!(info.get_thread(None).unwrap().len(), 2);
            let member = &info.memberships[user_id!("@bob:example.com")];
            assert_eq!(member.name(), "Bobby");
            assert_eq!(
                member.avatar_url.as_deref().map(|uri| uri.as_str()),
                Some("mxc://example.com/new-avatar")
            );
            assert_eq!(
                info.user_receipts[&ReceiptThread::Main][user_id!("@bob:example.com")],
                "$second"
            );
            assert_eq!(
                info.user_receipts[&ReceiptThread::Unthreaded][user_id!("@carol:example.com")],
                "$second"
            );
        }
        drop(worker);
        drop(store);
        drop(client);

        // Reopen only the SDK store: no new /sync, ephemeral receipts, or remote history response.
        let client = build_client().await.unwrap();
        client.restore_session(session).await.unwrap();
        let room = client.get_room(room_id).unwrap();
        let restored_member = room
            .get_member_no_sync(user_id!("@bob:example.com"))
            .await
            .unwrap()
            .unwrap();
        let restored_summary = member_summary(&restored_member);
        assert_eq!(restored_summary.name(), "Bobby");
        assert_eq!(
            restored_summary.avatar_url.as_deref().map(|uri| uri.as_str()),
            Some("mxc://example.com/new-avatar")
        );
        let stored = get_receipts_for_timeline_events(
            &room,
            events
                .as_array()
                .unwrap()
                .iter()
                .map(|event| {
                    TimelineEvent::from_plaintext(Raw::from_json(
                        serde_json::value::to_raw_value(event).unwrap(),
                    ))
                })
                .collect(),
        )
        .await;
        let mut info = RoomInfo::default();
        let settings = crate::tests::mock_settings();
        insert_msgs_and_receipts(stored, &mut info, &mut BTreeMap::default(), &settings);
        assert_eq!(
            info.user_receipts[&ReceiptThread::Main][user_id!("@bob:example.com")],
            "$second"
        );
        assert_eq!(
            info.user_receipts[&ReceiptThread::Unthreaded][user_id!("@carol:example.com")],
            "$second"
        );
        assert_eq!(
            info.user_receipts[&ReceiptThread::Unthreaded][user_id!("@sender:example.com")],
            "$second"
        );
        assert_eq!(
            info.user_receipts[&ReceiptThread::Thread(event_id!("$root").to_owned())]
                [user_id!("@dave:example.com")],
            "$root"
        );
        assert!(
            info.user_receipts
                .values()
                .all(|users| !users.contains_key(user_id!("@private:example.com")))
        );
        let thread = ReceiptThread::Thread(event_id!("$root").to_owned());
        assert_eq!(
            info.user_receipts[&thread][user_id!("@edit-reader:example.com")],
            "$reply-edit"
        );
        assert_eq!(
            info.user_receipts[&thread][user_id!("@reaction-reader:example.com")],
            "$reply-reaction"
        );
    }

    #[tokio::test]
    async fn connection_status_tracks_real_sync_failure_and_recovery() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (responses, receiver) = unbounded_channel::<(&'static str, &'static str)>();
        let receiver = Arc::new(tokio::sync::Mutex::new(receiver));
        let _server = TestTask(tokio::spawn(async move {
            let mut requests = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let Ok((mut socket, _)) = accepted else { break };
                        let receiver = receiver.clone();
                        requests.spawn(async move {
                            let mut bytes = [0u8; 8192];
                            let size = socket.read(&mut bytes).await.unwrap_or(0);
                            let request = String::from_utf8_lossy(&bytes[..size]);
                            let (status, body) = if request.starts_with("GET /_matrix/client/v3/sync?") {
                                match receiver.lock().await.recv().await {
                                    Some(response) => response,
                                    None => return,
                                }
                            } else if request.contains("/keys/upload") {
                                ("200 OK", r#"{"one_time_key_counts":{}}"#)
                            } else if request.contains("/keys/query") {
                                ("200 OK", r#"{"device_keys":{},"failures":{}}"#)
                            } else {
                                ("404 Not Found", r#"{"errcode":"M_NOT_FOUND","error":"fixture"}"#)
                            };
                            let reply = format!(
                                "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()
                            );
                            let _ = socket.write_all(reply.as_bytes()).await;
                        });
                    },
                    _ = requests.join_next(), if !requests.is_empty() => {},
                }
            }
        }));
        let client = Client::builder()
            .homeserver_url(url)
            .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11])
            .request_config(RequestConfig::new().retry_limit(0))
            .build()
            .await
            .unwrap();
        client
            .restore_session(MatrixSession {
                meta: matrix_sdk::SessionMeta {
                    user_id: matrix_sdk::ruma::user_id!("@fixture:example.com").to_owned(),
                    device_id: "FIXTURE".into(),
                },
                tokens: matrix_sdk::SessionTokens {
                    access_token: "fixture-token".into(),
                    refresh_token: None,
                },
            })
            .await
            .unwrap();
        let (status, mut observed) = watch::channel(SyncConnectionState::Connecting);
        let _sync = TestTask(tokio::spawn(sync_forever(
            client,
            status,
            Duration::from_millis(1),
            WorkerStop::default(),
            None,
        )));
        assert_eq!(*observed.borrow_and_update(), SyncConnectionState::Connecting);
        for (response, expected) in [
            (("200 OK", r#"{"next_batch":"one","rooms":{}}"#), SyncConnectionState::Connected),
            (
                (
                    "503 Service Unavailable",
                    r#"{"errcode":"M_UNKNOWN","error":"fixture unavailable"}"#,
                ),
                SyncConnectionState::Disconnected,
            ),
            (("200 OK", r#"{"next_batch":"two","rooms":{}}"#), SyncConnectionState::Connected),
            (
                ("403 Forbidden", r#"{"errcode":"M_FORBIDDEN","error":"fixture denied"}"#),
                SyncConnectionState::Disconnected,
            ),
            (("200 OK", r#"{"next_batch":"three","rooms":{}}"#), SyncConnectionState::Connected),
            (
                (
                    "401 Unauthorized",
                    r#"{"errcode":"M_UNKNOWN_TOKEN","error":"expired","soft_logout":true}"#,
                ),
                SyncConnectionState::SessionExpired,
            ),
        ] {
            responses.send(response).unwrap();
            tokio::time::timeout(Duration::from_secs(10), observed.changed())
                .await
                .unwrap()
                .unwrap();
            assert_eq!(*observed.borrow_and_update(), expected);
        }
        tokio::time::timeout(Duration::from_secs(1), async {
            while !_sync.0.is_finished() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("a final expired session must stop sync retries");
    }

    #[tokio::test]
    async fn duplicate_sync_results_do_not_publish_spurious_connection_changes() {
        let (status, mut observed) = watch::channel(SyncConnectionState::Connecting);
        publish_connection(&status, SyncConnectionState::Connected);
        observed.changed().await.unwrap();
        assert_eq!(*observed.borrow_and_update(), SyncConnectionState::Connected);
        publish_connection(&status, SyncConnectionState::Connected);
        assert!(!observed.has_changed().unwrap());
    }

    #[tokio::test]
    async fn final_expiry_is_sticky_and_does_not_rewrite_credentials() {
        let (events, changes) = tokio::sync::broadcast::channel(4);
        let (tx, mut rx) = unbounded_channel();
        let (status, mut observed) = watch::channel(SyncConnectionState::Connected);
        let _listener = TestTask(tokio::spawn(forward_session_changes(
            changes,
            tx,
            status.clone(),
            true,
            None,
        )));
        events
            .send(matrix_sdk::SessionChange::UnknownToken(
                matrix_sdk::ruma::api::error::UnknownTokenErrorData::new(),
            ))
            .unwrap();
        tokio::time::timeout(Duration::from_secs(1), observed.changed())
            .await
            .unwrap()
            .unwrap();
        assert_eq!(*observed.borrow_and_update(), SyncConnectionState::SessionExpired);
        assert!(rx.try_recv().is_err());
        publish_connection(&status, SyncConnectionState::Connected);
        publish_connection(&status, SyncConnectionState::Disconnected);
        assert_eq!(*observed.borrow(), SyncConnectionState::SessionExpired);
        events.send(matrix_sdk::SessionChange::TokensRefreshed).unwrap();
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(1), rx.recv()).await.unwrap(),
            Some(WorkerTask::SaveTokens)
        ));
    }

    #[tokio::test]
    async fn a_transient_native_refresh_notification_does_not_expire_the_session() {
        let (events, changes) = tokio::sync::broadcast::channel(4);
        let (tx, mut rx) = unbounded_channel();
        let (status, observed) = watch::channel(SyncConnectionState::Connected);
        let _listener =
            TestTask(tokio::spawn(forward_session_changes(changes, tx, status, false, None)));
        events
            .send(matrix_sdk::SessionChange::UnknownToken(
                matrix_sdk::ruma::api::error::UnknownTokenErrorData::new(),
            ))
            .unwrap();
        events.send(matrix_sdk::SessionChange::TokensRefreshed).unwrap();
        assert!(matches!(
            tokio::time::timeout(Duration::from_secs(1), rx.recv()).await.unwrap(),
            Some(WorkerTask::SaveTokens)
        ));
        assert_eq!(*observed.borrow(), SyncConnectionState::Connected);
        assert!(rx.try_recv().is_err());
    }

    struct LogoutFixture {
        worker: ClientWorker,
        directory: std::path::PathBuf,
        server: JoinHandle<()>,
        logout_paths: Arc<std::sync::Mutex<Vec<String>>>,
    }

    impl Drop for LogoutFixture {
        fn drop(&mut self) {
            self.server.abort();
            let _ = std::fs::remove_dir_all(&self.directory);
        }
    }

    async fn logout_fixture(response: &str) -> LogoutFixture {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let response = response.to_owned();
        let logout_paths = Arc::new(std::sync::Mutex::new(Vec::new()));
        let captured = logout_paths.clone();
        let server = tokio::spawn(async move {
            let mut refreshes = 0;
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut buffer = [0u8; 8192];
                let size = stream.read(&mut buffer).await.unwrap_or(0);
                let request = String::from_utf8_lossy(&buffer[..size]);
                let first = request.lines().next().unwrap_or_default();
                let is_logout = first.starts_with("POST /_matrix/client/v3/logout ");
                let reply = if is_logout {
                    captured.lock().unwrap().push(first.to_owned());
                    response.clone()
                } else if first.starts_with("POST /_matrix/client/v3/refresh ") {
                    refreshes += 1;
                    let body = serde_json::json!({
                        "access_token": format!("fixture-access-{refreshes}"),
                        "refresh_token": format!("fixture-refresh-{refreshes}"),
                    });
                    logout_response("200 OK", &body.to_string())
                } else {
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{}".into()
                };
                let _ = stream.write_all(reply.as_bytes()).await;
            }
        });
        let client = Client::builder()
            .homeserver_url(url)
            .server_versions([matrix_sdk::ruma::api::MatrixVersion::V1_11])
            .request_config(RequestConfig::new().retry_limit(0))
            .build()
            .await
            .unwrap();
        client
            .restore_session(MatrixSession {
                meta: matrix_sdk::SessionMeta {
                    user_id: matrix_sdk::ruma::user_id!("@user:example.com").to_owned(),
                    device_id: "TESTDEVICE".into(),
                },
                tokens: matrix_sdk::SessionTokens {
                    access_token: "fixture-token".into(),
                    refresh_token: Some("fixture-refresh-0".into()),
                },
            })
            .await
            .unwrap();
        let directory = tempfile::Builder::new()
            .prefix("ode-logout-test-")
            .tempdir()
            .unwrap()
            .keep();
        let mut settings = crate::tests::mock_settings();
        settings.session_json = directory.join("session.json");
        settings.device_json = directory.join("device.json");
        settings.sqlite_dir = directory.join("sqlite");
        std::fs::create_dir_all(&settings.sqlite_dir).unwrap();
        std::fs::write(settings.sqlite_dir.join("crypto"), "keep encryption keys").unwrap();
        settings.unlock_for_test();
        let session = client.matrix_auth().session().unwrap();
        settings.write_session(session.clone()).unwrap();
        std::fs::write(directory.join("other-account-session"), "other account token").unwrap();
        LogoutFixture {
            worker: ClientWorker {
                lifetime_stop: WorkerStop::default(),
                stop: WorkerStop::default(),
                initialized: false,
                signed_out: false,
                credentials_dirty: false,
                settings,
                client,
                connection_status: watch::channel(SyncConnectionState::Connecting).0,
                receipt_sender: ReceiptSender::for_test(),
                load_handle: None,
                sync_handle: None,
                token_handle: Some(tokio::spawn(std::future::pending())),
                unspawned_receipt_stream: None,
                background_start: None,
                store: None,
            },
            directory,
            server,
            logout_paths,
        }
    }

    fn logout_response(status: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    async fn next_token_save(rx: &mut UnboundedReceiver<WorkerTask>) -> WorkerTask {
        let task = tokio::time::timeout(Duration::from_secs(1), rx.recv())
            .await
            .expect("session changes must reach the worker")
            .expect("session listener must remain alive");
        assert!(matches!(task, WorkerTask::SaveTokens));
        task
    }

    fn assert_current_tokens_are_saved(fixture: &LogoutFixture) {
        let saved = fixture
            .worker
            .settings
            .read_session(&fixture.worker.settings.session_json)
            .unwrap();
        let matrix_sdk::AuthSession::Matrix(saved) = saved.into() else {
            panic!("Matrix fixture session");
        };
        assert_eq!(saved.tokens, fixture.worker.client.matrix_auth().session().unwrap().tokens);
        let encrypted = std::fs::read_to_string(&fixture.worker.settings.session_json).unwrap();
        assert!(!encrypted.contains("fixture-access-"));
        assert!(!encrypted.contains("fixture-refresh-"));
    }

    #[test]
    fn session_listener_subscribes_before_first_poll_and_persists_real_refresh() {
        // Refresh on a separate runtime while the listener's current-thread runtime is idle.
        // A subscription created inside the spawned task would miss this SDK notification.
        let network = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let mut fixture = network.block_on(logout_fixture(&logout_response("200 OK", "{}")));
        let listener = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let (tx, mut rx) = unbounded_channel();
        listener.block_on(async { fixture.worker.setup_persistent_tokens(tx) });
        network
            .block_on(fixture.worker.client.matrix_auth().refresh_access_token())
            .unwrap();
        listener.block_on(async {
            fixture.worker.run(next_token_save(&mut rx).await).await;
            assert_current_tokens_are_saved(&fixture);
        });
    }

    #[tokio::test]
    async fn lagged_session_listener_saves_latest_tokens_and_keeps_receiving_refreshes() {
        let mut fixture = logout_fixture(&logout_response("200 OK", "{}")).await;
        let (events, changes) = tokio::sync::broadcast::channel(1);
        let (tx, mut rx) = unbounded_channel();
        for _ in 0..3 {
            fixture.worker.client.matrix_auth().refresh_access_token().await.unwrap();
            events.send(matrix_sdk::SessionChange::TokensRefreshed).unwrap();
        }
        // Two notifications have been lost before the listener runs. Both the lag recovery
        // and retained notification request the *current* SDK session, not an old token.
        let _listener = TestTask(tokio::spawn(forward_session_changes(
            changes,
            tx,
            watch::channel(SyncConnectionState::Connecting).0,
            true,
            None,
        )));
        for _ in 0..2 {
            fixture.worker.run(next_token_save(&mut rx).await).await;
            assert_current_tokens_are_saved(&fixture);
        }
        fixture.worker.client.matrix_auth().refresh_access_token().await.unwrap();
        events.send(matrix_sdk::SessionChange::TokensRefreshed).unwrap();
        fixture.worker.run(next_token_save(&mut rx).await).await;
        assert_current_tokens_are_saved(&fixture);
    }

    #[tokio::test]
    async fn session_listener_exits_when_event_channel_closes() {
        let (events, changes) = tokio::sync::broadcast::channel(1);
        let (tx, mut rx) = unbounded_channel();
        drop(events);
        tokio::time::timeout(
            Duration::from_secs(1),
            forward_session_changes(
                changes,
                tx,
                watch::channel(SyncConnectionState::Connecting).0,
                true,
                None,
            ),
        )
        .await
        .expect("closed SDK notifications must stop the listener");
        assert!(rx.recv().await.is_none());
    }

    #[tokio::test]
    async fn session_listener_exits_when_idle_worker_channel_closes() {
        let (_events, changes) = tokio::sync::broadcast::channel(1);
        let (tx, rx) = unbounded_channel();
        let listener = tokio::spawn(forward_session_changes(
            changes,
            tx,
            watch::channel(SyncConnectionState::Connecting).0,
            true,
            None,
        ));
        tokio::task::yield_now().await;
        drop(rx);
        tokio::time::timeout(Duration::from_secs(1), listener)
            .await
            .expect("an idle listener must stop when its worker exits")
            .unwrap();
    }

    #[tokio::test]
    async fn lag_recovery_token_saves_queued_before_logout_cannot_restore_session() {
        let mut fixture = logout_fixture(&logout_response("200 OK", "{}")).await;
        let (events, changes) = tokio::sync::broadcast::channel(1);
        let (tx, mut rx) = unbounded_channel();
        events.send(matrix_sdk::SessionChange::TokensRefreshed).unwrap();
        events.send(matrix_sdk::SessionChange::TokensRefreshed).unwrap();
        let _listener = TestTask(tokio::spawn(forward_session_changes(
            changes,
            tx,
            watch::channel(SyncConnectionState::Connecting).0,
            true,
            None,
        )));
        let lag_recovery = next_token_save(&mut rx).await;
        let retained_refresh = next_token_save(&mut rx).await;
        fixture.worker.logout("@user:example.com".into()).await.unwrap();
        fixture.worker.run(lag_recovery).await;
        fixture.worker.run(retained_refresh).await;
        assert!(fixture.worker.signed_out);
        assert!(!fixture.worker.credentials_dirty);
        assert!(!fixture.worker.settings.session_json.exists());
    }

    #[tokio::test]
    async fn native_logout_revokes_only_current_session_and_preserves_encryption_and_other_accounts()
     {
        let mut fixture = logout_fixture(&logout_response("200 OK", "{}")).await;
        fixture.worker.logout("@user:example.com".into()).await.unwrap();
        let settings = fixture.worker.settings.clone();
        assert!(!settings.session_json.exists());
        assert!(settings.read_saved_device().is_some());
        assert!(settings.sqlite_dir.join("crypto").exists());
        assert!(fixture.directory.join("other-account-session").exists());
        assert!(fixture.worker.signed_out);
        assert!(fixture.worker.token_handle.is_none());
        // Even a SaveTokens command queued before logout cannot recreate the session.
        fixture.worker.save_tokens().await;
        assert!(!settings.session_json.exists());
        assert_eq!(fixture.logout_paths.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn local_logout_cleanup_can_retry_without_another_remote_revocation() {
        let mut fixture = logout_fixture(&logout_response("200 OK", "{}")).await;
        let path = fixture.worker.settings.session_json.clone();
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        assert!(fixture.worker.logout("@user:example.com".into()).await.is_err());
        assert!(fixture.worker.signed_out);
        assert_eq!(fixture.logout_paths.lock().unwrap().len(), 1);
        std::fs::remove_dir(&path).unwrap();
        fixture.worker.logout("@user:example.com".into()).await.unwrap();
        assert!(!path.exists());
        assert_eq!(fixture.logout_paths.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn failed_logout_keeps_saved_session_and_token_persistence_for_retry() {
        let mut fixture = logout_fixture(&logout_response(
            "403 Forbidden",
            r#"{"errcode":"M_FORBIDDEN","error":"fixture denial"}"#,
        ))
        .await;
        assert!(fixture.worker.logout("@user:example.com".into()).await.is_err());
        assert!(fixture.worker.settings.session_json.exists());
        assert!(!fixture.worker.signed_out);
        assert!(fixture.worker.token_handle.is_some());
    }

    #[tokio::test]
    async fn failed_token_persistence_retries_without_discarding_the_saved_credentials() {
        let mut fixture = logout_fixture(&logout_response("200 OK", "{}")).await;
        let path = fixture.worker.settings.session_json.clone();
        let backup = fixture.directory.join("held-session");
        let original = std::fs::read(&path).unwrap();
        std::fs::rename(&path, &backup).unwrap();
        std::fs::create_dir(&path).unwrap();
        fixture.worker.save_tokens().await;
        assert!(fixture.worker.credentials_dirty);
        assert_eq!(std::fs::read(&backup).unwrap(), original);
        std::fs::remove_dir(&path).unwrap();
        std::fs::rename(&backup, &path).unwrap();
        fixture.worker.save_tokens().await;
        assert!(!fixture.worker.credentials_dirty);
        let saved = fixture.worker.settings.read_session(&path).unwrap();
        assert_eq!(saved.user_id(), fixture.worker.settings.user_id);
        assert!(!std::fs::read_to_string(&path).unwrap().contains("fixture-token"));
        fixture.worker.logout("@user:example.com".into()).await.unwrap();
        fixture.worker.credentials_dirty = true;
        fixture.worker.save_tokens().await;
        assert!(!fixture.worker.credentials_dirty);
        assert!(!path.exists());
    }

    #[tokio::test]
    async fn expired_session_can_still_be_logged_out_locally() {
        let mut fixture = logout_fixture(&logout_response(
            "401 Unauthorized",
            r#"{"errcode":"M_UNKNOWN_TOKEN","error":"expired"}"#,
        ))
        .await;
        fixture.worker.logout("@user:example.com".into()).await.unwrap();
        assert!(!fixture.worker.settings.session_json.exists());
        assert!(fixture.worker.signed_out);
    }

    #[tokio::test]
    async fn logout_rejects_another_identity_before_revoking_or_deleting_session() {
        let mut fixture = logout_fixture(&logout_response("200 OK", "{}")).await;
        assert!(fixture.worker.logout("@other:example.com".into()).await.is_err());
        assert!(fixture.worker.settings.session_json.exists());
        assert!(fixture.logout_paths.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn dropping_a_native_connection_releases_the_store_while_sdk_client_still_exists() {
        let program = crate::tests::mock_store().await;
        let client = program.application.worker.client.clone();
        let store = Arc::new(crate::store::StateStore::new(program));
        let weak_store = Arc::downgrade(&store);
        let (_receipt_tx, receipt_rx) = receipt_delivery::channel();
        let (_tx, rx) = unbounded_channel();
        let mut worker = ClientWorker {
            lifetime_stop: WorkerStop::default(),
            stop: WorkerStop::default(),
            initialized: false,
            signed_out: false,
            credentials_dirty: false,
            settings: crate::tests::mock_settings(),
            client: client.clone(),
            connection_status: watch::channel(SyncConnectionState::Connecting).0,
            receipt_sender: _receipt_tx.clone(),
            load_handle: None,
            sync_handle: None,
            token_handle: None,
            unspawned_receipt_stream: Some(receipt_rx),
            background_start: None,
            store: None,
        };
        worker.init(store.clone()).await;
        let connection = WorkerGuard::spawn(worker, rx);
        drop(store);
        drop(connection);
        tokio::time::timeout(Duration::from_secs(1), async {
            while weak_store.upgrade().is_some() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("SDK event contexts and worker tasks must not retain a disconnected account");
        // Keeping this clone alive proves that the SDK itself holds only a weak store context.
        assert!(!client.is_active());
    }
}

#[cfg(test)]
#[path = "content_fallback_tests.rs"]
mod content_fallback_tests;

#[cfg(test)]
#[path = "timeline_projection_tests.rs"]
mod timeline_projection_tests;

#[cfg(test)]
mod projection_revision_tests {
    use matrix_sdk::ruma::{owned_event_id, owned_room_id, owned_user_id};

    use super::*;

    #[tokio::test]
    async fn repeated_housekeeping_and_space_state_do_not_publish_revisions() {
        let store = crate::store::StateStore::new(crate::tests::mock_store().await);
        let store = Arc::new(store);
        let client = store.lock().await.application.worker.client.clone();
        let mut changes = store.subscribe();
        refresh_rooms(&client, &store, true, &WorkerStop::default()).await;
        assert!(!changes.has_changed().unwrap());
        let event = || {
            serde_json::from_value::<SyncStateEvent<SpaceChildEventContent>>(serde_json::json!({
                "type":"m.space.child", "event_id":"$space", "sender":"@sender:example.org",
                "state_key":"!child:example.org", "origin_server_ts":1,
                "content":{"via":["example.org"]}
            }))
            .unwrap()
        };
        {
            let mut guard = store.lock().await;
            apply_space_child(&mut guard, owned_room_id!("!parent:example.org"), event());
        }
        assert!(changes.has_changed().unwrap());
        changes.borrow_and_update();
        {
            let mut guard = store.lock().await;
            apply_space_child(&mut guard, owned_room_id!("!parent:example.org"), event());
        }
        assert!(!changes.has_changed().unwrap());
    }

    #[test]
    fn duplicate_unknown_receipt_is_not_a_change() {
        let mut info = RoomInfo::default();
        let user = owned_user_id!("@reader:example.org");
        let event = owned_event_id!("$not-loaded");
        assert!(info.receipt_would_change(&ReceiptThread::Main, &user, &event));
        info.set_receipt(ReceiptThread::Main, user.clone(), event.clone());
        assert!(!info.receipt_would_change(&ReceiptThread::Main, &user, &event));
    }
}
#[cfg(test)]
#[path = "retention_sdk_tests.rs"]
mod retention_sdk_tests;

#[cfg(test)]
#[path = "retention_hint_tests.rs"]
mod retention_hint_tests;

#[path = "retention_worker.rs"]
mod retention_worker;

#[cfg(test)]
#[path = "receipt_delivery_protocol_tests.rs"]
mod receipt_delivery_protocol_tests;
