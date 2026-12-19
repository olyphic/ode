//! S6 current facts, relation provenance and media admission. Synthetic accounts only.
use matrix_sdk::ruma::events::room::message::{RoomMessageEvent, RoomMessageEventContent};
use serde_json::{Value, json};

use super::*;
use crate::tests::*;

fn event_json(id: &str, content: Value) -> Value {
    json!({
        "type":"m.room.message", "room_id":TEST_ROOM1_ID.as_str(), "event_id":id,
        "sender":TEST_USER1.as_str(), "origin_server_ts":100, "content":content
    })
}

fn event(id: &str, content: Value) -> RoomMessageEvent {
    serde_json::from_value(event_json(id, content)).unwrap()
}

fn gallery(source: &str) -> Value {
    json!({"msgtype":"dm.filament.gallery","body":"A collection", "itemtypes":[
        {"itemtype":"m.image","body":"one.png","url":source,
         "info":{"w":1600,"h":900,"size":12345,"mimetype":"image/png",
                 "thumbnail_url":"mxc://example.com/thumb","thumbnail_info":{"w":160,"h":90,"size":50,"mimetype":"image/webp"}}},
        {"itemtype":"m.video","body":"two.mov","url":"mxc://example.com/video",
         "info":{"w":1920,"h":1080,"size":45678,"duration":3400,"mimetype":"video/quicktime"}},
        {"itemtype":"m.audio","body":"three.ogg","url":"mxc://example.com/audio",
         "info":{"size":234,"duration":1250,"mimetype":"audio/ogg"}},
        {"itemtype":"m.file","body":"four.txt","url":"mxc://example.com/file",
         "info":{"size":12,"mimetype":"text/plain"}},
        {"itemtype":"m.image","body":"five.png","url":"mxc://example.com/five"},
        {"itemtype":"org.example.unknown","body":"PRIVATE_UNKNOWN_BODY","private":"PRIVATE_EXTENSION"}
    ]})
}

#[test]
fn current_message_metadata_tracks_accepted_edits_and_last_edit_redaction() {
    let settings = mock_settings();
    let mut info = crate::base::RoomInfo::default();
    let id: OwnedEventId = "$surface-edited".try_into().unwrap();
    info.insert_message(
        event(id.as_str(), json!({"msgtype":"m.text","body":"Original"})),
        &settings,
    );
    let original = message_item(info.get_event(&id).unwrap(), &info, &settings);
    assert!(!original.metadata.edited);
    assert_eq!(original.metadata.event_type, "m.room.message");
    assert_eq!(original.metadata.message_type.as_deref(), Some("m.text"));
    for (edit, author, body) in [
        ("$forged-surface-edit", TEST_USER2.as_str(), "Forged"),
        ("$accepted-surface-edit", TEST_USER1.as_str(), "Accepted"),
    ] {
        let mut incoming = event_json(
            edit,
            json!({"msgtype":"m.text","body":format!("* {body}"),"m.new_content":{"msgtype":"m.text","body":body},"m.relates_to":{"rel_type":"m.replace","event_id":id}}),
        );
        incoming["sender"] = json!(author);
        info.insert_message(serde_json::from_value(incoming).unwrap(), &settings);
        let projected = message_item(info.get_event(&id).unwrap(), &info, &settings);
        assert_eq!(projected.metadata.edited, author == TEST_USER1.as_str());
        assert_eq!(
            projected.body,
            if author == TEST_USER1.as_str() {
                "Accepted"
            } else {
                "Original"
            }
        );
    }
    let edited = message_item(info.get_event(&id).unwrap(), &info, &settings);
    assert!(!messages_equal(std::slice::from_ref(&original), std::slice::from_ref(&edited)));
    info.redact(serde_json::from_value(json!({"type":"m.room.redaction","event_id":"$remove-surface-edit","sender":TEST_USER1.as_str(),"origin_server_ts":102,"redacts":"$accepted-surface-edit","content":{}})).unwrap());
    let restored = message_item(info.get_event(&id).unwrap(), &info, &settings);
    assert!(!restored.metadata.edited);
    assert_eq!(restored.body, "Original");
}

