use matrix_sdk::authentication::matrix::MatrixSession;
use matrix_sdk::config::{RequestConfig, SyncSettings};
use matrix_sdk::ruma::api::MatrixVersion;
use matrix_sdk::ruma::push::Ruleset;
use matrix_sdk::ruma::{room_id, user_id};
use serde_json::{Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use super::*;

fn room() -> &'static RoomId {
    room_id!("!notifications:example.org")
}

fn user() -> &'static matrix_sdk::ruma::UserId {
    user_id!("@recipient:example.org")
}

struct Fixture {
    client: Client,
    store: AsyncProgramStore,
    responses: tokio::sync::mpsc::UnboundedSender<Value>,
    server: tokio::task::JoinHandle<()>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl Fixture {
    async fn new() -> Self {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (responses, receiver) = tokio::sync::mpsc::unbounded_channel::<Value>();
        let receiver = Arc::new(tokio::sync::Mutex::new(receiver));
        let server = tokio::spawn(async move {
            let mut requests = tokio::task::JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let Ok((mut socket, _)) = accepted else { break };
                        let receiver = receiver.clone();
                        requests.spawn(async move {
                            let response = tokio::time::timeout(
                                std::time::Duration::from_secs(5),
                                async {
                                    let mut bytes = [0; 8192];
                                    let size = socket.read(&mut bytes).await.unwrap_or(0);
                                    let request = String::from_utf8_lossy(&bytes[..size]);
                                    let body = if request.starts_with("GET /_matrix/client/v3/sync?") {
                                        let Some(body) = receiver.lock().await.recv().await else { return };
                                        body
                                    } else if request.contains("/keys/upload") {
                                        json!({"one_time_key_counts":{}})
                                    } else if request.contains("/keys/query") {
                                        json!({"device_keys":{}, "failures":{}})
                                    } else {
                                        json!({})
                                    }.to_string();
                                    let reply = format!(
                                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                        body.len()
                                    );
                                    let _ = socket.write_all(reply.as_bytes()).await;
                                },
                            ).await;
                            let _ = response;
                        });
                    },
                    _ = requests.join_next(), if !requests.is_empty() => {},
                }
            }
        });
        let client = Client::builder()
            .homeserver_url(url)
            .server_versions([MatrixVersion::V1_11])
            .request_config(
                RequestConfig::new()
                    .retry_limit(0)
                    .timeout(std::time::Duration::from_secs(5)),
            )
            .build()
            .await
            .unwrap();
        client
            .restore_session(MatrixSession {
                meta: matrix_sdk::SessionMeta {
                    user_id: user().to_owned(),
                    device_id: "NOTIFICATIONS".into(),
                },
                tokens: matrix_sdk::SessionTokens {
                    access_token: "synthetic-notification-token".into(),
                    refresh_token: None,
                },
            })
            .await
            .unwrap();
        let mut rules = serde_json::to_value(Ruleset::server_default(user())).unwrap();
        // A group room that notifies only for mentions and explicitly enabled keywords.
        rules["room"] = json!([{
            "rule_id":room().as_str(), "default":false, "enabled":true, "actions":[]
        }]);
        rules["content"] = json!([]);
        for (pattern, enabled) in [("release", true), ("deploy*", true), ("private", false)] {
            rules["content"].as_array_mut().unwrap().push(json!({
                "actions":["notify"], "default":false, "enabled":enabled,
                "rule_id":pattern, "pattern":pattern
            }));
        }
        responses.send(json!({
            "next_batch":"initial",
            "account_data":{"events":[{"type":"m.push_rules","content":{"global":rules}}]},
            "rooms":{"join":{room().as_str():{
                "state":{"events":[
                    {"type":"m.room.create","state_key":"","sender":"@sender:example.org","event_id":"$create","origin_server_ts":1,"content":{"creator":"@sender:example.org","room_version":"10"}},
                    {"type":"m.room.member","state_key":user().as_str(),"sender":user().as_str(),"event_id":"$self","origin_server_ts":2,"content":{"membership":"join","displayname":"Robin"}},
                    {"type":"m.room.member","state_key":"@sender:example.org","sender":"@sender:example.org","event_id":"$sender","origin_server_ts":3,"content":{"membership":"join","displayname":"Sender"}},
                    {"type":"m.room.name","state_key":"","sender":"@sender:example.org","event_id":"$name","origin_server_ts":4,"content":{"name":"Notifications"}}
                ]},
                "timeline":{"events":[],"limited":false}
            }}}
        })).unwrap();
        client.sync_once(SyncSettings::default()).await.unwrap();
        let mut program = crate::tests::mock_store().await;
        program.application.worker.client = client.clone();
        program.application.settings.user_id = user().to_owned();
        Self {
            client,
            store: Arc::new(crate::store::StateStore::new(program)),
            responses,
            server,
        }
    }

    async fn missing(&self, body: &str, mentions: Value) -> bool {
        self.missing_event(message(body, mentions)).await
    }

    async fn missing_event(&self, event: Raw<AnySyncTimelineEvent>) -> bool {
        let (_, _, _, mentions) = parse_full_notification(
            event.clone(),
            self.client.get_room(room()).unwrap(),
            &self.store,
        )
        .await
        .unwrap();
        is_missing_mention(
            &event,
            &mentions,
            RoomNotificationMode::MentionsAndKeywordsOnly,
            &self.client,
            &self.client.notification_settings().await,
            room(),
        )
        .await
    }
}

