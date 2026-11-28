//! The sessions sidebar as pure logic (spec F1): a display copy of the vault's folders and
//! sessions, the visible rows (nested folders, open or closed, live search), keyboard
//! movement, and the vault edits behind drag and drop, duplicate and delete.
//!
//! The display copy holds names, hosts, users, tags, icons and colours only, never a secret.
//! It is machine data: `Debug` hides it and it is wiped when dropped (the sidebar drops it
//! when the app locks).

use std::collections::{HashMap, HashSet};
use std::fmt;

use shellf_core::{FolderId, RgbColor, Session, SessionId, VaultData};
use zeroize::Zeroize;

/// One folder as the sidebar shows it.
#[derive(Clone, Zeroize)]
pub struct FolderItem {
    #[zeroize(skip)]
    pub id: FolderId,
    #[zeroize(skip)]
    pub parent: Option<FolderId>,
    pub name: String,
    pub collapsed: bool,
}

/// One saved session as the sidebar shows it.
#[derive(Clone, Zeroize)]
pub struct SessionItem {
    #[zeroize(skip)]
    pub id: SessionId,
    #[zeroize(skip)]
    pub folder: Option<FolderId>,
    pub name: String,
    pub host: String,
    pub user: String,
    pub tags: Vec<String>,
    pub icon: Option<String>,
    pub color: Option<RgbColor>,
    /// Name, host, user and tags in lower case, for the search.
    haystack: String,
}

impl SessionItem {
    fn from_session(s: &Session) -> Self {
        let mut haystack = String::with_capacity(s.name.len() + s.host.len() + s.user.len() + 8);
        for part in [&s.name, &s.host, &s.user].into_iter().chain(s.tags.iter()) {
            haystack.push_str(&part.to_lowercase());
            haystack.push('\n');
        }
        Self {
            id: s.id,
            folder: s.folder,
            name: s.name.clone(),
            host: s.host.clone(),
            user: s.user.clone(),
            tags: s.tags.clone(),
            icon: s.icon.clone(),
            color: s.color,
            haystack,
        }
    }

    /// Case-insensitive match on name, host, user or a tag. `query` is already lower case.
    fn matches(&self, query: &str) -> bool {
        self.haystack.contains(query)
    }
}

/// The sidebar's copy of the vault, in display order.
#[derive(Clone, Default, Zeroize)]
pub struct TreeData {
    pub folders: Vec<FolderItem>,
    pub sessions: Vec<SessionItem>,
}

impl Drop for TreeData {
    fn drop(&mut self) {
        self.zeroize();
    }
}

impl fmt::Debug for TreeData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TreeData")
            .field("folders", &self.folders.len())
            .field("sessions", &self.sessions.len())
            .finish()
    }
}

impl TreeData {
    /// Copies the display fields out of the vault (never `auth` or other secrets).
    pub fn from_vault(data: &VaultData) -> Self {
        Self {
            folders: data
                .folders
                .iter()
                .map(|f| FolderItem {
                    id: f.id,
                    parent: f.parent,
                    name: f.name.clone(),
                    collapsed: f.collapsed,
                })
                .collect(),
            sessions: data
                .sessions
                .iter()
                .map(SessionItem::from_session)
                .collect(),
        }
    }

    pub fn folder(&self, id: FolderId) -> Option<&FolderItem> {
        self.folders.iter().find(|f| f.id == id)
    }

    pub fn session(&self, id: SessionId) -> Option<&SessionItem> {
        self.sessions.iter().find(|s| s.id == id)
    }

    /// Sets a folder open or closed in the copy (the vault edit runs separately).
    pub fn set_collapsed(&mut self, id: FolderId, collapsed: bool) {
        if let Some(f) = self.folders.iter_mut().find(|f| f.id == id) {
            f.collapsed = collapsed;
        }
    }

