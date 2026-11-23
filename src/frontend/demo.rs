use super::model::*;

pub(super) const SPACE_AVATAR_URI: &str = "mxc://demo.ode/workspace";

/// A local fixture lets the offline demo exercise real terminal image placements.
pub(super) fn space_avatar() -> std::sync::Arc<Vec<u8>> {
    let mut picture = image::RgbaImage::from_pixel(64, 64, image::Rgba([42, 121, 143, 255]));
    for (row, bits) in [0b10001_u8, 0b10001, 0b10101, 0b10101, 0b01010].iter().enumerate() {
        for column in 0..5 {
            if bits & (1 << (4 - column)) != 0 {
                for y in 0..8 {
                    for x in 0..8 {
                        picture.put_pixel(
                            12 + column * 8 + x,
                            12 + row as u32 * 8 + y,
                            image::Rgba([255, 255, 255, 255]),
                        );
                    }
                }
            }
        }
    }
    let mut bytes = std::io::Cursor::new(Vec::new());
    picture
        .write_to(&mut bytes, image::ImageFormat::Png)
        .expect("encode offline Space avatar");
    std::sync::Arc::new(bytes.into_inner())
}

pub fn snapshot() -> Snapshot {
    Snapshot {
        content_warning: false,
        rooms: vec![
            RoomItem {
                id: "!studio:example.org".into(),
                name: "The studio".into(),
                avatar_url: None,
                kind: RoomKind::Room,
                unread: 0,
                topic: "A little space to make good things together.".into(),
                members: 8,
                favorite: true,
                space_children: vec![],
            },
            RoomItem {
                id: "!design:example.org".into(),
                name: "Design & ideas".into(),
                avatar_url: None,
                kind: RoomKind::Room,
                unread: 3,
                topic: "Sketches, experiments, and things worth sharing.".into(),
                members: 12,
                favorite: false,
                space_children: vec![],
            },
            RoomItem {
                id: "!maya:example.org".into(),
                name: "Maya Chen".into(),
                avatar_url: None,
                kind: RoomKind::Direct,
                unread: 1,
                topic: "Direct conversation".into(),
                members: 2,
                favorite: false,
                space_children: vec![],
            },
            RoomItem {
                id: "!engineering:example.org".into(),
                name: "Engineering".into(),
                avatar_url: None,
                kind: RoomKind::Room,
                unread: 0,
                topic: "Building the next thing.".into(),
                members: 16,
                favorite: false,
                space_children: vec![],
            },
            RoomItem {
                id: "!offtopic:example.org".into(),
                name: "Off topic".into(),
                avatar_url: None,
                kind: RoomKind::Room,
                unread: 0,
                topic: "Everything else.".into(),
                members: 24,
                favorite: false,
                space_children: vec![],
            },
            RoomItem {
                id: "!workspace:example.org".into(),
                name: "Workspace".into(),
                kind: RoomKind::Space,
                avatar_url: Some(SPACE_AVATAR_URI.into()),
                space_children: vec![
                    "!design:example.org".into(),
                    "!engineering:example.org".into(),
                ],
                ..Default::default()
            },
        ],
        view: None,
        messages: vec![],
        typing: String::new(),
        members: vec!["Maya Chen".into(), "Alex Rivera".into(), "You".into()],
        member_suggestions: vec![
            MemberItem {
                display_name: "Maya Chen".into(),
                user_id: "@maya:example.org".into(),
                avatar_url: None,
            },
            MemberItem {
                display_name: "Alex Rivera".into(),
                user_id: "@alex:example.org".into(),
                avatar_url: None,
            },
        ],
        verifications: vec![],
        can_load_more: false,
        history_is_historical: false,
        history_has_newer: false,
        read_target: None,
    }
}

pub fn messages(room: &str) -> Vec<MessageItem> {
    let texts = if room == "!studio:example.org" {
        vec![
            (
                "Maya Chen",
                "@maya:example.org",
                "09:41",
                "Morning! I put a few thoughts together for the new workspace.",
                false,
            ),
            (
                "Alex Rivera",
                "@alex:example.org",
                "09:42",
                "Love the direction. A room list, a conversation, and somewhere to type. Everything where you expect it.",
                false,
            ),
            (
                "You",
                "@you:example.org",
                "09:44",
                "And it should feel at home in the terminal.\n\nMouse when you want it, keyboard when you need it.",
                true,
            ),
            (
                "Maya Chen",
                "@maya:example.org",
                "09:45",
                "Exactly. Try clicking a message to reply, react, or open a thread.\n\nThe command palette is under Ctrl+P. You can find rooms, attach a file, and change the appearance there.",
                false,
            ),
            (
                "Alex Rivera",
                "@alex:example.org",
                "09:47",
                "This is the offline demo. You can send messages here and switch rooms without an account. Nothing leaves your machine.",
                false,
            ),
        ]
    } else if room == "!maya:example.org" {
        vec![(
            "Maya Chen",
            "@maya:example.org",
            "09:48",
            "Hey! This is a direct conversation. Drafts stay with each room, so you can switch back and forth without losing what you were writing.",
            false,
        )]
    } else {
        vec![(
            "Alex Rivera",
            "@alex:example.org",
            "09:30",
            "Welcome in. This room has its own conversation and its own draft. Try writing something, switching rooms, then coming back.",
            false,
        )]
    };
    texts
        .into_iter()
        .enumerate()
        .map(|(index, (sender, sender_id, time, body, own))| {
            MessageItem {
                id: Some(format!("$demo-{}-{index}", room)),
                sender: sender.into(),
                sender_id: sender_id.into(),
                time: time.into(),
                timestamp_ms: chrono::NaiveDateTime::parse_from_str(
                    &format!("2026-11-18 {time}"),
                    "%Y-%m-%d %H:%M",
                )
                .ok()
                .map(|time| time.and_utc().timestamp_millis()),
                groupable: true,
                body: body.into(),
                own,
                can_edit: true,
                transaction_id: None,
                inspection_body: None,
                content_notice: None,
                reply: None,
                capabilities: None,
                pending: false,
                reactions: if index == 2 {
                    vec![("👍".into(), 2)]
                } else {
                    vec![]
                },
                replies: 0,
                reaction_details: if index == 2 {
                    vec![ReactionItem {
                        emoji: "👍".into(),
                        count: 2,
                        own: false,
                        users: vec![
                            MemberItem {
                                user_id: "@maya:example.org".into(),
                                display_name: "Maya Chen".into(),
                                avatar_url: None,
                            },
                            MemberItem {
                                user_id: "@alex:example.org".into(),
                                display_name: "Alex Rivera".into(),
                                avatar_url: None,
                            },
                        ],
                    }]
                } else {
                    vec![]
                },
                read_markers: readers(room, index, true),
                read_by: readers(room, index, false).into(),
                has_attachment: false,
                image: None,
                full_image: None,
                video: None,
                gallery: Vec::new(),
                send_queue: None,
            }
        })
        .collect()
}

fn readers(room: &str, index: usize, exact: bool) -> Vec<MemberItem> {
    if room != "!studio:example.org" {
        return vec![];
    }
    [
        (4, "Alex Rivera", "@alex:example.org"),
        (3, "Maya Chen", "@maya:example.org"),
    ]
    .into_iter()
    .filter(|(position, _, _)| {
        if exact {
            *position == index
        } else {
            *position >= index
        }
    })
    .map(|(_, display_name, user_id)| {
        MemberItem {
            display_name: display_name.into(),
            user_id: user_id.into(),
            avatar_url: None,
        }
    })
    .collect()
}