fn message(body: &str, mentions: Value) -> Raw<AnySyncTimelineEvent> {
    Raw::new(&json!({
        "type":"m.room.message", "event_id":"$notification", "sender":"@sender:example.org",
        "origin_server_ts":MilliSecondsSinceUnixEpoch::from_system_time(SystemTime::now()).unwrap(),
        "content":{
            "msgtype":"m.text", "body":body, "format":"org.matrix.custom.html",
            "formatted_body":"<a href='https://matrix.to/#/@recipient:example.org'>Robin</a>",
            "m.mentions":mentions
        }
    }))
    .unwrap()
    .cast_unchecked()
}

#[test]
fn thread_messages_are_identified_in_notifications() {
    assert_eq!(thread_notification_body("hello".into(), true), "Thread: hello");
    assert_eq!(thread_notification_body("hello".into(), false), "hello");
}

#[test]
fn unsupported_notification_is_a_controlled_summary_not_a_debug_dump() {
    let event: AnySyncTimelineEvent = serde_json::from_value(json!({
        "type":"m.room.message", "event_id":"$unsupported-notification", "sender":"@sender:example.org",
        "origin_server_ts":1, "content":{"msgtype":"org.example.unknown", "body":"custom fallback",
            "private_extension":{"credential":"do-not-display-extension"},
            "m.relates_to":{"rel_type":"m.thread","event_id":"$thread","is_falling_back":true}}
    })).unwrap();
    let preview = event_notification_body(&event, "Sender").unwrap();
    assert_eq!(preview, "Thread: Sender sent an unsupported message.");
    assert!(!preview.contains("do-not-display-extension"));
    assert!(!preview.contains("private_extension"));
    assert!(!preview.contains("org.example.unknown"));
}

#[test]
fn gallery_notification_describes_content_without_exposing_its_payload() {
    let event: AnySyncTimelineEvent = serde_json::from_value(json!({
        "type":"m.room.message", "event_id":"$gallery-notification", "sender":"@sender:example.org",
        "origin_server_ts":1, "content":{"msgtype":"dm.filament.gallery", "body":"private gallery caption",
            "itemtypes":[{"itemtype":"m.image","body":"private filename","url":"mxc://example.org/private-media"}]}
    })).unwrap();
    let preview = event_notification_body(&event, "Sender").unwrap();
    assert_eq!(preview, "Sender sent a gallery: 1 image.");
    assert!(!preview.contains("private"));
    assert!(!preview.contains("mxc://"));
}