#[test]
fn mixed_gallery_facts_keep_original_metadata_every_ordinal_and_controlled_unknown_labels() {
    let message = Message::from(event("$surface-gallery", gallery("mxc://example.com/original")));
    let item = message_item(&message, &crate::base::RoomInfo::default(), &mock_settings());
    assert_eq!(item.gallery.len(), 6);
    assert_eq!(item.gallery.iter().map(|item| item.index).collect::<Vec<_>>(), [0, 1, 2, 3, 4, 5]);
    let image = item.gallery[0].metadata.as_ref().unwrap();
    assert_eq!((image.width, image.height, image.size_bytes), (Some(1600), Some(900), Some(12345)));
    assert_eq!(image.mime.as_deref(), Some("image/png"));
    assert_eq!(item.gallery[0].image.as_ref().unwrap().width, Some(160));
    let video = item.gallery[1].metadata.as_ref().unwrap();
    assert_eq!(video.kind, MediaKind::Video);
    assert_eq!(
        (video.width, video.height, video.duration_ms),
        (Some(1920), Some(1080), Some(3400))
    );
    let audio = item.gallery[2].metadata.as_ref().unwrap();
    assert_eq!(audio.kind, MediaKind::Audio);
    assert_eq!(audio.duration_ms, Some(1250));
    let file = item.gallery[3].metadata.as_ref().unwrap();
    assert_eq!(file.kind, MediaKind::File);
    assert_eq!(file.size_bytes, Some(12));
    assert!(item.gallery[5].metadata.is_none());
    assert_eq!(item.gallery[5].label, "[Unsupported gallery item: org.example.unknown]");
    assert!(!format!("{:?}", item.metadata).contains("mxc://"));
    assert!(!item.gallery.iter().any(|item| item.label.contains("PRIVATE")));
    let unknown = "x".repeat(127) + "é\u{1b}\n\u{7f}";
    let bounded = super::super::media::bounded_metadata(&unknown);
    assert!(bounded.len() <= 128);
    assert!(!bounded.chars().any(char::is_control));
    let mut content = json!({"msgtype":"m.image","body":"portrait.png","url":"mxc://example.com/portrait","info":{"w":500,"h":600,"mimetype":format!("image/png\u{1b}\n{}","é".repeat(100))}});
    let message = Message::from(event("$surface-image", content.take()));
    let facts = message_metadata(&message.event).media.unwrap();
    assert_eq!((facts.width, facts.height), (Some(500), Some(600)));
    assert!(facts.mime.as_ref().unwrap().len() <= 128);
    assert!(!facts.mime.unwrap().chars().any(char::is_control));
}

#[tokio::test]
async fn loaded_reply_count_ignores_bundle_total_and_pending_but_keeps_retained_remote_cards() {
    let fixture = tests::reaction_fixture(false).await;
    let queue = fixture.client.get_room(&TEST_ROOM1_ID).unwrap().send_queue();
    queue.set_enabled(false);
    let content: RoomMessageEventContent = serde_json::from_value(json!({"msgtype":"m.text","body":"Pending thread reply","m.relates_to":{"rel_type":"m.thread","event_id":"$surface-root","is_falling_back":true}})).unwrap();
    let handle = queue.send(content.clone().into()).await.unwrap();
    let transaction = fixture
        .client
        .state_store()
        .load_send_queue_requests(&TEST_ROOM1_ID)
        .await
        .unwrap()[0]
        .transaction_id
        .clone();
    let mut root = event_json("$surface-root", json!({"msgtype":"m.text","body":"Root"}));
    root["unsigned"] = json!({"m.relations":{"m.thread":{"count":99,"current_user_participated":false,"latest_event":{"type":"m.room.message","event_id":"$not-loaded","sender":TEST_USER2.as_str(),"origin_server_ts":101,"content":{"msgtype":"m.text","body":"Not admitted","m.relates_to":{"rel_type":"m.thread","event_id":"$surface-root","is_falling_back":true}}}}}});
    let mut info = crate::base::RoomInfo::default();
    info.insert_message(serde_json::from_value(root).unwrap(), &fixture.settings);
    let root_id: OwnedEventId = "$surface-root".try_into().unwrap();
    assert_eq!(
        message_item(info.get_event(&root_id).unwrap(), &info, &fixture.settings).replies,
        0
    );
    let pending = Message::new(
        MessageEvent::Local(transaction.clone(), handle, Box::new(content)),
        TEST_USER1.clone(),
        MSG1_KEY.ts,
    );
    let key = crate::message::MessageKey {
        order: i64::MAX,
        ts: MSG1_KEY.ts,
        id: crate::message::MessageId::Local(transaction),
    };
    info.get_thread_mut(Some(root_id.clone())).insert_message(key, pending);
    assert_eq!(
        message_item(info.get_event(&root_id).unwrap(), &info, &fixture.settings).replies,
        0
    );
    info.insert_message(event("$loaded-child",json!({"msgtype":"m.text","body":"Loaded child","m.relates_to":{"rel_type":"m.thread","event_id":root_id,"is_falling_back":true}})),&fixture.settings);
    assert_eq!(
        message_item(info.get_event(&root_id).unwrap(), &info, &fixture.settings).replies,
        1
    );
    info.redact(serde_json::from_value(json!({"type":"m.room.redaction","event_id":"$remove-loaded-child","sender":TEST_USER1.as_str(),"origin_server_ts":102,"redacts":"$loaded-child","content":{}})).unwrap());
    assert_eq!(
        message_item(info.get_event(&root_id).unwrap(), &info, &fixture.settings).replies,
        1,
        "a retained redacted child still occupies a loaded remote card"
    );
}

