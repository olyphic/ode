// Modified for ode in 2026; derived from iamb. See NOTICE for attribution.
use std::time::SystemTime;

use matrix_sdk::EncryptionState;
use matrix_sdk::deserialized_responses::RawAnySyncOrStrippedTimelineEvent;
use matrix_sdk::notification_settings::{
    IsEncrypted,
    IsOneToOne,
    NotificationSettings,
    RoomNotificationMode,
};
use matrix_sdk::ruma::events::room::message::Relation;
use matrix_sdk::ruma::events::{
    AnyMessageLikeEventContent,
    AnySyncMessageLikeEvent,
    AnySyncTimelineEvent,
    Mentions,
    SyncMessageLikeEvent,
};
use matrix_sdk::ruma::push::{
    FlattenedJson,
    PatternedPushRule,
    PatternedPushRuleInit,
    PushConditionRoomCtx,
};
use matrix_sdk::ruma::serde::Raw;

use crate::config::Notifications;
use crate::prelude::*;

#[cfg(any(not(feature = "desktop"), test))]
const ODE_XDG_NAME: &str = match option_env!("ODE_XDG_NAME") {
    None => "ode",
    Some(ode) => ode,
};

/// Local read index. Dropping an account store does not dismiss application-owned records.
pub struct NotificationHandle {
    event_id: Option<OwnedEventId>,
    desktop: Option<crate::desktop_notifications::DismissalHandle>,
}

impl NotificationHandle {
    pub(crate) fn event_id(&self) -> Option<&EventId> {
        self.event_id.as_deref()
    }
    pub(crate) fn dismiss(&self) {
        if let Some(handle) = &self.desktop {
            handle.dismiss();
        }
    }
    #[cfg(feature = "desktop")]
    fn is_active(&self) -> bool {
        self.desktop.as_ref().is_some_and(|handle| handle.is_active())
    }
    #[cfg(test)]
    pub(crate) fn synthetic(event_id: Option<OwnedEventId>) -> Self {
        Self { event_id, desktop: None }
    }
}

fn notification_thread(
    event: &Raw<AnySyncTimelineEvent>,
) -> crate::desktop_notifications::ThreadScope {
    use crate::desktop_notifications::ThreadScope;
    match event.deserialize() {
        Ok(AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::RoomMessage(
            SyncMessageLikeEvent::Original(event),
        ))) => {
            match event.content.relates_to {
                Some(Relation::Thread(thread)) => ThreadScope::Root(thread.event_id),
                _ => ThreadScope::Main,
            }
        },
        _ => ThreadScope::Unresolved,
    }
}

pub async fn register_notifications(
    client: &Client,
    settings: &ApplicationSettings,
    store: &AsyncProgramStore,
) {
    // Register once even when initially disabled: preference profiles can enable it live.
    // Never retain ApplicationSettings here: its unlocked account owns the vault
    // lease. The SDK may retain a notification handler beyond worker retirement.
    let configured = settings.tunables.clone();
    let Some(startup_ts) = MilliSecondsSinceUnixEpoch::from_system_time(SystemTime::now()) else {
        return;
    };

    let store = Arc::downgrade(store);
    client
        .register_notification_handler(move |notification, room: MatrixRoom, client: Client| {
            let store = store.upgrade();
            let configured = configured.clone();
            async move {
                let mut preferences = configured.clone();
                crate::profile_settings::apply(&mut preferences);
                if !preferences.notifications.enabled {
                    return;
                }
                let Some(store) = store else {
                    return;
                };
                let server_settings = client.notification_settings().await;
                let mode = global_or_room_mode(&server_settings, &room).await;
                if mode == RoomNotificationMode::Mute {
                    return;
                }

                if is_visible_room(&store, room.room_id()).await {
                    return;
                }

                let room_id = room.room_id().to_owned();
                match notification.event {
                    RawAnySyncOrStrippedTimelineEvent::Sync(e) => {
                        match parse_full_notification(e.clone(), room, &store).await {
                            Ok((summary, body, server_ts, mentions)) => {
                                if server_ts < startup_ts {
                                    return;
                                }

                                let Some(body) = body else {
                                    return;
                                };

                                if is_missing_mention(
                                    &e,
                                    &mentions,
                                    mode,
                                    &client,
                                    &server_settings,
                                    &room_id,
                                )
                                .await
                                {
                                    return;
                                }

                                let event_id =
                                    e.get_field::<OwnedEventId>("event_id").ok().flatten();
                                let base_notifications = configured.notifications.clone();
                                let mut preferences = configured;
                                crate::profile_settings::apply(&mut preferences);
                                let notifications = preferences.notifications;
                                if !notifications.enabled {
                                    return;
                                }
                                send_notification(
                                    &notifications,
                                    &base_notifications,
                                    &summary,
                                    &body,
                                    NotificationEvent {
                                        room: room_id,
                                        event: event_id,
                                        thread: notification_thread(&e),
                                    },
                                    &store,
                                )
                                .await;
                            },
                            Err(err) => {
                                tracing::error!("Failed to extract notification data: {err}")
                            },
                        }
                    },
                    // Stripped events may be dropped silently because they're
                    // only relevant if we're not in a room, and we presumably
                    // don't want notifications for rooms we're not in.
                    RawAnySyncOrStrippedTimelineEvent::Stripped(_) => (),
                }
            }
        })
        .await;
}