#[tokio::test]
async fn structured_mentions_use_full_account_identity_and_room_flag() {
    let fixture = Fixture::new().await;
    // The plaintext uses a display name, not the recipient's localpart.
    assert!(!fixture.missing("Hello Robin", json!({"user_ids":[user().as_str()]})).await);
    assert!(!fixture.missing("Everyone please read this", json!({"room":true})).await);
    assert!(
        fixture
            .missing("Hello Robin", json!({"user_ids":["@recipient:another.org"]}))
            .await
    );
    // Plain username substrings and an HTML anchor alone aren't intentional mentions.
    assert!(fixture.missing("recipient received the package", json!({})).await);
    assert!(fixture.missing("Hello Robin", json!({})).await);
    // Legacy events without m.mentions also do not use the old substring heuristic.
    let mut legacy = serde_json::to_value(message("recipient", json!({}))).unwrap();
    legacy["content"].as_object_mut().unwrap().remove("m.mentions");
    assert!(fixture.missing_event(Raw::new(&legacy).unwrap().cast_unchecked()).await);
}

#[tokio::test]
async fn keywords_use_enabled_matrix_patterns_and_original_untruncated_body() {
    let fixture = Fixture::new().await;
    assert!(!fixture.missing("A RELEASE is available", json!({})).await);
    assert!(!fixture.missing("Deployment starts soon", json!({})).await);
    assert!(fixture.missing("prerelease discussion", json!({})).await);
    assert!(fixture.missing("private discussion", json!({})).await);
    assert!(fixture.missing("unrelated text", json!({})).await);
    assert!(!fixture.missing(&format!("{} release", "x".repeat(6000)), json!({})).await);
}

#[tokio::test]
async fn previews_disabled_still_deliver_registered_notifications_via_bell() {
    let fixture = Fixture::new().await;
    let mut settings = crate::tests::mock_settings();
    settings.user_id = user().to_owned();
    settings.tunables.notifications.enabled = true;
    settings.tunables.notifications.show_message = false;
    settings.tunables.notifications.channels.bell = true;
    #[cfg(feature = "desktop")]
    {
        settings.tunables.notifications.channels.desktop = false;
    }
    register_notifications(&fixture.client, &settings, &fixture.store).await;
    let sdk_room = fixture.client.get_room(room()).unwrap();
    assert_eq!(
        global_or_room_mode(&fixture.client.notification_settings().await, &sdk_room).await,
        RoomNotificationMode::MentionsAndKeywordsOnly
    );
    let mut event =
        serde_json::to_value(message("Hello Robin", json!({"user_ids":[user().as_str()]})))
            .unwrap();
    // A timestamp after the handler's startup cutoff, without sleeps.
    event["origin_server_ts"] = json!(
        MilliSecondsSinceUnixEpoch::from_system_time(SystemTime::now())
            .unwrap()
            .checked_add(std::time::Duration::from_millis(1))
            .unwrap()
    );
    fixture
        .responses
        .send(json!({
            "next_batch":"notification", "rooms":{"join":{room().as_str():{
                "timeline":{"events":[event],"limited":false}
            }}}
        }))
        .unwrap();
    fixture
        .client
        .sync_once(SyncSettings::default().token("initial"))
        .await
        .unwrap();
    assert!(fixture.store.lock().await.application.ring_bell);
}

#[cfg(feature = "desktop")]
#[test]
fn desktop_previews_hide_only_the_body() {
    let mut settings = crate::tests::mock_settings().tunables.notifications;
    settings.show_message = false;
    let notification = desktop_notification(&settings, "Sender in Notifications", "sensitive body");
    assert_eq!(notification.summary, "Sender in Notifications");
    assert!(notification.body.is_empty());
    settings.show_message = true;
    let notification = desktop_notification(&settings, "Sender in Notifications", "visible body");
    assert_eq!(notification.body, "visible body");
}

#[test]
fn rich_notifications_conceal_spoiler_text_and_destinations_and_strip_only_real_reply_fallback() {
    let preview = |content: Value| {
        let event: AnySyncTimelineEvent = serde_json::from_value(json!({"type":"m.room.message","event_id":"$rich-notification","sender":"@sender:example.org","origin_server_ts":1,"content":content})).unwrap();
        event_notification_body(&event, "Sender").unwrap()
    };
    let body = preview(
        json!({"msgtype":"m.text","body":"PRIVATE_PLAIN_FALLBACK","format":"org.matrix.custom.html","formatted_body":"Public <span data-mx-spoiler><b>PRIVATE_SECRET</b><a href='https://private.example'>hidden destination</a></span>"}),
    );
    assert_eq!(body, "Public [Spoiler]");
    assert!(!body.contains("PRIVATE") && !body.contains("private.example"));
    assert_eq!(
        preview(
            json!({"msgtype":"m.text","body":"> <@sender:example.org> ancestor\n\nOwn answer","m.relates_to":{"m.in_reply_to":{"event_id":"$ancestor"}}})
        ),
        "Own answer"
    );
    assert_eq!(
        preview(json!({"msgtype":"m.text","body":"**literal** <b>literal</b>"})),
        "**literal** <b>literal</b>"
    );
    assert_eq!(
        preview(
            json!({"msgtype":"m.text","body":"PRIVATE_FALLBACK","format":"com.example.unknown","formatted_body":"unfamiliar"})
        ),
        "[Formatted message]"
    );
}