#[tokio::test]
async fn retained_media_descriptors_reject_changed_ordinals_redactions_and_other_thread_scopes() {
    let mut program = mock_store().await;
    let settings = program.application.settings.clone();
    let id: OwnedEventId = "$surface-admission".try_into().unwrap();
    program
        .application
        .get_room_info(TEST_ROOM1_ID.clone())
        .insert_message(event(id.as_str(), gallery("mxc://example.com/old")), &settings);
    let view = ViewKey { room: TEST_ROOM1_ID.to_string(), thread: None };
    let target = ImageTarget {
        room: view.room.clone(),
        event: id.to_string(),
        item: Some(0),
    };
    let message = program
        .application
        .rooms
        .get(TEST_ROOM1_ID.as_str())
        .unwrap()
        .get_event(&id)
        .unwrap();
    let preview = super::super::media::current_image(&message.event, Some(0), false).unwrap();
    let full = super::super::media::current_image(&message.event, Some(0), true).unwrap();
    assert!(validate_image(&program, Some(&view), &target, &preview, false).is_ok());
    assert!(validate_image(&program, Some(&view), &target, &full, true).is_ok());
    assert!(validate_image(&program, Some(&view), &target, &preview, true).is_err());
    let own_thread = ViewKey { thread: Some(id.to_string()), ..view.clone() };
    assert!(validate_image(&program, Some(&own_thread), &target, &full, true).is_ok());
    let other_thread = ViewKey {
        thread: Some("$unrelated-thread".into()),
        ..view.clone()
    };
    assert!(validate_image(&program, Some(&other_thread), &target, &full, true).is_err());
    let other_room = ViewKey { room: "!other:example.com".into(), thread: None };
    assert!(validate_image(&program, Some(&other_room), &target, &full, true).is_err());
    assert!(validate_image(&program, None, &target, &full, true).is_err());
    let nonimage = ImageTarget { item: Some(1), ..target.clone() };
    assert!(validate_image(&program, Some(&view), &nonimage, &full, true).is_err());
    let mut changed = gallery("mxc://example.com/new");
    changed["itemtypes"][0]["info"]["thumbnail_url"] = json!("mxc://example.com/new-thumb");
    program.application.get_room_info(TEST_ROOM1_ID.clone()).insert_message(event("$surface-admission-edit",json!({"msgtype":"m.text","body":"* Changed","m.new_content":changed,"m.relates_to":{"rel_type":"m.replace","event_id":id}})),&settings);
    assert!(validate_image(&program, Some(&view), &target, &preview, false).is_err());
    assert!(validate_image(&program, Some(&view), &target, &full, true).is_err());
    let current = super::super::media::current_image(
        &program
            .application
            .rooms
            .get(TEST_ROOM1_ID.as_str())
            .unwrap()
            .get_event(&id)
            .unwrap()
            .event,
        Some(0),
        true,
    )
    .unwrap();
    assert!(validate_image(&program, Some(&view), &target, &current, true).is_ok());
    program.application.get_room_info(TEST_ROOM1_ID.clone()).redact(serde_json::from_value(json!({"type":"m.room.redaction","event_id":"$surface-admission-remove","sender":TEST_USER1.as_str(),"origin_server_ts":102,"redacts":id,"content":{}})).unwrap());
    assert!(validate_image(&program, Some(&view), &target, &current, true).is_err());
}