    /// The folder's path from the top, such as `Work / Web`, for choosers.
    pub fn folder_path(&self, id: FolderId) -> String {
        let mut names = Vec::new();
        let mut seen = HashSet::new();
        let mut next = Some(id);
        while let Some(current) = next {
            if !seen.insert(current) {
                break;
            }
            let Some(folder) = self.folder(current) else {
                break;
            };
            names.push(folder.name.as_str());
            next = folder.parent;
        }
        names.reverse();
        names.join(" / ")
    }

    /// Every folder with its path, in tree order (for the form's folder chooser).
    pub fn folder_choices(&self) -> Vec<(FolderId, String)> {
        build_rows(self, "", true)
            .into_iter()
            .filter_map(|r| match r.node {
                NodeId::Folder(id) => Some((id, self.folder_path(id))),
                NodeId::Session(_) => None,
            })
            .collect()
    }
}

/// A folder or a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum NodeId {
    Folder(FolderId),
    Session(SessionId),
}

/// One visible line of the tree.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row {
    pub node: NodeId,
    /// Index into `TreeData::folders` or `TreeData::sessions`.
    pub index: usize,
    /// Nesting level, 0 at the top.
    pub depth: usize,
    /// A folder drawn open (always while searching).
    pub open: bool,
}

/// The folder each folder really sits in: `None` when its parent is missing.
fn effective_parents(data: &TreeData) -> HashMap<FolderId, Option<FolderId>> {
    let ids: HashSet<FolderId> = data.folders.iter().map(|f| f.id).collect();
    data.folders
        .iter()
        .map(|f| (f.id, f.parent.filter(|p| ids.contains(p) && *p != f.id)))
        .collect()
}

/// The visible rows: folders first, then sessions, each in vault order, nested by folder.
/// With a `query`, only matching sessions show, inside their (opened) folder path.
/// `all_open` ignores closed folders (for choosers).
pub fn build_rows(data: &TreeData, query: &str, all_open: bool) -> Vec<Row> {
    let query = query.trim().to_lowercase();
    let searching = !query.is_empty();
    let parents = effective_parents(data);
    let folder_ids: HashSet<FolderId> = data.folders.iter().map(|f| f.id).collect();

    let mut child_folders: HashMap<Option<FolderId>, Vec<usize>> = HashMap::new();
    for (i, f) in data.folders.iter().enumerate() {
        child_folders
            .entry(parents.get(&f.id).copied().flatten())
            .or_default()
            .push(i);
    }
    let mut child_sessions: HashMap<Option<FolderId>, Vec<usize>> = HashMap::new();
    let mut needed: HashSet<FolderId> = HashSet::new();
    for (i, s) in data.sessions.iter().enumerate() {
        if searching && !s.matches(&query) {
            continue;
        }
        let folder = s.folder.filter(|f| folder_ids.contains(f));
        child_sessions.entry(folder).or_default().push(i);
        if searching {
            // Every folder on the way up must show.
            let mut next = folder;
            while let Some(id) = next {
                if !needed.insert(id) {
                    break;
                }
                next = parents.get(&id).copied().flatten();
            }
        }
    }

    let mut rows = Vec::new();
    let mut visited: HashSet<FolderId> = HashSet::new();
    let walk_ctx = Walk {
        data,
        child_folders: &child_folders,
        child_sessions: &child_sessions,
        needed: searching.then_some(&needed),
        all_open,
    };
    walk_ctx.walk(None, 0, &mut rows, &mut visited);
    // Folders caught in a parent loop are never reached from the top: show them there.
    for (i, f) in data.folders.iter().enumerate() {
        if !visited.contains(&f.id) {
            walk_ctx.folder(i, 0, &mut rows, &mut visited);
        }
    }
    rows
}

struct Walk<'a> {
    data: &'a TreeData,
    child_folders: &'a HashMap<Option<FolderId>, Vec<usize>>,
    child_sessions: &'a HashMap<Option<FolderId>, Vec<usize>>,
    needed: Option<&'a HashSet<FolderId>>,
    all_open: bool,
}

