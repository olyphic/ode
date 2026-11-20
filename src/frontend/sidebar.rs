//! Deterministic sidebar rows, independent of native selection and focus handling.
use std::collections::{HashMap, HashSet};

use super::model::{RoomItem, RoomKind};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum SidebarTarget {
    Group(String),
    Space(String),
    Room(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct SidebarRow {
    pub label: String,
    pub target: SidebarTarget,
    pub depth: usize,
}

fn matches(room: &RoomItem, query: &str) -> bool {
    room.name.to_lowercase().contains(query) || room.id.to_lowercase().contains(query)
}

fn ordered<'a>(rooms: impl IntoIterator<Item = &'a RoomItem>) -> Vec<&'a RoomItem> {
    let mut rooms: Vec<_> = rooms.into_iter().collect();
    rooms.sort_by_cached_key(|room| (room.name.to_lowercase(), room.id.clone()));
    rooms
}

fn header(id: &str, label: &str, depth: usize, open: bool, space: bool) -> SidebarRow {
    SidebarRow {
        label: format!("{} {label}", if open { "−" } else { "+" }),
        target: if space {
            SidebarTarget::Space(id.into())
        } else {
            SidebarTarget::Group(id.into())
        },
        depth,
    }
}

fn room_row(room: &RoomItem, depth: usize) -> SidebarRow {
    SidebarRow {
        label: room.name.clone(),
        target: SidebarTarget::Room(room.id.clone()),
        depth,
    }
}

fn flat_group(
    rows: &mut Vec<SidebarRow>,
    rooms: Vec<&RoomItem>,
    collapsed: &HashSet<String>,
    searching: bool,
    id: &str,
    label: &str,
) {
    if rooms.is_empty() {
        return;
    }
    let open = searching || !collapsed.contains(id);
    rows.push(header(id, label, 0, open, false));
    if open {
        rows.extend(rooms.into_iter().map(|room| room_row(room, 1)));
    }
}

struct Spaces<'a> {
    by_id: &'a HashMap<&'a str, &'a RoomItem>,
    collapsed: &'a HashSet<String>,
    visible: &'a HashSet<String>,
    searching: bool,
}

impl Spaces<'_> {
    fn children(&self, room: &RoomItem) -> Vec<&RoomItem> {
        let mut seen = HashSet::new();
        room.space_children
            .iter()
            .filter_map(|id| self.by_id.get(id.as_str()).copied())
            .filter(|child| child.kind != RoomKind::Invite && seen.insert(child.id.as_str()))
            .collect()
    }

    fn render(
        &self,
        room: &RoomItem,
        depth: usize,
        path: &mut HashSet<String>,
        rows: &mut Vec<SidebarRow>,
    ) {
        if !path.insert(room.id.clone()) || (self.searching && !self.visible.contains(&room.id)) {
            return;
        }
        let open = self.searching || !self.collapsed.contains(&room.id);
        rows.push(header(&room.id, &room.name, depth, open, true));
        if open {
            for child in self.children(room) {
                if self.searching && !self.visible.contains(&child.id) {
                    continue;
                }
                if child.kind == RoomKind::Space {
                    self.render(child, depth + 1, path, rows);
                } else {
                    rows.push(room_row(child, depth + 1));
                }
            }
        }
        path.remove(&room.id);
    }
}