struct NotificationEvent {
    room: OwnedRoomId,
    event: Option<OwnedEventId>,
    thread: crate::desktop_notifications::ThreadScope,
}

async fn send_notification(
    settings: &Notifications,
    base: &Notifications,
    summary: &str,
    body: &str,
    event: NotificationEvent,
    store: &AsyncProgramStore,
) {
    let NotificationEvent { room: room_id, event: event_id, thread } = event;
    if !settings.enabled {
        return;
    }
    // Filter once, before either rich channel can copy or queue the presentation.
    let body = settings.show_message.then_some(body);
    if settings.channels.terminal {
        let (publisher, slot) = {
            let locked = store.lock().await;
            (
                locked.application.notification_publisher.clone(),
                locked.application.notification_producer.clone(),
            )
        };
        let permit = slot
            .lock()
            .expect("notification producer")
            .as_ref()
            .map(crate::desktop_notifications::Producer::publication_permit);
        if let (Some(publisher), Some(permit)) = (publisher, permit) {
            let intent = crate::terminal_notifications::TerminalNotification::new(
                summary,
                body,
                base.clone(),
                permit,
            );
            if let Err(error) = publisher.terminal(intent) {
                tracing::debug!(?error, "Terminal notification admission failed");
            }
        }
    }
    // Schedule terminal effects before awaiting any native delivery or permission response.
    if settings.channels.bell {
        send_notification_bell(store).await;
    }
    #[cfg(feature = "desktop")]
    if settings.channels.desktop {
        send_notification_desktop(settings, summary, body, room_id, event_id, thread, store).await;
    }
    #[cfg(not(feature = "desktop"))]
    {
        let _ = (room_id, event_id, thread, ODE_XDG_NAME);
    }
}

async fn send_notification_bell(store: &AsyncProgramStore) {
    let mut locked = store.lock().await;
    locked.application.ring_bell = true;
}

#[cfg(feature = "desktop")]
async fn send_notification_desktop(
    settings: &Notifications,
    summary: &str,
    body: Option<&str>,
    room_id: OwnedRoomId,
    event_id: Option<OwnedEventId>,
    thread: crate::desktop_notifications::ThreadScope,
    store: &AsyncProgramStore,
) {
    use crate::desktop_notifications::{NotificationPresentation, NotificationTarget};
    let slot = store.lock().await.application.notification_producer.clone();
    let producer = slot.lock().expect("notification producer").clone();
    let Some(producer) = producer else {
        return;
    };
    let target = NotificationTarget {
        account: producer.account().clone(),
        room: room_id.clone(),
        event: event_id.clone(),
        thread,
    };
    let presentation = NotificationPresentation {
        summary: summary.to_owned(),
        body: body.map(str::to_owned),
        sound_hint: settings.sound_hint.clone(),
        expires_at: SystemTime::now() + std::time::Duration::from_secs(24 * 60 * 60),
    };
    match producer.show(target, presentation).await {
        Ok(handle) => {
            tracing::debug!(notification_id = %handle.id(), "Desktop notification delivery completed");
            let mut locked = store.lock().await;
            // Authorization/native delivery can outlive a real admitted read. Recheck
            // under the same store lock used by read admission before indexing it.
            let already_read =
                event_id.as_deref().is_some_and(|event| {
                    locked.application.rooms.get(&room_id).is_some_and(|info| {
                    info.get_receipt_thread(event) == Some(crate::prelude::ReceiptThread::Main) &&
                        !info.receipt_would_change(&crate::prelude::ReceiptThread::Main,
                            &locked.application.settings.user_id, event)
                })
                });
            if already_read {
                handle.dismiss();
                return;
            }
            let notifications = &mut locked.application.open_notifications;
            notifications.retain(|_, handles| {
                handles.retain(NotificationHandle::is_active);
                !handles.is_empty()
            });
            // The shared service is authoritative and bounded; prune account-local references too.
            let count: usize = notifications.values().map(Vec::len).sum();
            if count < 128 {
                notifications
                    .entry(room_id)
                    .or_default()
                    .push(NotificationHandle { event_id, desktop: Some(handle) });
            } else {
                handle.dismiss();
            }
        },
        Err(error) => tracing::warn!("Desktop notification was not delivered: {error}"),
    }
}