#[tokio::test]
async fn audio_and_exports_revalidate_view_ordinal_caption_and_redaction() {
    let mut program = mock_store().await;
    let settings = program.application.settings.clone();
    let id: OwnedEventId = "$audio-admission".try_into().unwrap();
    program
        .application
        .get_room_info(TEST_ROOM1_ID.clone())
        .insert_message(event(id.as_str(), gallery("mxc://example.com/image")), &settings);
    let view = ViewKey { room: TEST_ROOM1_ID.to_string(), thread: None };
    let target = super::super::audio::Target {
        view: view.clone(),
        event: id.to_string(),
        item: Some(2),
        owner: 91,
    };
    let message = program
        .application
        .rooms
        .get(TEST_ROOM1_ID.as_str())
        .unwrap()
        .get_event(&id)
        .unwrap();
    let audio = super::super::audio::current(&message.event, target.item).unwrap();
    let export = super::super::attachments::current(&message.event, target.item).unwrap();
    assert!(validate_audio(&program, Some(&view), &target, &audio).is_ok());
    assert!(validate_export(&program, Some(&view), &target, &export).is_ok());
    assert!(validate_audio(&program, None, &target, &audio).is_err());
    let other = ViewKey { room: "!other:example.com".into(), thread: None };
    assert!(validate_export(&program, Some(&other), &target, &export).is_err());
    let wrong_item = super::super::audio::Target { item: Some(1), ..target.clone() };
    assert!(validate_audio(&program, Some(&view), &wrong_item, &audio).is_err());
    assert!(validate_export(&program, Some(&view), &wrong_item, &export).is_err());
    let thread = ViewKey { thread: Some(id.to_string()), ..view.clone() };
    let thread_target = super::super::audio::Target { view: thread.clone(), ..target.clone() };
    assert!(validate_audio(&program, Some(&thread), &thread_target, &audio).is_ok());
    assert!(validate_audio(&program, Some(&thread), &target, &audio).is_err());
    let mut changed = gallery("mxc://example.com/image");
    changed["itemtypes"][2]["format"] = json!("org.matrix.custom.html");
    changed["itemtypes"][2]["formatted_body"] = json!("<span data-mx-spoiler>three.ogg</span>");
    program.application.get_room_info(TEST_ROOM1_ID.clone()).insert_message(
        event(
            "$audio-caption-edit",
            json!({
                "msgtype":"m.text", "body":"* Updated", "m.new_content":changed,
                "m.relates_to":{"rel_type":"m.replace","event_id":id}
            }),
        ),
        &settings,
    );
    assert!(validate_audio(&program, Some(&view), &target, &audio).is_err());
    assert!(validate_export(&program, Some(&view), &target, &export).is_err());
    let current = super::super::audio::current(
        &program
            .application
            .rooms
            .get(TEST_ROOM1_ID.as_str())
            .unwrap()
            .get_event(&id)
            .unwrap()
            .event,
        target.item,
    )
    .unwrap();
    assert!(validate_audio(&program, Some(&view), &target, &current).is_ok());
    program.application.get_room_info(TEST_ROOM1_ID.clone()).redact(
        serde_json::from_value(json!({
            "type":"m.room.redaction", "event_id":"$audio-redaction", "sender":TEST_USER1.as_str(),
            "origin_server_ts":102, "redacts":id, "content":{}
        }))
        .unwrap(),
    );
    assert!(validate_audio(&program, Some(&view), &target, &current).is_err());
}

/// Tiny real SDK sync endpoint. No personal profile, keychain or host notification access.
struct CacheFixture {
    client: Client,
    responses: tokio::sync::mpsc::UnboundedSender<Value>,
    server: JoinHandle<()>,
}

impl Drop for CacheFixture {
    fn drop(&mut self) {
        self.server.abort();
    }
}