/// Group IDs are `favorites`, `direct`, `spaces`, `rooms`, and `invites`.
/// Space collapse keys are their Matrix room IDs. Search expands matching ancestry temporarily.
/// A favorite may also appear inside each of its Spaces; other assigned rooms stay in Spaces.
pub(super) fn rows(
    rooms: &[RoomItem],
    collapsed: &HashSet<String>,
    query: &str,
) -> Vec<SidebarRow> {
    let mut by_id = HashMap::new();
    for room in rooms {
        by_id.entry(room.id.as_str()).or_insert(room);
    }
    let all = ordered(by_id.values().copied());
    let spaces: Vec<_> = all.iter().copied().filter(|room| room.kind == RoomKind::Space).collect();
    let query = query.trim().to_lowercase();
    let searching = !query.is_empty();
    let mut assigned = HashSet::new();
    let mut parented_spaces = HashSet::new();
    for space in &spaces {
        for id in &space.space_children {
            if let Some(child) = by_id.get(id.as_str()) {
                if child.kind == RoomKind::Space {
                    parented_spaces.insert(id.as_str());
                } else if child.kind != RoomKind::Invite {
                    assigned.insert(id.as_str());
                }
            }
        }
    }
    let mut visible: HashSet<String> = all
        .iter()
        .filter(|room| matches(room, &query))
        .map(|room| room.id.clone())
        .collect();
    if searching {
        // Matching a Space name reveals that Space's joined descendants, including nested Spaces.
        let mut pending: Vec<_> = spaces
            .iter()
            .filter(|room| matches(room, &query))
            .map(|room| room.id.as_str())
            .collect();
        let mut expanded = HashSet::new();
        while let Some(id) = pending.pop() {
            if !expanded.insert(id) {
                continue;
            }
            if let Some(room) = by_id.get(id) {
                for child in &room.space_children {
                    if let Some(child) = by_id.get(child.as_str()) {
                        if child.kind == RoomKind::Invite {
                            continue;
                        }
                        visible.insert(child.id.clone());
                        if child.kind == RoomKind::Space {
                            pending.push(child.id.as_str());
                        }
                    }
                }
            }
        }
        // Fixed-point propagation also handles a matching descendant inside a cyclic Space graph.
        loop {
            let ancestors: Vec<_> = spaces
                .iter()
                .filter(|space| {
                    !visible.contains(&space.id) &&
                        space.space_children.iter().any(|child| visible.contains(child))
                })
                .map(|space| space.id.clone())
                .collect();
            if ancestors.is_empty() {
                break;
            }
            visible.extend(ancestors);
        }
    }
    let mut result = Vec::new();
    let joined = |room: &&RoomItem| matches!(room.kind, RoomKind::Direct | RoomKind::Room);
    flat_group(
        &mut result,
        all.iter()
            .copied()
            .filter(joined)
            .filter(|room| room.favorite && matches(room, &query))
            .collect(),
        collapsed,
        searching,
        "favorites",
        "Favorites",
    );
    flat_group(
        &mut result,
        all.iter()
            .copied()
            .filter(|room| {
                room.kind == RoomKind::Direct &&
                    !room.favorite &&
                    !assigned.contains(room.id.as_str()) &&
                    matches(room, &query)
            })
            .collect(),
        collapsed,
        searching,
        "direct",
        "Direct messages",
    );

    // Cover each component once at the top level; recursion still retains multiple parent paths.
    let mut roots: Vec<_> = spaces
        .iter()
        .copied()
        .filter(|space| !parented_spaces.contains(space.id.as_str()))
        .collect();
    let mut covered = HashSet::new();
    for candidate in roots.clone().into_iter().chain(spaces.iter().copied()) {
        if covered.contains(candidate.id.as_str()) {
            continue;
        }
        if !roots.iter().any(|root| root.id == candidate.id) {
            roots.push(candidate);
        }
        let mut pending = vec![candidate];
        while let Some(space) = pending.pop() {
            if !covered.insert(space.id.as_str()) {
                continue;
            }
            pending.extend(
                space
                    .space_children
                    .iter()
                    .filter_map(|id| by_id.get(id.as_str()).copied())
                    .filter(|room| room.kind == RoomKind::Space),
            );
        }
    }
    roots = ordered(roots);
    roots.retain(|room| !searching || visible.contains(&room.id));
    if !roots.is_empty() {
        let open = searching || !collapsed.contains("spaces");
        result.push(header("spaces", "Spaces", 0, open, false));
        if open {
            let renderer = Spaces {
                by_id: &by_id,
                collapsed,
                visible: &visible,
                searching,
            };
            for space in roots {
                renderer.render(space, 1, &mut HashSet::new(), &mut result);
            }
        }
    }
    flat_group(
        &mut result,
        all.iter()
            .copied()
            .filter(|room| {
                room.kind == RoomKind::Room &&
                    !room.favorite &&
                    !assigned.contains(room.id.as_str()) &&
                    matches(room, &query)
            })
            .collect(),
        collapsed,
        searching,
        "rooms",
        "Rooms",
    );
    flat_group(
        &mut result,
        all.iter()
            .copied()
            .filter(|room| room.kind == RoomKind::Invite && matches(room, &query))
            .collect(),
        collapsed,
        searching,
        "invites",
        "Invites",
    );
    result
}

/// A stable occurrence in the tree, including its group and Space ancestry.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct RevealPath {
    pub ancestors: Vec<String>,
    pub path: Vec<SidebarTarget>,
}

fn advance_path(path: &mut Vec<(usize, SidebarTarget)>, row: &SidebarRow) {
    while path.last().is_some_and(|(depth, _)| *depth >= row.depth) {
        path.pop();
    }
    path.push((row.depth, row.target.clone()));
}

