//! Renderer-neutral commands, events, and projected values crossing the Matrix worker boundary.
use std::collections::HashMap;
use std::sync::Arc;

use zeroize::Zeroize;

use crate::base::VerifyAction;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConnectionStatus {
    #[default]
    Connecting,
    Connected,
    Disconnected,
    SessionExpired,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum ComposePermission {
    #[default]
    Allowed,
    ReadOnly(String),
}

impl ComposePermission {
    pub fn reason(&self) -> Option<&str> {
        match self {
            Self::Allowed => None,
            Self::ReadOnly(reason) => Some(reason),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustWarning {
    pub user_id: String,
    pub display_name: String,
    pub own: bool,
}

/// Recovery material must never appear in intent diagnostics.
#[derive(Clone)]
pub struct RecoveryKey(String);

impl RecoveryKey {
    pub fn new(value: String) -> Self {
        Self(value)
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl std::fmt::Debug for RecoveryKey {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str("[REDACTED]")
    }
}

impl Drop for RecoveryKey {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum RecoveryStatus {
    #[default]
    Checking,
    Ready,
    Needed,
    NotConfigured,
    Unavailable(String),
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum RoomKind {
    Direct,
    #[default]
    Room,
    Space,
    Invite,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RoomItem {
    pub id: String,
    pub name: String,
    /// Cached Matrix Space avatar. Ordinary conversation rows remain text-only.
    pub avatar_url: Option<String>,
    pub kind: RoomKind,
    pub unread: u64,
    pub topic: String,
    pub members: u64,
    pub favorite: bool,
    pub space_children: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MemberItem {
    pub user_id: String,
    pub display_name: String,
    pub avatar_url: Option<String>,
}

/// One room reader and its latest known position in the projected conversation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct RankedReader {
    pub rank: usize,
    pub member: MemberItem,
}

/// A message's eligible readers, sharing the room's reader details with every other message.
/// Details are visited on demand; the ordinary snapshot path stores only a rank and count.
#[derive(Clone, Default)]
pub struct ReadBy {
    readers: Arc<[RankedReader]>,
    minimum_rank: usize,
    count: usize,
}

impl std::fmt::Debug for ReadBy {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ReadBy")
            .field("count", &self.count)
            .field("minimum_rank", &self.minimum_rank)
            .field("shared_reader_entries", &self.readers.len())
            .finish_non_exhaustive()
    }
}

pub struct ReadByIter<'a> {
    readers: std::slice::Iter<'a, RankedReader>,
    minimum_rank: usize,
}

impl<'a> Iterator for ReadByIter<'a> {
    type Item = &'a MemberItem;

    fn next(&mut self) -> Option<Self::Item> {
        self.readers
            .find(|reader| reader.rank >= self.minimum_rank)
            .map(|reader| &reader.member)
    }
}

impl<'a> IntoIterator for &'a ReadBy {
    type Item = &'a MemberItem;
    type IntoIter = ReadByIter<'a>;

    fn into_iter(self) -> Self::IntoIter {
        self.iter()
    }
}

impl ReadBy {
    pub(crate) fn shared(readers: Arc<[RankedReader]>, minimum_rank: usize, count: usize) -> Self {
        Self { readers, minimum_rank, count }
    }

    pub fn iter(&self) -> ReadByIter<'_> {
        ReadByIter {
            readers: self.readers.iter(),
            minimum_rank: self.minimum_rank,
        }
    }

    pub fn len(&self) -> usize {
        self.count
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    #[cfg(test)]
    pub(crate) fn storage_id(&self) -> usize {
        self.readers.as_ptr() as usize
    }

    #[cfg(test)]
    pub(crate) fn storage_len(&self) -> usize {
        self.readers.len()
    }

    #[cfg(test)]
    pub(crate) fn push(&mut self, member: MemberItem) {
        let mut members: Vec<_> = self.iter().cloned().collect();
        members.push(member);
        *self = members.into();
    }

    #[cfg(test)]
    pub(crate) fn pop(&mut self) -> Option<MemberItem> {
        let mut members: Vec<_> = self.iter().cloned().collect();
        let member = members.pop();
        *self = members.into();
        member
    }

    fn eq_cached(&self, other: &Self, compared: &mut HashMap<(usize, usize), bool>) -> bool {
        if self.count != other.count {
            return false;
        }
        if self.count == 0 {
            return true;
        }
        if self.minimum_rank != other.minimum_rank {
            return self.iter().eq(other.iter());
        }
        if Arc::ptr_eq(&self.readers, &other.readers) {
            return true;
        }
        let pair = (self.readers.as_ptr() as usize, other.readers.as_ptr() as usize);
        *compared.entry(pair).or_insert_with(|| self.readers == other.readers)
    }
}

impl From<Vec<MemberItem>> for ReadBy {
    fn from(members: Vec<MemberItem>) -> Self {
        let count = members.len();
        Self {
            readers: members
                .into_iter()
                .map(|member| RankedReader { rank: 0, member })
                .collect(),
            minimum_rank: 0,
            count,
        }
    }
}

impl PartialEq for ReadBy {
    fn eq(&self, other: &Self) -> bool {
        self.count == other.count &&
            (self.count == 0 ||
                (self.minimum_rank == other.minimum_rank &&
                    Arc::ptr_eq(&self.readers, &other.readers)) ||
                self.iter().eq(other.iter()))
    }
}

impl Eq for ReadBy {}

impl PartialEq<Vec<MemberItem>> for ReadBy {
    fn eq(&self, other: &Vec<MemberItem>) -> bool {
        self.count == other.len() && self.iter().eq(other.iter())
    }
}

impl FromIterator<MemberItem> for ReadBy {
    fn from_iter<T: IntoIterator<Item = MemberItem>>(iter: T) -> Self {
        Vec::from_iter(iter).into()
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReactionItem {
    pub emoji: String,
    pub count: usize,
    pub own: bool,
    pub users: Vec<MemberItem>,
}

/// A media item within a real Matrix event. Ordinals never replace event identity.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct ImageTarget {
    pub room: String,
    pub event: String,
    pub item: Option<usize>,
}

impl ImageTarget {
    pub fn new(room: impl Into<String>, event: impl Into<String>) -> Self {
        Self { room: room.into(), event: event.into(), item: None }
    }
}

/// Safe, bounded facts about current accepted content; no source URLs or raw JSON.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MessageMetadata {
    pub edited: bool,
    pub event_type: String,
    pub message_type: Option<String>,
    pub media: Option<MediaMetadata>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    Video,
    Audio,
    File,
    #[default]
    Other,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MediaMetadata {
    pub kind: MediaKind,
    pub mime: Option<String>,
    pub size_bytes: Option<u64>,
    pub width: Option<u64>,
    pub height: Option<u64>,
    pub duration_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GalleryItem {
    pub metadata: Option<MediaMetadata>,
    pub index: usize,
    pub label: String,
    pub image: Option<super::media::ImageAttachment>,
    pub full_image: Option<super::media::ImageAttachment>,
    pub audio: Option<super::audio::AudioAttachment>,
    pub video: Option<super::video::VideoAttachment>,
    pub export: Option<super::attachments::Attachment>,
}

/// An explicit rich reply; thread continuity fallbacks are not ordinary quotes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplyContext {
    pub event: String,
    pub sender: String,
    pub sender_id: String,
    /// Bounded, spoiler-safe text; never includes another reply's quoted ancestor.
    pub body: String,
    pub availability: ReplyAvailability,
    /// Known thread scope of the original; None means the main room or unknown scope.
    pub thread: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ReplyAvailability {
    #[default]
    NotLoaded,
    Loading,
    Ready,
    Redacted,
    UnableToDecrypt,
    Offline,
    Inaccessible,
    Unavailable,
    Unsupported,
}

impl ReplyContext {
    pub fn unavailable(event: String, availability: ReplyAvailability) -> Self {
        Self {
            event,
            sender: String::new(),
            sender_id: String::new(),
            body: String::new(),
            availability,
            thread: None,
        }
    }
}

/// Validated again at execution; remote identity alone never grants an action.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MessageCapabilities {
    pub reply: bool,
    pub react: bool,
    pub thread: bool,
    pub download: bool,
}

/// A visible fallback whose explanation is controlled by the frontend, not server JSON.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ContentNoticeKind {
    Unsupported,
    Invalid,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ContentNotice {
    pub kind: ContentNoticeKind,
    /// Bounded technical identifiers; shown only under explicit message details.
    pub event_type: String,
    pub message_type: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MessageItem {
    pub metadata: MessageMetadata,
    pub id: Option<String>,
    /// Stable local send identity retained when the corresponding remote echo arrives.
    pub transaction_id: Option<String>,
    pub sender: String,
    pub sender_id: String,
    pub time: String,
    pub timestamp_ms: Option<i64>,
    /// Only ordinary message events may share a sender header. Unknown/system events stay separate.
    pub groupable: bool,
    pub body: String,
    /// Safe display override for explicit inspection (for example a concealed spoiler).
    pub inspection_body: Option<String>,
    /// Sanitized owned runs; body remains the concealed fallback for ordinary consumers.
    pub rich_body: Option<std::sync::Arc<super::rich_text::RichBody>>,
    /// Authoritative editable plaintext for explicit Edit only.
    pub edit_body: Option<super::rich_text::EditBody>,
    pub content_notice: Option<ContentNotice>,
    pub own: bool,
    /// The composer can safely replace this message type without dropping media or poll data.
    pub can_edit: bool,
    pub reply: Option<ReplyContext>,
    /// None is retained for offline/demo fixtures; production always supplies capabilities.
    pub capabilities: Option<MessageCapabilities>,
    pub pending: bool,
    pub send_queue: Option<SendQueueItem>,
    pub has_attachment: bool,
    pub image: Option<super::media::ImageAttachment>,
    pub full_image: Option<super::media::ImageAttachment>,
    pub video: Option<super::video::VideoAttachment>,
    pub audio: Option<super::audio::AudioAttachment>,
    pub location: Option<super::location::LocationAttachment>,
    pub export: Option<super::attachments::Attachment>,
    pub gallery: Vec<GalleryItem>,
    pub reactions: Vec<(String, usize)>,
    pub reaction_details: Vec<ReactionItem>,
    /// Other members whose latest known public receipt is displayed at this message.
    pub read_markers: Vec<MemberItem>,
    /// Other members with a known public receipt at or beyond this message in this conversation.
    pub read_by: ReadBy,
    /// Retained remote thread children only; never an authoritative server total.
    pub replies: usize,
}

/// Compare each shared reader table once, even when hundreds of message cards refer to it.
pub(crate) fn messages_equal(a: &[MessageItem], b: &[MessageItem]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut compared = HashMap::new();
    a.iter()
        .zip(b)
        .all(|(a, b)| a.same_content(b) && a.read_by.eq_cached(&b.read_by, &mut compared))
}

impl MessageItem {
    pub fn preview_image(&self, item: Option<usize>) -> Option<&super::media::ImageAttachment> {
        match item {
            None => self.image.as_ref().or_else(|| self.video.as_ref()?.thumbnail.as_ref()),
            Some(index) => self.gallery.iter().find(|item| item.index == index)?.image.as_ref(),
        }
    }

    pub fn original_image(&self, item: Option<usize>) -> Option<&super::media::ImageAttachment> {
        match item {
            None => self.full_image.as_ref().or(self.image.as_ref()),
            Some(index) => {
                let item = self.gallery.iter().find(|item| item.index == index)?;
                item.full_image.as_ref().or(item.image.as_ref())
            },
        }
    }

    pub fn has_images(&self) -> bool {
        self.full_image.is_some() ||
            self.image.is_some() ||
            self.gallery.iter().any(|item| item.image.is_some())
    }

    fn same_content(&self, other: &Self) -> bool {
        // Exhaustive destructuring keeps new message fields in the comparison contract.
        let Self {
            metadata,
            id,
            transaction_id,
            sender,
            sender_id,
            time,
            timestamp_ms,
            groupable,
            body,
            inspection_body,
            rich_body,
            edit_body,
            content_notice,
            own,
            can_edit,
            reply,
            capabilities,
            pending,
            send_queue,
            has_attachment,
            image,
            full_image,
            video,
            audio,
            location,
            export,
            gallery,
            reactions,
            reaction_details,
            read_markers,
            read_by: _,
            replies,
        } = self;
        let Self {
            metadata: b_metadata,
            id: b_id,
            transaction_id: b_transaction_id,
            sender: b_sender,
            sender_id: b_sender_id,
            time: b_time,
            timestamp_ms: b_timestamp_ms,
            groupable: b_groupable,
            body: b_body,
            inspection_body: b_inspection_body,
            rich_body: b_rich_body,
            edit_body: b_edit_body,
            content_notice: b_content_notice,
            own: b_own,
            can_edit: b_can_edit,
            reply: b_reply,
            capabilities: b_capabilities,
            pending: b_pending,
            send_queue: b_send_queue,
            has_attachment: b_has_attachment,
            image: b_image,
            full_image: b_full_image,
            video: b_video,
            audio: b_audio,
            location: b_location,
            export: b_export,
            gallery: b_gallery,
            reactions: b_reactions,
            reaction_details: b_reaction_details,
            read_markers: b_read_markers,
            read_by: _,
            replies: b_replies,
        } = other;
        (
            id,
            sender,
            sender_id,
            time,
            timestamp_ms,
            groupable,
            body,
            own,
            can_edit,
            pending,
            send_queue,
        ) == (
            b_id,
            b_sender,
            b_sender_id,
            b_time,
            b_timestamp_ms,
            b_groupable,
            b_body,
            b_own,
            b_can_edit,
            b_pending,
            b_send_queue,
        ) && (reply, capabilities, transaction_id, inspection_body, content_notice) ==
            (b_reply, b_capabilities, b_transaction_id, b_inspection_body, b_content_notice) &&
            (rich_body, edit_body, metadata, audio, location, export) ==
                (b_rich_body, b_edit_body, b_metadata, b_audio, b_location, b_export) &&
            (
                has_attachment,
                image,
                full_image,
                video,
                gallery,
                reactions,
                reaction_details,
                read_markers,
                replies,
            ) == (
                b_has_attachment,
                b_image,
                b_full_image,
                b_video,
                b_gallery,
                b_reactions,
                b_reaction_details,
                b_read_markers,
                b_replies,
            )
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SendQueueItem {
    pub transaction_id: String,
    pub error: Option<String>,
    pub recoverable: bool,
    pub upload: Option<crate::base::UploadProgress>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QueueAction {
    Retry,
    Cancel,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub struct ViewKey {
    pub room: String,
    pub thread: Option<String>,
}

/// The exact visible read boundary from a backend projection, never a future room tail.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReadTarget {
    pub view: ViewKey,
    pub remote_event: Option<String>,
    pub local_event: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReadObservation {
    pub target: ReadTarget,
    pub sequence: u64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadOutcome {
    Accepted,
    Full,
    Closed,
    Stale,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VerificationItem {
    pub id: String,
    pub label: String,
    pub detail: String,
    pub can_accept: bool,
    pub can_confirm: bool,
}

/// Direction of a bounded history transition; explicit event focus is separate.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryDirection {
    Older,
    Newer,
    Latest,
}

/// Request lifecycle and raw SDK corridor boundaries, scoped to the selected view.
/// Errors use the ordinary notice channel rather than being duplicated here.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HistoryState {
    pub generation: u64,
    /// Correlates an admitted automatic request even if its snapshot beats its ack.
    pub automatic_request: Option<u64>,
    pub committed_generation: Option<u64>,
    pub loading: bool,
    pub failed: bool,
    pub direction: Option<HistoryDirection>,
    pub first_event: Option<String>,
    pub last_event: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub rooms: Vec<RoomItem>,
    pub view: Option<ViewKey>,
    pub messages: Vec<MessageItem>,
    /// Current bounded room projection contained unreadable content without a trusted envelope.
    pub content_warning: bool,
    pub typing: String,
    pub members: Vec<String>,
    pub member_suggestions: Vec<MemberItem>,
    pub verifications: Vec<VerificationItem>,
    pub can_load_more: bool,
    pub history_is_historical: bool,
    pub history_has_newer: bool,
    pub history: HistoryState,
    pub read_target: Option<ReadTarget>,
}

impl PartialEq for Snapshot {
    fn eq(&self, other: &Self) -> bool {
        let Self {
            rooms,
            view,
            messages,
            content_warning,
            typing,
            members,
            member_suggestions,
            verifications,
            can_load_more,
            history_is_historical,
            history_has_newer,
            history,
            read_target,
        } = self;
        let Self {
            rooms: b_rooms,
            view: b_view,
            messages: b_messages,
            content_warning: b_content_warning,
            typing: b_typing,
            members: b_members,
            member_suggestions: b_member_suggestions,
            verifications: b_verifications,
            can_load_more: b_can_load_more,
            history_is_historical: b_history_is_historical,
            history_has_newer: b_history_has_newer,
            history: b_history,
            read_target: b_read_target,
        } = other;
        (
            rooms,
            view,
            content_warning,
            typing,
            members,
            member_suggestions,
            verifications,
            can_load_more,
            history_is_historical,
            history_has_newer,
            history,
            read_target,
        ) == (
            b_rooms,
            b_view,
            b_content_warning,
            b_typing,
            b_members,
            b_member_suggestions,
            b_verifications,
            b_can_load_more,
            b_history_is_historical,
            b_history_has_newer,
            b_history,
            b_read_target,
        ) && messages_equal(messages, b_messages)
    }
}

impl Eq for Snapshot {}

#[derive(Clone, Debug)]
pub enum Intent {
    RefreshPreferences,
    ResolveReply {
        view: ViewKey,
        source: String,
        target: String,
        request: u64,
    },
    FocusEvent {
        view: ViewKey,
        event: String,
        request: u64,
    },
    CheckUploadLimit {
        owner: u64,
    },
    RetryQueued {
        view: ViewKey,
        transaction_id: String,
    },
    CancelQueued {
        view: ViewKey,
        transaction_id: String,
    },
    OpenVideoExternally {
        target: super::audio::Target,
        video: super::video::VideoAttachment,
        file: Option<std::sync::Arc<super::video::VideoFile>>,
        owner: u64,
    },
    LoadVideo {
        target: super::audio::Target,
        video: super::video::VideoAttachment,
    },
    PlayAudio {
        target: super::audio::Target,
        audio: super::audio::AudioAttachment,
        start_position_ms: u64,
    },
    ControlAudio {
        target: super::audio::Target,
        audio: super::audio::AudioAttachment,
        control: super::audio::AudioControl,
    },
    StopAudio {
        owner: u64,
    },
    ExportAttachment {
        target: super::audio::Target,
        attachment: super::attachments::Attachment,
        open: bool,
    },
    LoadVideoPoster {
        target: super::audio::Target,
        video: super::video::VideoAttachment,
        allow_download: bool,
    },
    Favorite {
        room: String,
        favorite: bool,
    },
    LoadImage {
        target: ImageTarget,
        image: super::media::ImageAttachment,
    },
    LoadAvatar {
        uri: String,
    },
    LoadFullImage {
        target: ImageTarget,
        image: super::media::ImageAttachment,
    },
    View(ViewKey),
    Send {
        view: ViewKey,
        text: String,
        reply: Option<String>,
        edit: Option<String>,
        nonce: u64,
    },
    React {
        view: ViewKey,
        event: String,
        emoji: String,
    },
    ToggleReaction {
        view: ViewKey,
        event: String,
        emoji: String,
    },
    /// Automatic edge loading is guarded against stale boundaries and duplicate requests.
    /// A bounded set of visible history bridge cards requiring authoritative refresh.
    HistoryPins {
        view: ViewKey,
        request: u64,
        events: Vec<String>,
    },
    HistoryEdge {
        request: u64,
        view: ViewKey,
        direction: HistoryDirection,
        boundary: Option<String>,
    },
    LoadMore(ViewKey),
    LoadNewer(ViewKey),
    Latest(ViewKey),
    StartDirectMessage {
        user: String,
        request: u64,
    },
    Join(String),
    AcceptInvite(String),
    Upload {
        view: ViewKey,
        path: String,
        owner: u64,
    },
    Download {
        view: ViewKey,
        event: String,
    },
    Verify {
        id: String,
        action: VerifyAction,
    },
    RequestVerification,
    RequestUserVerification(String),
    CheckRecovery,
    Recover(RecoveryKey),
    Logout,
    Focus(bool),
    Read(ReadObservation),
    Typing(ViewKey),
}

#[derive(Clone, Debug)]
pub enum BackendEvent {
    DirectMessageOpened {
        request: u64,
        result: Result<String, String>,
    },
    HistoryPinsUpdated {
        view: ViewKey,
        request: u64,
        messages: Vec<MessageItem>,
    },
    HistoryEdgeAcknowledged {
        request: u64,
        view: ViewKey,
        direction: HistoryDirection,
        boundary: Option<String>,
        generation: Option<u64>,
    },
    ReplyResolved {
        view: ViewKey,
        source: String,
        request: u64,
        context: ReplyContext,
    },
    EventFocused {
        view: ViewKey,
        event: String,
        request: u64,
        result: Result<(), String>,
    },
    ReadFinished {
        observation: ReadObservation,
        outcome: ReadOutcome,
    },
    RoomAccess {
        view: ViewKey,
        permission: ComposePermission,
    },
    TrustWarnings {
        view: Option<ViewKey>,
        warnings: Vec<TrustWarning>,
    },
    UploadPrepared {
        owner: u64,
        result: Result<(), String>,
    },
    AvatarLoaded {
        uri: String,
        result: Result<std::sync::Arc<Vec<u8>>, String>,
    },
    VideoPosterLoaded {
        target: super::audio::Target,
        video: super::video::VideoAttachment,
        result: Result<Option<std::sync::Arc<Vec<u8>>>, String>,
    },
    UploadLimit {
        owner: u64,
        result: Result<Option<u64>, String>,
    },
    QueueActionFinished {
        view: ViewKey,
        transaction_id: String,
        action: QueueAction,
        result: Result<(), String>,
    },
    VideoExternalOpened {
        target: super::audio::Target,
        owner: u64,
        result: Result<(), String>,
    },
    VideoLoaded {
        target: super::audio::Target,
        video: super::video::VideoAttachment,
        result: Result<std::sync::Arc<super::video::VideoFile>, String>,
    },
    ConnectionStatus(ConnectionStatus),
    Audio {
        target: super::audio::Target,
        audio: super::audio::AudioAttachment,
        update: super::audio::AudioUpdate,
    },
    AttachmentExported {
        target: super::audio::Target,
        attachment: super::attachments::Attachment,
        open: bool,
        result: Result<std::path::PathBuf, String>,
    },
    ReactionToggled {
        view: ViewKey,
        event: String,
        emoji: String,
        result: Result<bool, String>,
    },
    FullImageLoaded {
        target: ImageTarget,
        image: super::media::ImageAttachment,
        result: Result<std::sync::Arc<Vec<u8>>, String>,
    },
    ImageLoaded {
        target: ImageTarget,
        image: super::media::ImageAttachment,
        result: Result<std::sync::Arc<Vec<u8>>, String>,
    },
    RecoveryStatus(RecoveryStatus),
    RecoveryStarted,
    RecoveryFinished(Result<(), String>),
    LoggedOut,
    LogoutFailed,
    Snapshot(Snapshot),
    Notice(String),
    Sent {
        nonce: u64,
        result: Result<(), String>,
    },
    Joined(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fallback_kind_and_unindexed_room_warning_changes_invalidate_snapshots() {
        let original = MessageItem { id: Some("$fallback".into()), ..Default::default() };
        let mut changed = original.clone();
        changed.content_notice = Some(ContentNotice {
            kind: ContentNoticeKind::Unsupported,
            event_type: "org.example.message".into(),
            message_type: None,
        });
        assert!(!messages_equal(std::slice::from_ref(&original), std::slice::from_ref(&changed)));
        let before = changed.clone();
        changed.content_notice.as_mut().unwrap().kind = ContentNoticeKind::Invalid;
        assert!(!messages_equal(&[before], &[changed]));
        let original = Snapshot::default();
        assert_ne!(original, Snapshot { content_warning: true, ..original.clone() });
    }

    #[test]
    fn reply_and_capability_changes_invalidate_message_snapshots() {
        let original = MessageItem { id: Some("$reply".into()), ..Default::default() };
        let mut changed = original.clone();
        changed.reply =
            Some(ReplyContext::unavailable("$original".into(), ReplyAvailability::NotLoaded));
        assert!(!messages_equal(std::slice::from_ref(&original), std::slice::from_ref(&changed)));
        let before = changed.clone();
        changed.reply.as_mut().unwrap().availability = ReplyAvailability::Redacted;
        assert!(!messages_equal(&[before], std::slice::from_ref(&changed)));
        let before = changed.clone();
        changed.capabilities = Some(MessageCapabilities { reply: true, ..Default::default() });
        assert!(!messages_equal(&[before], &[changed]));
    }

    #[test]
    fn shared_reader_views_retain_one_table_and_materialize_only_the_requested_message() {
        let readers: Arc<[RankedReader]> = (0..100)
            .map(|index| {
                RankedReader {
                    rank: index,
                    member: MemberItem {
                        user_id: format!("@reader{index:03}:example.org"),
                        ..Default::default()
                    },
                }
            })
            .collect();
        let messages: Vec<_> = (0..200)
            .map(|index| ReadBy::shared(readers.clone(), index, 100usize.saturating_sub(index)))
            .collect();
        assert!(
            messages
                .iter()
                .all(|message| message.storage_id() == messages[0].storage_id())
        );
        assert_eq!(messages[0].storage_len(), 100);
        assert_eq!(messages[50].len(), 50);
        assert_eq!(messages[50].iter().next().unwrap().user_id, "@reader050:example.org");
        assert!(messages[100].is_empty());
    }

    #[test]
    fn snapshot_and_message_comparison_detect_reader_only_changes_without_markers() {
        let build = |name: &str| {
            Snapshot {
                messages: (0..200)
                    .map(|_| {
                        MessageItem {
                            read_by: vec![MemberItem {
                                user_id: "@reader:example.org".into(),
                                display_name: name.into(),
                                ..Default::default()
                            }]
                            .into(),
                            ..Default::default()
                        }
                    })
                    .collect(),
                ..Default::default()
            }
        };
        let original = build("Old name");
        assert_eq!(original, build("Old name"));
        let changed = build("New name");
        assert_ne!(original, changed);
        assert!(!messages_equal(&original.messages, &changed.messages));
        assert_ne!(original.messages[0], changed.messages[0]);
    }

    #[test]
    fn recovery_material_is_redacted_from_intent_diagnostics() {
        let intent = Intent::Recover(RecoveryKey::new("fixture-recovery-secret".into()));
        let debug = format!("{intent:?}");
        assert!(!debug.contains("fixture-recovery-secret"));
        assert!(debug.contains("REDACTED"));
    }

    #[test]
    fn rich_only_changes_invalidate_snapshots_without_exposing_hidden_payloads_in_debug() {
        use super::super::rich_text::{EditBody, RichBody, RichRun};

        let original = Snapshot {
            messages: vec![MessageItem {
                body: "[Spoiler]".into(),
                inspection_body: Some("[Spoiler]".into()),
                rich_body: Some(std::sync::Arc::new(RichBody {
                    revision: [1; 32],
                    runs: vec![RichRun {
                        text: "PRIVATE_RICH_TEXT".into(),
                        href: Some("https://example.invalid/PRIVATE_DESTINATION".into()),
                        spoiler: true,
                        ..Default::default()
                    }],
                })),
                edit_body: Some(EditBody::new("PRIVATE_EDIT_SOURCE".into())),
                ..Default::default()
            }],
            ..Default::default()
        };
        assert!(!format!("{original:?}").contains("PRIVATE_"));
        assert_eq!(original, original.clone());
        let mut href_edit = original.clone();
        let rich = std::sync::Arc::make_mut(href_edit.messages[0].rich_body.as_mut().unwrap());
        rich.runs[0].href = Some("https://example.invalid/changed".into());
        assert_eq!(original.messages[0].body, href_edit.messages[0].body);
        assert_ne!(original, href_edit);
        let mut revision_edit = original.clone();
        std::sync::Arc::make_mut(revision_edit.messages[0].rich_body.as_mut().unwrap()).revision =
            [2; 32];
        assert_ne!(original, revision_edit);
        let mut plain_edit = original.clone();
        plain_edit.messages[0].edit_body = Some(EditBody::new("PRIVATE_NEW_EDIT_SOURCE".into()));
        assert_ne!(original, plain_edit);
    }
}

#[cfg(test)]
mod metadata_equality_tests {
    use super::*;

    #[test]
    fn metadata_only_changes_invalidate_shared_message_snapshots() {
        let original = MessageItem::default();
        let mut changed = original.clone();
        changed.metadata.edited = true;
        assert!(!messages_equal(std::slice::from_ref(&original), &[changed]));
        let mut changed = original.clone();
        changed.metadata.media = Some(MediaMetadata { size_bytes: Some(42), ..Default::default() });
        assert!(!messages_equal(&[original], &[changed]));
    }

    #[test]
    fn raw_history_progress_and_loading_changes_invalidate_even_empty_snapshots() {
        let original = Snapshot::default();
        let mut loading = original.clone();
        loading.history = HistoryState {
            generation: 1,
            loading: true,
            direction: Some(HistoryDirection::Older),
            ..Default::default()
        };
        assert_ne!(original, loading);
        let mut progressed = loading.clone();
        progressed.history.first_event = Some("$hidden-boundary".into());
        progressed.history.loading = false;
        progressed.history.committed_generation = Some(1);
        assert_ne!(loading, progressed);
        assert!(progressed.messages.is_empty());
        let mut failed = progressed.clone();
        failed.history.failed = true;
        assert_ne!(progressed, failed);
    }
}