impl Walk<'_> {
    fn walk(
        &self,
        parent: Option<FolderId>,
        depth: usize,
        rows: &mut Vec<Row>,
        visited: &mut HashSet<FolderId>,
    ) {
        if let Some(folders) = self.child_folders.get(&parent) {
            for &i in folders {
                self.folder(i, depth, rows, visited);
            }
        }
        if let Some(sessions) = self.child_sessions.get(&parent) {
            for &i in sessions {
                rows.push(Row {
                    node: NodeId::Session(self.data.sessions[i].id),
                    index: i,
                    depth,
                    open: false,
                });
            }
        }
    }

    fn folder(&self, i: usize, depth: usize, rows: &mut Vec<Row>, visited: &mut HashSet<FolderId>) {
        let folder = &self.data.folders[i];
        if !visited.insert(folder.id) {
            return;
        }
        if let Some(needed) = self.needed
            && !needed.contains(&folder.id)
        {
            return;
        }
        let open = self.needed.is_some() || self.all_open || !folder.collapsed;
        rows.push(Row {
            node: NodeId::Folder(folder.id),
            index: i,
            depth,
            open,
        });
        if open {
            self.walk(Some(folder.id), depth + 1, rows, visited);
        } else {
            // Mark closed subfolders as reached, so the loop check does not lift them out.
            self.mark_visited(folder.id, visited);
        }
    }

    fn mark_visited(&self, parent: FolderId, visited: &mut HashSet<FolderId>) {
        if let Some(folders) = self.child_folders.get(&Some(parent)) {
            for &i in folders {
                let id = self.data.folders[i].id;
                if visited.insert(id) {
                    self.mark_visited(id, visited);
                }
            }
        }
    }
}

/// The row after (`delta` > 0) or before the selected one, for Up and Down. With nothing
/// selected, Down picks the first row and Up the last.
pub fn step_selection(rows: &[Row], selected: Option<NodeId>, delta: isize) -> Option<NodeId> {
    if rows.is_empty() {
        return None;
    }
    let current = selected.and_then(|s| rows.iter().position(|r| r.node == s));
    let next = match current {
        None if delta >= 0 => 0,
        None => rows.len() - 1,
        Some(i) => (i as isize + delta).clamp(0, rows.len() as isize - 1) as usize,
    };
    Some(rows[next].node)
}

/// Where a dragged item lands.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Placement {
    /// Just before this item, in the same folder.
    Before(NodeId),
    /// Just after this item, in the same folder.
    After(NodeId),
    /// At the end of this folder (`None`: the top level).
    Into(Option<FolderId>),
}

/// Why a move was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveError {
    /// A folder cannot go inside itself or one of its own subfolders.
    IntoItself,
    /// The item or the target no longer exists.
    Missing,
}

impl fmt::Display for MoveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::IntoItself => "A folder cannot go inside itself.",
            Self::Missing => "That item no longer exists.",
        })
    }
}

/// Moves a session or folder in the vault (drag and drop). The order of
/// `VaultData::folders` and `VaultData::sessions` is the display order.
pub fn move_node(data: &mut VaultData, node: NodeId, to: Placement) -> Result<(), MoveError> {
    if let Placement::Before(target) | Placement::After(target) = to
        && target == node
    {
        return Ok(());
    }
    match node {
        NodeId::Session(id) => move_session(data, id, to),
        NodeId::Folder(id) => move_folder(data, id, to),
    }
}

fn folder_of(data: &VaultData, node: NodeId) -> Option<Option<FolderId>> {
    match node {
        NodeId::Folder(id) => data.folders.iter().find(|f| f.id == id).map(|f| f.parent),
        NodeId::Session(id) => data.sessions.iter().find(|s| s.id == id).map(|s| s.folder),
    }
}