#[test]
fn mixed_gallery_notification_counts_kinds_without_captions_names_or_extension_payloads() {
    let event: AnySyncTimelineEvent = serde_json::from_value(json!({
        "type":"m.room.message", "event_id":"$mixed-gallery-notification", "sender":"@sender:example.org",
        "origin_server_ts":1, "content":{"msgtype":"dm.filament.gallery", "body":"PRIVATE_PARENT",
        "m.relates_to":{"rel_type":"m.thread","event_id":"$root","is_falling_back":true},
        "itemtypes":[
          {"itemtype":"m.image","body":"PRIVATE_IMAGE","url":"mxc://example.org/private-image"},
          {"itemtype":"m.image","body":"PRIVATE_IMAGE_2","url":"mxc://example.org/private-image-2"},
          {"itemtype":"m.video","body":"PRIVATE_VIDEO","url":"mxc://example.org/private-video"},
          {"itemtype":"m.audio","body":"PRIVATE_AUDIO","url":"mxc://example.org/private-audio"},
          {"itemtype":"m.file","body":"PRIVATE_FILE","url":"mxc://example.org/private-file"},
          {"itemtype":"org.example.PRIVATE_CUSTOM","body":"PRIVATE_CUSTOM_BODY","private":"PRIVATE_EXTENSION"}
        ]}
    })).unwrap();
    let preview = event_notification_body(&event, "Sender").unwrap();
    assert_eq!(
        preview,
        "Thread: Sender sent a gallery: 2 images, 1 video, 1 audio file, 1 file, 1 unsupported item."
    );
    assert!(!preview.contains("PRIVATE"));
    assert!(!preview.contains("mxc://"));
    let empty: AnySyncTimelineEvent = serde_json::from_value(json!({
        "type":"m.room.message", "event_id":"$empty-gallery-notification", "sender":"@sender:example.org",
        "origin_server_ts":1,"content":{"msgtype":"dm.filament.gallery","body":"PRIVATE_EMPTY","itemtypes":[]}
    })).unwrap();
    assert_eq!(event_notification_body(&empty, "Sender").unwrap(), "Sender sent an empty gallery.");
}

