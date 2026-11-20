//! Unread navigation follows the full sidebar tree, independent of what is currently visible.
use std::collections::{HashMap, HashSet};

use super::model::{RoomItem, RoomKind};
use super::sidebar::{self, SidebarTarget};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Direction {
    Next,
    Previous,
}

/// Find another joined unread room, wrapping once in the expanded, unfiltered sidebar order.
/// A room appearing in Favorites or multiple Spaces occupies only its first position. Spaces
/// and invitations can anchor navigation, but never become its destination. No state is changed.
pub(super) fn adjacent_unread(
    rooms: &[RoomItem],
    current: Option<&str>,
    direction: Direction,
) -> Option<String> {
    let mut by_id = HashMap::new();
    for room in rooms {
        by_id.entry(room.id.as_str()).or_insert(room);
    }
    let mut seen = HashSet::new();
    let order: Vec<_> = sidebar::rows(rooms, &HashSet::new(), "")
        .into_iter()
        .filter_map(|row| {
            match row.target {
                SidebarTarget::Room(id) | SidebarTarget::Space(id) => Some(id),
                SidebarTarget::Group(_) => None,
            }
        })
        .filter(|id| seen.insert(id.clone()))
        .collect();
    if order.is_empty() {
        return None;
    }
    let anchor = current.and_then(|current| order.iter().position(|id| id == current));
    let mut index = anchor.unwrap_or(match direction {
        Direction::Next => order.len() - 1,
        Direction::Previous => 0,
    });
    let steps = if anchor.is_some() {
        order.len() - 1
    } else {
        order.len()
    };
    for _ in 0..steps {
        index = match direction {
            Direction::Next if index == order.len() - 1 => 0,
            Direction::Next => index + 1,
            Direction::Previous if index == 0 => order.len() - 1,
            Direction::Previous => index - 1,
        };
        let id = &order[index];
        if Some(id.as_str()) != current &&
            by_id.get(id.as_str()).is_some_and(|room| {
                matches!(room.kind, RoomKind::Direct | RoomKind::Room) && room.unread > 0
            })
        {
            return Some(id.clone());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn room(id: &str, name: &str, kind: RoomKind, unread: u64) -> RoomItem {
        RoomItem {
            id: id.into(),
            name: name.into(),
            kind,
            unread,
            ..Default::default()
        }
    }

    fn fixture() -> Vec<RoomItem> {
        let mut favorite = room("!favorite", "Favorite", RoomKind::Room, 2);
        favorite.favorite = true;
        let direct = room("!dm", "Direct", RoomKind::Direct, 1);
        let mut root = room("!space", "Workspace", RoomKind::Space, 100);
        root.space_children = vec![
            "!favorite".into(),
            "!zchild".into(),
            "!nested".into(),
            "!achild".into(),
        ];
        let mut nested = room("!nested", "Nested", RoomKind::Space, 100);
        nested.space_children = vec!["!deep".into(), "!favorite".into()];
        // Deliberately shuffled snapshot and non-alphabetical space order.
        vec![
            room("!invite", "Invitation", RoomKind::Invite, 100),
            room("!free", "Unassigned", RoomKind::Room, 1),
            room("!achild", "A child", RoomKind::Room, 1),
            nested,
            room("!read", "Already read", RoomKind::Room, 0),
            room("!deep", "Deep room", RoomKind::Room, 1),
            room("!zchild", "Z child", RoomKind::Room, 1),
            root,
            direct,
            favorite,
        ]
    }

    #[test]
    fn follows_full_sidebar_groups_and_matrix_child_order_with_a_single_wrap() {
        let rooms = fixture();
        let expected = ["!favorite", "!dm", "!zchild", "!deep", "!achild", "!free"];
        let mut current = None;
        let mut visited = Vec::new();
        for _ in 0..expected.len() {
            let next = adjacent_unread(&rooms, current.as_deref(), Direction::Next).unwrap();
            visited.push(next.clone());
            current = Some(next);
        }
        assert_eq!(visited, expected);
        assert_eq!(
            adjacent_unread(&rooms, current.as_deref(), Direction::Next).as_deref(),
            Some("!favorite")
        );
        assert_eq!(
            adjacent_unread(&rooms, Some("!favorite"), Direction::Previous).as_deref(),
            Some("!free")
        );
        assert_eq!(
            adjacent_unread(&rooms, Some("!achild"), Direction::Previous).as_deref(),
            Some("!deep")
        );
    }

    #[test]
    fn hidden_current_room_uses_its_full_tree_position_without_changing_the_snapshot() {
        let rooms = fixture();
        let before = rooms.clone();
        let collapsed = ["spaces".into(), "!space".into(), "rooms".into()].into_iter().collect();
        let visible = sidebar::rows(&rooms, &collapsed, "Direct");
        assert!(!visible.iter().any(|row| row.target == SidebarTarget::Room("!deep".into())));
        assert_eq!(
            adjacent_unread(&rooms, Some("!deep"), Direction::Next).as_deref(),
            Some("!achild")
        );
        assert_eq!(
            adjacent_unread(&rooms, Some("!deep"), Direction::Previous).as_deref(),
            Some("!zchild")
        );
        assert_eq!(rooms, before);
    }

    #[test]
    fn ignores_space_invite_and_read_counts_and_never_returns_the_current_room() {
        let mut rooms = vec![
            room("!only", "Only unread conversation", RoomKind::Direct, 3),
            room("!read", "Read conversation", RoomKind::Room, 0),
            room("!space", "Space", RoomKind::Space, u64::MAX),
            room("!invite", "Invitation", RoomKind::Invite, u64::MAX),
        ];
        for direction in [Direction::Next, Direction::Previous] {
            assert_eq!(adjacent_unread(&rooms, Some("!only"), direction), None);
            assert_eq!(adjacent_unread(&rooms, Some("!read"), direction).as_deref(), Some("!only"));
            assert_eq!(adjacent_unread(&[], None, direction), None);
        }
        rooms[0].unread = 0;
        assert_eq!(adjacent_unread(&rooms, None, Direction::Next), None);
        assert_eq!(adjacent_unread(&rooms, None, Direction::Previous), None);
    }

    #[test]
    fn a_missing_current_room_starts_at_the_directional_edge_and_non_message_rooms_can_anchor() {
        let rooms = fixture();
        for current in [None, Some("!removed")] {
            assert_eq!(
                adjacent_unread(&rooms, current, Direction::Next).as_deref(),
                Some("!favorite")
            );
            assert_eq!(
                adjacent_unread(&rooms, current, Direction::Previous).as_deref(),
                Some("!free")
            );
        }
        assert_eq!(
            adjacent_unread(&rooms, Some("!space"), Direction::Next).as_deref(),
            Some("!zchild")
        );
        assert_eq!(
            adjacent_unread(&rooms, Some("!space"), Direction::Previous).as_deref(),
            Some("!dm")
        );
        assert_eq!(
            adjacent_unread(&rooms, Some("!invite"), Direction::Next).as_deref(),
            Some("!favorite")
        );
    }

    #[test]
    fn duplicate_room_records_and_favorite_space_paths_are_deduplicated_like_the_sidebar() {
        let mut rooms = fixture();
        let mut duplicate = rooms.iter().find(|room| room.id == "!favorite").unwrap().clone();
        duplicate.unread = 0;
        rooms.push(duplicate);
        assert_eq!(
            adjacent_unread(&rooms, Some("!free"), Direction::Next).as_deref(),
            Some("!favorite")
        );
        assert_eq!(
            adjacent_unread(&rooms, Some("!favorite"), Direction::Next).as_deref(),
            Some("!dm")
        );
        assert_eq!(
            adjacent_unread(&rooms, Some("!zchild"), Direction::Previous).as_deref(),
            Some("!dm")
        );
    }

    #[test]
    fn cyclic_space_graphs_still_expose_each_joined_unread_room_once() {
        let mut first = room("!one", "First space", RoomKind::Space, 1);
        let mut second = room("!two", "Second space", RoomKind::Space, 1);
        first.space_children = vec!["!two".into(), "!child".into()];
        second.space_children = vec!["!one".into(), "!other".into()];
        let rooms = vec![
            first,
            second,
            room("!child", "Child", RoomKind::Room, 1),
            room("!other", "Other", RoomKind::Direct, 1),
        ];
        let next = adjacent_unread(&rooms, None, Direction::Next).unwrap();
        let after = adjacent_unread(&rooms, Some(&next), Direction::Next).unwrap();
        assert_ne!(next, after);
        assert_eq!(adjacent_unread(&rooms, Some(&after), Direction::Next), Some(next));
    }
}