fn move_session(data: &mut VaultData, id: SessionId, to: Placement) -> Result<(), MoveError> {
    let from = data
        .sessions
        .iter()
        .position(|s| s.id == id)
        .ok_or(MoveError::Missing)?;
    let (folder, anchor) = match to {
        Placement::Into(folder) => (folder, None),
        Placement::Before(target) | Placement::After(target) => {
            let folder = folder_of(data, target).ok_or(MoveError::Missing)?;
            match target {
                // Sessions show after the folders, so "next to a folder" means "in its folder".
                NodeId::Folder(_) => (folder, None),
                NodeId::Session(t) => (folder, Some((t, matches!(to, Placement::After(_))))),
            }
        }
    };
    if let Some(f) = folder
        && !data.folders.iter().any(|x| x.id == f)
    {
        return Err(MoveError::Missing);
    }
    let mut session = data.sessions.remove(from);
    session.folder = folder;
    let at = match anchor {
        None => data.sessions.len(),
        Some((t, after)) => match data.sessions.iter().position(|s| s.id == t) {
            Some(i) => i + usize::from(after),
            None => data.sessions.len(),
        },
    };
    data.sessions.insert(at, session);
    Ok(())
}

fn move_folder(data: &mut VaultData, id: FolderId, to: Placement) -> Result<(), MoveError> {
    let from = data
        .folders
        .iter()
        .position(|f| f.id == id)
        .ok_or(MoveError::Missing)?;
    let (parent, anchor) = match to {
        Placement::Into(parent) => (parent, None),
        Placement::Before(target) | Placement::After(target) => {
            let parent = folder_of(data, target).ok_or(MoveError::Missing)?;
            match target {
                NodeId::Folder(t) => (parent, Some((t, matches!(to, Placement::After(_))))),
                NodeId::Session(_) => (parent, None),
            }
        }
    };
    if let Some(p) = parent {
        if !data.folders.iter().any(|f| f.id == p) {
            return Err(MoveError::Missing);
        }
        if data.folder_is_within(p, id) {
            return Err(MoveError::IntoItself);
        }
    }
    let mut folder = data.folders.remove(from);
    folder.parent = parent;
    let at = match anchor {
        None => data.folders.len(),
        Some((t, after)) => match data.folders.iter().position(|f| f.id == t) {
            Some(i) => i + usize::from(after),
            None => data.folders.len(),
        },
    };
    data.folders.insert(at, folder);
    Ok(())
}

/// Deletes a folder and keeps its contents: what it held (sessions and subfolders) moves
/// up into its parent (decision 085, "Keep its contents"). Returns false if it did not
/// exist.
pub fn delete_folder(data: &mut VaultData, id: FolderId) -> bool {
    let Some(index) = data.folders.iter().position(|f| f.id == id) else {
        return false;
    };
    // With data that already has a loop, the parent may sit inside this folder's own
    // subtree: then its contents go to the top level instead of into the loop.
    let subtree = folder_subtree(data, id);
    let parent = data.folders[index].parent.filter(|p| !subtree.contains(p));
    data.folders.remove(index);
    for f in &mut data.folders {
        if f.parent == Some(id) {
            f.parent = parent;
        }
    }
    for s in &mut data.sessions {
        if s.folder == Some(id) {
            s.folder = parent;
        }
    }
    true
}

/// A folder and every folder below it, at any depth. Safe with loops in the data.
fn folder_subtree(data: &VaultData, id: FolderId) -> HashSet<FolderId> {
    let mut subtree = HashSet::from([id]);
    let mut queue = vec![id];
    while let Some(next) = queue.pop() {
        for f in data.folders.iter().filter(|f| f.parent == Some(next)) {
            if subtree.insert(f.id) {
                queue.push(f.id);
            }
        }
    }
    subtree
}

/// What [`delete_folder_with_contents`] removed.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Deleted {
    pub folders: usize,
    pub sessions: usize,
}

