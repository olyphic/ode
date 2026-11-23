//! Deterministic sidebar rows, independent of native selection and focus handling.
use std::collections::{HashMap, HashSet};

use super::model::{RoomItem, RoomKind};

/// The rail selects a navigation scope; room membership comes only from Matrix data.
#[derive(Clone, Debug, Default, PartialEq, Eq, Hash)]
pub(super) enum Scope {
    #[default]
    Home,
    Direct,
    Space(String),
}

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

fn joined(room: &RoomItem) -> bool {
    matches!(room.kind, RoomKind::Direct | RoomKind::Room)
}

fn room_index(rooms: &[RoomItem]) -> HashMap<&str, &RoomItem> {
    let mut index = HashMap::new();
    for room in rooms {
        index.entry(room.id.as_str()).or_insert(room);
    }
    index
}

/// Include only explicitly linked joined descendants, traversing Spaces rather than people.
fn descendants<'a>(index: &HashMap<&'a str, &'a RoomItem>, root: &str) -> HashSet<String> {
    descendants_before(index, root, None)
}

fn descendants_before<'a>(
    index: &HashMap<&'a str, &'a RoomItem>,
    root: &str,
    boundary: Option<&str>,
) -> HashSet<String> {
    let mut included = HashSet::new();
    let mut pending = vec![root.to_owned()];
    while let Some(id) = pending.pop() {
        if boundary == Some(id.as_str()) {
            continue;
        }
        let Some(room) = index.get(id.as_str()).copied() else {
            continue;
        };
        if room.kind == RoomKind::Invite || !included.insert(room.id.clone()) {
            continue;
        }
        if room.kind == RoomKind::Space {
            pending.extend(room.space_children.iter().cloned());
        }
    }
    included
}

pub(super) fn scope_contains(rooms: &[RoomItem], scope: &Scope, room: &str) -> bool {
    let index = room_index(rooms);
    let Some(room) = index.get(room).copied() else {
        return false;
    };
    match scope {
        Scope::Home => room.kind != RoomKind::Space,
        Scope::Direct => room.kind == RoomKind::Direct,
        Scope::Space(root) => {
            joined(room)
                && index.get(root.as_str()).is_some_and(|root| root.kind == RoomKind::Space)
                && descendants(&index, root).contains(&room.id)
        },
    }
}

/// Every known Space has one deterministic picker/rail entry, including nested/cyclic Spaces.
pub(super) fn space_ids(rooms: &[RoomItem]) -> Vec<String> {
    let mut seen = HashSet::new();
    ordered(rooms.iter().filter(|room| room.kind == RoomKind::Space))
        .into_iter()
        .filter(|room| seen.insert(room.id.clone()))
        .map(|room| room.id.clone())
        .collect()
}

/// Prefer a containing unparented Space; name/ID order breaks ties and covers cyclic components.
pub(super) fn containing_space(rooms: &[RoomItem], room: &str) -> Option<String> {
    let index = room_index(rooms);
    if !index.get(room).is_some_and(|room| joined(room)) {
        return None;
    }
    let spaces = space_ids(rooms);
    let parented: HashSet<_> = spaces
        .iter()
        .filter_map(|id| index.get(id.as_str()))
        .flat_map(|space| space.space_children.iter())
        .filter(|child| {
            index
                .get(child.as_str())
                .is_some_and(|child| child.kind == RoomKind::Space)
        })
        .collect();
    spaces
        .iter()
        .filter(|id| !parented.contains(id))
        .chain(spaces.iter().filter(|id| parented.contains(id)))
        .find(|id| descendants(&index, id).contains(room))
        .cloned()
}