#[cfg(feature = "desktop")]
#[tokio::test]
async fn an_admitted_read_during_native_delivery_withdraws_the_late_notification() {
    use std::sync::atomic::{AtomicUsize, Ordering};

    use futures::future::BoxFuture;

    use crate::desktop_notifications::{
        AccountIdentity,
        NativeAdapter,
        NotificationId,
        NotificationPresentation,
        ResponseSink,
        Service,
        ThreadScope,
    };
    struct Deferred {
        entered: Arc<tokio::sync::Notify>,
        release: Arc<tokio::sync::Notify>,
        closed: Arc<AtomicUsize>,
    }
    impl NativeAdapter for Deferred {
        fn show(
            &self,
            _: NotificationId,
            _: NotificationPresentation,
            _: ResponseSink,
        ) -> BoxFuture<'static, Result<(), String>> {
            let entered = self.entered.clone();
            let release = self.release.clone();
            Box::pin(async move {
                entered.notify_one();
                release.notified().await;
                Ok(())
            })
        }
        fn close(&self, _: NotificationId) -> BoxFuture<'static, Result<(), String>> {
            self.closed.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { Ok(()) })
        }
        fn shutdown(&self) -> BoxFuture<'static, Result<(), String>> {
            Box::pin(async { Ok(()) })
        }
    }
    let fixture = Fixture::new().await;
    let entered = Arc::new(tokio::sync::Notify::new());
    let release = Arc::new(tokio::sync::Notify::new());
    let closed = Arc::new(AtomicUsize::new(0));
    let service = Service::with_adapter(Arc::new(Deferred {
        entered: entered.clone(),
        release: release.clone(),
        closed: closed.clone(),
    }));
    let slot = fixture.store.lock().await.application.notification_producer.clone();
    *slot.lock().unwrap() = Some(service.producer(AccountIdentity {
        registry: "/test/late-read.sqlite3".into(),
        account_id: "late-read".into(),
    }));
    let frames = Arc::new(std::sync::Mutex::new(Vec::new()));
    fixture.store.lock().await.application.notification_publisher =
        Some(crate::backend::publish::Publisher::new(TerminalCapture {
            frames: frames.clone(),
            fail: false,
        }));
    let store = fixture.store.clone();
    let sending = tokio::spawn(async move {
        let settings = Notifications {
            enabled: true,
            channels: crate::config::NotificationChannels {
                desktop: true,
                terminal: true,
                bell: true,
            },
            ..Default::default()
        };
        send_notification(
            &settings,
            &settings,
            "Sender",
            "Already read",
            NotificationEvent {
                room: room().to_owned(),
                event: Some("$notification".try_into().unwrap()),
                thread: ThreadScope::Main,
            },
            &store,
        )
        .await;
    });
    tokio::time::timeout(std::time::Duration::from_secs(2), entered.notified())
        .await
        .unwrap();
    assert!(!sending.is_finished(), "native delivery is still waiting");
    assert_eq!(frames.lock().unwrap().len(), 1, "terminal must not wait for native permission");
    assert!(fixture.store.lock().await.application.ring_bell);
    {
        let mut locked = fixture.store.lock().await;
        let info = locked.application.get_room_info(room().to_owned());
        info.append_timeline_order(vec![
            "$notification".try_into().unwrap(),
            "$read".try_into().unwrap(),
        ]);
        info.timeline_scopes
            .insert("$notification".try_into().unwrap(), crate::prelude::ReceiptThread::Main);
        info.timeline_scopes
            .insert("$read".try_into().unwrap(), crate::prelude::ReceiptThread::Main);
        // This is the state committed by admitted read progress while delivery waits.
        info.set_receipt(
            crate::prelude::ReceiptThread::Main,
            user().to_owned(),
            "$read".try_into().unwrap(),
        );
    }
    release.notify_one();
    sending.await.unwrap();
    tokio::time::timeout(std::time::Duration::from_secs(2), async {
        while closed.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(
        !fixture
            .store
            .lock()
            .await
            .application
            .open_notifications
            .contains_key(room())
    );
    service.shutdown().await;
}

struct TerminalCapture {
    frames: Arc<std::sync::Mutex<Vec<Vec<u8>>>>,
    fail: bool,
}

impl crate::backend::publish::EventSink for TerminalCapture {
    fn try_send(
        &self,
        _: crate::backend::model::BackendEvent,
    ) -> Result<(), crate::backend::publish::PublishError> {
        Ok(())
    }
    fn bell(&self) -> Result<(), crate::backend::publish::PublishError> {
        Ok(())
    }
    fn terminal(
        &self,
        intent: crate::terminal_notifications::TerminalNotification,
    ) -> Result<(), crate::backend::publish::PublishError> {
        if self.fail {
            return Err(crate::backend::publish::PublishError::Full);
        }
        assert_eq!(
            intent.write(|frame| {
                self.frames.lock().unwrap().push(frame.to_vec());
                Ok(())
            }),
            crate::terminal_notifications::DeliveryOutcome::Written
        );
        Ok(())
    }
}

#[cfg(feature = "desktop")]
#[tokio::test]
async fn explicit_channel_subsets_deliver_independently_and_filter_both_previews() {
    use futures::future::BoxFuture;

    use crate::desktop_notifications::*;
    struct Denied(Arc<std::sync::Mutex<Vec<NotificationPresentation>>>);
    impl NativeAdapter for Denied {
        fn show(
            &self,
            _: NotificationId,
            presentation: NotificationPresentation,
            _: ResponseSink,
        ) -> BoxFuture<'static, Result<(), String>> {
            self.0.lock().unwrap().push(presentation);
            Box::pin(async { Err("synthetic permission denial".into()) })
        }
        fn close(&self, _: NotificationId) -> BoxFuture<'static, Result<(), String>> {
            Box::pin(async { Ok(()) })
        }
        fn shutdown(&self) -> BoxFuture<'static, Result<(), String>> {
            Box::pin(async { Ok(()) })
        }
    }
    crate::profile_settings::clear();
    let fixture = Fixture::new().await;
    for mask in 0..8 {
        for previews in [false, true] {
            let frames = Arc::new(std::sync::Mutex::new(Vec::new()));
            let native = Arc::new(std::sync::Mutex::new(Vec::<NotificationPresentation>::new()));
            let service = Service::with_adapter(Arc::new(Denied(native.clone())));
            let settings = Notifications {
                enabled: true,
                show_message: previews,
                channels: crate::config::NotificationChannels {
                    desktop: mask & 1 != 0,
                    terminal: mask & 2 != 0,
                    bell: mask & 4 != 0,
                },
                sound_hint: None,
            };
            {
                let mut locked = fixture.store.lock().await;
                locked.application.ring_bell = false;
                locked.application.notification_publisher =
                    Some(crate::backend::publish::Publisher::new(TerminalCapture {
                        frames: frames.clone(),
                        fail: false,
                    }));
                *locked.application.notification_producer.lock().unwrap() =
                    Some(service.producer(AccountIdentity {
                        registry: "/synthetic/channels".into(),
                        account_id: "subsets".into(),
                    }));
            }
            send_notification(
                &settings,
                &settings,
                "Sender",
                "Private preview",
                NotificationEvent {
                    room: room().to_owned(),
                    event: None,
                    thread: ThreadScope::Main,
                },
                &fixture.store,
            )
            .await;
            assert_eq!(frames.lock().unwrap().len(), usize::from(settings.channels.terminal));
            for frame in frames.lock().unwrap().iter() {
                assert_eq!(String::from_utf8_lossy(frame).contains("Private preview"), previews);
            }
            {
                let presentations = native.lock().unwrap();
                assert_eq!(presentations.len(), usize::from(settings.channels.desktop));
                for presentation in presentations.iter() {
                    assert_eq!(presentation.body.as_deref(), previews.then_some("Private preview"));
                }
            }
            assert_eq!(fixture.store.lock().await.application.ring_bell, settings.channels.bell);
            service.shutdown().await;
        }
    }
}