/// Deletes a folder with everything in it: its subfolders and their sessions at any depth
/// (decision 085, "Delete everything in it"). Keys stored in the vault stay. `None` if the
/// folder did not exist.
pub fn delete_folder_with_contents(data: &mut VaultData, id: FolderId) -> Option<Deleted> {
    if !data.folders.iter().any(|f| f.id == id) {
        return None;
    }
    let subtree = folder_subtree(data, id);
    let (folders, sessions) = (data.folders.len(), data.sessions.len());
    data.folders.retain(|f| !subtree.contains(&f.id));
    data.sessions
        .retain(|s| !s.folder.is_some_and(|f| subtree.contains(&f)));
    Some(Deleted {
        folders: folders - data.folders.len(),
        sessions: sessions - data.sessions.len(),
    })
}

/// How many sessions and subfolders sit directly in a folder (for the delete question).
pub fn folder_contents(data: &TreeData, id: FolderId) -> (usize, usize) {
    let sessions = data
        .sessions
        .iter()
        .filter(|s| s.folder == Some(id))
        .count();
    let folders = data.folders.iter().filter(|f| f.parent == Some(id)).count();
    (sessions, folders)
}

/// Copies a session (with its saved login, which stays inside the vault) right after the
/// original, named "… (copy)". Returns the new id.
pub fn duplicate_session(data: &mut VaultData, id: SessionId) -> Option<SessionId> {
    let index = data.sessions.iter().position(|s| s.id == id)?;
    let mut copy = data.sessions[index].clone();
    copy.id = SessionId::new();
    copy.name = format!("{} (copy)", copy.name);
    let new_id = copy.id;
    data.sessions.insert(index + 1, copy);
    Some(new_id)
}

/// Every session in a folder and its subfolders, in display order ("Open all as tabs").
pub fn sessions_in_folder(data: &TreeData, id: FolderId) -> Vec<SessionId> {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    collect_sessions(data, id, &mut out, &mut seen);
    out
}

fn collect_sessions(
    data: &TreeData,
    id: FolderId,
    out: &mut Vec<SessionId>,
    seen: &mut HashSet<FolderId>,
) {
    if !seen.insert(id) {
        return;
    }
    for f in data.folders.iter().filter(|f| f.parent == Some(id)) {
        collect_sessions(data, f.id, out, seen);
    }
    out.extend(
        data.sessions
            .iter()
            .filter(|s| s.folder == Some(id))
            .map(|s| s.id),
    );
}

/// "Open all as tabs" asks first above this many sessions.
pub const OPEN_ALL_ASK_ABOVE: usize = 20;

#[cfg(test)]
mod tests {
    use std::time::Instant;

    use shellf_core::{Auth, CountryCode, Folder, Location};

    use super::*;

    fn session(name: &str, folder: Option<FolderId>) -> Session {
        let mut s = Session::new(
            name,
            format!("{name}.example"),
            "deploy",
            Location::country(CountryCode::parse("DE").expect("code")),
            Auth::Auto,
        );
        s.folder = folder;
        s
    }

