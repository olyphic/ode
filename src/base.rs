// Modified for ode in 2026; derived from iamb. See NOTICE for attribution.
//! # Common types and utilities
//!
//! The types defined here get used throughout ode.

use std::collections::HashSet;

use matrix_sdk::ruma::events::poll::start::PollStartEvent;
use matrix_sdk::ruma::events::poll::unstable_start::{
    UnstablePollStartEvent,
    UnstablePollStartEventContent,
};
use matrix_sdk::ruma::events::reaction::ReactionEvent;
use matrix_sdk::ruma::events::relation::Replacement;
use matrix_sdk::ruma::events::room::encrypted::RoomEncryptedEvent;
use matrix_sdk::ruma::events::room::member::MembershipState;
use matrix_sdk::ruma::events::room::message::{
    RelationWithoutReplacement,
    RoomMessageEvent,
    RoomMessageEventContentWithoutRelation,
};
use matrix_sdk::ruma::events::room::redaction::{
    OriginalSyncRoomRedactionEvent,
    SyncRoomRedactionEvent,
};
use matrix_sdk::ruma::events::space::child::SpaceChildEventContent;
use matrix_sdk::ruma::events::sticker::{StickerEvent, StickerEventContent};
use matrix_sdk::ruma::events::{MessageLikeEvent, OriginalMessageLikeEvent};
use matrix_sdk::ruma::presence::PresenceState;
use matrix_sdk::ruma::{OwnedMxcUri, OwnedTransactionId};
use tokio::sync::Notify;

use crate::message::poll::{
    PendingPollEdit,
    Poll,
    PollEventLocation,
    PollIdentity,
    PollRelation,
    UnloadedPoll,
    UnloadedUnstablePoll,
    UnstablePoll,
    UnstablePollRelation,
};
use crate::notifications::NotificationHandle;
use crate::prelude::*;

#[path = "retention.rs"]
mod retention;
pub use retention::{HistoryAction, HistoryRequest, HistoryRetention};

const ROOM_FETCH_DEBOUNCE: Duration = Duration::from_secs(2);

/// An action taken against an ongoing verification request.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum VerifyAction {
    /// Accept a verification request.
    Accept,

    /// Cancel an in-progress verification.
    Cancel,

    /// Confirm an in-progress verification.
    Confirm,

    /// Reject an in-progress verification due to mismatched Emoji.
    Mismatch,

    /// Start an interactive (SAS) emoji verification
    Emoji,
}

/// Shared domain state; rendering and editor state belong to the native frontend.
pub struct ProgramStore {
    pub application: ChatStore,
}

impl ProgramStore {
    pub fn new(application: ChatStore) -> Self {
        Self { application }
    }
}

pub type AsyncProgramStore = Arc<crate::store::StateStore<ProgramStore>>;
pub type OdeResult<T> = Result<T, OdeError>;

/// Insert a default value without tying Matrix state to an editor completion map.
pub trait GetOrDefault<K, V> {
    fn get_or_default(&mut self, key: K) -> &mut V;
}

impl<K: Ord, V: Default> GetOrDefault<K, V> for BTreeMap<K, V> {
    fn get_or_default(&mut self, key: K) -> &mut V {
        self.entry(key).or_default()
    }
}

/// Reaction events for some message.
///
/// The event identifier used as a key here is the ID for the reaction, and not for the message
/// it's reacting to.
pub type MessageReactions = HashMap<OwnedEventId, (String, OwnedUserId, Option<MediaSource>)>;

pub type MessageEdits = BTreeMap<MessageKey, RoomMessageEventContentWithoutRelation>;
pub type UserReceipts = HashMap<ReceiptThread, HashMap<OwnedUserId, OwnedEventId>>;

/// Captured projection IDs and their immutable UI observation order.
pub(crate) struct ReadPosition {
    pub local_event: OwnedEventId,
    pub remote_event: Option<OwnedEventId>,
    pub sequence: u64,
}

/// Keep the author until the original arrives; a replacement's target ID alone
/// never authorizes it to change a message.
struct PendingMessageEdit {
    sender: OwnedUserId,
    room: OwnedRoomId,
    content: RoomMessageEventContentWithoutRelation,
    was_encrypted: bool,
}

impl PendingMessageEdit {
    fn applies_to(&self, message: &Message) -> bool {
        matches!(&message.event, MessageEvent::Original(original, _)
            if original.sender == self.sender && original.room_id == self.room
                && (!message.was_encrypted || self.was_encrypted))
    }
}