fn reveal_from_path(path: &[(usize, SidebarTarget)]) -> RevealPath {
    RevealPath {
        ancestors: path
            .iter()
            .take(path.len().saturating_sub(1))
            .filter_map(|(_, target)| {
                match target {
                    SidebarTarget::Group(id) | SidebarTarget::Space(id) => Some(id.clone()),
                    SidebarTarget::Room(_) => None,
                }
            })
            .collect(),
        path: path.iter().map(|(_, target)| target.clone()).collect(),
    }
}

/// Capture the exact currently selected occurrence, including folder selections, before a rebuild.
pub(super) fn row_path(rows: &[SidebarRow], index: usize) -> Option<RevealPath> {
    let mut path = Vec::new();
    for row in rows.get(..=index)? {
        advance_path(&mut path, row);
    }
    Some(reveal_from_path(&path))
}

/// Stable row identities for a native list rebuild, retaining ancestry for duplicate room links.
pub(super) fn row_paths(rows: &[SidebarRow]) -> Vec<RevealPath> {
    let mut path = Vec::new();
    rows.iter()
        .map(|row| {
            advance_path(&mut path, row);
            reveal_from_path(&path)
        })
        .collect()
}

/// Prefer the first Space occurrence over a Favorite/direct duplicate. Otherwise use the first
/// canonical occurrence. Expanded rows already define ordering and guard cyclic Space graphs.
pub(super) fn reveal_path(rooms: &[RoomItem], room: &str) -> Option<RevealPath> {
    let mut path = Vec::new();
    let mut fallback = None;
    for row in rows(rooms, &HashSet::new(), "") {
        advance_path(&mut path, &row);
        if !matches!(&row.target, SidebarTarget::Room(id) if id == room) {
            continue;
        }
        let reveal = reveal_from_path(&path);
        if reveal.path.iter().any(|target| matches!(target, SidebarTarget::Space(_))) {
            return Some(reveal);
        }
        fallback.get_or_insert(reveal);
    }
    fallback
}