#[cfg(all(test, feature = "desktop"))]
fn desktop_notification(
    settings: &Notifications,
    summary: &str,
    body: &str,
) -> notify_rust::Notification {
    let mut notification = notify_rust::Notification::new();
    notification
        .summary(summary)
        .appname(ODE_XDG_NAME)
        .icon(ODE_XDG_NAME)
        .action("default", "default");
    if settings.show_message {
        notification.body(body);
    }
    if let Some(sound) = &settings.sound_hint {
        notification.sound_name(sound);
    }
    notification
}

async fn global_or_room_mode(
    settings: &NotificationSettings,
    room: &MatrixRoom,
) -> RoomNotificationMode {
    let room_mode = settings.get_user_defined_room_notification_mode(room.room_id()).await;
    if let Some(mode) = room_mode {
        return mode;
    }
    let is_one_to_one = match room.is_direct().await {
        Ok(true) => IsOneToOne::Yes,
        _ => IsOneToOne::No,
    };
    let is_encrypted = match room.latest_encryption_state().await {
        Ok(EncryptionState::Encrypted) => IsEncrypted::Yes,
        _ => IsEncrypted::No,
    };
    settings
        .get_default_room_notification_mode(is_encrypted, is_one_to_one)
        .await
}

async fn is_missing_mention(
    event: &Raw<AnySyncTimelineEvent>,
    mentions: &Mentions,
    mode: RoomNotificationMode,
    client: &Client,
    settings: &NotificationSettings,
    room_id: &RoomId,
) -> bool {
    if mode != RoomNotificationMode::MentionsAndKeywordsOnly || mentions.room {
        return false;
    }
    let Some(user_id) = client.user_id() else {
        return true;
    };
    if mentions.user_ids.contains(user_id) {
        return false;
    }

    // Match the original content.body, without sender labels, truncation or thread prefixes.
    // Ruma supplies Matrix's case-insensitive word/glob matching for content rules.
    let event = FlattenedJson::from_raw(event);
    // Only content.body is evaluated here, so member counts and power levels are unused.
    let context = PushConditionRoomCtx::new(
        room_id.to_owned(),
        0u8.into(),
        user_id.to_owned(),
        String::new(),
    );
    for keyword in settings.enabled_keywords().await {
        let rule: PatternedPushRule = PatternedPushRuleInit {
            actions: Vec::new(),
            default: false,
            enabled: true,
            rule_id: keyword.clone(),
            pattern: keyword,
        }
        .into();
        if rule.applies_to("content.body", &event, &context) {
            return false;
        }
    }
    true
}

fn is_open(locked: &mut ProgramStore, room_id: &RoomId) -> bool {
    if let Some(draw_curr) = locked.application.draw_curr {
        let info = locked.application.get_room_info(room_id.to_owned());
        if let Some(draw_last) = info.draw_last {
            return draw_last == draw_curr;
        }
    }
    false
}

fn is_focused(locked: &ProgramStore) -> bool {
    locked.application.focused
}

async fn is_visible_room(store: &AsyncProgramStore, room_id: &RoomId) -> bool {
    let mut locked = store.lock().await;

    is_focused(&locked) && is_open(&mut locked, room_id)
}

pub async fn parse_full_notification(
    event: Raw<AnySyncTimelineEvent>,
    room: MatrixRoom,
    store: &AsyncProgramStore,
) -> OdeResult<(String, Option<String>, MilliSecondsSinceUnixEpoch, Mentions)> {
    let event = event.deserialize().map_err(OdeError::from)?;

    let server_ts = event.origin_server_ts();

    let (settings, cached_name) = {
        let locked = store.lock().await;
        (
            locked.application.settings.clone(),
            locked.application.rooms.get(room.room_id()).and_then(|info| {
                info.display_names.get(event.sender()).map(|name| name.into_owned())
            }),
        )
    };
    // Store ownership ends before SDK member/room lookups and bounded HTML parsing.
    let member = if cached_name.is_none() {
        room.get_member_no_sync(event.sender()).await.map_err(OdeError::from)?
    } else {
        None
    };
    let name = cached_name
        .as_deref()
        .or_else(|| member.as_ref().and_then(|member| member.display_name()));
    let sender_name = settings.get_user_name(event.sender(), name.map(Cow::Borrowed));

    let summary = if let Some(room_name) = room.cached_display_name() {
        if room.is_direct().await.map_err(OdeError::from)? && sender_name == room_name.to_string() {
            sender_name.to_string()
        } else {
            format!("{sender_name} in {room_name}")
        }
    } else {
        sender_name.to_string()
    };

    let body = event_notification_body(&event, &sender_name).map(truncate);
    let mentions = if let AnySyncTimelineEvent::MessageLike(AnySyncMessageLikeEvent::RoomMessage(
        SyncMessageLikeEvent::Original(event),
    )) = event
    {
        event.content.mentions.unwrap_or_default()
    } else {
        Mentions::default()
    };

    return Ok((summary, body, server_ts, mentions));
}

