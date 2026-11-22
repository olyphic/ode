//! Opt-in network tests; cargo run -p ode-test-driver --locked -- tuwunel supplies a disposable, pinned local homeserver.
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result, bail, ensure};
use matrix_sdk::attachment::{AttachmentConfig, AttachmentInfo, BaseFileInfo};
use matrix_sdk::config::{RequestConfig, SyncSettings};
use matrix_sdk::event_cache::{EventFocusThreadMode, EventFocusedCache};
use matrix_sdk::media::{MediaFormat, MediaRequestParameters};
use matrix_sdk::room::{IncludeRelations, RelationsOptions};
use matrix_sdk::ruma::api::Direction;
use matrix_sdk::ruma::api::client::account::register;
use matrix_sdk::ruma::api::client::room::{create_room, get_room_event};
use matrix_sdk::ruma::events::room::encryption::RoomEncryptionEventContent;
use matrix_sdk::ruma::events::room::message::{
    MessageType,
    OriginalSyncRoomMessageEvent,
    RoomMessageEventContent,
};
use matrix_sdk::ruma::events::{InitialStateEvent, StateEventType};
use matrix_sdk::ruma::serde::Raw;
use matrix_sdk::ruma::{EventId, OwnedEventId, OwnedUserId, RoomId, RoomVersionId};
use matrix_sdk::{Client, Room};
use ode_tuwunel_tests::config::ApplicationSettings;
use ode_tuwunel_tests::secure_store;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use tokio::time::timeout;

const STEP: Duration = Duration::from_secs(30);
const PASSWORD: &str = "disposable-local-test-password-never-a-real-account";

fn environment() -> Result<(String, String, String)> {
    let url = std::env::var("ODE_TUWUNEL_URL")
        .context("run cargo run -p ode-test-driver --locked -- tuwunel")?;
    let parsed = url::Url::parse(&url)?;
    ensure!(
        parsed.scheme() == "http" &&
            matches!(parsed.host_str(), Some("127.0.0.1" | "localhost" | "[::1]")) &&
            parsed.username().is_empty() &&
            parsed.password().is_none(),
        "real-server tests only accept an explicit loopback HTTP homeserver"
    );
    Ok((
        url,
        std::env::var("ODE_TUWUNEL_SERVER_NAME")?,
        std::env::var("ODE_TUWUNEL_REGISTRATION_TOKEN")?,
    ))
}

async fn register(url: &str, username: &str, registration_token: &str) -> Result<()> {
    let client = Client::builder()
        .homeserver_url(url)
        .request_config(RequestConfig::new().timeout(Duration::from_secs(10)).retry_limit(0))
        .build()
        .await?;
    let mut auth = None;
    let mut token_submitted = false;
    for _ in 0..4 {
        let mut request = register::v3::Request::new();
        request.username = Some(username.to_owned());
        request.password = Some(PASSWORD.to_owned());
        request.inhibit_login = true;
        request.auth = auth;
        match client.matrix_auth().register(request).await {
            Ok(response) => {
                ensure!(
                    token_submitted,
                    "server allowed registration without the required token stage"
                );
                ensure!(response.user_id.localpart() == username, "registered unexpected account");
                return Ok(());
            },
            Err(error) => {
                let info = error.as_uiaa_response().context("registration did not offer UIAA")?;
                let stage = info
                    .flows
                    .iter()
                    .flat_map(|flow| &flow.stages)
                    .find(|stage| !info.completed.contains(stage))
                    .context("no unfinished registration stage")?
                    .as_str();
                let value = match stage {
                    "m.login.registration_token" => {
                        token_submitted = true;
                        json!({"type":stage,"session":info.session,"token":registration_token})
                    },
                    "m.login.dummy" => json!({"type":stage,"session":info.session}),
                    _ => bail!("unsupported registration stage: {stage}"),
                };
                auth = Some(serde_json::from_value(value)?);
            },
        }
    }
    bail!("registration did not finish within four UIAA steps")
}

async fn persistent_client(
    url: &str,
    settings: &ApplicationSettings,
    key: &[u8; 32],
) -> Result<Client> {
    let store = secure_store::open(settings, key).await.map_err(anyhow::Error::msg)?;
    Ok(Client::builder()
        .homeserver_url(url)
        .store_config(store)
        .request_config(RequestConfig::new().timeout(Duration::from_secs(10)).retry_limit(0))
        .build()
        .await?)
}