/// Locate the chosen occurrence after expansion/filter changes. A different Favorite or Space
/// occurrence is intentionally not a match; callers can retain this path across snapshots.
pub(super) fn reveal_index(rows: &[SidebarRow], reveal: &RevealPath) -> Option<usize> {
    let mut path = Vec::new();
    for (index, row) in rows.iter().enumerate() {
        advance_path(&mut path, row);
        if path.len() == reveal.path.len() &&
            path.iter().map(|(_, target)| target).eq(reveal.path.iter())
        {
            return Some(index);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    fn room(id: &str, name: &str, kind: RoomKind, children: &[&str]) -> RoomItem {
        RoomItem {
            id: id.into(),
            name: name.into(),
            kind,
            space_children: children.iter().map(|id| (*id).into()).collect(),
            ..RoomItem::default()
        }
    }
    fn ids(rows: &[SidebarRow]) -> Vec<&str> {
        rows.iter()
            .filter_map(|row| {
                match &row.target {
                    SidebarTarget::Room(id) => Some(id.as_str()),
                    _ => None,
                }
            })
            .collect()
    }

    #[test]
    fn reveal_prefers_nested_space_context_and_expands_only_its_ancestors() {
        let mut favorite = room("chat", "Pinned chat", RoomKind::Room, &[]);
        favorite.favorite = true;
        let rooms = vec![
            favorite,
            room("root", "Workspace", RoomKind::Space, &["nested"]),
            room("nested", "Team", RoomKind::Space, &["chat"]),
            room("other", "Other space", RoomKind::Space, &["other-chat"]),
            room("other-chat", "Other chat", RoomKind::Room, &[]),
        ];
        let reveal = reveal_path(&rooms, "chat").unwrap();
        assert_eq!(reveal.ancestors, ["spaces", "root", "nested"]);
        assert_eq!(reveal.path, [
            SidebarTarget::Group("spaces".into()),
            SidebarTarget::Space("root".into()),
            SidebarTarget::Space("nested".into()),
            SidebarTarget::Room("chat".into()),
        ]);
        let mut collapsed: HashSet<String> = ["favorites", "spaces", "root", "nested", "other"]
            .into_iter()
            .map(str::to_owned)
            .collect();
        let hidden = rows(&rooms, &collapsed, "");
        assert!(reveal_index(&hidden, &reveal).is_none());
        for ancestor in &reveal.ancestors {
            collapsed.remove(ancestor);
        }
        let visible = rows(&rooms, &collapsed, "");
        let index = reveal_index(&visible, &reveal).unwrap();
        assert_eq!(visible[index].target, SidebarTarget::Room("chat".into()));
        assert_eq!(row_path(&visible, index), Some(reveal));
        assert!(collapsed.contains("favorites") && collapsed.contains("other"));
    }

    #[test]
    fn exact_space_occurrence_survives_reordering_and_never_falls_back_to_favorites() {
        let mut favorite = room("chat", "Pinned chat", RoomKind::Direct, &[]);
        favorite.favorite = true;
        let mut rooms = vec![
            room("b", "Beta", RoomKind::Space, &["chat"]),
            favorite,
            room("a", "Alpha", RoomKind::Space, &["chat"]),
        ];
        let reveal = reveal_path(&rooms, "chat").unwrap();
        assert_eq!(reveal.ancestors, ["spaces", "a"]);
        let expanded = rows(&rooms, &HashSet::new(), "");
        let first_favorite = expanded
            .iter()
            .position(|row| row.target == SidebarTarget::Room("chat".into()))
            .unwrap();
        let chosen = reveal_index(&expanded, &reveal).unwrap();
        assert_ne!(chosen, first_favorite);
        rooms[2].name = "Zeta".into();
        let reordered = rows(&rooms, &HashSet::new(), "");
        let new_index = reveal_index(&reordered, &reveal).unwrap();
        assert_ne!(chosen, new_index);
        assert_eq!(row_path(&reordered, new_index), Some(reveal.clone()));
        let collapsed = rows(&rooms, &HashSet::from(["a".into()]), "");
        assert!(ids(&collapsed).contains(&"chat"), "other occurrences stay visible");
        assert!(
            reveal_index(&collapsed, &reveal).is_none(),
            "another occurrence must not steal the anchor"
        );
    }

    #[test]
    fn unassigned_rooms_reveal_their_canonical_group_and_missing_targets_are_absent() {
        let mut favorite = room("favorite", "Pinned", RoomKind::Room, &[]);
        favorite.favorite = true;
        let rooms = vec![
            favorite,
            room("dm", "Direct", RoomKind::Direct, &[]),
            room("plain", "Plain", RoomKind::Room, &[]),
            room("invite", "Invitation", RoomKind::Invite, &[]),
        ];
        for (id, group) in [
            ("favorite", "favorites"),
            ("dm", "direct"),
            ("plain", "rooms"),
            ("invite", "invites"),
        ] {
            let reveal = reveal_path(&rooms, id).unwrap();
            assert_eq!(reveal.ancestors, [group]);
            assert_eq!(reveal.path, [
                SidebarTarget::Group(group.into()),
                SidebarTarget::Room(id.into())
            ]);
            assert!(reveal_index(&rows(&rooms, &HashSet::new(), ""), &reveal).is_some());
        }
        assert!(reveal_path(&rooms, "missing").is_none());
        assert!(reveal_path(&[], "plain").is_none());
    }

    #[test]
    fn reveal_and_occurrence_lookup_are_cycle_safe_and_ignore_search_hidden_paths() {
        let rooms = vec![
            room("a", "Alpha", RoomKind::Space, &["b", "chat"]),
            room("b", "Beta", RoomKind::Space, &["a", "chat"]),
            room("chat", "Conversation", RoomKind::Room, &[]),
        ];
        let reveal = reveal_path(&rooms, "chat").unwrap();
        assert_eq!(reveal.ancestors, ["spaces", "a", "b"]);
        assert!(reveal_index(&rows(&rooms, &HashSet::new(), ""), &reveal).is_some());
        assert!(
            reveal_index(&rows(&rooms, &HashSet::new(), "no matching room"), &reveal).is_none()
        );
    }

    #[test]
    fn selected_folder_and_room_paths_can_be_captured_before_snapshot_updates() {
        let rooms = vec![
            room("space", "Work", RoomKind::Space, &["chat"]),
            room("chat", "Chat", RoomKind::Room, &[]),
        ];
        let expanded = rows(&rooms, &HashSet::new(), "");
        for index in 0..expanded.len() {
            let captured = row_path(&expanded, index).unwrap();
            assert_eq!(reveal_index(&expanded, &captured), Some(index));
            assert_eq!(captured.path.last(), Some(&expanded[index].target));
        }
        let space_index = expanded
            .iter()
            .position(|row| row.target == SidebarTarget::Space("space".into()))
            .unwrap();
        let folder = row_path(&expanded, space_index).unwrap();
        assert_eq!(folder.ancestors, ["spaces"]);
        let collapsed = rows(&rooms, &HashSet::from(["space".into()]), "");
        assert_eq!(reveal_index(&collapsed, &folder), Some(space_index));
        assert!(row_path(&expanded, expanded.len()).is_none());
        assert!(row_path(&[], 0).is_none());
    }

    #[test]
    fn groups_are_stable_and_favorites_keep_their_space_context() {
        let mut favorite = room("favorite", "Pinned", RoomKind::Room, &[]);
        favorite.favorite = true;
        let rooms = vec![
            room("loose", "Zebra", RoomKind::Room, &[]),
            favorite,
            room("space", "Work", RoomKind::Space, &["child", "favorite", "child"]),
            room("child", "Alpha", RoomKind::Room, &[]),
            room("dm", "Alice", RoomKind::Direct, &[]),
            room("invite", "Invite", RoomKind::Invite, &[]),
        ];
        let rows = rows(&rooms, &HashSet::new(), "");
        assert_eq!(ids(&rows), ["favorite", "dm", "child", "favorite", "loose", "invite"]);
        assert_eq!(
            rows.iter()
                .filter_map(|row| {
                    match &row.target {
                        SidebarTarget::Group(id) => Some(id.as_str()),
                        _ => None,
                    }
                })
                .collect::<Vec<_>>(),
            ["favorites", "direct", "spaces", "rooms", "invites"]
        );
        assert_eq!(
            rows.iter()
                .find(|row| row.target == SidebarTarget::Room("child".into()))
                .unwrap()
                .depth,
            2
        );
    }

    #[test]
    fn multiple_parents_keep_room_context_without_a_flat_duplicate() {
        let rooms = vec![
            room("a", "A", RoomKind::Space, &["child"]),
            room("b", "B", RoomKind::Space, &["child"]),
            room("child", "Chat", RoomKind::Room, &[]),
        ];
        let result = rows(&rooms, &HashSet::new(), "");
        assert_eq!(ids(&result), ["child", "child"]);
        assert!(!result.iter().any(|row| row.target == SidebarTarget::Group("rooms".into())));
    }

    #[test]
    fn cycles_and_orphan_components_are_visible_and_finite() {
        let rooms = vec![
            room("a", "A", RoomKind::Space, &["b", "a"]),
            room("b", "B", RoomKind::Space, &["a", "child"]),
            room("child", "Chat", RoomKind::Room, &[]),
            room("empty", "Empty", RoomKind::Space, &["not-joined"]),
        ];
        let result = rows(&rooms, &HashSet::new(), "");
        assert_eq!(ids(&result), ["child"]);
        assert_eq!(
            result
                .iter()
                .filter(|row| matches!(row.target, SidebarTarget::Space(_)))
                .count(),
            3
        );
        assert!(result.len() < 10);
    }

    #[test]
    fn search_opens_collapsed_ancestors_without_mutating_collapse_state() {
        let rooms = vec![
            room("a", "Work", RoomKind::Space, &["b"]),
            room("b", "Engineering", RoomKind::Space, &["chat", "other"]),
            room("chat", "Rust help", RoomKind::Room, &[]),
            room("other", "Random", RoomKind::Room, &[]),
        ];
        let collapsed = HashSet::from(["spaces".into(), "a".into(), "b".into()]);
        assert!(ids(&rows(&rooms, &collapsed, "")).is_empty());
        let result = rows(&rooms, &collapsed, "RUST");
        assert_eq!(ids(&result), ["chat"]);
        assert_eq!(
            result
                .iter()
                .filter(|row| matches!(row.target, SidebarTarget::Space(_)))
                .count(),
            2
        );
        assert_eq!(collapsed.len(), 3);
        assert_eq!(ids(&rows(&rooms, &collapsed, "Engineering")), ["chat", "other"]);
    }

    #[test]
    fn collapse_does_not_turn_hidden_children_into_ungrouped_orphans() {
        let rooms = vec![
            room("a", "Work", RoomKind::Space, &["dm", "chat"]),
            room("chat", "Chat", RoomKind::Room, &[]),
            room("dm", "Direct", RoomKind::Direct, &[]),
        ];
        let result = rows(&rooms, &HashSet::from(["a".into()]), "");
        assert!(ids(&result).is_empty());
        assert!(result.iter().any(|row| {
            row.target == SidebarTarget::Space("a".into()) && row.label.starts_with('+')
        }));
    }
    #[test]
    fn matrix_child_order_is_preserved_while_repeated_links_are_deduplicated() {
        let rooms = vec![
            room("space", "Work", RoomKind::Space, &["z", "a", "z"]),
            room("a", "Alpha", RoomKind::Room, &[]),
            room("z", "Zebra", RoomKind::Room, &[]),
        ];
        assert_eq!(ids(&rows(&rooms, &HashSet::new(), "")), ["z", "a"]);
    }
}