impl CacheFixture {
    async fn new() -> Self {
        use matrix_sdk::authentication::matrix::MatrixSession;
        use matrix_sdk::config::RequestConfig;
        use matrix_sdk::ruma::api::MatrixVersion;
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let (responses, receiver) = tokio::sync::mpsc::unbounded_channel::<Value>();
        let receiver = Arc::new(Mutex::new(receiver));
        let server = tokio::spawn(async move {
            let mut requests = JoinSet::new();
            loop {
                tokio::select! {
                    accepted = listener.accept() => {
                        let Ok((mut socket,_)) = accepted else { break; };
                        let receiver = receiver.clone();
                        requests.spawn(async move {
                            let _ = tokio::time::timeout(Duration::from_secs(10), async {
                                let mut bytes = [0;8192];
                                let count = socket.read(&mut bytes).await.unwrap_or_default();
                                let first = String::from_utf8_lossy(&bytes[..count]);
                                let body = if first.starts_with("GET /_matrix/client/v3/sync?") {
                                    let Some(body) = receiver.lock().await.recv().await else { return; };
                                    body
                                } else if first.contains("/keys/upload") {
                                    json!({"one_time_key_counts":{}})
                                } else if first.contains("/keys/query") {
                                    json!({"device_keys":{},"failures":{}})
                                } else { json!({}) }.to_string();
                                let response = format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",body.len());
                                let _ = socket.write_all(response.as_bytes()).await;
                            }).await;
                        });
                    },
                    _ = requests.join_next(), if !requests.is_empty() => {},
                }
            }
        });
        let client = Client::builder()
            .homeserver_url(url)
            .server_versions([MatrixVersion::V1_11])
            .request_config(RequestConfig::new().retry_limit(0).timeout(Duration::from_secs(10)))
            .build()
            .await
            .unwrap();
        client
            .restore_session(MatrixSession {
                meta: matrix_sdk::SessionMeta {
                    user_id: TEST_USER1.clone(),
                    device_id: "S6_BUNDLE_PROBE".into(),
                },
                tokens: matrix_sdk::SessionTokens {
                    access_token: "synthetic-s6-token".into(),
                    refresh_token: None,
                },
            })
            .await
            .unwrap();
        client.event_cache().subscribe().unwrap();
        let fixture = Self { client, responses, server };
        fixture.responses.send(json!({"next_batch":"initial","rooms":{"join":{TEST_ROOM1_ID.as_str():{
            "state":{"events":[
                {"type":"m.room.create","state_key":"","event_id":"$create","sender":TEST_USER1.as_str(),"origin_server_ts":1,"content":{"creator":TEST_USER1.as_str(),"room_version":"10"}},
                {"type":"m.room.member","state_key":TEST_USER1.as_str(),"event_id":"$self","sender":TEST_USER1.as_str(),"origin_server_ts":2,"content":{"membership":"join"}}
            ]},"timeline":{"events":[],"limited":false}
        }}}})).unwrap();
        fixture
            .client
            .sync_once(matrix_sdk::config::SyncSettings::default())
            .await
            .unwrap();
        fixture
    }

