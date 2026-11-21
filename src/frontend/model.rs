//! Values crossing the Matrix worker / OpenTUI thread boundary.
use zeroize::Zeroize;

use crate::base::VerifyAction;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ConnectionStatus {
    #[default]
    Connecting,
    Connected,
    Disconnected,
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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ReactionItem {
    pub emoji: String,
    pub count: usize,
    pub own: bool,
    pub users: Vec<MemberItem>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MessageItem {
    pub id: Option<String>,
    pub sender: String,
    pub sender_id: String,
    pub time: String,
    pub timestamp_ms: Option<i64>,
    /// Only ordinary message events may share a sender header. Unknown/system events stay separate.
    pub groupable: bool,
    pub body: String,
    pub own: bool,
    pub pending: bool,
    pub send_queue: Option<SendQueueItem>,
    pub has_attachment: bool,
    pub image: Option<super::media::ImageAttachment>,
    pub full_image: Option<super::media::ImageAttachment>,
    pub video: Option<super::video::VideoAttachment>,
    pub reactions: Vec<(String, usize)>,
    pub reaction_details: Vec<ReactionItem>,
    /// Other members whose latest known public receipt is displayed at this message.
    pub read_markers: Vec<MemberItem>,
    /// Other members with a known public receipt at or beyond this message in this conversation.
    pub read_by: Vec<MemberItem>,
    pub replies: usize,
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

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct VerificationItem {
    pub id: String,
    pub label: String,
    pub detail: String,
    pub can_accept: bool,
    pub can_confirm: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub rooms: Vec<RoomItem>,
    pub view: Option<ViewKey>,
    pub messages: Vec<MessageItem>,
    pub typing: String,
    pub members: Vec<String>,
    pub member_suggestions: Vec<MemberItem>,
    pub verifications: Vec<VerificationItem>,
    pub can_load_more: bool,
}

#[derive(Clone, Debug)]
pub enum Intent {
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
        room: String,
        event: String,
        video: super::video::VideoAttachment,
        file: Option<std::sync::Arc<super::video::VideoFile>>,
        owner: u64,
    },
    LoadVideo {
        room: String,
        event: String,
        video: super::video::VideoAttachment,
    },
    LoadVideoPoster {
        room: String,
        event: String,
        video: super::video::VideoAttachment,
        allow_download: bool,
    },
    Favorite {
        room: String,
        favorite: bool,
    },
    LoadImage {
        room: String,
        event: String,
        image: super::media::ImageAttachment,
    },
    LoadAvatar {
        uri: String,
    },
    LoadFullImage {
        room: String,
        event: String,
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
    LoadMore(ViewKey),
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
    CheckRecovery,
    Recover(RecoveryKey),
    Logout,
    Focus(bool),
    Read(ViewKey),
    Typing(ViewKey),
}

#[derive(Clone, Debug)]
pub enum BackendEvent {
    UploadPrepared {
        owner: u64,
        result: Result<(), String>,
    },
    AvatarLoaded {
        uri: String,
        result: Result<std::sync::Arc<Vec<u8>>, String>,
    },
    VideoPosterLoaded {
        room: String,
        event: String,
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
        room: String,
        event: String,
        owner: u64,
        result: Result<(), String>,
    },
    VideoLoaded {
        room: String,
        event: String,
        video: super::video::VideoAttachment,
        result: Result<std::sync::Arc<super::video::VideoFile>, String>,
    },
    ConnectionStatus(ConnectionStatus),
    ReactionToggled {
        view: ViewKey,
        event: String,
        emoji: String,
        result: Result<bool, String>,
    },
    FullImageLoaded {
        room: String,
        event: String,
        image: super::media::ImageAttachment,
        result: Result<std::sync::Arc<Vec<u8>>, String>,
    },
    ImageLoaded {
        room: String,
        event: String,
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
    fn recovery_material_is_redacted_from_intent_diagnostics() {
        let intent = Intent::Recover(RecoveryKey::new("fixture-recovery-secret".into()));
        let debug = format!("{intent:?}");
        assert!(!debug.contains("fixture-recovery-secret"));
        assert!(debug.contains("REDACTED"));
    }
}