async fn sync(client: &Client) -> Result<()> {
    timeout(STEP, client.sync_once(SyncSettings::default().timeout(Duration::from_millis(100))))
        .await
        .context("sync timed out")??;
    Ok(())
}

fn settings(root: &Path, name: &str, server: &str) -> Result<ApplicationSettings> {
    Ok(ApplicationSettings {
        user_id: OwnedUserId::try_from(format!("@{name}:{server}"))?,
        sqlite_dir: root.join(name).join("sqlite"),
        sqlite_cache_dir: root.join(name).join("cache"),
    })
}

async fn wire_event(client: &Client, room: &RoomId, event: &EventId) -> Result<Value> {
    let response = client
        .send(get_room_event::v3::Request::new(room.to_owned(), event.to_owned()))
        .await?;
    Ok(serde_json::from_str(response.event.json().get())?)
}

async fn assert_decrypts(room: &Room, event: &EventId, expected: &str) -> Result<()> {
    let event = room.event(event, None).await?;
    ensure!(event.encryption_info().is_some(), "event lacked successful SDK decryption metadata");
    let decrypted: Value = serde_json::from_str(event.raw().json().get())?;
    ensure!(decrypted["type"] == "m.room.message", "decryption did not produce a message");
    ensure!(decrypted["content"]["body"] == expected, "decrypted body differs");
    Ok(())
}

async fn assert_focused_thread_history(
    cache: &EventFocusedCache,
    root: &EventId,
    replies: &[OwnedEventId],
) -> Result<()> {
    ensure!(cache.thread_root().await?.as_deref() == Some(root), "focused thread root changed");
    for _ in 0..20 {
        if cache.hit_timeline_start().await? {
            break;
        }
        cache.paginate_backwards(3).await.context("focused thread older page")?;
    }
    ensure!(cache.hit_timeline_start().await?, "thread older pagination did not terminate");
    for _ in 0..20 {
        if cache.hit_timeline_end().await? {
            break;
        }
        cache.paginate_forwards(3).await.context("focused thread newer page")?;
    }
    ensure!(cache.hit_timeline_end().await?, "thread newer pagination did not terminate");
    let ids: Vec<_> = cache
        .events()
        .await?
        .iter()
        .filter_map(|event| event.event_id().map(ToOwned::to_owned))
        .collect();
    let expected: Vec<_> =
        std::iter::once(root.to_owned()).chain(replies.iter().cloned()).collect();
    let labels: Vec<_> = ids
        .iter()
        .map(|id| {
            if id == root {
                "root".to_owned()
            } else if let Some(index) = replies.iter().position(|reply| reply == id) {
                format!("reply{index}")
            } else {
                "unrelated".to_owned()
            }
        })
        .collect();
    ensure!(
        ids == expected,
        "focused thread must contain root and replies0..14 once in order; observed {labels:?}"
    );
    Ok(())
}