    async fn sync(&self, events: Vec<Value>) {
        self.responses
            .send(json!({"next_batch":"surface-bundles","rooms":{"join":{TEST_ROOM1_ID.as_str():{
                "timeline":{"events":events,"limited":false}
            }}}}))
            .unwrap();
        self.client
            .sync_once(matrix_sdk::config::SyncSettings::default().token("initial"))
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn pinned_sdk_bundle_snapshots_room_diffs_and_persisted_relations_have_distinct_provenance() {
    use matrix_sdk::event_cache::RoomEventCacheUpdate;
    let fixture = CacheFixture::new().await;
    let room = fixture.client.get_room(&TEST_ROOM1_ID).unwrap();
    let (cache, _keep_alive) = room.event_cache().await.unwrap();
    let (initial, mut updates) = cache.subscribe().await.unwrap();
    let mut observed: eyeball_im::Vector<_> = initial.into_iter().collect();
    let root_id: OwnedEventId = "$sdk-bundle-root".try_into().unwrap();
    let child = json!({"type":"m.room.message","event_id":"$sdk-bundled-latest","sender":TEST_USER2.as_str(),"origin_server_ts":12,"content":{"msgtype":"m.text","body":"Latest bundled child","m.relates_to":{"rel_type":"m.thread","event_id":root_id,"is_falling_back":true}}});
    let mut root = json!({"type":"m.room.message","event_id":root_id,"sender":TEST_USER1.as_str(),"origin_server_ts":10,"content":{"msgtype":"m.text","body":"Original root"}});
    root["unsigned"] = json!({"m.relations":{
        "m.thread":{"count":23,"current_user_participated":false,"latest_event":child},
        "m.replace":{"type":"m.room.message","event_id":"$sdk-bundled-edit","sender":TEST_USER1.as_str(),"origin_server_ts":11,"content":{"msgtype":"m.text","body":"* HINT_EDIT","m.new_content":{"msgtype":"m.text","body":"HINT_EDIT"},"m.relates_to":{"rel_type":"m.replace","event_id":root_id}}},
        "m.annotation":{"chunk":[{"type":"m.reaction","key":"👍","count":42}]}
    }});
    fixture.sync(vec![root]).await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while !observed.iter().any(|event| event.event_id() == Some(root_id.as_ref())) {
            if let RoomEventCacheUpdate::UpdateTimelineEvents(update) =
                updates.recv().await.unwrap()
            {
                for diff in update.diffs {
                    diff.apply(&mut observed);
                }
            }
        }
    })
    .await
    .unwrap();
    let observer_event = observed
        .iter()
        .find(|event| event.event_id() == Some(root_id.as_ref()))
        .unwrap();
    let observer: Value = observer_event.raw().deserialize_as().unwrap();
    assert_eq!(observer["unsigned"]["m.relations"]["m.thread"]["count"], 23);
    let snapshot = cache.events().await.unwrap();
    assert_eq!(snapshot.len(), 1, "the bundled latest child is not a room timeline card");
    let snapshot_root: Value = snapshot[0].raw().deserialize_as().unwrap();
    assert_eq!(snapshot_root["unsigned"]["m.relations"]["m.thread"]["count"], 23);
    // The SDK's persisted relation index is an intentionally different surface.
    let (persisted, related) =
        cache.find_event_with_relations(&root_id, None).await.unwrap().unwrap();
    let persisted: Value = persisted.raw().deserialize_as().unwrap();
    assert!(persisted["unsigned"].get("m.relations").is_none());
    assert!(related.iter().any(|event| {
        event.event_id() == Some(matrix_sdk::ruma::event_id!("$sdk-bundled-latest"))
    }));
    assert!(!related.iter().any(|event| {
        event.event_id() == Some(matrix_sdk::ruma::event_id!("$sdk-bundled-edit"))
    }));
    // The app consumes the room snapshot/diff, not the out-of-band relation index.
    // It must not turn a bundled hint into an accepted edit, loaded count or participant list.
    let mut full = observer;
    full["room_id"] = json!(TEST_ROOM1_ID.as_str());
    let settings = mock_settings();
    let mut info = crate::base::RoomInfo::default();
    info.insert_message(serde_json::from_value(full).unwrap(), &settings);
    let projected = message_item(info.get_event(&root_id).unwrap(), &info, &settings);
    assert_eq!(projected.body, "Original root");
    assert!(!projected.metadata.edited);
    assert_eq!(projected.replies, 0);
    assert!(projected.reaction_details.is_empty());
}