/// Errors encountered during application use.
#[derive(thiserror::Error, Debug)]
pub enum OdeError {
    /// A failure related to the cryptographic store.
    #[error("Cryptographic storage error: {0}")]
    CryptoStore(#[from] matrix_sdk::encryption::CryptoStoreError),

    #[error("Failed to import room keys: {0}")]
    FailedKeyImport(#[from] matrix_sdk::encryption::RoomKeyImportError),

    /// An HTTP error.
    #[error("HTTP client error: {0}")]
    Http(#[from] matrix_sdk::HttpError),

    /// A failure from the Matrix client.
    #[error("Matrix client error: {0}")]
    Matrix(#[from] matrix_sdk::Error),

    /// A failure when sending a message.
    #[error("Send queue error: {0}")]
    SendQueue(#[from] matrix_sdk::send_queue::RoomSendQueueError),

    /// A failure in the sled storage.
    #[error("Matrix client storage error: {0}")]
    Store(#[from] matrix_sdk::StoreError),

    /// A failure during serialization or deserialization.
    #[error("Serialization/deserialization error: {0}")]
    Serde(#[from] serde_json::Error),

    /// An unknown room was specified.
    #[error("Unknown room identifier: {0}")]
    UnknownRoom(OwnedRoomId),

    /// An invalid room alias id was specified.
    #[error("Invalid room alias id: {0}")]
    InvalidRoomAliasId(#[from] matrix_sdk::ruma::IdParseError),

    /// A failure occurred during verification.
    #[error("Verification request error: {0}")]
    VerificationRequestError(#[from] matrix_sdk::encryption::identities::RequestVerificationError),

    /// A failure occurred while recovering the encryption secrets.
    #[error("Recovery error: {0}")]
    RecoveryError(#[from] matrix_sdk::encryption::recovery::RecoveryError),

    #[error("Notification setting error: {0}")]
    NotificationSettingError(#[from] matrix_sdk::NotificationSettingsError),

    /// A failure related to images.
    #[error("Image error: {0}")]
    Image(#[from] image::ImageError),

    /// An failure during disk/network/ipc/etc. I/O.
    #[error("Input/Output error: {0}")]
    IOError(#[from] std::io::Error),

    /// A generic error that doesn't need a specific error type.
    #[error("{0}")]
    Custom(String),
}

impl From<matrix_sdk::event_cache::EventCacheError> for OdeError {
    fn from(value: matrix_sdk::event_cache::EventCacheError) -> Self {
        Self::from(matrix_sdk::Error::from(value))
    }
}

impl From<matrix_sdk::authentication::oauth::OAuthError> for OdeError {
    fn from(value: matrix_sdk::authentication::oauth::OAuthError) -> Self {
        Self::from(matrix_sdk::Error::from(value))
    }
}

/// Indicates where an [EventId] lives in the [ChatStore].
#[derive(Clone)]
pub enum EventLocation {
    /// The [EventId] belongs to a message like event.
    ///
    /// If the first argument is [None], then it's part of the main scrollback. When [Some],
    /// it specifies which thread it's in reply to.
    Message(Option<OwnedEventId>, MessageKey),

    /// The [EventId] belongs to a reaction to the given event.
    Reaction(OwnedEventId),

    /// The [EventId] belongs to an edit for the given event and has key [MessageKey].
    Edit(OwnedEventId, MessageKey),

    /// The [EventId] belongs to an aggregation for the given poll.
    Poll(OwnedEventId, PollEventLocation),
}

impl EventLocation {
    fn to_message_key(&self) -> Option<&MessageKey> {
        match self {
            EventLocation::Message(_, key) => Some(key),
            _ => None,
        }
    }
    fn to_thread_root(&self) -> Option<&EventId> {
        match self {
            EventLocation::Message(root, _) => root.as_deref(),
            _ => None,
        }
    }
}

/// Indicates where a local echo lives in the [`ChatStore`].
#[derive(Debug, Clone)]
pub enum EchoLocation {
    /// The [`OwnedTransactionId`] belongs to a message.
    ///
    /// If the first argument is [`None`], then it's part of the main scrollback. When [`Some`], it
    /// specifies which thread it's in reply to.
    Message(Option<OwnedEventId>, MessageKey),

    /// The local echo has been replaced by an event with this event id.
    Replaced(OwnedEventId),
}

/// Byte progress from the SDK upload operation, independent of room-event delivery.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct UploadProgress {
    pub current: u64,
    pub total: u64,
    /// The complete attachment has been accepted by the media server, not yet sent as a room event.
    pub finished: bool,
}

/// Durable SDK errors are restored into this UI-neutral local echo state.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct LocalSendState {
    pub error: Option<String>,
    pub recoverable: bool,
    pub upload: Option<UploadProgress>,
}

impl Default for LocalSendState {
    fn default() -> Self {
        Self { error: None, recoverable: true, upload: None }
    }
}

/// The [`OwnedUserId`]s for users with the given displayname in [`DisplayNameStore`].
#[derive(Default)]
struct DisplayNameUsers {
    /// Joined or invited users. Count towards username disambiguation.
    active: HashSet<OwnedUserId>,

    /// Left and knocking users. Are always disambiguated.
    inactive: HashSet<OwnedUserId>,
}

/// Information about a user within a specific room.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MemberSummary {
    /// The member's user identifier.
    pub user_id: OwnedUserId,

    /// The member's display name in this room, if they have one.
    pub display_name: Option<String>,

    /// The member's current Matrix avatar, if set.
    pub avatar_url: Option<OwnedMxcUri>,

    /// The member's current room membership (joined/invited/knocked/etc).
    pub membership: MembershipState,
}

impl MemberSummary {
    /// The display name to show for this member, falling back to their localpart.
    pub fn name(&self) -> &str {
        self.display_name.as_deref().unwrap_or_else(|| self.user_id.localpart())
    }

    /// Whether this member has joined the room.
    pub fn is_join(&self) -> bool {
        self.membership == MembershipState::Join
    }

    /// Whether this member has been invited to the room.
    pub fn is_invite(&self) -> bool {
        self.membership == MembershipState::Invite
    }

    /// Whether this member has knocked on the room.
    pub fn is_knock(&self) -> bool {
        self.membership == MembershipState::Knock
    }

    /// Whether this member should be counted as active in the room.
    ///
    /// Active room members appear in the member list and participate in display name disambiguation,
    /// and so on.
    pub fn is_active(&self) -> bool {
        self.is_join() || self.is_invite() || self.is_knock()
    }
}

/// Track the display names for users and render any needed disambiguation for
/// those with overlapping names.
#[derive(Default)]
pub struct DisplayNameStore {
    /// The boolean is the same `is_active` field as the argument to [`Self::set`].
    by_ids: BTreeMap<OwnedUserId, (Option<String>, bool)>,

    by_names: BTreeMap<String, DisplayNameUsers>,
}

impl DisplayNameStore {
    /// Update the `HashSet` associated with a given displayname.
    ///
    /// Note that this *could* be done more elegantly using the Entry API, but
    /// is intentionally written in a way to avoid cloning conflicting display
    /// names.
    fn set_by_name(&mut self, user_id: OwnedUserId, name: &str, is_active: bool) {
        if let Some(existing) = self.by_names.get_mut(name) {
            if is_active {
                existing.active.insert(user_id);
            } else {
                existing.inactive.insert(user_id);
            }
        } else {
            let mut value = DisplayNameUsers::default();
            if is_active {
                value.active.insert(user_id);
            } else {
                value.inactive.insert(user_id);
            }
            self.by_names.insert(name.to_owned(), value);
        }
    }

    /// Track a new user ID to displayname mapping, or unset any existing ones. `is_active` tracks,
    /// whether the user is an active member (invited or joined) or not.
    pub fn set(&mut self, user_id: OwnedUserId, name: Option<String>, is_active: bool) {
        if let Some(name) = name.as_deref() {
            self.set_by_name(user_id.clone(), name, is_active);
        }

        if self
            .by_ids
            .get(&user_id)
            .is_some_and(|(n, a)| *n == name && *a == is_active)
        {
            // nothing to do
            return;
        }

        let previous = self.by_ids.insert(user_id.to_owned(), (name, is_active));

        let Some((Some(name), was_active)) = previous else {
            // no previous entry in `self.by_names` to remove
            return;
        };

        let Some(users) = self.by_names.get_mut(&name) else {
            return;
        };

        if was_active {
            users.active.remove(&user_id);
        } else {
            users.inactive.remove(&user_id);
        }

        if users.active.is_empty() && users.inactive.is_empty() {
            self.by_names.remove(&name);
        }
    }

    pub fn get<'a>(&'a self, user_id: &UserId) -> Option<Cow<'a, str>> {
        let (displayname, is_active) = self.by_ids.get(user_id)?;
        let displayname = displayname.as_ref()?;
        let users = self.by_names.get(displayname)?;

        if !users.active.contains(user_id) && !users.inactive.contains(user_id) {
            // Internal consistency error? Assume no display name:
            return None;
        }

        // Inactive members are always assumed to be ambiguous.
        if *is_active && users.active.len() == 1 {
            // Unambiguous!
            return Some(Cow::Borrowed(displayname.as_str()));
        }

        // Ambiguous username, so include unique user ID:
        Some(Cow::Owned(format!("{displayname} ({user_id})")))
    }
}

bitflags::bitflags! {
    /// Additional information about a room.
    #[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
    pub struct RoomInfoFlags: u32 {
        /// No flags specified.
        const NONE = 0b00000000;

        /// All notifications for this room have been muted.
        const MUTED = 0b00000001;

        /// Non-mention/keyword notifications for this room have been muted.
        const CALMED = 0b00000010;
    }
}

/// Information about room's the user's joined.
/// Bounded SDK-authoritative payload for a currently visible history bridge card.
/// It is actionable context, never an ordering or receipt position in a timeline.
pub struct HistoryPin {
    pub message: Message,
    pub scope: ReceiptThread,
    pub reactions: MessageReactions,
}

#[derive(Default)]
pub struct RoomInfo {
    pub history_pins: HashMap<OwnedEventId, HistoryPin>,
    pub history_pin_owner: Option<u64>,
    /// The display name for this room.
    pub name: Option<String>,

    /// The tags placed on this room.
    pub tags: Option<Tags>,

    pub flags: RoomInfoFlags,

    /// A map of event IDs to where they are stored in this struct.
    pub keys: HashMap<OwnedEventId, EventLocation>,
    pub echo_keys: HashMap<OwnedTransactionId, EchoLocation>,
    pub local_send: HashMap<OwnedTransactionId, LocalSendState>,
    /// Successful sends whose remote cache event has not arrived yet.
    pub acknowledged_echoes: HashMap<OwnedTransactionId, OwnedEventId>,

    /// Ordered SDK positions, including events hidden from the rendered timeline.
    pub timeline_positions: HashMap<OwnedEventId, MessageKey>,
    pub timeline_scopes: HashMap<OwnedEventId, ReceiptThread>,
    /// Relation event identities remain hidden when redaction strips their relation content.
    pub hidden_relations: HashSet<OwnedEventId>,

    /// The messages loaded for this room.
    messages: Messages,

    /// A map of read markers to display on different events.
    pub event_receipts: HashMap<ReceiptThread, HashMap<OwnedEventId, HashSet<OwnedUserId>>>,
    /// A map of the most recent read marker for each user.
    ///
    /// Every receipt in this map should also have an entry in [`event_receipts`](`Self::event_receipts`),
    /// however not every user has an entry. If a user's most recent receipt is
    /// older than the oldest loaded event, that user will not be included.
    pub user_receipts: UserReceipts,
    /// A map of message identifiers to a map of reaction events.
    pub reactions: HashMap<OwnedEventId, MessageReactions>,
    /// A map of message identifiers to a list of edit events for message that are not yet cached.
    unloaded_edits: HashMap<OwnedEventId, BTreeMap<MessageKey, PendingMessageEdit>>,
    /// A map of message identifiers to the aggregated data for a poll that hasn't been loaded.
    pub unloaded_polls: HashMap<OwnedEventId, UnloadedPoll>,
    pub unloaded_unstable_polls: HashMap<OwnedEventId, UnloadedUnstablePoll>,

    /// A map of message identifiers to thread replies.
    threads: HashMap<OwnedEventId, Messages>,

    /// Whether the scrollback for this room is currently being fetched.
    pub fetching: bool,

    /// Whether all messages are loaded.
    pub reached_timeline_start: bool,

    pub history_is_historical: bool,
    pub history_has_newer: bool,
    /// An SDK entry lacked a trustworthy envelope; shown as an unindexed room warning.
    pub content_warning: bool,

    /// The time that we last fetched scrollback for this room.
    pub fetch_last: Option<Instant>,

    /// Users currently typing in this room, and when we received notification of them doing so.
    pub users_typing: Option<(Instant, Vec<OwnedUserId>)>,

    /// The display names for users in this room.
    pub display_names: DisplayNameStore,

    /// Cached information about the members in this room.
    ///
    /// Note that this includes members who have left or been banned, so you may need to
    /// filter out values when iterating over it, depending on the use case.
    pub memberships: HashMap<OwnedUserId, MemberSummary>,

    /// The last time the room was rendered, used to detect if it is currently open.
    pub draw_last: Option<Instant>,

    /// The room's pinned events, mirrored from the SDK's room state for rendering.
    pub pinned_events: Vec<OwnedEventId>,

    /// Pinned events fetched from the SDK that aren't in the loaded scrollback.
    pub pinned_previews: HashMap<OwnedEventId, Message>,

    /// How many times fetching each pinned event has failed.
    pub pinned_failures: HashMap<OwnedEventId, u8>,
}

impl RoomInfo {
    /// Reset the remote projection while retaining durable pending sends and room metadata.
    pub fn reset_remote_timeline(&mut self, event_ids: Vec<OwnedEventId>) {
        self.messages.retain(|key, _| matches!(key.id, MessageId::Local(_)));
        self.threads.retain(|_, messages| {
            messages.retain(|key, _| matches!(key.id, MessageId::Local(_)));
            !messages.is_empty()
        });
        self.content_warning = false;
        self.keys.clear();
        self.reactions.clear();
        self.unloaded_edits.clear();
        self.unloaded_polls.clear();
        self.unloaded_unstable_polls.clear();
        self.timeline_scopes.clear();
        self.hidden_relations.clear();
        self.timeline_positions.clear();
        self.append_timeline_order(event_ids);
    }

    pub fn append_timeline_order(&mut self, event_ids: Vec<OwnedEventId>) {
        let start = self.timeline_positions.len();
        self.timeline_positions
            .extend(event_ids.into_iter().enumerate().map(|(index, id)| {
                let key = MessageKey {
                    order: (start + index) as i64 + 1,
                    ts: MilliSecondsSinceUnixEpoch::from_system_time(std::time::UNIX_EPOCH)
                        .unwrap()
                        .into(),
                    id: id.clone().into(),
                };
                (id, key)
            }));
    }

    /// Install a prepared remote projection without replacing newer receipts or local send state.
    pub fn install_remote_timeline(&mut self, mut remote: Self, baseline_receipts: &UserReceipts) {
        let mut replaced: Vec<_> = remote
            .echo_keys
            .iter()
            .filter_map(|(transaction, location)| {
                if let EchoLocation::Replaced(event) = location {
                    Some((transaction.clone(), event.clone()))
                } else {
                    None
                }
            })
            .collect();
        replaced.extend(
            self.acknowledged_echoes
                .iter()
                .filter(|(_, event)| remote.get_event(event).is_some())
                .map(|(transaction, event)| (transaction.clone(), event.clone())),
        );
        for (transaction, event) in replaced {
            self.remove_local_echo(&transaction);
            self.echo_keys.insert(transaction, EchoLocation::Replaced(event));
        }
        // Pending events can arrive while the SDK cache is being hydrated.
        for (key, message) in std::mem::take(&mut self.messages).into_entries() {
            if matches!(key.id, MessageId::Local(_)) {
                remote.messages.insert(key, message);
            }
        }
        for (root, messages) in std::mem::take(&mut self.threads) {
            for (key, message) in messages.into_entries() {
                if matches!(key.id, MessageId::Local(_)) {
                    remote.get_thread_mut(Some(root.clone())).insert(key, message);
                }
            }
        }
        // Receipt users remain complete for represented scopes. Historical thread
        // scopes outside this window reload from the SDK rather than accumulating forever.
        let mut retained_roots = remote.timeline_positions.keys().cloned().collect::<HashSet<_>>();
        retained_roots.extend(remote.threads.keys().cloned());
        retained_roots.extend(remote.timeline_scopes.values().filter_map(|scope| {
            if let ReceiptThread::Thread(root) = scope {
                Some(root.clone())
            } else {
                None
            }
        }));
        // Current store receipts can be newer than the SDK reads used to prepare this projection.
        for (scope, users) in std::mem::take(&mut self.user_receipts) {
            if matches!(&scope, ReceiptThread::Thread(root) if !retained_roots.contains(root)) {
                continue;
            }
            for (user, event) in users {
                let changed_during_preparation =
                    baseline_receipts.get(&scope).and_then(|users| users.get(&user)) !=
                        Some(&event);
                let prepared_known = remote
                    .user_receipts
                    .get(&scope)
                    .and_then(|users| users.get(&user))
                    .is_some_and(|anchor| remote.receipt_key(anchor).is_some());
                if changed_during_preparation ||
                    !prepared_known ||
                    remote.receipt_key(&event).is_some()
                {
                    remote.set_receipt(scope.clone(), user, event);
                }
            }
        }
        self.content_warning = remote.content_warning;
        self.messages = remote.messages;
        self.threads = remote.threads;
        self.keys = remote.keys;
        self.timeline_positions = remote.timeline_positions;
        self.timeline_scopes = remote.timeline_scopes;
        self.hidden_relations = remote.hidden_relations;
        self.reactions = remote.reactions;
        self.unloaded_edits = remote.unloaded_edits;
        self.unloaded_polls = remote.unloaded_polls;
        self.unloaded_unstable_polls = remote.unloaded_unstable_polls;
        self.user_receipts = remote.user_receipts;
        self.event_receipts = remote.event_receipts;
        self.echo_keys.retain(|transaction, location| {
            match location {
                EchoLocation::Message(..) => true,
                EchoLocation::Replaced(event) => {
                    self.timeline_positions.contains_key(event) ||
                        self.acknowledged_echoes.contains_key(transaction)
                },
            }
        });
    }

    /// Removing a queue item must also remove the displayed local message, including thread echoes.
    pub fn remove_local_echo(&mut self, transaction: &matrix_sdk::ruma::TransactionId) {
        self.local_send.remove(transaction);
        self.acknowledged_echoes.remove(transaction);
        if let Some(EchoLocation::Message(thread, key)) = self.echo_keys.remove(transaction) {
            self.get_thread_mut(thread).remove(&key);
        }
    }

    pub fn get_thread(&self, root: Option<&EventId>) -> Option<&Messages> {
        if let Some(thread_root) = root {
            self.threads.get(thread_root)
        } else {
            Some(&self.messages)
        }
    }

    pub fn get_thread_mut(&mut self, root: Option<OwnedEventId>) -> &mut Messages {
        if let Some(thread_root) = root {
            self.threads.entry(thread_root).or_default()
        } else {
            &mut self.messages
        }
    }

    /// Get the event for the last message in a thread (or the thread root if there are no
    /// in-thread replies yet).
    ///
    /// This does not apply edits to the returned event.
    ///
    /// This returns `None` if the event identifier isn't in the room.
    pub fn get_thread_last<'a>(
        &'a self,
        thread_root: &OwnedEventId,
    ) -> Option<&'a OriginalRoomMessageEvent> {
        let last = self.threads.get(thread_root).and_then(|t| Some(t.last_key_value()?.1));

        let msg = if let Some(last) = last {
            &last.event
        } else if let EventLocation::Message(_, key) = self.keys.get(thread_root)? {
            let msg = self.messages.get(key)?;
            &msg.event
        } else {
            return None;
        };

        if let MessageEvent::Original(ev, _) = &msg {
            Some(ev)
        } else {
            None
        }
    }

    /// Get a pinned message, from the scrollback if it's loaded or else from the fetched previews.
    pub fn get_pinned(&self, event_id: &EventId) -> Option<&Message> {
        self.get_event(event_id).or_else(|| self.pinned_previews.get(event_id))
    }

    /// Whether fetching a pinned event has failed too many times to keep retrying.
    pub fn pinned_unavailable(&self, event_id: &EventId) -> bool {
        self.pinned_failures
            .get(event_id)
            .is_some_and(|failures| *failures >= PINNED_FETCH_ATTEMPTS)
    }

    /// Record the result of fetching a pinned event.
    pub fn insert_pinned(&mut self, event_id: OwnedEventId, msg: Option<Message>) {
        match msg {
            Some(msg) => {
                self.pinned_failures.remove(&event_id);
                self.pinned_previews.insert(event_id, msg);
            },
            None => {
                let failures = self.pinned_failures.entry(event_id).or_default();
                *failures = failures.saturating_add(1);
            },
        }
    }

    /// Pinned events that still need to be fetched.
    pub fn missing_pinned(&self) -> Vec<OwnedEventId> {
        self.pinned_events
            .iter()
            .filter(|id| self.get_pinned(id).is_none() && !self.pinned_unavailable(id))
            .cloned()
            .collect()
    }

    pub fn get_receipt_thread(&self, event_id: &EventId) -> Option<ReceiptThread> {
        match self.keys.get(event_id) {
            Some(EventLocation::Message(None, _)) => Some(ReceiptThread::Main),
            Some(EventLocation::Message(Some(root), _)) => {
                Some(ReceiptThread::Thread(root.clone()))
            },
            _ if self.timeline_scopes.contains_key(event_id) => {
                self.timeline_scopes.get(event_id).cloned()
            },
            _ if self.timeline_positions.contains_key(event_id) => Some(ReceiptThread::Main),
            _ => self.history_pins.get(event_id).map(|pin| pin.scope.clone()),
        }
    }

    /// Map an event identifier to its [MessageKey].
    pub fn get_message_key(&self, event_id: &EventId) -> Option<&MessageKey> {
        self.keys
            .get(event_id)
            .and_then(EventLocation::to_message_key)
            .or_else(|| self.timeline_positions.get(event_id))
    }

    /// Get an event for an identifier.
    pub fn get_event(&self, event_id: &EventId) -> Option<&Message> {
        self.keys
            .get(event_id)
            .and_then(|loc| self.get_thread(loc.to_thread_root())?.get(loc.to_message_key()?))
            .or_else(|| self.history_pins.get(event_id).map(|pin| &pin.message))
    }

    /// Get an event for an identifier as mutable. Main corridor values always win.
    pub fn get_event_mut(&mut self, event_id: &EventId) -> Option<&mut Message> {
        if let Some(loc) = self.keys.get(event_id).cloned() &&
            let Some(key) = loc.to_message_key()
        {
            let root = loc.to_thread_root();
            if self.get_thread(root).is_some_and(|messages| messages.get(key).is_some()) {
                return self.get_thread_mut(root.map(ToOwned::to_owned)).get_mut(key);
            }
        }
        self.history_pins.get_mut(event_id).map(|pin| &mut pin.message)
    }

    pub fn message_reactions(&self, event_id: &EventId) -> Option<&MessageReactions> {
        if matches!(self.keys.get(event_id), Some(EventLocation::Message(..))) {
            self.reactions.get(event_id)
        } else {
            self.history_pins
                .get(event_id)
                .map(|pin| &pin.reactions)
                .or_else(|| self.reactions.get(event_id))
        }
    }

    pub fn message_reactions_mut(&mut self, event_id: &EventId) -> Option<&mut MessageReactions> {
        if matches!(self.keys.get(event_id), Some(EventLocation::Message(..))) {
            Some(self.reactions.entry(event_id.to_owned()).or_default())
        } else {
            self.history_pins.get_mut(event_id).map(|pin| &mut pin.reactions)
        }
    }

    /// Map an event identifier to its [`MessageKey`] and thread root.
    fn get_message_thread_key(
        &self,
        message_id: &MessageId,
    ) -> Option<(Option<&EventId>, &MessageKey)> {
        let event_id = match message_id {
            MessageId::Local(id) => {
                let loc = self.echo_keys.get(id)?;
                match loc {
                    EchoLocation::Message(root, key) => return Some((root.as_deref(), key)),
                    EchoLocation::Replaced(event_id) => event_id,
                }
            },
            MessageId::Origin(event_id) => event_id,
        };

        let loc = self.keys.get(event_id)?;

        Some((loc.to_thread_root(), loc.to_message_key()?))
    }

    /// Get an event for an identifier.
    pub fn get_message(&self, message_id: &MessageId) -> Option<&Message> {
        if let MessageId::Origin(event_id) = message_id {
            return self.get_event(event_id);
        }
        let (root, key) = self.get_message_thread_key(message_id)?;

        self.get_thread(root)?.get(key)
    }

    pub fn redact(&mut self, ev: OriginalSyncRoomRedactionEvent) {
        let Some(redacts) = &ev.redacts else {
            return;
        };

        match self.keys.get(redacts) {
            None => return,
            Some(EventLocation::Edit(msg_event_id, edit_key)) => {
                let edit_key = edit_key.clone();
                let msg_loc = self.keys.get(msg_event_id).cloned();
                if let Some(EventLocation::Message(thread, msg_key)) = msg_loc {
                    if let Some(msg) = self.get_thread_mut(thread).get_mut(&msg_key) {
                        msg.remove_edit(&edit_key);
                    }
                } else {
                    self.unloaded_edits
                        .get_mut(msg_event_id)
                        .and_then(|edits| edits.remove(&edit_key));
                }

                if let Some(msg) = self.messages.get_mut(&edit_key) {
                    let ev = SyncRoomRedactionEvent::Original(ev);
                    msg.redact(ev);
                }
            },
            Some(EventLocation::Poll(poll_event_id, loc)) => {
                let poll_event_id = poll_event_id.to_owned();
                let loc = loc.to_owned();
                if let Some(Message { event, .. }) = self.get_event_mut(&poll_event_id) {
                    match event {
                        MessageEvent::Poll(poll) => poll.redact(&loc),
                        MessageEvent::UnstablePoll(poll) => poll.redact(&loc),
                        _ => (),
                    }
                } else if let Some(poll) = self.unloaded_polls.get_mut(&poll_event_id) {
                    poll.redact(&loc);
                } else if let Some(poll) = self.unloaded_unstable_polls.get_mut(&poll_event_id) {
                    poll.redact(&loc);
                }
            },
            Some(EventLocation::Message(None, key)) => {
                if let Some(msg) = self.messages.get_mut(key) {
                    let ev = SyncRoomRedactionEvent::Original(ev);
                    msg.redact(ev);
                }
            },
            Some(EventLocation::Message(Some(root), key)) => {
                if let Some(thread) = self.threads.get_mut(root) &&
                    let Some(msg) = thread.get_mut(key)
                {
                    let ev = SyncRoomRedactionEvent::Original(ev);
                    msg.redact(ev);
                }
            },
            Some(EventLocation::Reaction(event_id)) => {
                if let Some(reactions) = self.reactions.get_mut(event_id) {
                    reactions.remove(redacts);
                }

                self.keys.remove(redacts);
            },
        }
    }

    /// Insert a message with a [`EventLocation::Message`].
    fn insert_msglike(
        &mut self,
        event_id: OwnedEventId,
        thread_root: Option<OwnedEventId>,
        message: Message,
    ) {
        // Typed redacted contents no longer contain their thread relation. Preserve known
        // routing for this event identity when the cache replaces it with a redacted version.
        let thread_root = thread_root.or_else(|| {
            if matches!(
                message.event,
                MessageEvent::Redacted(..) | MessageEvent::EncryptedRedacted(..)
            ) {
                match self.timeline_scopes.get(&event_id) {
                    Some(ReceiptThread::Thread(root)) => Some(root.clone()),
                    _ => None,
                }
            } else {
                None
            }
        });
        let sender = message.sender.clone();

        let key = MessageKey {
            order: self.timeline_positions.get(&event_id).map_or(0, |key| key.order),
            ts: message.timestamp,
            id: event_id.clone().into(),
        };
        let loc = EventLocation::Message(thread_root.clone(), key.clone());
        if self.timeline_positions.contains_key(&event_id) {
            self.timeline_positions.insert(event_id.clone(), key.clone());
        }
        self.keys.insert(event_id.clone(), loc);

        let thread = self.get_thread_mut(thread_root);
        thread.insert_message(key, message);
        self.set_implicit_receipt(sender, event_id);
    }

    /// Insert a reaction to a message.
    pub fn insert_reaction(&mut self, react: ReactionEvent) {
        let MessageLikeEvent::Original(react) = react else {
            return;
        };
        let image_uri = OwnedMxcUri::from(react.content.relates_to.key.as_str());
        let source = image_uri.is_valid().then_some(MediaSource::Plain(image_uri));
        let rel_id = react.content.relates_to.event_id;
        let key = react.content.relates_to.key;

        let message = self.reactions.entry(rel_id.clone()).or_default();
        let event_id = react.event_id;
        let user_id = react.sender;

        message.insert(event_id.clone(), (key, user_id, source));

        let loc = EventLocation::Reaction(rel_id);
        self.keys.insert(event_id, loc);
    }

    /// Insert an identity-preserving presentation placeholder, never a synthetic wire event.
    pub fn insert_content_fallback(&mut self, message: Message, thread: Option<OwnedEventId>) {
        let Some(event_id) = message.event.event_id().map(ToOwned::to_owned) else {
            return;
        };
        self.insert_msglike(event_id, thread, message);
    }

    /// Insert a sticker
    pub fn insert_sticker(&mut self, sticker: StickerEvent) {
        let event_id = sticker.event_id().to_owned();
        let thread_root = match &sticker {
            MessageLikeEvent::Original(OriginalMessageLikeEvent {
                content:
                    StickerEventContent {
                        relates_to: Some(Relation::Thread(Thread { event_id, .. })),
                        ..
                    },
                ..
            }) => Some(event_id.to_owned()),
            _ => None,
        };

        self.insert_msglike(event_id, thread_root, sticker.into());
    }

    /// Insert the start of a poll.
    pub fn insert_poll_start_with_encryption(
        &mut self,
        poll: PollStartEvent,
        own_user_id: &UserId,
        was_encrypted: bool,
    ) {
        let event_id = poll.event_id().to_owned();
        let key = MessageKey {
            order: 0,
            ts: poll.origin_server_ts().into(),
            id: event_id.clone().into(),
        };

        match poll {
            MessageLikeEvent::Original(ev) => {
                let identity = PollIdentity {
                    sender: ev.sender.clone(),
                    room: ev.room_id.clone(),
                    was_encrypted,
                };
                if let Some(Relation::Replacement(Replacement {
                    event_id: poll_event_id,
                    new_content,
                    ..
                })) = ev.content.relates_to
                {
                    let loc = EventLocation::Poll(
                        poll_event_id.to_owned(),
                        PollEventLocation::Replacement(key.clone()),
                    );
                    let edit = PendingPollEdit { identity, content: new_content };
                    if let Some(msg) = self.get_event_mut(&poll_event_id) {
                        let MessageEvent::Poll(poll) = &mut msg.event else {
                            tracing::warn!("encountered poll replacement for non-poll message");
                            return;
                        };

                        if !poll.insert_replacement(key, edit) {
                            return;
                        }
                    } else {
                        self.unloaded_polls
                            .entry(poll_event_id)
                            .or_default()
                            .replacements
                            .insert(key, edit);
                    }
                    self.keys.insert(event_id.clone(), loc);
                } else {
                    let thread_root = match &ev.content.relates_to {
                        Some(Relation::Thread(Thread { event_id, .. })) => {
                            Some(event_id.to_owned())
                        },
                        _ => None,
                    };

                    let unloaded = self.unloaded_polls.remove(&ev.event_id).unwrap_or_default();
                    let msg = MessageEvent::Poll(
                        Poll::new(
                            ev.event_id,
                            own_user_id.to_owned(),
                            ev.content,
                            unloaded,
                            identity,
                        )
                        .into(),
                    );
                    let msg = Message::new(msg, ev.sender, ev.origin_server_ts.into());

                    self.insert_msglike(event_id, thread_root, msg);
                }
            },
            MessageLikeEvent::Redacted(ev) => {
                let message: Message = ev.into();

                self.insert_msglike(event_id, None, message);
            },
        }
    }

    /// Insert the start of a poll.
    pub fn insert_unstable_poll_start_with_encryption(
        &mut self,
        poll: UnstablePollStartEvent,
        own_user_id: &UserId,
        was_encrypted: bool,
    ) {
        let event_id = poll.event_id().to_owned();
        let key = MessageKey {
            order: 0,
            ts: poll.origin_server_ts().into(),
            id: event_id.clone().into(),
        };

        match poll {
            MessageLikeEvent::Original(ev) => {
                let identity = PollIdentity {
                    sender: ev.sender.clone(),
                    room: ev.room_id.clone(),
                    was_encrypted,
                };
                match ev.content {
                    UnstablePollStartEventContent::New(content) => {
                        let thread_root = match &content.relates_to {
                            Some(RelationWithoutReplacement::Thread(Thread {
                                event_id, ..
                            })) => Some(event_id.to_owned()),
                            _ => None,
                        };

                        let unloaded =
                            self.unloaded_unstable_polls.remove(&ev.event_id).unwrap_or_default();
                        let msg = MessageEvent::UnstablePoll(
                            UnstablePoll::new(
                                ev.event_id,
                                own_user_id.to_owned(),
                                content,
                                unloaded,
                                identity,
                            )
                            .into(),
                        );
                        let msg = Message::new(msg, ev.sender, ev.origin_server_ts.into());

                        self.insert_msglike(event_id, thread_root, msg);
                    },
                    UnstablePollStartEventContent::Replacement(content) => {
                        let loc = EventLocation::Poll(
                            content.relates_to.event_id.to_owned(),
                            PollEventLocation::Replacement(key.clone()),
                        );
                        let target = content.relates_to.event_id.clone();
                        let edit = PendingPollEdit { identity, content };
                        if let Some(msg) = self.get_event_mut(&target) {
                            let MessageEvent::UnstablePoll(poll) = &mut msg.event else {
                                tracing::warn!("encountered poll replacement for non-poll message");
                                return;
                            };

                            if !poll.insert_replacement(key, edit) {
                                return;
                            }
                        } else {
                            self.unloaded_unstable_polls
                                .entry(target)
                                .or_default()
                                .replacements
                                .insert(key, edit);
                        }
                        self.keys.insert(event_id.clone(), loc);
                    },
                    _ => {
                        tracing::warn!("ignoring unknown unstable poll variant");
                    },
                }
            },
            MessageLikeEvent::Redacted(ev) => {
                let message: Message = ev.into();

                self.insert_msglike(event_id, None, message);
            },
        }
    }

    /// Insert an event that relates to a poll
    #[cfg(test)]
    pub fn insert_poll_relation(&mut self, relation: PollRelation) {
        self.insert_poll_relation_with_provenance(relation, false, false);
    }

    pub fn insert_poll_relation_with_provenance(
        &mut self,
        relation: PollRelation,
        was_encrypted: bool,
        can_redact: bool,
    ) {
        let event_id = relation.event_id().to_owned();
        let poll_event_id = relation.poll_event_id().to_owned();

        let loc = if let Some(msg) = self.get_event_mut(&poll_event_id) {
            let MessageEvent::Poll(poll) = &mut msg.event else {
                tracing::warn!("encountered poll replacement for non-poll message");
                return;
            };

            poll.insert_relation(relation, was_encrypted, can_redact)
        } else {
            Some(
                self.unloaded_polls
                    .entry(poll_event_id.to_owned())
                    .or_default()
                    .insert_relation(relation, was_encrypted, can_redact),
            )
        };
        let Some(loc) = loc else {
            return;
        };
        self.keys.insert(event_id, EventLocation::Poll(poll_event_id, loc));
    }

    pub fn insert_unstable_poll_relation_with_provenance(
        &mut self,
        relation: UnstablePollRelation,
        was_encrypted: bool,
        can_redact: bool,
    ) {
        let event_id = relation.event_id().to_owned();
        let poll_event_id = relation.poll_event_id().to_owned();

        let loc = if let Some(msg) = self.get_event_mut(&poll_event_id) {
            let MessageEvent::UnstablePoll(poll) = &mut msg.event else {
                tracing::warn!("encountered poll replacement for non-poll message");
                return;
            };

            poll.insert_relation(relation, was_encrypted, can_redact)
        } else {
            Some(
                self.unloaded_unstable_polls
                    .entry(poll_event_id.to_owned())
                    .or_default()
                    .insert_relation(relation, was_encrypted, can_redact),
            )
        };
        let Some(loc) = loc else {
            return;
        };
        self.keys.insert(event_id, EventLocation::Poll(poll_event_id, loc));
    }

    /// Insert an edit.
    fn insert_edit(
        &mut self,
        edit_msg: RoomMessageEvent,
        replacement: Replacement<RoomMessageEventContentWithoutRelation>,
        was_encrypted: bool,
    ) {
        let RoomMessageEvent::Original(edit_msg) = edit_msg else {
            return;
        };
        let edit_key = MessageKey {
            order: 0,
            ts: edit_msg.origin_server_ts.into(),
            id: edit_msg.event_id.clone().into(),
        };
        let msg_loc = self.keys.get(&replacement.event_id).cloned();
        let edit = PendingMessageEdit {
            sender: edit_msg.sender,
            room: edit_msg.room_id,
            content: replacement.new_content,
            was_encrypted,
        };

        if let Some(EventLocation::Message(thread, key)) = msg_loc {
            // The edited message is already loaded in cache
            let Some(msg) = self.get_thread_mut(thread).get_mut(&key) else {
                return;
            };
            if edit.applies_to(msg) {
                msg.insert_edit(edit_key.clone(), edit.content);
            }
        } else {
            // The edited message is not yet loaded
            let entry = self.unloaded_edits.entry(replacement.event_id.clone());
            entry.or_default().insert(edit_key.clone(), edit);
        }

        let loc = EventLocation::Edit(replacement.event_id.clone(), edit_key.clone());
        self.keys.insert(edit_msg.event_id.clone(), loc);
    }

    pub fn insert_any_state(&mut self, msg: AnySyncStateEvent) {
        let event_id = msg.event_id().to_owned();

        self.insert_msglike(event_id, None, msg.into());
    }

    /// Inserts events that couldn't be decrypted into the scrollback.
    pub fn insert_encrypted(&mut self, msg: RoomEncryptedEvent) {
        let event_id = msg.event_id().to_owned();

        let thread_root = if let Some(EncryptedRelation::Thread(Thread { event_id, .. })) =
            msg.as_original().and_then(|ev| ev.content.relates_to.as_ref())
        {
            Some(event_id.to_owned())
        } else {
            None
        };

        self.insert_msglike(event_id, thread_root, msg.into());
    }

    /// Insert a message event and reconcile an acknowledged local transaction.
    #[cfg(test)]
    pub fn insert_message(&mut self, ev: RoomMessageEvent, settings: &ApplicationSettings) {
        self.insert_message_with_encryption(ev, settings, false);
    }

    /// Preserve SDK-proven encryption when validating incoming replacements.
    pub fn insert_message_with_encryption(
        &mut self,
        ev: RoomMessageEvent,
        settings: &ApplicationSettings,
        was_encrypted: bool,
    ) {
        let event_id = ev.event_id().to_owned();
        let acknowledged: Vec<_> = self
            .acknowledged_echoes
            .iter()
            .filter(|(_, id)| **id == event_id)
            .map(|(transaction, _)| transaction.clone())
            .collect();
        for transaction in acknowledged {
            self.remove_local_echo(&transaction);
            self.echo_keys
                .insert(transaction, EchoLocation::Replaced(event_id.clone()));
        }
        if let Some(original) = ev.as_original() &&
            original.sender == settings.user_id &&
            let Some(transaction) = &original.unsigned.transaction_id
        {
            self.remove_local_echo(transaction);
            self.echo_keys
                .insert(transaction.clone(), EchoLocation::Replaced(event_id.clone()));
        }
        let thread_root = match ev.as_original().and_then(|ev| ev.content.relates_to.as_ref()) {
            Some(Relation::Replacement(repl)) => {
                let repl = repl.to_owned();
                self.insert_edit(ev, repl, was_encrypted);
                return;
            },
            Some(Relation::Thread(Thread { event_id, .. })) => Some(event_id.to_owned()),
            _ => None,
        };
        let mut message: Message = ev.into();
        message.was_encrypted = was_encrypted;
        if let Some(edits) = self.unloaded_edits.remove(&event_id) {
            let valid = edits
                .into_iter()
                .filter(|(_, edit)| edit.applies_to(&message))
                .map(|(key, edit)| (key, edit.content))
                .collect();
            message.set_edits(valid);
        }
        self.insert_msglike(event_id, thread_root, message);
    }

    /// Indicates whether we've recently fetched scrollback for this room.
    pub fn recently_fetched(&self) -> bool {
        self.fetch_last.is_some_and(|i| i.elapsed() < ROOM_FETCH_DEBOUNCE)
    }

    fn clear_receipt(&mut self, thread: &ReceiptThread, user_id: &OwnedUserId) -> Option<()> {
        let old_user_receipts = self.user_receipts.get_mut(thread);
        let old_event_id = old_user_receipts.and_then(|rs| rs.remove(user_id))?;
        let old_thread = self.event_receipts.get_mut(thread)?;
        let old_receipts = old_thread.get_mut(&old_event_id)?;
        old_receipts.remove(user_id);

        if old_receipts.is_empty() {
            old_thread.remove(&old_event_id);
        }
        if old_thread.is_empty() {
            self.event_receipts.remove(thread);
        }

        None
    }

    /// Duplicate or older receipts do not change the projected read markers.
    pub fn receipt_would_change(
        &self,
        thread: &ReceiptThread,
        user_id: &UserId,
        event_id: &EventId,
    ) -> bool {
        let Some(old) = self.user_receipts.get(thread).and_then(|r| r.get(user_id)) else {
            return true;
        };
        if old == event_id {
            return false;
        }
        match (self.receipt_key(old), self.receipt_key(event_id)) {
            (Some(old), Some(new)) => new > old,
            _ => true,
        }
    }

    pub fn set_receipt(
        &mut self,
        thread: ReceiptThread,
        user_id: OwnedUserId,
        event_id: OwnedEventId,
    ) {
        if !self.receipt_would_change(&thread, &user_id, &event_id) {
            return;
        }

        self.clear_receipt(&thread, &user_id);
        self.event_receipts(&thread, &event_id).insert(user_id.clone());
        self.user_receipts.entry(thread).or_default().insert(user_id, event_id);
    }

    /// Get the users whose receipts currently point at the given event in the specified `thread`.
    fn event_receipts(
        &mut self,
        thread: &ReceiptThread,
        event_id: &EventId,
    ) -> &mut HashSet<OwnedUserId> {
        self.event_receipts
            .entry(thread.clone())
            .or_default()
            .entry(event_id.to_owned())
            .or_default()
    }

    fn receipt_key(&self, event_id: &EventId) -> Option<&MessageKey> {
        self.timeline_positions.get(event_id).or_else(|| {
            match self.keys.get(event_id)? {
                EventLocation::Message(_, key) => Some(key),
                _ => None,
            }
        })
    }

    /// Whenever a user sends a message, we can consider that an effective update to their
    /// read receipt, even when their client isn't sending them to the room.
    ///
    /// While the Matrix specification doesn't explicitly mention "implicit receipts", this
    /// is effectively what is described by "Marking notifications as read",
    ///
    /// > When the user updates their read receipt (either by using the API or by sending an
    /// > event), notifications prior to and including that event MUST be marked as read.
    ///
    /// This method is called every time we insert a new message into the [RoomInfo], so that
    /// we show in the timeline that the user has now read up to the point where they sent
    /// a message.
    fn set_implicit_receipt(&mut self, user_id: OwnedUserId, event_id: OwnedEventId) {
        let Some(thread) = self.get_receipt_thread(&event_id) else {
            return;
        };

        let current = self.user_receipts.get(&thread).and_then(|receipts| receipts.get(&user_id));
        let current_key = current.and_then(|event_id| self.receipt_key(event_id));

        if current.is_some() && current_key.is_none() {
            // Do not set an implicit receipt if we have an explicit receipt that points
            // at an event whose information we don't have, since we need it to make sure
            // that we don't move the receipt backwards in the timeline.
            //
            // This event could technically be newer than the one the receipt currently
            // points at, but we can't be sure, so just trust what the user's receipt in
            // the room says to point at, and we'll update it once they send us a new one.
            //
            // This technically makes it possible for a user who previously sent room
            // receipts and then switched to just private receipts to not have their marker
            // moved with recent messages, but solving that would require us to force a
            // load of the event that every user's read marker points at.
            return;
        }

        // If the user's client isn't thread-aware then make sure the implicit receipt
        // doesn't result in displaying a second read receipt after where their unthreaded
        // receipt is currently pointing at:
        self.clear_receipt(&ReceiptThread::Unthreaded, &user_id);

        self.set_receipt(thread, user_id, event_id);
    }

    /// This is called whenever the user has viewed the most recent message sent to a room or
    /// thread, so that we can update the read receipt on the homeserver.
    ///
    /// Note that the Matrix specification says:
    ///
    /// > Clients should send read receipts when there is some certainty that the event in
    /// > question has been displayed to the user. Simply receiving an event does not provide
    /// > enough certainty that the user has seen the event. The user SHOULD need to take some
    /// > action such as viewing the room that the event was sent to or dismissing a notification
    /// > in order for the event to count as “read”. Clients SHOULD NOT send read receipts for
    /// > events sent by their own user.
    pub(crate) fn fully_read(
        &mut self,
        room_id: OwnedRoomId,
        thread: ReceiptThread,
        observed: ReadPosition,
        worker: &Requester,
        settings: &ApplicationSettings,
        open_notifications: &mut HashMap<OwnedRoomId, Vec<NotificationHandle>>,
    ) -> Result<bool, crate::worker::ReceiptError> {
        let user_id = &settings.user_id;
        let Some(local) = self.get_event(&observed.local_event) else {
            return Ok(false);
        };
        let Some(local_order) =
            self.timeline_positions.get(&observed.local_event).map(|key| key.order)
        else {
            return Ok(false);
        };
        if self.get_receipt_thread(&observed.local_event).as_ref() != Some(&thread) ||
            matches!(&thread, ReceiptThread::Thread(root) if root == &observed.local_event)
        {
            return Ok(false);
        }
        if let Some(previous) = self.user_receipts.get(&thread).and_then(|users| users.get(user_id)) &&
            let Some(previous) = self.timeline_positions.get(previous) &&
            previous.order > local_order
        {
            return Ok(false);
        }
        if let Some(remote) = &observed.remote_event {
            let Some(message) = self.get_event(remote) else {
                return Ok(false);
            };
            let Some(remote_order) = self.timeline_positions.get(remote).map(|key| key.order)
            else {
                return Ok(false);
            };
            if message.sender == *user_id ||
                remote_order > local_order ||
                self.get_receipt_thread(remote).as_ref() != Some(&thread) ||
                matches!(&thread, ReceiptThread::Thread(root) if root == remote)
            {
                return Ok(false);
            }
        } else if local.sender != *user_id {
            return Ok(false);
        }
        if worker.receipts.is_closed() {
            return Err(crate::worker::ReceiptError::Closed);
        }
        if let Some(remote) = observed.remote_event {
            worker.send_receipt(
                room_id.clone(),
                thread.clone(),
                remote,
                settings,
                observed.sequence,
            )?;
        }
        let main = thread == ReceiptThread::Main;
        self.set_receipt(thread, user_id.clone(), observed.local_event);
        if main && let Some(handles) = open_notifications.get_mut(&room_id) {
            handles.retain(|notification| {
                let Some(event) = notification.event_id() else {
                    return true;
                };
                let keep = self.get_receipt_thread(event) != Some(ReceiptThread::Main) ||
                    self.timeline_positions
                        .get(event)
                        .is_none_or(|position| position.order > local_order);
                if !keep {
                    notification.dismiss();
                }
                keep
            });
            if handles.is_empty() {
                open_notifications.remove(&room_id);
            }
        }
        Ok(true)
    }

    /// Update typing information for this room.
    pub fn set_typing(&mut self, user_ids: Vec<OwnedUserId>) {
        self.users_typing = (Instant::now(), user_ids).into();
    }

    /// Checks if a given user has reacted with the given emoji on the given event
    pub fn user_reactions_contains(
        &self,
        user_id: &UserId,
        event_id: &EventId,
        emoji: &str,
    ) -> bool {
        if let Some(reactions) = self.message_reactions(event_id) {
            reactions
                .values()
                .any(|(annotation, user, _)| annotation == emoji && user == user_id)
        } else {
            false
        }
    }
}

/// Information about spaces the user's joined.
#[derive(Default)]
pub struct SpaceInfo {
    /// The space child events with content and `origin_server_ts`.
    pub children: HashMap<OwnedRoomId, (SpaceChildEventContent, MilliSecondsSinceUnixEpoch)>,
}

/// Information gathered during server syncs about joined rooms.
#[derive(Default)]
pub struct SyncInfo {
    /// Spaces that the user is a member of.
    pub spaces: Vec<MatrixRoom>,

    /// Rooms that the user is a member of.
    pub rooms: Vec<MatrixRoom>,

    /// DMs that the user is a member of.
    pub dms: Vec<MatrixRoom>,
}

impl SyncInfo {
    pub fn dms(&self) -> impl Iterator<Item = &RoomId> {
        self.dms.iter().map(|r| r.room_id())
    }
}

static MESSAGE_NEED_TTL: u8 = 30;

/// How many failed fetches of a pinned event before pinned-event loading stops retrying.
const PINNED_FETCH_ATTEMPTS: u8 = 10;

#[derive(Debug, PartialEq)]
/// Load messages until the event is loaded or `ttl` loads are exceeded
pub struct MessageNeed {
    pub event_id: OwnedEventId,
    pub ttl: u8,
}

#[derive(Default, Debug, PartialEq)]
pub struct Need {
    pub members: bool,
    pub pinned: bool,
    pub messages: Option<Vec<MessageNeed>>,
}

/// Things that need loading for different rooms.
#[derive(Default, Debug)]
pub struct RoomNeeds {
    needs: HashMap<OwnedRoomId, Need>,
    notify: Arc<Notify>,
}

impl RoomNeeds {
    /// Mark a room for needing to load members.
    pub fn need_members(&mut self, room_id: OwnedRoomId) {
        self.needs.entry(room_id).or_default().members = true;
        self.notify.notify_waiters();
    }

    /// Mark a room for needing to load messages.
    pub fn need_messages(&mut self, room_id: OwnedRoomId) {
        self.needs.entry(room_id).or_default().messages.get_or_insert_default();
        self.notify.notify_waiters();
    }

    /// Mark a room for needing to load messages until the given message is loaded or a retry limit
    /// is exceeded.
    pub fn need_message(&mut self, room_id: OwnedRoomId, event_id: OwnedEventId) {
        let messages = &mut self.needs.entry(room_id).or_default().messages.get_or_insert_default();

        messages.push(MessageNeed { event_id, ttl: MESSAGE_NEED_TTL });
        self.notify.notify_waiters();
    }

    pub fn need_messages_all(&mut self, room_id: OwnedRoomId, message_needs: Vec<MessageNeed>) {
        self.needs
            .entry(room_id)
            .or_default()
            .messages
            .get_or_insert_default()
            .extend(message_needs);
        self.notify.notify_waiters();
    }

    /// Return all requested rooms
    pub fn room_needs(&mut self) -> impl Iterator<Item = (OwnedRoomId, Need)> + use<> {
        std::mem::take(&mut self.needs).into_iter()
    }

    pub fn rooms(&self) -> usize {
        self.needs.len()
    }

    /// The returned [`Notify`] instance will be notified with [`Notify::notify_waiters`] for every
    /// inserted [`Need`].
    pub fn notifier(&self) -> Arc<Notify> {
        Arc::clone(&self.notify)
    }
}

/// The main application state.
pub struct ChatStore {
    /// Handle for communicating w/ the worker thread.
    pub worker: Requester,

    /// Map of joined rooms.
    pub rooms: BTreeMap<OwnedRoomId, RoomInfo>,

    /// Map of joined spaces.
    pub spaces: HashMap<OwnedRoomId, SpaceInfo>,

    /// Map of room aliases.
    pub aliases: BTreeMap<OwnedRoomAliasId, OwnedRoomId>,

    /// Presence information for other users.
    pub presences: BTreeMap<OwnedUserId, PresenceState>,

    /// In-progress and completed verifications.
    /// The map key is the `flow_id`.
    pub verifications: BTreeMap<String, VerificationRequest>,

    /// Settings for the current profile loaded from config file.
    pub settings: ApplicationSettings,

    /// Set of rooms that need more messages loaded in their scrollback.
    pub need_load: RoomNeeds,

    pub history: HistoryRetention,

    /// Information gathered by the background thread.
    pub sync_info: SyncInfo,

    /// Last draw time, used to match with RoomInfo's draw_last.
    pub draw_curr: Option<Instant>,

    /// Whether to ring the terminal bell on the next redraw.
    pub ring_bell: bool,

    /// An error raised while drawing, shown in the message bar on the next redraw.
    pub draw_error: Option<String>,

    /// Whether the application is currently focused
    pub focused: bool,

    /// Notifications that should be dismissed when the user opens the room.
    pub open_notifications: HashMap<OwnedRoomId, Vec<NotificationHandle>>,

    /// Renderer publication shares its existing bounded mailbox; no forwarding queue.
    pub(crate) notification_publisher: Option<crate::backend::publish::Publisher>,

    /// Shared with worker cancellation; contains no account credentials or SDK client.
    pub(crate) notification_producer:
        std::sync::Arc<std::sync::Mutex<Option<crate::desktop_notifications::Producer>>>,
}

impl ChatStore {
    /// Create a new [ChatStore].
    pub fn new(worker: Requester, settings: ApplicationSettings) -> OdeResult<Self> {
        let store = ChatStore {
            worker,
            settings,

            aliases: Default::default(),
            rooms: Default::default(),
            spaces: Default::default(),
            presences: Default::default(),
            verifications: Default::default(),
            need_load: Default::default(),
            history: Default::default(),
            sync_info: Default::default(),
            draw_curr: None,
            ring_bell: false,
            draw_error: None,
            focused: true,
            open_notifications: Default::default(),
            notification_producer: Default::default(),
            notification_publisher: None,
        };

        Ok(store)
    }

    /// Get the [RoomInfo] for a given room identifier.
    pub fn get_room_info(&mut self, room_id: OwnedRoomId) -> &mut RoomInfo {
        self.rooms.get_or_default(room_id)
    }

    /// Set the name and tags for a room.
    pub fn set_room_info(
        &mut self,
        room_id: OwnedRoomId,
        name: String,
        tags: Option<Tags>,
        aliases: Vec<OwnedRoomAliasId>,
        flags: RoomInfoFlags,
    ) {
        for alias in aliases {
            self.aliases.insert(alias, room_id.clone());
        }

        let info = self.rooms.get_or_default(room_id);
        info.name = name.into();
        info.flags = flags;
        info.tags = tags;
    }
}

#[cfg(test)]
pub mod tests {
    use std::iter::FromIterator as _;

    use matrix_sdk::ruma::events::reaction::ReactionEventContent;
    use matrix_sdk::ruma::events::relation::Annotation;
    use matrix_sdk::ruma::{MilliSecondsSinceUnixEpoch, owned_event_id};
    use pretty_assertions::assert_eq;
    use serde_json::{Map, Value};

    use super::*;
    use crate::tests::*;

    fn mock_room_message_event(
        content: RoomMessageEventContent,
        sender: OwnedUserId,
        key: MessageKey,
    ) -> RoomMessageEvent {
        let message = mock_room1_message(content, sender, key);
        let MessageEvent::Original(event, _) = message.event else {
            unreachable!("mock_room1_message always returns an original room message")
        };

        MessageLikeEvent::Original(*event)
    }

    fn create_reaction_event(
        content: &ReactionEventContent,
        event_id: &str,
        sender: &str,
    ) -> ReactionEvent {
        serde_json::from_value(Value::Object(Map::from_iter([
            ("type".to_owned(), Value::String("m.reaction".into())),
            ("content".to_owned(), serde_json::to_value(content).unwrap()),
            ("event_id".to_owned(), serde_json::to_value(event_id).unwrap()),
            ("sender".to_owned(), Value::String(sender.into())),
            (
                "origin_server_ts".to_owned(),
                serde_json::to_value(MilliSecondsSinceUnixEpoch::now()).unwrap(),
            ),
            ("room_id".to_owned(), Value::String("!foo:example.org".into())),
        ])))
        .unwrap()
    }

    fn replacement_event(id: &str, sender: &str, room: &RoomId, body: &str) -> RoomMessageEvent {
        serde_json::from_value(serde_json::json!({
            "type": "m.room.message",
            "event_id": id,
            "sender": sender,
            "room_id": room,
            "origin_server_ts": 2,
            "content": {
                "msgtype": "m.text", "body": format!("* {body}"),
                "m.new_content": { "msgtype": "m.text", "body": body },
                "m.relates_to": { "rel_type": "m.replace", "event_id": *MSG1_EVID }
            }
        }))
        .unwrap()
    }

    #[test]
    fn cross_sender_edits_never_replace_loaded_or_backfilled_messages() {
        for edit_first in [false, true] {
            let mut info = RoomInfo::default();
            let settings = mock_settings();
            let original = mock_room_message_event(
                RoomMessageEventContent::text_plain("original"),
                TEST_USER1.clone(),
                MSG1_KEY.clone(),
            );
            let forged =
                replacement_event("$forged-edit", TEST_USER2.as_str(), &TEST_ROOM1_ID, "forged");
            if edit_first {
                info.insert_message(forged, &settings);
                info.insert_message(original, &settings);
            } else {
                info.insert_message(original, &settings);
                info.insert_message(forged, &settings);
            }
            let message = info.get_event(&MSG1_EVID).unwrap();
            assert_eq!(message.sender, *TEST_USER1);
            assert_eq!(message.event.body(), "original", "edit first: {edit_first}");
        }
    }

    #[test]
    fn cross_room_edits_never_replace_loaded_or_backfilled_messages() {
        let other_room = matrix_sdk::ruma::room_id!("!other:example.org");
        for edit_first in [false, true] {
            let mut info = RoomInfo::default();
            let settings = mock_settings();
            let original = mock_room_message_event(
                RoomMessageEventContent::text_plain("original"),
                TEST_USER1.clone(),
                MSG1_KEY.clone(),
            );
            let forged = replacement_event(
                "$wrong-room-edit",
                TEST_USER1.as_str(),
                other_room,
                "wrong room",
            );
            if edit_first {
                info.insert_message(forged, &settings);
                info.insert_message(original, &settings);
            } else {
                info.insert_message(original, &settings);
                info.insert_message(forged, &settings);
            }
            assert_eq!(info.get_event(&MSG1_EVID).unwrap().event.body(), "original");
        }
    }

    #[test]
    fn plaintext_edits_cannot_replace_encrypted_messages_in_either_arrival_order() {
        for edit_first in [false, true] {
            for encrypted_original in [false, true] {
                for encrypted_edit in [false, true] {
                    let mut info = RoomInfo::default();
                    let settings = mock_settings();
                    let original = mock_room_message_event(
                        RoomMessageEventContent::text_plain("original"),
                        TEST_USER1.clone(),
                        MSG1_KEY.clone(),
                    );
                    let edit = replacement_event(
                        "$same-author-edit",
                        TEST_USER1.as_str(),
                        &TEST_ROOM1_ID,
                        "edited",
                    );
                    if edit_first {
                        info.insert_message_with_encryption(edit, &settings, encrypted_edit);
                        info.insert_message_with_encryption(
                            original,
                            &settings,
                            encrypted_original,
                        );
                    } else {
                        info.insert_message_with_encryption(
                            original,
                            &settings,
                            encrypted_original,
                        );
                        info.insert_message_with_encryption(edit, &settings, encrypted_edit);
                    }
                    let expected = if encrypted_original && !encrypted_edit {
                        "original"
                    } else {
                        "edited"
                    };
                    assert_eq!(info.get_event(&MSG1_EVID).unwrap().event.body(), expected);
                }
            }
        }
    }

    #[test]
    fn valid_edits_still_apply_and_redact_when_mixed_with_forged_edits() {
        for edit_first in [false, true] {
            let mut info = RoomInfo::default();
            let settings = mock_settings();
            let original = mock_room_message_event(
                RoomMessageEventContent::text_plain("original"),
                TEST_USER1.clone(),
                MSG1_KEY.clone(),
            );
            if !edit_first {
                info.insert_message(original.clone(), &settings);
            }
            info.insert_message(
                replacement_event("$valid-edit", TEST_USER1.as_str(), &TEST_ROOM1_ID, "valid edit"),
                &settings,
            );
            info.insert_message(
                replacement_event(
                    "$z-forged-edit",
                    TEST_USER2.as_str(),
                    &TEST_ROOM1_ID,
                    "forged edit",
                ),
                &settings,
            );
            if edit_first {
                info.insert_message(original, &settings);
            }
            assert_eq!(info.get_event(&MSG1_EVID).unwrap().event.body(), "valid edit");
            info.redact(
                serde_json::from_value(serde_json::json!({
                    "type": "m.room.redaction", "event_id": "$redact-valid-edit",
                    "sender": *TEST_USER1, "origin_server_ts": 3,
                    "redacts": "$valid-edit", "content": {}
                }))
                .unwrap(),
            );
            assert_eq!(info.get_event(&MSG1_EVID).unwrap().event.body(), "original");
        }
    }

    #[test]
    fn redacting_a_stable_poll_response_before_its_start_is_loaded_removes_it() {
        let mut info = RoomInfo::default();
        let poll_id = owned_event_id!("$unloaded-poll");
        let response: matrix_sdk::ruma::events::poll::response::OriginalPollResponseEvent =
            serde_json::from_value(serde_json::json!({
                "type": "m.poll.response",
                "event_id": "$early-response",
                "sender": "@voter:example.org",
                "room_id": "!room:example.org",
                "origin_server_ts": 1,
                "content": {
                    "m.selections": ["answer-a"],
                    "m.relates_to": { "rel_type": "m.reference", "event_id": poll_id }
                }
            }))
            .unwrap();
        info.insert_poll_relation(PollRelation::Response(response));
        assert_eq!(info.unloaded_polls[&poll_id].responses.len(), 1);
        let redaction = serde_json::from_value(serde_json::json!({
            "type": "m.room.redaction",
            "event_id": "$response-redaction",
            "sender": "@voter:example.org",
            "origin_server_ts": 2,
            "redacts": "$early-response",
            "content": {}
        }))
        .unwrap();
        info.redact(redaction);
        assert!(
            info.unloaded_polls[&poll_id].responses.is_empty(),
            "a backfilled poll must not resurrect an already redacted response"
        );
    }

    #[test]
    fn reaction_media_sources_are_preserved_without_a_rendering_manager() {
        let mut info = RoomInfo::default();
        let target = owned_event_id!("$custom-reaction-target");
        let content = ReactionEventContent::new(Annotation::new(
            target.clone(),
            "mxc://example.org/celebration".into(),
        ));
        info.insert_reaction(create_reaction_event(
            &content,
            "$custom-reaction",
            "@user:example.org",
        ));
        let (_, _, source) = info.reactions[&target].values().next().unwrap();
        assert!(
            matches!(source, Some(MediaSource::Plain(uri)) if uri.as_str() == "mxc://example.org/celebration")
        );
    }

    #[test]
    fn test_multiple_identical_reactions() {
        let mut info = RoomInfo::default();

        let content = ReactionEventContent::new(Annotation::new(
            owned_event_id!("$my_reaction"),
            "🏠".to_owned(),
        ));

        for i in 0..3 {
            let event_id = format!("$house_{i}");
            let react = create_reaction_event(&content, &event_id, "@foo:example.com");
            info.insert_reaction(react);
        }

        let content = ReactionEventContent::new(Annotation::new(
            owned_event_id!("$my_reaction"),
            "🙂".to_owned(),
        ));

        for i in 0..2 {
            let event_id = format!("$smile_{i}");
            let react = create_reaction_event(&content, &event_id, "@foo:example.com");
            info.insert_reaction(react);
        }

        for i in 2..4 {
            let event_id = format!("$smile2_{i}");
            let react = create_reaction_event(&content, &event_id, "@bar:example.com");
            info.insert_reaction(react);
        }

        let reactions = &info.reactions[&owned_event_id!("$my_reaction")];
        assert_eq!(reactions.len(), 7, "each reaction event stays addressable for removal");
        let mut counts = HashMap::new();
        for (emoji, user, _) in reactions.values() {
            *counts.entry((emoji.as_str(), user.as_str())).or_insert(0) += 1;
        }
        assert_eq!(counts.get(&("🏠", "@foo:example.com")), Some(&3));
        assert_eq!(counts.get(&("🙂", "@foo:example.com")), Some(&2));
        assert_eq!(counts.get(&("🙂", "@bar:example.com")), Some(&2));
    }

    #[test]
    fn test_implicit_receipt_tracks_message_sender_for_display() {
        let mut info = RoomInfo::default();
        let settings = mock_settings();
        let event = mock_room_message_event(
            RoomMessageEventContent::text_plain("sent by another user"),
            TEST_USER2.clone(),
            MSG5_KEY.clone(),
        );

        info.insert_message(event, &settings);

        assert_eq!(
            info.user_receipts
                .get(&ReceiptThread::Main)
                .and_then(|receipts| receipts.get(&*TEST_USER2)),
            Some(&*MSG5_EVID),
        );
        assert!(
            info.event_receipts
                .get(&ReceiptThread::Main)
                .and_then(|receipts| receipts.get(&*MSG5_EVID))
                .is_some_and(|users| users.contains(&*TEST_USER2))
        );
    }

    #[test]
    fn test_implicit_receipts_do_not_move_backwards_during_backpagination() {
        let mut info = RoomInfo::default();
        let settings = mock_settings();
        let newer = mock_room_message_event(
            RoomMessageEventContent::text_plain("newer"),
            TEST_USER2.clone(),
            MSG5_KEY.clone(),
        );
        let older = mock_room_message_event(
            RoomMessageEventContent::text_plain("older"),
            TEST_USER2.clone(),
            MSG2_KEY.clone(),
        );

        info.insert_message(newer, &settings);
        info.insert_message(older, &settings);

        assert_eq!(
            info.user_receipts
                .get(&ReceiptThread::Main)
                .and_then(|receipts| receipts.get(&*TEST_USER2)),
            Some(&*MSG5_EVID),
        );
    }

    #[test]
    fn test_implicit_receipt_preserves_thread_context() {
        let mut info = RoomInfo::default();
        let root = owned_event_id!("$thread_root");
        let reply = owned_event_id!("$thread_reply");
        let thread = ReceiptThread::Thread(root.clone());

        info.keys
            .insert(reply.clone(), EventLocation::Message(Some(root), MSG5_KEY.clone()));
        info.set_implicit_receipt(TEST_USER1.clone(), reply.clone());

        assert_eq!(
            info.user_receipts
                .get(&thread)
                .and_then(|receipts| receipts.get(&*TEST_USER1)),
            Some(&reply),
        );
    }

    #[test]
    fn test_implicit_receipt_supports_state_events() {
        let mut info = RoomInfo::default();
        info.keys
            .insert(MSG5_EVID.clone(), EventLocation::Message(None, MSG5_KEY.clone()));

        info.set_implicit_receipt(TEST_USER2.clone(), MSG5_EVID.clone());

        assert_eq!(
            info.user_receipts
                .get(&ReceiptThread::Main)
                .and_then(|receipts| receipts.get(&*TEST_USER2)),
            Some(&*MSG5_EVID),
        );
    }

    #[test]
    fn test_explicit_receipt_does_not_move_implicit_receipt_backwards() {
        let settings = mock_settings();
        let mut info = RoomInfo::default();
        let older = mock_room_message_event(
            RoomMessageEventContent::text_plain("older"),
            TEST_USER2.clone(),
            MSG2_KEY.clone(),
        );
        let newer = mock_room_message_event(
            RoomMessageEventContent::text_plain("newer"),
            TEST_USER2.clone(),
            MSG5_KEY.clone(),
        );

        info.insert_message(older, &settings);
        info.insert_message(newer, &settings);
        info.set_receipt(ReceiptThread::Main, TEST_USER2.clone(), MSG2_EVID.clone());

        assert_eq!(
            info.user_receipts
                .get(&ReceiptThread::Main)
                .and_then(|receipts| receipts.get(&*TEST_USER2)),
            Some(&*MSG5_EVID),
        );
    }

    #[test]
    fn test_implicit_receipt_waits_for_unloaded_explicit_receipt() {
        let settings = mock_settings();
        let mut info = RoomInfo::default();
        info.set_receipt(ReceiptThread::Main, TEST_USER2.clone(), MSG5_EVID.clone());
        let older = mock_room_message_event(
            RoomMessageEventContent::text_plain("older"),
            TEST_USER2.clone(),
            MSG2_KEY.clone(),
        );

        info.insert_message(older, &settings);

        assert_eq!(
            info.user_receipts
                .get(&ReceiptThread::Main)
                .and_then(|receipts| receipts.get(&*TEST_USER2)),
            Some(&*MSG5_EVID),
        );
    }

    #[test]
    fn test_need_load() {
        let room_id = TEST_ROOM1_ID.clone();

        let mut need_load = RoomNeeds::default();

        need_load.need_messages(room_id.clone());
        need_load.need_members(room_id.clone());

        assert_eq!(need_load.room_needs().collect::<Vec<(OwnedRoomId, Need)>>(), vec![(
            room_id,
            Need {
                members: true,
                messages: Some(Vec::new()),
                pinned: false
            }
        )],);
    }

    #[test]
    fn test_pinned_lookup() {
        let mut info = mock_room();
        let unloaded = owned_event_id!("$unloaded");

        info.pinned_events = vec![MSG3_EVID.clone(), unloaded.clone()];

        // Loaded messages come from the scrollback, so only the unloaded one needs fetching.
        assert!(info.get_pinned(&MSG3_EVID).is_some());
        assert_eq!(info.missing_pinned(), vec![unloaded.clone()]);

        info.insert_pinned(unloaded.clone(), mock_message1().into());
        assert!(info.get_pinned(&unloaded).is_some());
        assert!(info.missing_pinned().is_empty());

        // Failed fetches are retried until they hit the limit.
        let broken = owned_event_id!("$broken");
        info.pinned_events.push(broken.clone());

        for _ in 1..PINNED_FETCH_ATTEMPTS {
            info.insert_pinned(broken.clone(), None);
        }
        assert!(!info.pinned_unavailable(&broken));
        assert_eq!(info.missing_pinned(), vec![broken.clone()]);

        info.insert_pinned(broken.clone(), None);
        assert!(info.pinned_unavailable(&broken));
        assert!(info.missing_pinned().is_empty());
    }

    #[test]
    fn test_ambiguous_displaynames() {
        let mut store = DisplayNameStore::default();

        store.set(TEST_USER1.clone(), Some("John".into()), true);
        store.set(TEST_USER2.clone(), Some("John".into()), true);
        store.set(TEST_USER3.clone(), Some("Jane".into()), true);
        store.set(TEST_USER4.clone(), Some("Alice".into()), true);
        store.set(TEST_USER5.clone(), Some("Bob".into()), true);

        // TEST_USER1 and TEST_USER2 are both ambiguous, while the other are unambiguous:
        assert_eq!(store.get(&TEST_USER1).unwrap().as_ref(), "John (@user1:example.com)");
        assert_eq!(store.get(&TEST_USER2).unwrap().as_ref(), "John (@user2:example.com)");
        assert_eq!(store.get(&TEST_USER3).unwrap().as_ref(), "Jane");
        assert_eq!(store.get(&TEST_USER4).unwrap().as_ref(), "Alice");
        assert_eq!(store.get(&TEST_USER5).unwrap().as_ref(), "Bob");

        // TEST_USER1 becomes unambiguous when TEST_USER2 changes:
        store.set(TEST_USER2.clone(), Some("Eve".into()), true);
        assert_eq!(store.get(&TEST_USER1).unwrap().as_ref(), "John");
        assert_eq!(store.get(&TEST_USER2).unwrap().as_ref(), "Eve");
        assert_eq!(store.get(&TEST_USER3).unwrap().as_ref(), "Jane");
        assert_eq!(store.get(&TEST_USER4).unwrap().as_ref(), "Alice");
        assert_eq!(store.get(&TEST_USER5).unwrap().as_ref(), "Bob");

        // TEST_USER5 becomes ambiguous when TEST_USER2 once again changes their name to match:
        store.set(TEST_USER2.clone(), Some("Bob".into()), true);
        assert_eq!(store.get(&TEST_USER1).unwrap().as_ref(), "John");
        assert_eq!(store.get(&TEST_USER2).unwrap().as_ref(), "Bob (@user2:example.com)");
        assert_eq!(store.get(&TEST_USER3).unwrap().as_ref(), "Jane");
        assert_eq!(store.get(&TEST_USER4).unwrap().as_ref(), "Alice");
        assert_eq!(store.get(&TEST_USER5).unwrap().as_ref(), "Bob (@user5:example.com)");

        // Now "Everyone is John":
        store.set(TEST_USER2.clone(), Some("John".into()), true);
        store.set(TEST_USER3.clone(), Some("John".into()), true);
        store.set(TEST_USER4.clone(), Some("John".into()), true);
        store.set(TEST_USER5.clone(), Some("John".into()), true);
        assert_eq!(store.get(&TEST_USER1).unwrap().as_ref(), "John (@user1:example.com)");
        assert_eq!(store.get(&TEST_USER2).unwrap().as_ref(), "John (@user2:example.com)");
        assert_eq!(store.get(&TEST_USER3).unwrap().as_ref(), "John (@user3:example.com)");
        assert_eq!(store.get(&TEST_USER4).unwrap().as_ref(), "John (@user4:example.com)");
        assert_eq!(store.get(&TEST_USER5).unwrap().as_ref(), "John (@user5:example.com)");

        // 2-4 unset their displayname:
        store.set(TEST_USER2.clone(), None, true);
        store.set(TEST_USER3.clone(), None, true);
        store.set(TEST_USER4.clone(), None, true);
        // and 5 leaves
        store.set(TEST_USER5.clone(), Some("John".into()), false);
        assert_eq!(store.get(&TEST_USER1).unwrap().as_ref(), "John");
        assert_eq!(store.get(&TEST_USER2), None);
        assert_eq!(store.get(&TEST_USER3), None);
        assert_eq!(store.get(&TEST_USER4), None);
        assert_eq!(store.get(&TEST_USER5).unwrap().as_ref(), "John (@user5:example.com)");
    }
}

#[cfg(test)]
#[path = "poll_validation_tests.rs"]
mod poll_validation_tests;