    fn names(tree: &TreeData, rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|r| {
                let name = match r.node {
                    NodeId::Folder(_) => format!("[{}]", tree.folders[r.index].name),
                    NodeId::Session(_) => tree.sessions[r.index].name.clone(),
                };
                format!("{}{}", "  ".repeat(r.depth), name)
            })
            .collect()
    }

    /// Work/{Web/{web-1}, db-1}, top-level: lab.
    fn sample() -> VaultData {
        let work = Folder::new("Work", None);
        let web = Folder::new("Web", Some(work.id));
        let mut web1 = session("web-1", Some(web.id));
        web1.tags = vec!["Prod".into()];
        let db1 = session("db-1", Some(work.id));
        let lab = session("lab", None);
        VaultData {
            folders: vec![work, web],
            sessions: vec![lab, web1, db1],
            ..Default::default()
        }
    }

    #[test]
    fn nested_folders_first_then_sessions() {
        let tree = TreeData::from_vault(&sample());
        let rows = build_rows(&tree, "", false);
        assert_eq!(
            names(&tree, &rows),
            ["[Work]", "  [Web]", "    web-1", "  db-1", "lab"]
        );
    }

    #[test]
    fn closed_folders_hide_their_contents() {
        let mut data = sample();
        data.folders[0].collapsed = true;
        let tree = TreeData::from_vault(&data);
        assert_eq!(
            names(&tree, &build_rows(&tree, "", false)),
            ["[Work]", "lab"]
        );
        // Choosers see everything.
        assert_eq!(build_rows(&tree, "", true).len(), 5);
        assert_eq!(tree.folder_choices().len(), 2);
        assert_eq!(tree.folder_choices()[1].1, "Work / Web");
    }

    #[test]
    fn search_shows_matches_inside_their_folder_path() {
        let mut data = sample();
        data.folders[0].collapsed = true;
        let tree = TreeData::from_vault(&data);
        // Tag, case-insensitive; the closed folder opens for the match.
        assert_eq!(
            names(&tree, &build_rows(&tree, "prod", false)),
            ["[Work]", "  [Web]", "    web-1"]
        );
        // Host and user.
        assert_eq!(
            names(&tree, &build_rows(&tree, "LAB.EXAMPLE", false)),
            ["lab"]
        );
        assert_eq!(build_rows(&tree, "deploy", false).len(), 5);
        assert!(build_rows(&tree, "nothing-like-this", false).is_empty());
    }

    #[test]
    fn missing_parents_and_loops_still_show() {
        let mut a = Folder::new("A", None);
        let mut b = Folder::new("B", Some(a.id));
        a.parent = Some(b.id); // a loop
        let orphan = Folder::new("Orphan", Some(FolderId::new()));
        let lost = session("lost", Some(FolderId::new()));
        b.name = "B".into();
        let data = VaultData {
            folders: vec![a, b, orphan],
            sessions: vec![lost],
            ..Default::default()
        };
        let tree = TreeData::from_vault(&data);
        let rows = build_rows(&tree, "", false);
        let shown = names(&tree, &rows);
        assert_eq!(rows.len(), 4, "{shown:?}");
        assert!(shown.contains(&"[Orphan]".to_string()));
        assert!(shown.contains(&"lost".to_string()));
        assert_eq!(tree.folder_path(data.folders[0].id), "B / A");
    }

    #[test]
    fn keyboard_steps() {
        let tree = TreeData::from_vault(&sample());
        let rows = build_rows(&tree, "", false);
        assert_eq!(step_selection(&rows, None, 1), Some(rows[0].node));
        assert_eq!(step_selection(&rows, None, -1), Some(rows[4].node));
        assert_eq!(
            step_selection(&rows, Some(rows[0].node), -1),
            Some(rows[0].node)
        );
        assert_eq!(
            step_selection(&rows, Some(rows[1].node), 1),
            Some(rows[2].node)
        );
        assert_eq!(
            step_selection(&rows, Some(rows[4].node), 1),
            Some(rows[4].node)
        );
        assert_eq!(step_selection(&[], None, 1), None);
    }

    #[test]
    fn moving_sessions() {
        let mut data = sample();
        let (lab, web1, db1) = (
            data.sessions[0].id,
            data.sessions[1].id,
            data.sessions[2].id,
        );
        let work = data.folders[0].id;
        // lab before db-1: into Work, just before it.
        move_node(
            &mut data,
            NodeId::Session(lab),
            Placement::Before(NodeId::Session(db1)),
        )
        .expect("move");
        let tree = TreeData::from_vault(&data);
        assert_eq!(
            names(&tree, &build_rows(&tree, "", false)),
            ["[Work]", "  [Web]", "    web-1", "  lab", "  db-1"]
        );
        // web-1 to the top level, then after lab.
        move_node(&mut data, NodeId::Session(web1), Placement::Into(None)).expect("move");
        assert_eq!(data.sessions.last().map(|s| s.folder), Some(None));
        move_node(
            &mut data,
            NodeId::Session(web1),
            Placement::After(NodeId::Session(lab)),
        )
        .expect("move");
        let tree = TreeData::from_vault(&data);
        assert_eq!(
            names(&tree, &build_rows(&tree, "", false)),
            ["[Work]", "  [Web]", "  lab", "  web-1", "  db-1"]
        );
        // Dropped next to a folder: into that folder's folder.
        move_node(
            &mut data,
            NodeId::Session(db1),
            Placement::Before(NodeId::Folder(work)),
        )
        .expect("move");
        assert_eq!(
            data.sessions.iter().find(|s| s.id == db1).map(|s| s.folder),
            Some(None)
        );
        assert_eq!(
            move_node(
                &mut data,
                NodeId::Session(SessionId::new()),
                Placement::Into(None)
            ),
            Err(MoveError::Missing)
        );
    }

    #[test]
    fn moving_folders_refuses_loops() {
        let mut data = sample();
        let (work, web) = (data.folders[0].id, data.folders[1].id);
        assert_eq!(
            move_node(&mut data, NodeId::Folder(work), Placement::Into(Some(web))),
            Err(MoveError::IntoItself)
        );
        assert_eq!(
            move_node(&mut data, NodeId::Folder(work), Placement::Into(Some(work))),
            Err(MoveError::IntoItself)
        );
        // Web to the top level, before Work.
        move_node(
            &mut data,
            NodeId::Folder(web),
            Placement::Before(NodeId::Folder(work)),
        )
        .expect("move");
        assert_eq!(data.folders[0].id, web);
        assert_eq!(data.folders[0].parent, None);
        // Work into Web is fine now.
        move_node(&mut data, NodeId::Folder(work), Placement::Into(Some(web))).expect("move");
        assert_eq!(data.folders[1].parent, Some(web));
    }

    #[test]
    fn deleting_a_folder_in_a_loop_never_parents_into_its_own_subtree() {
        // A -> B -> C -> A: a loop that older or damaged data may hold.
        let mut a = Folder::new("A", None);
        let mut b = Folder::new("B", None);
        let c = Folder::new("C", Some(b.id));
        b.parent = Some(a.id);
        a.parent = Some(c.id);
        let (a_id, b_id, c_id) = (a.id, b.id, c.id);
        let mut data = VaultData {
            folders: vec![a, b, c],
            sessions: vec![session("in-a", Some(a_id))],
            ..Default::default()
        };
        assert!(delete_folder(&mut data, a_id));
        // C (A's parent) is inside A's subtree, so A's contents go to the top level.
        let b = data.folders.iter().find(|f| f.id == b_id).expect("B");
        assert_eq!(b.parent, None);
        let c = data.folders.iter().find(|f| f.id == c_id).expect("C");
        assert_eq!(c.parent, Some(b_id));
        assert_eq!(data.sessions[0].folder, None);
        // No folder is its own parent.
        assert!(data.folders.iter().all(|f| f.parent != Some(f.id)));
    }

    #[test]
    fn deleting_a_folder_with_its_contents_removes_every_level() {
        let mut data = sample();
        let (work, web) = (data.folders[0].id, data.folders[1].id);
        let deep = Folder::new("Deep", Some(web));
        let deep_id = deep.id;
        data.folders.push(deep);
        data.sessions.push(session("deep-1", Some(deep_id)));
        let keys = data.keys.len();
        let sessions = data.sessions.len();
        let deleted = delete_folder_with_contents(&mut data, work).expect("deleted");
        assert_eq!(
            deleted,
            Deleted {
                folders: 3,
                sessions: 3
            }
        );
        assert!(data.folders.is_empty());
        assert_eq!(data.sessions.len(), sessions - 3);
        assert!(data.sessions.iter().all(|s| s.folder.is_none()));
        assert_eq!(data.keys.len(), keys, "stored keys stay");
        assert_eq!(delete_folder_with_contents(&mut data, work), None);
    }

    #[test]
    fn deleting_a_folder_with_its_contents_survives_a_loop() {
        let mut a = Folder::new("A", None);
        let b = Folder::new("B", Some(a.id));
        a.parent = Some(b.id);
        let other = Folder::new("Other", None);
        let (a_id, b_id, other_id) = (a.id, b.id, other.id);
        let mut data = VaultData {
            folders: vec![a, b, other],
            sessions: vec![
                session("in-b", Some(b_id)),
                session("elsewhere", Some(other_id)),
            ],
            ..Default::default()
        };
        let deleted = delete_folder_with_contents(&mut data, a_id).expect("deleted");
        assert_eq!(deleted.folders, 2);
        assert_eq!(deleted.sessions, 1);
        assert_eq!(data.folders.len(), 1);
        assert_eq!(data.sessions[0].name, "elsewhere");
    }

    #[test]
    fn deleting_a_folder_moves_its_contents_up() {
        let mut data = sample();
        let (work, web) = (data.folders[0].id, data.folders[1].id);
        let tree = TreeData::from_vault(&data);
        assert_eq!(folder_contents(&tree, work), (1, 1));
        assert_eq!(sessions_in_folder(&tree, work).len(), 2);
        assert!(delete_folder(&mut data, work));
        assert!(!delete_folder(&mut data, work));
        assert_eq!(data.folders.len(), 1);
        assert_eq!(data.folders[0].parent, None);
        assert!(data.sessions.iter().all(|s| s.folder != Some(work)));
        assert_eq!(
            data.sessions
                .iter()
                .filter(|s| s.folder == Some(web))
                .count(),
            1
        );
    }

    #[test]
    fn duplicate_goes_right_after_the_original() {
        let mut data = sample();
        let lab = data.sessions[0].id;
        let copy = duplicate_session(&mut data, lab).expect("copy");
        assert_eq!(data.sessions[1].id, copy);
        assert_eq!(data.sessions[1].name, "lab (copy)");
        assert_eq!(data.sessions[1].host, data.sessions[0].host);
        assert!(duplicate_session(&mut data, SessionId::new()).is_none());
    }

    #[test]
    fn debug_hides_machine_data() {
        let tree = TreeData::from_vault(&sample());
        let text = format!("{tree:?}");
        assert!(!text.contains("example"), "{text}");
    }

    fn many(count: usize) -> VaultData {
        let mut folders = Vec::new();
        for n in 0..20 {
            let parent = if n % 4 == 0 {
                None
            } else {
                folders.last().map(|f: &Folder| f.id)
            };
            folders.push(Folder::new(format!("Folder {n}"), parent));
        }
        let sessions = (0..count)
            .map(|n| session(&format!("host-{n}"), Some(folders[n % 20].id)))
            .collect();
        VaultData {
            folders,
            sessions,
            ..Default::default()
        }
    }

    /// The acceptance criterion "200 sessions load instantly": copy plus row build, with a
    /// generous limit for slow test machines (debug build).
    #[test]
    fn timing_200_and_2000_sessions() {
        for (count, limit_ms) in [(200, 50), (2000, 300)] {
            let data = many(count);
            let start = Instant::now();
            let tree = TreeData::from_vault(&data);
            let rows = build_rows(&tree, "", false);
            let searched = build_rows(&tree, "host-1", false);
            let took = start.elapsed().as_millis();
            assert_eq!(rows.len(), count + 20);
            assert!(!searched.is_empty());
            assert!(took < limit_ms, "{count} sessions took {took} ms");
        }
    }
}
