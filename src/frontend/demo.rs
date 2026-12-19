use super::model::*;

pub(super) const SPACE_AVATAR_URI: &str = "mxc://demo.ode/workspace";

/// A local fixture lets the offline demo exercise real terminal image placements.
pub(super) fn space_avatar() -> std::sync::Arc<Vec<u8>> {
    std::sync::Arc::new(include_bytes!("../../assets/rail/demo-space.png").to_vec())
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
        history: Default::default(),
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
                "Exactly. Try clicking a message to reply, react, or open a thread.\n\nThe command palette is under Ctrl+Shift+P. You can find rooms, attach a file, and change the appearance there.",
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
    let mut messages: Vec<_> = texts
        .into_iter()
        .enumerate()
        .map(|(index, (sender, sender_id, time, body, own))| {
            MessageItem {
                metadata: Default::default(),
                rich_body: None,
                edit_body: None,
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
                audio: None,
                location: None,
                export: None,
                gallery: Vec::new(),
                send_queue: None,
            }
        })
        .collect();
    // Keep Studio's canonical message identities and keyboard demo sequence unchanged.
    if room == "!design:example.org" {
        use crate::backend::rich_text::{RichBody, RichRun, RichStyle};
        let rich = std::sync::Arc::new(RichBody {
            revision: [0x51; 32],
            runs: vec![
                RichRun {
                    text: "Review notes\n".into(),
                    style: RichStyle { bold: true, ..Default::default() },
                    ..Default::default()
                },
                RichRun {
                    text: "Keep the main conversation quiet. Run ".into(),
                    ..Default::default()
                },
                RichRun {
                    text: "cargo test".into(),
                    style: RichStyle { code: true, ..Default::default() },
                    ..Default::default()
                },
                RichRun {
                    text: " before sharing a change.\n".into(),
                    ..Default::default()
                },
                RichRun {
                    text: "Matrix formatting reference".into(),
                    href: Some(
                        "https://spec.matrix.org/v1.16/client-server-api/#mroommessage".into(),
                    ),
                    ..Default::default()
                },
                RichRun {
                    text: "\nLaunch note: ".into(),
                    ..Default::default()
                },
                RichRun {
                    text: "The secret demo mascot is a sleepy otter.".into(),
                    spoiler: true,
                    ..Default::default()
                },
            ],
        });
        messages.push(MessageItem {
            id: Some("$demo-rich-design".into()),
            sender: "Maya Chen".into(),
            sender_id: "@maya:example.org".into(),
            time: "09:46".into(),
            body: rich.visible(false).text,
            rich_body: Some(rich),
            ..Default::default()
        });
        // Keep the canonical Studio fixture stable; Design demonstrates richer details.
        let gallery = [
            ("layout-notes.pdf", MediaKind::File, "application/pdf", 8192, None),
            ("voice-note.ogg", MediaKind::Audio, "audio/ogg", 64000, Some(45000)),
            ("walkthrough.mp4", MediaKind::Video, "video/mp4", 240000, Some(12000)),
            ("palette.txt", MediaKind::File, "text/plain", 2048, None),
            ("review-checklist.md", MediaKind::File, "text/markdown", 4096, None),
            ("release-notes.txt", MediaKind::File, "text/plain", 6144, None),
        ]
        .into_iter()
        .enumerate()
        .map(|(index, (name, kind, mime, size, duration))| {
            GalleryItem {
                index,
                label: name.into(),
                metadata: Some(MediaMetadata {
                    kind,
                    mime: Some(mime.into()),
                    size_bytes: Some(size),
                    duration_ms: duration,
                    ..Default::default()
                }),
                image: None,
                full_image: None,
                audio: None,
                video: None,
                export: None,
            }
        })
        .collect();
        messages.push(MessageItem {
            id: Some("$demo-attachments-design".into()),
            sender: "Alex Rivera".into(),
            sender_id: "@alex:example.org".into(),
            time: "09:47".into(),
            body: "Files for the next review. Inspect this message to see every attachment.".into(),
            metadata: MessageMetadata {
                edited: true,
                event_type: "m.room.message".into(),
                message_type: Some("dm.filament.gallery".into()),
                ..Default::default()
            },
            gallery,
            reactions: vec![("👍".into(), 1)],
            reaction_details: vec![ReactionItem {
                emoji: "👍".into(),
                count: 1,
                own: false,
                users: vec![MemberItem {
                    user_id: "@maya:example.org".into(),
                    display_name: "Maya Chen".into(),
                    avatar_url: None,
                }],
            }],
            ..Default::default()
        });
    }
    messages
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

#[cfg(test)]
mod avatar_tests {
    #[test]
    fn offline_space_avatar_matches_real_circular_thumbnail_geometry() {
        let image = image::load_from_memory(&super::space_avatar()).unwrap().to_rgba8();
        assert_eq!(image.dimensions(), (64, 64));
        for (x, y) in [(0, 0), (63, 0), (0, 63), (63, 63)] {
            assert_eq!(image.get_pixel(x, y).0[3], 0);
        }
        assert_eq!(image.get_pixel(32, 32).0[3], 255);
        assert_ne!(image.get_pixel(32, 10), image.get_pixel(32, 55));
    }
}