#[tokio::test(flavor = "current_thread")]
async fn stale_media_is_rejected_before_service_queue_admission_and_valid_images_still_enqueue() {
    let fixture = tests::reaction_fixture(false).await;
    let app = opentui::testing::TestApp::new(80, 24);
    let service = super::super::media::Service::start(fixture.client.clone(), app.proxy().into());
    let view = ViewKey { room: TEST_ROOM1_ID.to_string(), thread: None };
    let selection = Mutex::new(Selection { view: Some(view.clone()), limit: PAGE_SIZE });
    let id: OwnedEventId = "$queued-surface-gallery".try_into().unwrap();
    let ordinary: OwnedEventId = "$queued-surface-image".try_into().unwrap();
    let (stale, current, ordinary_image) = {
        let mut locked = fixture.store.lock().await;
        let info = locked.application.get_room_info(TEST_ROOM1_ID.clone());
        info.insert_message(
            event(id.as_str(), gallery("mxc://example.com/old-queued-image")),
            &fixture.settings,
        );
        let stale =
            super::super::media::current_image(&info.get_event(&id).unwrap().event, Some(0), true)
                .unwrap();
        info.insert_message(event("$queued-surface-edit",json!({"msgtype":"m.text","body":"* Updated","m.new_content":gallery("mxc://example.com/current-queued-image"),"m.relates_to":{"rel_type":"m.replace","event_id":id}})),&fixture.settings);
        let current =
            super::super::media::current_image(&info.get_event(&id).unwrap().event, Some(0), true)
                .unwrap();
        info.insert_message(event(ordinary.as_str(),json!({"msgtype":"m.image","body":"ordinary.png","url":"mxc://example.com/current-ordinary-image"})),&fixture.settings);
        let ordinary_image = super::super::media::current_image(
            &info.get_event(&ordinary).unwrap().event,
            None,
            false,
        )
        .unwrap();
        (stale, current, ordinary_image)
    };
    let target = ImageTarget {
        room: view.room.clone(),
        event: id.to_string(),
        item: Some(0),
    };
    // The current-thread test never yields after these uncontended guards. The worker
    // cannot drain the actual bounded mailbox between the admission and capacity checks.
    assert_eq!(service.queued_image_requests(), 0);
    assert!(
        admit_image(&fixture.store, &selection, &service, &target, &stale, true)
            .await
            .is_err()
    );
    assert_eq!(service.queued_image_requests(), 0);
    selection.lock().await.view = Some(ViewKey {
        thread: Some("$wrong-thread".into()),
        ..view.clone()
    });
    assert!(
        admit_image(&fixture.store, &selection, &service, &target, &current, true)
            .await
            .is_err()
    );
    assert_eq!(service.queued_image_requests(), 0);
    selection.lock().await.view = Some(ViewKey { room: "!other:example.com".into(), thread: None });
    assert!(
        admit_image(&fixture.store, &selection, &service, &target, &current, true)
            .await
            .is_err()
    );
    assert_eq!(service.queued_image_requests(), 0);
    selection.lock().await.view = Some(view.clone());
    // A view changed while admission waits must be validated after acquiring selection.
    let mut held_selection = selection.lock().await;
    let mut changed_view =
        Box::pin(admit_image(&fixture.store, &selection, &service, &target, &current, true));
    assert!(futures::FutureExt::now_or_never(changed_view.as_mut()).is_none());
    assert_eq!(service.queued_image_requests(), 0);
    held_selection.view = Some(ViewKey {
        thread: Some("$changed-during-admission".into()),
        ..view.clone()
    });
    drop(held_selection);
    assert!(changed_view.await.is_err());
    assert_eq!(service.queued_image_requests(), 0);
    selection.lock().await.view = Some(view);

    // Waiting on selection must leave store writers free; a descriptor changed in
    // that interval is rejected before enqueue, even though the view remains valid.
    let held_selection = selection.lock().await;
    let mut changed_descriptor =
        Box::pin(admit_image(&fixture.store, &selection, &service, &target, &current, true));
    assert!(futures::FutureExt::now_or_never(changed_descriptor.as_mut()).is_none());
    let newest = {
        let mut writer = futures::FutureExt::now_or_never(fixture.store.lock())
            .expect("selection waiter must not own store");
        let info = writer.application.get_room_info(TEST_ROOM1_ID.clone());
        info.insert_message(event("$queued-surface-edit-afterwait",json!({"msgtype":"m.text","body":"* Updated while waiting","m.new_content":gallery("mxc://example.com/newest-queued-image"),"m.relates_to":{"rel_type":"m.replace","event_id":id}})),&fixture.settings);
        super::super::media::current_image(&info.get_event(&id).unwrap().event, Some(0), true)
            .unwrap()
    };
    assert_ne!(newest, current);
    drop(held_selection);
    assert!(changed_descriptor.await.is_err());
    assert_eq!(service.queued_image_requests(), 0);

    // Ordinary contention does not become a permanent preview error. Polling the
    // same future after the guard is released admits the still-current image once.
    let held_selection = selection.lock().await;
    let mut waiting =
        Box::pin(admit_image(&fixture.store, &selection, &service, &target, &newest, true));
    assert!(futures::FutureExt::now_or_never(waiting.as_mut()).is_none());
    assert_eq!(service.queued_image_requests(), 0);
    assert!(futures::FutureExt::now_or_never(fixture.store.lock()).is_some());
    drop(held_selection);
    assert!(waiting.await.is_ok());
    assert_eq!(service.queued_image_requests(), 1);
    let ordinary_target = ImageTarget::new(TEST_ROOM1_ID.to_string(), ordinary.to_string());
    assert!(
        admit_image(&fixture.store, &selection, &service, &ordinary_target, &ordinary_image, false)
            .await
            .is_ok()
    );
    assert_eq!(service.queued_image_requests(), 2);
    assert!(
        !fixture
            .requests
            .lock()
            .unwrap()
            .iter()
            .any(|(path, _)| path.contains("/media/")),
        "no network job ran during admission checks"
    );
    drop(service);
}