#[tokio::test]
async fn full_terminal_mailbox_does_not_block_bell_and_master_switch_blocks_all() {
    let fixture = Fixture::new().await;
    let frames = Arc::new(std::sync::Mutex::new(Vec::new()));
    let producer = crate::desktop_notifications::service().producer(
        crate::desktop_notifications::AccountIdentity {
            registry: "/synthetic/channels".into(),
            account_id: "full".into(),
        },
    );
    {
        let mut locked = fixture.store.lock().await;
        locked.application.notification_publisher =
            Some(crate::backend::publish::Publisher::new(TerminalCapture {
                frames: frames.clone(),
                fail: true,
            }));
        *locked.application.notification_producer.lock().unwrap() = Some(producer);
    }
    let mut settings = Notifications {
        enabled: true,
        channels: crate::config::NotificationChannels {
            desktop: false,
            terminal: true,
            bell: true,
        },
        ..Default::default()
    };
    send_notification(
        &settings,
        &settings,
        "Sender",
        "Preview",
        NotificationEvent {
            room: room().to_owned(),
            event: None,
            thread: crate::desktop_notifications::ThreadScope::Main,
        },
        &fixture.store,
    )
    .await;
    assert!(fixture.store.lock().await.application.ring_bell);
    fixture.store.lock().await.application.ring_bell = false;
    settings.enabled = false;
    send_notification(
        &settings,
        &settings,
        "Sender",
        "Preview",
        NotificationEvent {
            room: room().to_owned(),
            event: None,
            thread: crate::desktop_notifications::ThreadScope::Main,
        },
        &fixture.store,
    )
    .await;
    assert!(!fixture.store.lock().await.application.ring_bell);
    assert!(frames.lock().unwrap().is_empty());
}
