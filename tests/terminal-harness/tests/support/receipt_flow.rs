//! Coherent synthetic public receipts, member profiles and authenticated avatar media.
use std::collections::{BTreeMap, BTreeSet};
use std::io::Cursor;
use std::sync::atomic::{AtomicU64, Ordering};

use anyhow::{Result, ensure};
use ode_terminal_harness::Terminal;
use ode_terminal_harness::matrix::{MatrixFixture, MatrixOptions, Media, Room};
use serde_json::{Value, json};

use crate::account_flow::{self, Credentials};

pub const ALICE: &str = "@alice:example.invalid";
pub const BOB: &str = "@bob:example.invalid";
pub const CAROL: &str = "@carol:example.invalid";
pub const DAVE: &str = "@dave:example.invalid";
pub const ERIN: &str = "@erin:example.invalid";
pub const PRIVATE: &str = "@private:example.invalid";
pub const ROOM: &str = "!alice:example.invalid";
pub const ANCHORS: [&str; 3] = [
    "Receipt anchor one",
    "Receipt anchor two",
    "Receipt anchor three",
];
pub const EVENTS: [&str; 3] = ["$receipt-one", "$receipt-two", "$receipt-three"];
pub const MEMBERS: [(&str, &str); 6] = [
    (ALICE, "Alice Account"),
    (BOB, "Bob Baker"),
    (CAROL, "Carol Chen"),
    (DAVE, "Dave Dunn"),
    (ERIN, "Erin Evans"),
    (PRIVATE, "Private Viewer"),
];
pub const BOB_MEDIA: &str = "receipt-avatar-bob";
pub const CAROL_MEDIA: &str = "receipt-avatar-carol";
pub const BOB_AVATAR: &str = "mxc://example.invalid/receipt-avatar-bob";
pub const CAROL_AVATAR: &str = "mxc://example.invalid/receipt-avatar-carol";
pub const AVATAR_SIZE: (u32, u32) = (64, 64);
pub const AVATAR_RED: [u8; 4] = [240, 40, 20, 255];
pub const AVATAR_BLUE: [u8; 4] = [20, 100, 240, 255];

pub fn event(kind: &str, content: Value, event_id: &str, state_key: Option<&str>) -> Value {
    let mut event = json!({"type":kind,"content":content,"event_id":event_id,"sender":ALICE,"origin_server_ts":1_700_000_000_000u64});
    if let Some(key) = state_key {
        event["state_key"] = key.into();
    }
    event
}

fn ephemeral(positions: &[(&str, usize)], timestamp: u64) -> Result<Vec<Value>> {
    let mut content = json!({});
    for (index, (user, anchor)) in positions.iter().enumerate() {
        ensure!(*anchor < EVENTS.len(), "Unknown receipt anchor");
        ensure!(MEMBERS.iter().any(|(member, _)| member == user), "Unknown fixture reader");
        let mut receipt = json!({"ts":timestamp+index as u64});
        if *user == BOB {
            receipt["thread_id"] = "main".into();
        }
        content[EVENTS[*anchor]]["m.read"][*user] = receipt;
    }
    content[EVENTS[2]]["m.read"][ALICE] = json!({"ts":1_700_000_008_000u64});
    content[EVENTS[2]]["m.read.private"][PRIVATE] = json!({"ts":1_700_000_009_000u64});
    Ok(vec![json!({"type":"m.receipt","content":content})])
}

fn avatar_png() -> Result<Vec<u8>> {
    let pixels = image::RgbaImage::from_fn(AVATAR_SIZE.0, AVATAR_SIZE.1, |_, y| {
        image::Rgba(if y < AVATAR_SIZE.1 / 2 {
            AVATAR_RED
        } else {
            AVATAR_BLUE
        })
    });
    let mut output = Cursor::new(Vec::new());
    image::DynamicImage::ImageRgba8(pixels).write_to(&mut output, image::ImageFormat::Png)?;
    Ok(output.into_inner())
}

pub fn options(avatars: bool) -> Result<MatrixOptions> {
    let mut state = vec![
        event(
            "m.room.create",
            json!({"creator":ALICE,"room_version":"10"}),
            "$receipt-create",
            Some(""),
        ),
        event("m.room.name", json!({"name":"Public receipt fixture"}), "$receipt-name", Some("")),
    ];
    for (index, (user, name)) in MEMBERS.iter().enumerate() {
        let mut content = json!({"membership":"join","displayname":name});
        if avatars && *user == BOB {
            content["avatar_url"] = BOB_AVATAR.into();
        }
        if avatars && *user == CAROL {
            content["avatar_url"] = CAROL_AVATAR.into();
        }
        state.push(event(
            "m.room.member",
            content,
            &format!("$receipt-member-{index}"),
            Some(user),
        ));
    }
    let timeline = ANCHORS
        .iter()
        .zip(EVENTS)
        .enumerate()
        .map(|(index, (body, id))| {
            let mut message =
                event("m.room.message", json!({"msgtype":"m.text","body":body}), id, None);
            message["origin_server_ts"] = (1_700_000_000_000u64 + index as u64 * 1000).into();
            message
        })
        .collect();
    let mut options = MatrixOptions {
        rooms: BTreeMap::from([(ROOM.into(), Room {
            state,
            timeline,
            ephemeral: ephemeral(&[(BOB, 0), (CAROL, 0), (DAVE, 0), (ERIN, 0)], 1_700_000_005_000)?,
        })]),
        ..Default::default()
    };
    if avatars {
        options.media = BTreeMap::from([
            (BOB_MEDIA.into(), Media {
                content_type: "image/png".into(),
                bytes: avatar_png()?,
            }),
            (CAROL_MEDIA.into(), Media { content_type: "image/png".into(), bytes: vec![] }),
        ]);
        options.unavailable_media = BTreeSet::from([CAROL_MEDIA.into()]);
    }
    Ok(options)
}

pub fn start(avatars: bool) -> Result<MatrixFixture> {
    MatrixFixture::start(options(avatars)?)
}

pub fn set_public(server: &MatrixFixture, positions: &[(&str, usize)]) -> Result<()> {
    static CLOCK: AtomicU64 = AtomicU64::new(1_700_000_010_000);
    server.set_room_ephemeral(ROOM, ephemeral(positions, CLOCK.fetch_add(1000, Ordering::Relaxed))?)
}

pub fn stop_receipts(server: &MatrixFixture) -> Result<()> {
    server.set_room_ephemeral(ROOM, vec![])
}

pub fn sign_in(
    terminal: &mut Terminal,
    server: &MatrixFixture,
    credentials: &Credentials,
) -> Result<()> {
    account_flow::prepare_sign_in(terminal, server, credentials)?;
    restore(terminal, server, credentials)
}

pub fn restore(
    terminal: &mut Terminal,
    server: &MatrixFixture,
    credentials: &Credentials,
) -> Result<()> {
    account_flow::wait_text(terminal, server, credentials, ANCHORS[2])
}