async fn focused_thread_history(client: &Client, room: &Room) -> Result<()> {
    let root = room
        .send(RoomMessageEventContent::text_plain("focused thread root"))
        .await?
        .response
        .event_id;
    let other_root = room
        .send(RoomMessageEventContent::text_plain("unrelated thread root"))
        .await?
        .response
        .event_id;
    let mut replies = Vec::new();
    for index in 0..15 {
        replies.push(
            room.send_raw(
                "m.room.message",
                json!({
                    "msgtype":"m.text", "body":format!("thread reply {index}"),
                    "m.relates_to":{"rel_type":"m.thread","event_id":root,"is_falling_back":true,
                        "m.in_reply_to":{"event_id":root}}
                }),
            )
            .await?
            .response
            .event_id,
        );
        room.send(RoomMessageEventContent::text_plain(format!("unrelated room event {index}")))
            .await?;
        if index == 5 {
            room.send_raw(
                "m.room.message",
                json!({
                    "msgtype":"m.text", "body":"reply in a different thread",
                    "m.relates_to":{"rel_type":"m.thread","event_id":other_root,
                        "is_falling_back":true,"m.in_reply_to":{"event_id":other_root}}
                }),
            )
            .await?;
        }
    }
    sync(client).await?;
    client.event_cache().subscribe()?;

    let anchor = &replies[7];
    let context = room.event_with_context(anchor, false, 2u32.into(), None).await?;
    ensure!(context.event.as_ref().and_then(|event| event.event_id()) == Some(anchor.as_ref()));
    // Observe this server's behavior, without making its acceptance of a foreign
    // endpoint's opaque token a portable API contract or inspecting the token.
    for (direction, token, label) in [
        (Direction::Backward, context.prev_batch_token, "older"),
        (Direction::Forward, context.next_batch_token, "newer"),
    ] {
        let token = token.context("middle context lacked a pagination token")?;
        let result = room
            .relations(root.clone(), RelationsOptions {
                from: Some(token),
                dir: direction,
                limit: Some(3u32.into()),
                include_relations: IncludeRelations::AllRelations,
                recurse: true,
            })
            .await;
        println!(
            "OBSERVE Tuwunel context token in relations {label}: {}",
            if result.is_ok() {
                "accepted"
            } else {
                "rejected"
            }
        );
    }
    let (cache, handles) = client
        .event_cache()
        .event_focused(room.room_id(), anchor, EventFocusThreadMode::ForceThread, 2)
        .await?;
    assert_focused_thread_history(&cache, &root, &replies).await?;
    drop(cache);
    drop(handles);
    println!("PASS focused thread older/newer history excludes unrelated room and thread events");

    room.redact(&root, None, None).await?;
    let redacted = wire_event(client, room.room_id(), &root).await?;
    ensure!(redacted["unsigned"].get("redacted_because").is_some(), "root was not redacted");
    sync(client).await?;
    let (cache, handles) = client
        .event_cache()
        .event_focused(room.room_id(), &replies[8], EventFocusThreadMode::ForceThread, 2)
        .await?;
    assert_focused_thread_history(&cache, &root, &replies).await?;
    let events = cache.events().await?;
    let loaded_root = events
        .iter()
        .find(|event| event.event_id().as_deref() == Some(root.as_ref()))
        .context("redacted thread root was omitted")?;
    let loaded: Value = serde_json::from_str(loaded_root.raw().json().get())?;
    ensure!(loaded["content"].get("body").is_none(), "redacted root body reappeared in cache");
    drop(cache);
    drop(handles);
    println!("PASS focused thread older/newer history retains its redacted root");

    let redacted_anchor = &replies[9];
    room.redact(redacted_anchor, None, None).await?;
    let wire = wire_event(client, room.room_id(), redacted_anchor).await?;
    ensure!(wire["unsigned"].get("redacted_because").is_some(), "anchor was not redacted");
    ensure!(wire["content"].get("m.relates_to").is_none(), "anchor still disclosed its thread");
    sync(client).await?;
    let (cache, handles) = client
        .event_cache()
        .event_focused_in_thread(room.room_id(), redacted_anchor, &root, 2)
        .await?;
    assert_focused_thread_history(&cache, &root, &replies).await?;
    let events = cache.events().await?;
    let loaded_anchor = events
        .iter()
        .find(|event| event.event_id() == Some(redacted_anchor.as_ref()))
        .context("known redacted anchor was omitted")?;
    let loaded: Value = serde_json::from_str(loaded_anchor.raw().json().get())?;
    ensure!(loaded["content"].get("body").is_none(), "redacted anchor body reappeared in cache");
    drop(cache);
    drop(handles);
    println!("PASS known-root focus preserves a redacted anchor and both history directions");
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires the disposable local server from cargo run -p ode-test-driver --locked -- tuwunel"]
async fn real_accounts_sync_messages_media_spaces_and_encrypted_store_restart() -> Result<()> {
    timeout(Duration::from_secs(180), scenario())
        .await
        .context("real-server scenario timed out")?
}

async fn scenario() -> Result<()> {
    let (url, server, registration_token) = environment()?;
    let root = std::env::var_os("ODE_TUWUNEL_PROFILE_ROOT")
        .context("runner did not supply a disposable profile root")?;
    let profiles = tempfile::tempdir_in(root)?;
    let alice_settings = settings(profiles.path(), "alice", &server)?;
    let bob_settings = settings(profiles.path(), "bob", &server)?;
    register(&url, "alice", &registration_token)
        .await
        .context("register alice")?;
    register(&url, "bob", &registration_token).await.context("register bob")?;
    let alice = persistent_client(&url, &alice_settings, &[11; 32]).await?;
    let bob = persistent_client(&url, &bob_settings, &[22; 32]).await?;
    alice
        .matrix_auth()
        .login_username("alice", PASSWORD)
        .device_id("ODE_ALICE")
        .initial_device_display_name("Ode disposable Alice")
        .await?;
    bob.matrix_auth()
        .login_username("bob", PASSWORD)
        .device_id("ODE_BOB")
        .initial_device_display_name("Ode disposable Bob")
        .await?;
    ensure!(alice.user_id() == Some(alice_settings.user_id.as_ref()));
    ensure!(bob.user_id() == Some(bob_settings.user_id.as_ref()));
    sync(&alice).await?;
    sync(&bob).await?;
    println!("PASS synthetic account registration, real password login and initial sync");

    let mut request = create_room::v3::Request::new();
    request.name = Some("Ode real-server plaintext fixture".to_owned());
    request.invite = vec![bob_settings.user_id.clone()];
    // Version 11 is supported by the app's pinned Ruma; server defaults can advance independently.
    request.room_version = Some(RoomVersionId::V11);
    let plain = alice.create_room(request).await?;
    sync(&bob).await?;
    ensure!(bob.get_room(plain.room_id()).is_some(), "invite did not arrive through real sync");
    let bob_plain = bob.join_room_by_id(plain.room_id()).await?;
    sync(&alice).await?;
    sync(&bob).await?;
    let (received, mut messages) = mpsc::unbounded_channel();
    bob.add_event_handler(move |event: OriginalSyncRoomMessageEvent, room: Room| {
        let received = received.clone();
        async move {
            let _ = received.send((room.room_id().to_owned(), event));
        }
    });
    let sent = plain
        .send(RoomMessageEventContent::text_plain("a real server delivered this"))
        .await?;
    sync(&bob).await?;
    let (received_room, received) =
        timeout(STEP, messages.recv()).await?.context("message handler closed")?;
    ensure!(received_room == plain.room_id());
    ensure!(received.event_id == sent.response.event_id);
    ensure!(received.content.body() == "a real server delivered this");
    println!("PASS live room invite/join, send and sync-handler delivery");

    focused_thread_history(&alice, &plain).await?;

    let payload = b"Ode authenticated media integration fixture\n".to_vec();
    let config = AttachmentConfig::new()
        .info(AttachmentInfo::File(BaseFileInfo { size: Some((payload.len() as u32).into()) }));
    let sent_media = plain
        .send_attachment(
            "fixture.bin",
            &"application/octet-stream".parse()?,
            payload.clone(),
            config,
        )
        .await?;
    sync(&bob).await?;
    let media_event = bob_plain.event(&sent_media.event_id, None).await?;
    let media_event = media_event.raw().deserialize()?;
    let matrix_sdk::ruma::events::AnySyncTimelineEvent::MessageLike(
        matrix_sdk::ruma::events::AnySyncMessageLikeEvent::RoomMessage(
            matrix_sdk::ruma::events::SyncMessageLikeEvent::Original(media_event),
        ),
    ) = media_event
    else {
        bail!("attachment was not a room message")
    };
    let MessageType::File(file) = media_event.content.msgtype else {
        bail!("attachment was not m.file")
    };
    ensure!(
        file.info.as_ref().and_then(|info| info.size).map(u64::from) == Some(payload.len() as u64)
    );
    let bytes = bob
        .media()
        .get_media_content(
            &MediaRequestParameters { source: file.source, format: MediaFormat::File },
            false,
        )
        .await?;
    ensure!(bytes == payload, "authenticated media did not roundtrip");
    println!("PASS real attachment upload, event metadata and authenticated download");

    let mut request = create_room::v3::Request::new();
    request.name = Some("Ode fixture Space".to_owned());
    request.invite = vec![bob_settings.user_id.clone()];
    request.room_version = Some(RoomVersionId::V11);
    request.creation_content = Some(Raw::from_json(serde_json::value::to_raw_value(
        &json!({"type":"m.space","m.federate":false}),
    )?));
    let space = alice.create_room(request).await?;
    space
        .send_state_event_raw(
            "m.space.child",
            plain.room_id().as_str(),
            json!({"via":[server],"order":"a"}),
        )
        .await?;
    sync(&bob).await?;
    let bob_space = bob.join_room_by_id(space.room_id()).await?;
    sync(&bob).await?;
    ensure!(bob_space.is_space());
    let child = bob_space
        .get_state_event(StateEventType::SpaceChild, plain.room_id().as_str())
        .await?
        .context("space child absent in SDK state")?;
    let child = child
        .cast::<matrix_sdk::ruma::events::space::child::SpaceChildEventContent>()
        .deserialize()?;
    ensure!(
        child
            .as_sync()
            .and_then(|event| event.as_original())
            .context("space child was redacted or still stripped")?
            .content
            .via
            .first()
            .map(|via| via.as_str()) ==
            Some(server.as_str())
    );
    println!("PASS Space create/join and child state hydrated by real sync");

    let mut request = create_room::v3::Request::new();
    request.name = Some("Ode encrypted fixture".to_owned());
    request.invite = vec![bob_settings.user_id.clone()];
    request.room_version = Some(RoomVersionId::V11);
    request.initial_state = vec![
        InitialStateEvent::with_empty_state_key(
            RoomEncryptionEventContent::with_recommended_defaults(),
        )
        .to_raw_any(),
    ];
    let encrypted = alice.create_room(request).await?;
    sync(&bob).await?;
    let bob_encrypted = bob.join_room_by_id(encrypted.room_id()).await?;
    sync(&alice).await?;
    sync(&bob).await?;
    encrypted.sync_members().await?;
    let body = "genuine Megolm plaintext must never appear in the wire event";
    let sent_encrypted = encrypted.send(RoomMessageEventContent::text_plain(body)).await?;
    let wire = wire_event(&alice, encrypted.room_id(), &sent_encrypted.response.event_id).await?;
    ensure!(
        wire["type"] == "m.room.encrypted",
        "server received plaintext rather than an encrypted event"
    );
    ensure!(wire["content"].get("body").is_none(), "wire event exposes message body");
    let mut decrypted = false;
    for _ in 0..10 {
        sync(&bob).await?;
        if assert_decrypts(&bob_encrypted, &sent_encrypted.response.event_id, body)
            .await
            .is_ok()
        {
            decrypted = true;
            break;
        }
    }
    ensure!(decrypted, "Bob never decrypted Alice's actual encrypted event");
    println!("PASS encrypted wire event and actual two-account Megolm decryption");

    let bob_session = bob.matrix_auth().session().context("Bob session missing")?;
    let bob_device = bob.device_id().context("Bob device missing")?.to_owned();
    let encrypted_room_id = encrypted.room_id().to_owned();
    drop(bob_encrypted);
    drop(bob_plain);
    drop(bob_space);
    bob.pause().await?;
    drop(bob);
    let reopened = persistent_client(&url, &bob_settings, &[22; 32]).await?;
    reopened
        .matrix_auth()
        .restore_session(bob_session, Default::default())
        .await?;
    ensure!(
        reopened.device_id() == Some(bob_device.as_ref()),
        "restart changed crypto device identity"
    );
    // Do not sync first: a redelivered to-device key could hide missing persisted crypto data.
    let room = reopened
        .get_room(&encrypted_room_id)
        .context("saved encrypted room missing after restart")?;
    assert_decrypts(&room, &sent_encrypted.response.event_id, body)
        .await
        .context("historical decrypt after keyed-store reopen before any new sync")?;
    sync(&reopened).await?;
    ensure!(
        secure_store::has_encrypted_crypto(&profiles.path().join("bob"))
            .map_err(anyhow::Error::msg)?
    );
    println!(
        "PASS production encrypted store reopen preserves device and historical room-key decryption"
    );
    drop(room);
    reopened.pause().await?;
    alice.pause().await?;
    Ok(())
}