pub fn event_notification_body(event: &AnySyncTimelineEvent, sender_name: &str) -> Option<String> {
    let AnySyncTimelineEvent::MessageLike(event) = event else {
        return None;
    };

    match event.original_content()? {
        AnyMessageLikeEventContent::RoomMessage(message) => {
            let is_thread = matches!(&message.relates_to, Some(Relation::Thread(_)));
            let strip_reply = matches!(&message.relates_to, Some(Relation::Reply(_))) ||
                matches!(&message.relates_to, Some(Relation::Thread(thread)) if thread.in_reply_to.is_some());
            let text_message = matches!(
                &message.msgtype,
                MessageType::Text(_) | MessageType::Notice(_) | MessageType::Emote(_)
            );
            let mut budget = crate::backend::formatted::MAX_BATCH;
            let rich = text_message
                .then(|| {
                    crate::backend::formatted::capture(&message.msgtype, strip_reply, &mut budget)
                })
                .flatten();
            let body = match message.msgtype {
                MessageType::Audio(_) => {
                    format!("{sender_name} sent an audio file.")
                },
                MessageType::Emote(content) => content.body,
                MessageType::File(_) => {
                    format!("{sender_name} sent a file.")
                },
                MessageType::Gallery(content) => gallery_notification_body(&content, sender_name),
                MessageType::Image(_) => {
                    format!("{sender_name} sent an image.")
                },
                MessageType::Location(_) => {
                    format!("{sender_name} sent their location.")
                },
                MessageType::Notice(content) => content.body,
                MessageType::ServerNotice(content) => content.body,
                MessageType::Text(content) => content.body,
                MessageType::Video(_) => {
                    format!("{sender_name} sent a video.")
                },
                MessageType::VerificationRequest(_) => {
                    format!("{sender_name} sent a verification request.")
                },
                _ => {
                    format!("{sender_name} sent an unsupported message.")
                },
            };
            let body = if let Some(source) = rich {
                crate::backend::formatted::concealed(source)
            } else if text_message && strip_reply {
                matrix_sdk::ruma::events::room::message::sanitize::remove_plain_reply_fallback(
                    &body,
                )
                .to_owned()
            } else {
                body
            };
            Some(thread_notification_body(body, is_thread))
        },
        AnyMessageLikeEventContent::Sticker(_) => Some(format!("{sender_name} sent a sticker.")),
        AnyMessageLikeEventContent::PollStart(_) |
        AnyMessageLikeEventContent::UnstablePollStart(_) => {
            Some(format!("{sender_name} started a poll."))
        },
        AnyMessageLikeEventContent::PollEnd(_) | AnyMessageLikeEventContent::UnstablePollEnd(_) => {
            Some(format!("{sender_name} closed a poll."))
        },
        _ => None,
    }
}

/// A gallery's arbitrary captions, filenames and sources do not belong in host previews.
fn gallery_notification_body(
    gallery: &matrix_sdk::ruma::events::room::message::GalleryMessageEventContent,
    sender_name: &str,
) -> String {
    use matrix_sdk::ruma::events::room::message::GalleryItemType;
    let mut counts = [0_usize; 5];
    for item in &gallery.itemtypes {
        let index = match item {
            GalleryItemType::Image(_) => 0,
            GalleryItemType::Video(_) => 1,
            GalleryItemType::Audio(_) => 2,
            GalleryItemType::File(_) => 3,
            _ => 4,
        };
        counts[index] += 1;
    }
    let kinds = ["image", "video", "audio file", "file", "unsupported item"];
    let parts: Vec<_> = counts
        .iter()
        .zip(kinds)
        .filter(|(count, _)| **count > 0)
        .map(|(count, kind)| format!("{count} {kind}{}", if *count == 1 { "" } else { "s" }))
        .collect();
    if parts.is_empty() {
        format!("{sender_name} sent an empty gallery.")
    } else {
        format!("{sender_name} sent a gallery: {}.", parts.join(", "))
    }
}

fn thread_notification_body(body: String, is_thread: bool) -> String {
    if is_thread {
        format!("Thread: {body}")
    } else {
        body
    }
}

fn truncate(s: String) -> String {
    static MAX_LENGTH: usize = 5000;
    if s.graphemes(true).count() > MAX_LENGTH {
        let truncated: String = s.graphemes(true).take(MAX_LENGTH).collect();
        truncated + "..."
    } else {
        s
    }
}

#[cfg(test)]
#[path = "notifications_tests.rs"]
mod tests;