/// Render the compact selected scope without changing the legacy all-rooms tree helper.
/// Home deduplicates Favorites -> Unread -> Recent and preserves actionable Invitations.
/// Search always reaches all joined rooms and matching Invitations.
/// A Space favorite can still occur in nested trees where its membership has useful context.
pub(super) fn scoped_rows(
    rooms: &[RoomItem],
    collapsed: &HashSet<String>,
    query: &str,
    scope: &Scope,
    recent: &[String],
) -> Vec<SidebarRow> {
    let index = room_index(rooms);
    let all = ordered(index.values().copied());
    let query = query.trim().to_lowercase();
    let searching = !query.is_empty();
    let invites = all
        .iter()
        .copied()
        .filter(|room| room.kind == RoomKind::Invite && matches(room, &query))
        .collect();
    let mut result = Vec::new();
    match scope {
        Scope::Home if searching => {
            flat_group(
                &mut result,
                all.into_iter()
                    .filter(|room| joined(room) && matches(room, &query))
                    .collect(),
                collapsed,
                true,
                "rooms",
                "Rooms",
            );
        },
        Scope::Home => {
            let favorites = all
                .iter()
                .copied()
                .filter(|room| joined(room) && room.favorite)
                .collect::<Vec<_>>();
            let unread = all
                .iter()
                .copied()
                .filter(|room| joined(room) && !room.favorite && room.unread > 0)
                .collect::<Vec<_>>();
            let mut shown: HashSet<_> =
                favorites.iter().chain(&unread).map(|room| room.id.as_str()).collect();
            let recent = recent
                .iter()
                .filter_map(|id| index.get(id.as_str()).copied())
                .filter(|room| joined(room) && shown.insert(room.id.as_str()))
                .take(10)
                .collect();
            flat_group(&mut result, favorites, collapsed, false, "favorites", "Favorites");
            flat_group(&mut result, unread, collapsed, false, "unread", "Unread");
            flat_group(&mut result, recent, collapsed, false, "recent", "Recent");
        },
        Scope::Direct => {
            flat_group(
                &mut result,
                all.into_iter()
                    .filter(|room| room.kind == RoomKind::Direct && matches(room, &query))
                    .collect(),
                collapsed,
                searching,
                "direct",
                "Direct messages",
            );
        },
        Scope::Space(root) => {
            let Some(root) = index
                .get(root.as_str())
                .copied()
                .filter(|room| room.kind == RoomKind::Space)
            else {
                return result;
            };
            let included = descendants(&index, &root.id);
            let mut visible = included
                .iter()
                .filter(|id| index.get(id.as_str()).is_some_and(|room| matches(room, &query)))
                .cloned()
                .collect::<HashSet<_>>();
            if searching {
                // Matching a nested Space reveals its descendants; matching a room reveals
                // just that room's in-scope ancestry. No outside parent links are imported.
                for space in all.iter().filter(|space| {
                    space.kind == RoomKind::Space
                        && included.contains(&space.id)
                        && matches(space, &query)
                }) {
                    // A back edge to the selected Space must not make a matching
                    // nested Space reveal unrelated siblings of that nested branch.
                    let boundary = (space.id != root.id).then_some(root.id.as_str());
                    visible.extend(descendants_before(&index, &space.id, boundary));
                }
                loop {
                    let parents = all
                        .iter()
                        .filter(|space| {
                            space.kind == RoomKind::Space
                                && included.contains(&space.id)
                                && !visible.contains(&space.id)
                                && space.space_children.iter().any(|child| visible.contains(child))
                        })
                        .map(|space| space.id.clone())
                        .collect::<Vec<_>>();
                    if parents.is_empty() {
                        break;
                    }
                    visible.extend(parents);
                }
            }
            let favorites = all
                .iter()
                .copied()
                .filter(|room| {
                    joined(room)
                        && room.favorite
                        && included.contains(&room.id)
                        && (!searching || visible.contains(&room.id))
                })
                .collect();
            flat_group(&mut result, favorites, collapsed, searching, "favorites", "Favorites");
            let renderer = Spaces {
                by_id: &index,
                collapsed,
                visible: &visible,
                searching,
            };
            let children = renderer.children(root);
            flat_group(
                &mut result,
                children
                    .iter()
                    .copied()
                    .filter(|room| {
                        joined(room) && !room.favorite && (!searching || visible.contains(&room.id))
                    })
                    .collect(),
                collapsed,
                searching,
                "rooms",
                "Rooms",
            );
            for child in children.into_iter().filter(|child| child.kind == RoomKind::Space) {
                renderer.render(child, 0, &mut HashSet::from([root.id.clone()]), &mut result);
            }
        },
    }
    if matches!(scope, Scope::Home) {
        flat_group(&mut result, invites, collapsed, searching, "invites", "Invites");
    }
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

#[cfg(test)]
mod scope_tests {
    use super::*;

    fn room(id: &str, name: &str, kind: RoomKind, children: &[&str]) -> RoomItem {
        RoomItem {
            id: id.into(),
            name: name.into(),
            kind,
            space_children: children.iter().map(|id| (*id).into()).collect(),
            ..Default::default()
        }
    }
    fn ids(rows: &[SidebarRow]) -> Vec<&str> {
        rows.iter()
            .filter_map(|row| {
                if let SidebarTarget::Room(id) = &row.target {
                    Some(id.as_str())
                } else {
                    None
                }
            })
            .collect()
    }
    fn groups(rows: &[SidebarRow]) -> Vec<&str> {
        rows.iter()
            .filter_map(|row| {
                if let SidebarTarget::Group(id) = &row.target {
                    Some(id.as_str())
                } else {
                    None
                }
            })
            .collect()
    }
    fn graph() -> Vec<RoomItem> {
        vec![
            room(
                "root",
                "Work",
                RoomKind::Space,
                &["direct", "nested", "invite", "outside-missing", "favorite"],
            ),
            room("nested", "Engineering", RoomKind::Space, &["root", "deep", "direct"]),
            room("direct", "Team", RoomKind::Room, &[]),
            room("deep", "Rust help", RoomKind::Room, &[]),
            room("dm", "Alice", RoomKind::Direct, &[]),
            room("outside", "Outside", RoomKind::Room, &[]),
            room("invite", "Invitation", RoomKind::Invite, &[]),
            room("favorite", "Pinned", RoomKind::Room, &[]),
        ]
    }

    #[test]
    fn scope_membership_uses_only_explicit_joined_space_edges_and_is_cycle_safe() {
        let rooms = graph();
        for id in ["direct", "deep", "favorite"] {
            assert!(scope_contains(&rooms, &Scope::Space("root".into()), id));
        }
        for id in ["dm", "outside", "invite", "root", "nested", "missing"] {
            assert!(!scope_contains(&rooms, &Scope::Space("root".into()), id));
        }
        assert!(scope_contains(&rooms, &Scope::Home, "dm"));
        assert!(scope_contains(&rooms, &Scope::Home, "invite"));
        assert!(!scope_contains(&rooms, &Scope::Home, "root"));
        assert!(scope_contains(&rooms, &Scope::Direct, "dm"));
        assert!(!scope_contains(&rooms, &Scope::Direct, "direct"));
        assert!(!scope_contains(&rooms, &Scope::Space("direct".into()), "direct"));
    }

    #[test]
    fn home_prioritizes_and_deduplicates_favorites_unread_and_bounded_recent_order() {
        let mut favorite = room("favorite", "Pinned", RoomKind::Room, &[]);
        favorite.favorite = true;
        favorite.unread = 5;
        let mut unread = room("unread", "Unread", RoomKind::Direct, &[]);
        unread.unread = 2;
        let mut rooms = vec![
            favorite,
            unread,
            room("space", "Space", RoomKind::Space, &[]),
            room("invite", "Invite", RoomKind::Invite, &[]),
        ];
        rooms.extend(
            (0..15).map(|index| {
                room(&format!("r{index}"), &format!("Room{index}"), RoomKind::Room, &[])
            }),
        );
        let recent = [
            "favorite", "unread", "space", "invite", "missing", "r9", "r9", "r1", "r2", "r3", "r4",
            "r5", "r6", "r7", "r8", "r10", "r11",
        ]
        .map(str::to_owned);
        let result = scoped_rows(&rooms, &HashSet::new(), "", &Scope::Home, &recent);
        assert_eq!(groups(&result), ["favorites", "unread", "recent", "invites"]);
        assert_eq!(
            ids(&result),
            [
                "favorite", "unread", "r9", "r1", "r2", "r3", "r4", "r5", "r6", "r7", "r8",
                "r10", "invite"
            ]
        );
        let collapsed =
            scoped_rows(&rooms, &HashSet::from(["recent".into()]), "", &Scope::Home, &recent);
        assert_eq!(ids(&collapsed), ["favorite", "unread", "invite"]);
    }

    #[test]
    fn home_search_reaches_all_joined_rooms_without_recent_history_or_space_tree() {
        let rooms = graph();
        let collapsed = HashSet::from(["rooms".into(), "root".into(), "nested".into()]);
        let result = scoped_rows(&rooms, &collapsed, "RUST", &Scope::Home, &[]);
        assert_eq!(groups(&result), ["rooms"]);
        assert_eq!(ids(&result), ["deep"]);
        assert!(!result.iter().any(|row| matches!(row.target, SidebarTarget::Space(_))));
        assert_eq!(ids(&scoped_rows(&rooms, &collapsed, "alice", &Scope::Home, &[])), ["dm"]);
        let invitation = scoped_rows(&rooms, &collapsed, "invitation", &Scope::Home, &[]);
        assert_eq!(groups(&invitation), ["invites"]);
        assert_eq!(ids(&invitation), ["invite"]);
        assert_eq!(collapsed.len(), 3);
    }

    #[test]
    fn invitations_remain_actionable_only_in_home_and_open_during_search() {
        let mut rooms = graph();
        let invite = rooms.iter_mut().find(|room| room.id == "invite").unwrap();
        invite.favorite = true;
        invite.unread = 10;
        let collapsed = HashSet::from(["invites".into()]);
        let home = scoped_rows(&rooms, &collapsed, "", &Scope::Home, &["invite".into()]);
        assert_eq!(groups(&home), ["invites"]);
        assert!(ids(&home).is_empty());
        let search = scoped_rows(&rooms, &collapsed, "Invitation", &Scope::Home, &[]);
        assert_eq!(groups(&search), ["invites"]);
        assert_eq!(ids(&search), ["invite"]);
        assert!(scope_contains(&rooms, &Scope::Home, "invite"));
        for scope in [Scope::Direct, Scope::Space("root".into())] {
            assert!(!scope_contains(&rooms, &scope, "invite"));
            assert!(scoped_rows(&rooms, &collapsed, "Invitation", &scope, &[]).is_empty());
        }
    }

    #[test]
    fn direct_scope_does_not_infer_dms_from_shared_space_or_member_names() {
        let rooms = graph();
        assert_eq!(ids(&scoped_rows(&rooms, &HashSet::new(), "", &Scope::Direct, &[])), ["dm"]);
        assert!(scoped_rows(&rooms, &HashSet::new(), "Team", &Scope::Direct, &[]).is_empty());
    }

    #[test]
    fn space_scope_excludes_outside_rooms_and_deduplicates_root_favorites() {
        let mut rooms = graph();
        rooms.iter_mut().find(|room| room.id == "favorite").unwrap().favorite = true;
        rooms.iter_mut().find(|room| room.id == "outside").unwrap().favorite = true;
        let result = scoped_rows(
            &rooms,
            &HashSet::new(),
            "",
            &Scope::Space("root".into()),
            &["outside".into()],
        );
        assert_eq!(groups(&result), ["favorites", "rooms"]);
        assert_eq!(ids(&result), ["favorite", "direct", "deep", "direct"]);
        assert!(!result.iter().any(|row| row.target == SidebarTarget::Space("root".into())));
        assert_eq!(
            result
                .iter()
                .filter(|row| row.target == SidebarTarget::Space("nested".into()))
                .count(),
            1
        );
        assert!(scoped_rows(&rooms, &HashSet::new(), "", &Scope::Space("missing".into()), &[])
            .is_empty());
    }

    #[test]
    fn scoped_search_reveals_only_matching_descendant_ancestry_without_mutating_collapses() {
        let rooms = graph();
        let collapsed = HashSet::from(["nested".into(), "rooms".into()]);
        let scope = Scope::Space("root".into());
        let result = scoped_rows(&rooms, &collapsed, "Rust", &scope, &[]);
        assert_eq!(ids(&result), ["deep"]);
        assert_eq!(
            result
                .iter()
                .filter(|row| matches!(row.target, SidebarTarget::Space(_)))
                .count(),
            1
        );
        assert_eq!(
            ids(&scoped_rows(&rooms, &collapsed, "Engineering", &scope, &[])),
            ["direct", "deep", "direct"]
        );
        assert!(scoped_rows(&rooms, &collapsed, "Outside", &scope, &[]).is_empty());
        assert_eq!(collapsed.len(), 2);
    }

    #[test]
    fn every_space_is_named_once_and_container_prefers_roots_before_nested_names() {
        let rooms = vec![
            room("root", "Zulu Work", RoomKind::Space, &["nested"]),
            room("nested", "Alpha Team", RoomKind::Space, &["chat"]),
            room("other", "Other", RoomKind::Space, &[]),
            room("chat", "Chat", RoomKind::Room, &[]),
            room("nested", "Alpha Team", RoomKind::Space, &["chat"]),
        ];
        assert_eq!(space_ids(&rooms), ["nested", "other", "root"]);
        assert_eq!(containing_space(&rooms, "chat").as_deref(), Some("root"));
        assert!(containing_space(&rooms, "missing").is_none());
        let mut reversed = rooms.clone();
        reversed.reverse();
        assert_eq!(space_ids(&rooms), space_ids(&reversed));
        assert_eq!(containing_space(&rooms, "chat"), containing_space(&reversed, "chat"));
    }

    #[test]
    fn cyclic_and_multiple_parent_containers_have_deterministic_membership() {
        let rooms = graph();
        assert_eq!(containing_space(&rooms, "deep").as_deref(), Some("nested"));
        let mut reversed = rooms.clone();
        reversed.reverse();
        assert_eq!(containing_space(&rooms, "deep"), containing_space(&reversed, "deep"));
        let roots = vec![
            room("a", "Alpha", RoomKind::Space, &["chat"]),
            room("b", "Beta", RoomKind::Space, &["chat"]),
            room("chat", "Chat", RoomKind::Room, &[]),
        ];
        assert_eq!(containing_space(&roots, "chat").as_deref(), Some("a"));
        assert!(
            scope_contains(&roots, &Scope::Space("a".into()), "chat")
                && scope_contains(&roots, &Scope::Space("b".into()), "chat")
        );
    }

    #[test]
    fn collapsed_scoped_space_keeps_descendants_scoped_not_promoted_to_root_rooms() {
        let rooms = graph();
        let result = scoped_rows(
            &rooms,
            &HashSet::from(["nested".into()]),
            "",
            &Scope::Space("root".into()),
            &[],
        );
        assert_eq!(ids(&result), ["direct", "favorite"]);
        assert!(result.iter().any(|row| {
            row.target == SidebarTarget::Space("nested".into()) && row.label.starts_with('+')
        }));
        assert!(!ids(&result).contains(&"deep"));
    }
}
