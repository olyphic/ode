//! Message action identities and availability, shared by contextual controls and their menu.
use super::model::{MessageItem, ViewKey};

// A card is created as a View, but WeakWidget upgrades to AnyWidget. This adapter gives that
// known box the public Container operations without retaining a strong card handle in its callbacks.
#[derive(Clone)]
struct Card(opentui::widget::AnyWidget);
impl opentui::widget::Widget for Card {
    fn element(&self) -> &opentui::widget::Element {
        self.0.element()
    }
}
impl opentui::widget::Container for Card {}

pub(super) fn attach_strip(card: &opentui::widget::AnyWidget, strip: &opentui::widget::View) {
    use opentui::widget::Container;
    Card(card.clone()).add(strip);
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub(super) struct Target {
    pub view: ViewKey,
    pub event: String,
    pub transaction_id: Option<String>,
}
impl Target {
    pub fn new(view: &ViewKey, message: &MessageItem) -> Option<Self> {
        if let Some(event) = &message.id {
            Some(Self {
                view: view.clone(),
                event: event.clone(),
                transaction_id: None,
            })
        } else {
            Some(Self {
                view: view.clone(),
                event: String::new(),
                transaction_id: Some(message.send_queue.as_ref()?.transaction_id.clone()),
            })
        }
    }

    pub fn resolve<'a>(
        &self,
        view: Option<&ViewKey>,
        messages: &'a [MessageItem],
    ) -> Option<(usize, &'a MessageItem)> {
        if view != Some(&self.view) {
            return None;
        }
        messages.iter().enumerate().find(|(_, message)| {
            match &self.transaction_id {
                Some(transaction) => {
                    message.id.is_none() &&
                        message
                            .send_queue
                            .as_ref()
                            .is_some_and(|queue| &queue.transaction_id == transaction)
                },
                None => message.id.as_deref() == Some(&self.event),
            }
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Action {
    RevealSpoilers,
    HideSpoilers,
    Inspect,
    Original,
    Reply,
    Thread,
    React,
    Edit,
    Copy,
    Download,
    OpenLink,
    ViewImage,
    PlayVideo,
    PlayAudio,
    ReactionInfo,
    ReadBy,
    RetryQueued,
    CancelQueued,
}
impl Action {
    pub fn label(self) -> &'static str {
        match self {
            Self::RevealSpoilers => "Reveal spoilers",
            Self::HideSpoilers => "Hide spoilers",
            Self::Inspect => "Inspect message",
            Self::Original => "Jump to original",
            Self::Reply => "Reply",
            Self::Thread => "Thread",
            Self::React => "React",
            Self::Edit => "Edit",
            Self::Copy => "Copy",
            Self::Download => "Save",
            Self::OpenLink => "Open link",
            Self::ViewImage => "View image",
            Self::PlayVideo => "Play video",
            Self::PlayAudio => "Play audio",
            Self::ReactionInfo => "Who reacted",
            Self::ReadBy => "Who has read",
            Self::RetryQueued => "Retry send",
            Self::CancelQueued => "Cancel send",
        }
    }
}

/// One live reason for keys, menus and contextual discovery after binding selection.
pub(super) fn unavailable_reason(
    message: &MessageItem,
    action: Action,
    reveal: bool,
) -> Option<String> {
    if actions_visible(message, reveal).contains(&action) {
        return None;
    }
    let detail = match action {
        Action::Edit if !message.own => "Only your own messages can be edited.",
        Action::Edit if message.pending || message.send_queue.is_some() => {
            "Wait for this message to finish sending before editing."
        },
        Action::Edit if !message.can_edit => "Editing is not permitted for this message.",
        Action::Edit => "This message's contents cannot be edited here.",
        Action::Reply | Action::React | Action::Thread
            if message.pending || message.send_queue.is_some() =>
        {
            "Wait for this message to finish sending."
        },
        Action::RetryQueued | Action::CancelQueued => "This message has no failed send to act on.",
        Action::ViewImage => "This message has no supported image.",
        Action::PlayVideo => "This message has no supported video.",
        Action::PlayAudio => "This message has no supported audio.",
        _ => "",
    };
    Some(if detail.is_empty() {
        "That action is no longer available for this message.".into()
    } else {
        format!("That action is no longer available for this message. {detail}")
    })
}

/// One predicate for discovery and execution; an event ID alone does not make a
/// reply reference safe or meaningful to follow. An unloaded valid target is allowed
/// because explicit resolution can establish its content and thread scope.
pub(super) fn can_follow_original(message: &MessageItem) -> bool {
    let Some(reply) = message.reply.as_ref() else {
        return false;
    };
    !message.pending &&
        message.send_queue.is_none() &&
        message.id.as_deref().is_some_and(|source| source != reply.event) &&
        reply.availability != super::model::ReplyAvailability::Unsupported &&
        matrix_sdk::ruma::EventId::parse(&reply.event).is_ok()
}

pub(super) fn actions(message: &MessageItem) -> Vec<Action> {
    actions_visible(message, false)
}

pub(super) fn actions_visible(message: &MessageItem, reveal: bool) -> Vec<Action> {
    if let Some(queue) = &message.send_queue {
        let mut queued = if queue.error.is_some() {
            vec![
                Action::RetryQueued,
                Action::CancelQueued,
                Action::Copy,
                Action::Inspect,
            ]
        } else {
            vec![Action::Copy, Action::Inspect]
        };
        if message.rich_body.as_ref().is_some_and(|rich| rich.has_spoilers()) {
            queued.push(if reveal {
                Action::HideSpoilers
            } else {
                Action::RevealSpoilers
            });
        }
        return queued;
    }
    let mut actions = Vec::new();
    if message.rich_body.as_ref().is_some_and(|rich| rich.has_spoilers()) {
        actions.push(if reveal {
            Action::HideSpoilers
        } else {
            Action::RevealSpoilers
        });
    }
    if message.audio.is_some() &&
        (!message.rich_body.as_ref().is_some_and(|rich| rich.has_spoilers()) || reveal)
    {
        actions.push(Action::PlayAudio);
    }
    if message.video.is_some() &&
        (message.rich_body.as_ref().is_none_or(|rich| !rich.has_spoilers()) || reveal)
    {
        actions.push(Action::PlayVideo);
    }
    if message.id.is_some() && !message.pending {
        if message
            .capabilities
            .map_or(message.content_notice.is_none(), |capabilities| capabilities.reply)
        {
            actions.push(Action::Reply);
        }
        if message
            .capabilities
            .map_or(message.content_notice.is_none(), |capabilities| capabilities.react)
        {
            actions.push(Action::React);
        }
        if message
            .capabilities
            .map_or(message.content_notice.is_none(), |capabilities| capabilities.thread)
        {
            actions.push(Action::Thread);
        }
        if message.own &&
            message.can_edit &&
            message.content_notice.is_none() &&
            (message.rich_body.is_none() || message.edit_body.is_some())
        {
            actions.push(Action::Edit);
        }
    }
    if message.content_notice.is_none() ||
        super::message_presentation::body_text(message, false)
            .is_some_and(|body| !body.trim().is_empty())
    {
        actions.push(Action::Copy);
    }
    actions.push(Action::Inspect);
    if can_follow_original(message) {
        actions.push(Action::Original);
    }
    if message.id.is_some() && !message.pending {
        actions.push(Action::ReadBy);
    }
    if message.has_images() {
        actions.push(Action::ViewImage);
    }
    if !message.reactions.is_empty() || !message.reaction_details.is_empty() {
        actions.push(Action::ReactionInfo);
    }
    if message.has_attachment &&
        message.id.is_some() &&
        !message.pending &&
        message
            .capabilities
            .map_or(message.content_notice.is_none(), |capabilities| capabilities.download)
    {
        actions.push(Action::Download);
    }
    if first_link_visible(message, reveal).is_some() {
        actions.push(Action::OpenLink);
    }
    actions
}

pub(super) fn navigable(message: &MessageItem) -> bool {
    (message.id.is_some() && !message.pending) || message.send_queue.is_some()
}

pub(super) fn contextual(action: Action) -> bool {
    matches!(action, Action::Reply | Action::React | Action::RetryQueued | Action::CancelQueued)
}

#[cfg(test)]
pub(super) fn first_link(message: &MessageItem) -> Option<url::Url> {
    first_link_visible(message, false)
}
pub(super) fn first_link_visible(message: &MessageItem, reveal: bool) -> Option<url::Url> {
    let links = if let Some(rich) = &message.rich_body {
        rich.visible(reveal).links
    } else {
        super::links::destinations(message.inspection_body.as_deref().unwrap_or(&message.body))
    };
    links.first().and_then(|link| url::Url::parse(link).ok())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets_follow_event_identity_and_exact_conversation_after_history_changes() {
        let view = ViewKey { room: "!room:example.org".into(), thread: None };
        let message = MessageItem {
            id: Some("$target".into()),
            body: "original".into(),
            ..Default::default()
        };
        let target = Target::new(&view, &message).unwrap();
        let mut edited = message.clone();
        edited.body = "latest body".into();
        let messages = [
            MessageItem { id: Some("$inserted".into()), ..Default::default() },
            edited,
        ];
        assert_eq!(target.resolve(Some(&view), &messages).unwrap().0, 1);
        assert_eq!(target.resolve(Some(&view), &messages).unwrap().1.body, "latest body");
        assert!(
            target
                .resolve(
                    Some(&ViewKey {
                        room: view.room.clone(),
                        thread: Some("$thread".into())
                    }),
                    &messages
                )
                .is_none()
        );
        assert!(target.resolve(Some(&view), &messages[..1]).is_none());
    }

    #[test]
    fn edit_and_server_actions_require_the_current_message_permissions() {
        let mut message = MessageItem {
            id: Some("$target".into()),
            has_attachment: true,
            ..Default::default()
        };
        assert!(actions(&message).contains(&Action::Reply));
        assert!(!actions(&message).contains(&Action::Edit));
        message.own = true;
        assert!(
            !actions(&message).contains(&Action::Edit),
            "ownership alone must not authorize type conversion"
        );
        message.can_edit = true;
        assert!(actions(&message).contains(&Action::Edit));
        message.pending = true;
        assert!(!actions(&message).contains(&Action::Edit));
        assert!(!actions(&message).contains(&Action::Download));
        assert!(!actions(&message).contains(&Action::Reply));
        assert!(actions(&message).contains(&Action::Copy));
    }

    #[test]
    fn link_actions_only_offer_a_real_http_or_https_destination() {
        let message = MessageItem {
            body: "See https://example.org/picture?q=hello#details".into(),
            ..Default::default()
        };
        assert_eq!(
            first_link(&message).unwrap().as_str(),
            "https://example.org/picture?q=hello#details"
        );
        assert!(
            first_link(&MessageItem {
                body: "javascript:alert(1) file:///tmp/private".into(),
                ..Default::default()
            })
            .is_none()
        );
    }

    #[test]
    fn video_play_leads_menu_while_selected_strip_stays_reply_react_only() {
        let mut message = MessageItem {
            id: Some("$video".into()),
            own: true,
            has_attachment: true,
            body: "See https://example.org".into(),
            ..Default::default()
        };
        let ordinary = vec![
            Action::Reply,
            Action::React,
            Action::Thread,
            Action::Copy,
            Action::Inspect,
            Action::ReadBy,
            Action::Download,
            Action::OpenLink,
        ];
        assert_eq!(actions(&message), ordinary);
        message.video = Some(super::super::video::VideoAttachment {
            source: matrix_sdk::ruma::events::room::MediaSource::Plain(
                "mxc://example.org/video".into(),
            ),
            filename: "clip.mov".into(),
            caption_revision: [0; 32],
            thumbnail: None,
            width: None,
            height: None,
            duration_ms: None,
            size: None,
            mime: Some("video/quicktime".into()),
        });
        let available = actions(&message);
        assert_eq!(available.first(), Some(&Action::PlayVideo));
        assert_eq!(
            available.iter().copied().find(|action| contextual(*action)),
            Some(Action::Reply)
        );
        assert_eq!(&available[1..], ordinary.as_slice());
    }
}
