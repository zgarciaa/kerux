//! The collection tree as the sidebar shows it: every entry of the
//! collection in display order, which folders are expanded, which entry is
//! selected, and the rows that are visible, flattened for a virtualized
//! list.
//!
//! Entries are known by their path (`users/create-user.toml`, `users`), so
//! the expand state and the selection survive a reload of the collection.

use std::collections::HashSet;

use crate::model::{Collection, EntryKind, FileError, Item};

/// What an entry of the tree is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Folder,
    Request {
        method: String,
    },
    /// A request file, or a folder's `folder.toml`, that did not load. A
    /// broken folder has no entries in the tree.
    Broken {
        kind: EntryKind,
        error: FileError,
    },
}

/// An entry of the tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Node {
    /// Relative to the collection folder, with `/` separators.
    pub path: String,
    /// The display name: the request's or the folder's `name`, else the
    /// name on disk.
    pub name: String,
    /// 0 at the top level.
    pub depth: usize,
    pub kind: NodeKind,
    /// The index after the last of its descendants.
    end: usize,
}

impl Node {
    pub fn is_folder(&self) -> bool {
        self.kind == NodeKind::Folder
    }

    /// The folder it is in; `None` at the top level.
    pub fn parent(&self) -> Option<&str> {
        self.path.rsplit_once('/').map(|(parent, _)| parent)
    }
}

/// A visible row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Row<'a> {
    pub node: &'a Node,
    /// Whether the folder shows its entries; `false` for the rest.
    pub expanded: bool,
    pub selected: bool,
}

/// A key that moves the selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Move {
    Up,
    Down,
    /// Collapses an expanded folder, or goes to the folder the entry is in.
    Left,
    /// Expands a collapsed folder, or goes to the first entry of an
    /// expanded one.
    Right,
}

/// Where, over a row, a dragged entry is dropped.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    /// Above the entry, in its folder.
    Before,
    /// Into the folder, last.
    Into,
    /// Below the entry, in its folder; below an expanded folder, its first
    /// entry.
    After,
}

impl Place {
    /// The place for a pointer at `fraction` of a row's height (0 at its
    /// top): a request's row in halves, a folder's middle half is
    /// [`Place::Into`].
    pub fn at(is_folder: bool, fraction: f32) -> Place {
        match (is_folder, fraction) {
            (false, f) if f < 0.5 => Place::Before,
            (false, _) => Place::After,
            (true, f) if f < 0.25 => Place::Before,
            (true, f) if f >= 0.75 => Place::After,
            (true, _) => Place::Into,
        }
    }
}

/// Where a dropped entry goes, as [`Commands::move_to`] takes it: the folder
/// (`""` for the top level) and the place in its display order (`None`:
/// last, without writing an `order` that does not list it).
///
/// [`Commands::move_to`]: crate::commands::Commands::move_to
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Destination {
    pub dir: String,
    pub index: Option<usize>,
}

/// The tree of one collection.
#[derive(Clone, Debug, Default)]
pub struct Tree {
    /// Every entry, depth first in display order.
    nodes: Vec<Node>,
    /// Paths of the expanded folders.
    expanded: HashSet<String>,
    selected: Option<String>,
    /// Indices in `nodes` of the visible rows.
    rows: Vec<usize>,
    requests: usize,
}

impl Tree {
    /// The tree of `collection`, every folder collapsed.
    pub fn new(collection: &Collection) -> Self {
        let mut tree = Tree::default();
        tree.reload(collection);
        tree
    }

    /// Takes the entries of `collection`, loaded again. Folders that are
    /// still there stay expanded, and the selection stays if its entry is.
    pub fn reload(&mut self, collection: &Collection) {
        self.nodes.clear();
        self.requests = 0;
        build(
            &collection.items,
            "",
            0,
            &mut self.nodes,
            &mut self.requests,
        );
        let folders: HashSet<&str> = self
            .nodes
            .iter()
            .filter(|node| node.is_folder())
            .map(|node| node.path.as_str())
            .collect();
        self.expanded.retain(|path| folders.contains(path.as_str()));
        if let Some(selected) = &self.selected
            && !self.nodes.iter().any(|node| &node.path == selected)
        {
            self.selected = None;
        }
        self.flatten();
    }

    /// The requests that loaded, expanded or not.
    pub fn request_count(&self) -> usize {
        self.requests
    }

    /// The number of visible rows.
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }

    /// The visible row at `index`.
    pub fn row(&self, index: usize) -> Option<Row<'_>> {
        let node = &self.nodes[*self.rows.get(index)?];
        Some(Row {
            node,
            expanded: self.expanded.contains(&node.path),
            selected: self.selected.as_ref() == Some(&node.path),
        })
    }

    /// The visible row of the entry at `path`.
    pub fn row_of(&self, path: &str) -> Option<usize> {
        self.rows
            .iter()
            .position(|&index| self.nodes[index].path == path)
    }

    /// The entry at `path`, visible or not.
    pub fn node(&self, path: &str) -> Option<&Node> {
        self.nodes.iter().find(|node| node.path == path)
    }

    pub fn is_expanded(&self, path: &str) -> bool {
        self.expanded.contains(path)
    }

    /// Expands or collapses the folder at `path`. Returns whether there is
    /// one. A selection inside a folder that collapses moves to the folder.
    pub fn set_expanded(&mut self, path: &str, expanded: bool) -> bool {
        if !self.node(path).is_some_and(Node::is_folder) {
            return false;
        }
        if expanded {
            self.expanded.insert(path.to_owned());
        } else {
            self.expanded.remove(path);
            if self
                .selected
                .as_deref()
                .is_some_and(|selected| is_inside(selected, path))
            {
                self.selected = Some(path.to_owned());
            }
        }
        self.flatten();
        true
    }

    /// Expands a collapsed folder, collapses an expanded one. Returns
    /// whether there is a folder at `path`.
    pub fn toggle(&mut self, path: &str) -> bool {
        let expanded = self.is_expanded(path);
        self.set_expanded(path, !expanded)
    }

    /// Expands every folder: every entry is a row.
    pub fn expand_all(&mut self) {
        self.expanded = self
            .nodes
            .iter()
            .filter(|node| node.is_folder())
            .map(|node| node.path.clone())
            .collect();
        self.flatten();
    }

    /// The selected entry.
    pub fn selected(&self) -> Option<&Node> {
        self.node(self.selected.as_deref()?)
    }

    /// The row of the selected entry; `None` when nothing is selected.
    pub fn selected_row(&self) -> Option<usize> {
        self.row_of(self.selected.as_deref()?)
    }

    /// Selects the entry at `path` and expands the folders it is in, so that
    /// it is a row. Returns its row; `None`, and nothing changes, when there
    /// is no such entry.
    pub fn select(&mut self, path: &str) -> Option<usize> {
        self.node(path)?;
        let mut parent = path;
        while let Some((folder, _)) = parent.rsplit_once('/') {
            self.expanded.insert(folder.to_owned());
            parent = folder;
        }
        self.selected = Some(path.to_owned());
        self.flatten();
        self.row_of(path)
    }

    /// Moves the selection as the key says. With nothing selected, Down
    /// selects the first row and Up the last. Returns the selected row.
    pub fn move_selection(&mut self, to: Move) -> Option<usize> {
        let last = self.rows.len().checked_sub(1)?;
        let Some(row) = self.selected_row() else {
            let index = if to == Move::Up { last } else { 0 };
            let path = self.nodes[self.rows[index]].path.clone();
            return self.select(&path);
        };
        let node = &self.nodes[self.rows[row]];
        let expanded = self.expanded.contains(&node.path);
        let target = match to {
            Move::Up => row.saturating_sub(1),
            Move::Down => (row + 1).min(last),
            Move::Right if node.is_folder() && !expanded => {
                let path = node.path.clone();
                self.set_expanded(&path, true);
                row
            }
            // The next row is its first entry, if it has any.
            Move::Right if node.is_folder() && node.end > self.rows[row] + 1 => row + 1,
            Move::Right => row,
            Move::Left if node.is_folder() && expanded => {
                let path = node.path.clone();
                self.set_expanded(&path, false);
                row
            }
            Move::Left => match node.parent() {
                Some(parent) => self.row_of(parent).unwrap_or(row),
                None => row,
            },
        };
        let path = self.nodes[self.rows[target]].path.clone();
        self.select(&path)
    }

    /// The folder a new request or folder goes in: the selected folder, the
    /// one the selected entry is in, or the top level (`""`).
    pub fn new_entry_dir(&self) -> &str {
        match self.selected() {
            Some(node) if node.is_folder() => &node.path,
            Some(node) => node.parent().unwrap_or(""),
            None => "",
        }
    }

    /// Where the entry `dragged` goes when it is dropped at `place` over the
    /// entry `target`, or below the last row (`target` `None`: last at the
    /// top level). `None` when it cannot go there (a folder into itself, a
    /// broken entry) or would stay where it is.
    pub fn destination(
        &self,
        dragged: &str,
        target: Option<&str>,
        place: Place,
    ) -> Option<Destination> {
        let node = self.node(dragged)?;
        if matches!(node.kind, NodeKind::Broken { .. }) {
            return None;
        }
        let (dir, index) = match target {
            None => (String::new(), None),
            Some(target) => {
                let over = self.node(target)?;
                match place {
                    Place::Into if over.is_folder() => (target.to_owned(), None),
                    Place::After if over.is_folder() && self.is_expanded(target) => {
                        (target.to_owned(), Some(0))
                    }
                    Place::Before => (parent_of(target).to_owned(), Some(self.position(target))),
                    Place::Into | Place::After => (
                        parent_of(target).to_owned(),
                        Some(self.position(target) + 1),
                    ),
                }
            }
        };
        if node.is_folder() && (dir == dragged || is_inside(&dir, dragged)) {
            return None;
        }
        if dir != parent_of(dragged) {
            return Some(Destination { dir, index });
        }
        // Within its folder: the place it ends at once it left its own.
        let from = self.position(dragged);
        let to = match index {
            // Dropped into the folder it is in.
            None if target.is_some() => return None,
            None => self.children(&dir).len() - 1,
            Some(index) if index > from => index - 1,
            Some(index) => index,
        };
        (to != from).then_some(Destination {
            dir,
            index: Some(to),
        })
    }

    /// Indices in `nodes` of the entries of the folder at `dir` (`""`: the
    /// top level), in display order.
    fn children(&self, dir: &str) -> Vec<usize> {
        let (mut index, end) = if dir.is_empty() {
            (0, self.nodes.len())
        } else {
            match self.nodes.iter().position(|node| node.path == dir) {
                Some(at) => (at + 1, self.nodes[at].end),
                None => return Vec::new(),
            }
        };
        let mut children = Vec::new();
        while index < end {
            children.push(index);
            index = self.nodes[index].end;
        }
        children
    }

    /// The place of the entry at `path` in its folder's display order.
    fn position(&self, path: &str) -> usize {
        self.children(parent_of(path))
            .into_iter()
            .position(|index| self.nodes[index].path == path)
            .unwrap_or(0)
    }

    fn flatten(&mut self) {
        self.rows.clear();
        let mut index = 0;
        while let Some(node) = self.nodes.get(index) {
            self.rows.push(index);
            index = if node.is_folder() && !self.expanded.contains(&node.path) {
                node.end
            } else {
                index + 1
            };
        }
    }
}

/// The folder the entry at `path` is in; `""` at the top level.
fn parent_of(path: &str) -> &str {
    path.rsplit_once('/').map_or("", |(parent, _)| parent)
}

/// Whether `path` is an entry inside the folder `folder`, at any depth.
fn is_inside(path: &str, folder: &str) -> bool {
    path.strip_prefix(folder)
        .is_some_and(|rest| rest.starts_with('/'))
}

fn build(items: &[Item], prefix: &str, depth: usize, nodes: &mut Vec<Node>, requests: &mut usize) {
    for item in items {
        let path = format!("{prefix}{}", item.disk_name());
        let index = nodes.len();
        let (name, kind) = match item {
            Item::Request(entry) => {
                *requests += 1;
                let method = entry.request.method.as_str().to_owned();
                (entry.request.name.clone(), NodeKind::Request { method })
            }
            Item::Folder(folder) => (folder.name().to_owned(), NodeKind::Folder),
            Item::Broken(entry) => (
                entry.name.clone(),
                NodeKind::Broken {
                    kind: entry.kind,
                    error: entry.error.clone(),
                },
            ),
        };
        nodes.push(Node {
            path,
            name,
            depth,
            kind,
            end: index + 1,
        });
        if let Item::Folder(folder) = item {
            let prefix = format!("{}/", nodes[index].path);
            build(&folder.items, &prefix, depth + 1, nodes, requests);
            nodes[index].end = nodes.len();
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use super::*;
    use crate::model::{
        Auth, BrokenEntry, CollectionFile, CollectionId, Folder, FolderFile, Method, Request,
        RequestEntry, Revision, SPEC_VERSION, Scripts, Variables,
    };

    pub(crate) fn request(name: &str, method: &str, url: &str) -> Request {
        Request {
            name: name.into(),
            description: None,
            method: Method::try_from(method.to_owned()).unwrap(),
            url: url.into(),
            query: Vec::new(),
            headers: Vec::new(),
            variables: Variables::default(),
            auth: Auth::Inherit,
            body: None,
            scripts: Scripts::default(),
            asserts: Vec::new(),
        }
    }

    pub(crate) fn entry(file_name: &str, request: Request, bytes: &[u8]) -> Item {
        Item::Request(RequestEntry {
            file_name: file_name.into(),
            request,
            revision: Revision::of(bytes),
        })
    }

    pub(crate) fn folder(dir_name: &str, name: Option<&str>, items: Vec<Item>) -> Item {
        Item::Folder(Folder {
            dir_name: dir_name.into(),
            file: FolderFile {
                name: name.map(Into::into),
                ..FolderFile::default()
            },
            revision: None,
            items,
        })
    }

    pub(crate) fn broken(kind: EntryKind, name: &str, path: &str) -> Item {
        Item::Broken(BrokenEntry {
            kind,
            name: name.into(),
            error: FileError {
                path: path.into(),
                position: None,
                message: "expected `=`".into(),
            },
            revision: None,
        })
    }

    pub(crate) fn collection(items: Vec<Item>) -> Collection {
        Collection {
            root: PathBuf::from("c"),
            file: CollectionFile {
                version: SPEC_VERSION,
                id: CollectionId::try_from("0b6f6a3e-5d2c-4f1e-9a7b-3c8d2e1f4a50".to_owned())
                    .unwrap(),
                name: "C".into(),
                description: None,
                order: Vec::new(),
                variables: Default::default(),
                auth: Auth::None,
                scripts: Scripts::default(),
            },
            revision: Revision::of(b""),
            items,
            environments: BTreeMap::new(),
            broken_environments: BTreeMap::new(),
            warnings: Vec::new(),
        }
    }

    /// `a.toml`, `users/` (`log-in.toml`, `admin/` (`purge.toml`),
    /// `bad.toml`), `z.toml`.
    fn sample() -> Collection {
        collection(vec![
            entry("a.toml", request("A", "GET", "/a"), b"a"),
            folder(
                "users",
                Some("Users"),
                vec![
                    entry("log-in.toml", request("Log in", "POST", "/in"), b"in"),
                    folder(
                        "admin",
                        None,
                        vec![entry("purge.toml", request("Purge", "DELETE", "/"), b"p")],
                    ),
                    broken(EntryKind::Request, "bad.toml", "users/bad.toml"),
                ],
            ),
            entry("z.toml", request("Z", "GET", "/z"), b"z"),
        ])
    }

    /// The visible rows as `path` with a `+` for an expanded folder and a
    /// `*` for the selection.
    fn rows(tree: &Tree) -> Vec<String> {
        (0..tree.len())
            .map(|i| {
                let row = tree.row(i).unwrap();
                let mut out = row.node.path.clone();
                if row.expanded {
                    out.push('+');
                }
                if row.selected {
                    out.push('*');
                }
                out
            })
            .collect()
    }

    #[test]
    fn folders_start_collapsed() {
        let tree = Tree::new(&sample());
        assert_eq!(rows(&tree), ["a.toml", "users", "z.toml"]);
        assert_eq!(tree.request_count(), 4);
        let users = tree.row(1).unwrap().node;
        assert_eq!((users.name.as_str(), users.depth), ("Users", 0));
        assert!(tree.row(3).is_none());
    }

    #[test]
    fn expanding_shows_the_entries_in_order() {
        let mut tree = Tree::new(&sample());
        assert!(tree.toggle("users"));
        assert_eq!(
            rows(&tree),
            [
                "a.toml",
                "users+",
                "users/log-in.toml",
                "users/admin",
                "users/bad.toml",
                "z.toml"
            ]
        );
        let admin = tree.node("users/admin").unwrap();
        // No `name` in its `folder.toml`: the directory's.
        assert_eq!((admin.name.as_str(), admin.depth), ("admin", 1));
        assert_eq!(
            tree.node("users/bad.toml").unwrap().kind,
            NodeKind::Broken {
                kind: EntryKind::Request,
                error: FileError {
                    path: "users/bad.toml".into(),
                    position: None,
                    message: "expected `=`".into(),
                },
            }
        );
        // A collapsed folder inside keeps its entries hidden.
        assert_eq!(tree.row_of("users/admin/purge.toml"), None);
        tree.expand_all();
        assert_eq!(tree.len(), 7);
        assert_eq!(tree.row_of("users/admin/purge.toml"), Some(4));
        assert!(!tree.toggle("a.toml"));
        assert!(!tree.toggle("nope"));
        tree.toggle("users");
        assert_eq!(rows(&tree), ["a.toml", "users", "z.toml"]);
        // Its folders inside stay expanded for when it opens again.
        assert!(tree.is_expanded("users/admin"));
    }

    #[test]
    fn selecting_reveals_the_entry() {
        let mut tree = Tree::new(&sample());
        assert_eq!(tree.select("users/admin/purge.toml"), Some(4));
        assert_eq!(
            rows(&tree)[1..5],
            [
                "users+",
                "users/log-in.toml",
                "users/admin+",
                "users/admin/purge.toml*"
            ]
        );
        assert_eq!(tree.selected().unwrap().name, "Purge");
        assert_eq!(tree.select("nope"), None);
        assert_eq!(tree.selected_row(), Some(4));
        // Collapsing a folder around the selection selects the folder.
        tree.set_expanded("users", false);
        assert_eq!(rows(&tree), ["a.toml", "users*", "z.toml"]);
    }

    #[test]
    fn keys_move_the_selection() {
        let mut tree = Tree::new(&sample());
        assert_eq!(tree.move_selection(Move::Down), Some(0));
        assert_eq!(tree.move_selection(Move::Up), Some(0));
        assert_eq!(tree.move_selection(Move::Down), Some(1));
        // Right expands, then enters.
        assert_eq!(tree.move_selection(Move::Right), Some(1));
        assert!(tree.is_expanded("users"));
        assert_eq!(tree.move_selection(Move::Right), Some(2));
        // Right on a request does nothing; Left goes to its folder, then
        // collapses it.
        assert_eq!(tree.move_selection(Move::Right), Some(2));
        assert_eq!(tree.move_selection(Move::Left), Some(1));
        assert_eq!(tree.move_selection(Move::Left), Some(1));
        assert_eq!(rows(&tree), ["a.toml", "users*", "z.toml"]);
        assert_eq!(tree.move_selection(Move::Down), Some(2));
        assert_eq!(tree.move_selection(Move::Down), Some(2));
        // At the top level Left stays.
        assert_eq!(tree.move_selection(Move::Left), Some(2));

        let mut fresh = Tree::new(&sample());
        assert_eq!(fresh.move_selection(Move::Up), Some(2));
        let mut empty = Tree::new(&collection(Vec::new()));
        assert_eq!(empty.move_selection(Move::Down), None);
        // An expanded folder with no entries: Right stays.
        let mut tree = Tree::new(&collection(vec![folder("e", None, Vec::new())]));
        tree.select("e");
        tree.move_selection(Move::Right);
        assert_eq!(tree.move_selection(Move::Right), Some(0));
    }

    #[test]
    fn a_reload_keeps_what_is_still_there() {
        let mut tree = Tree::new(&sample());
        tree.select("users/admin/purge.toml");
        let mut changed = sample();
        // `admin` is gone, a request is new.
        let Item::Folder(users) = &mut changed.items[1] else {
            unreachable!()
        };
        users.items.remove(1);
        changed
            .items
            .push(entry("new.toml", request("New", "GET", "/"), b""));
        tree.reload(&changed);
        assert_eq!(
            rows(&tree),
            [
                "a.toml",
                "users+",
                "users/log-in.toml",
                "users/bad.toml",
                "z.toml",
                "new.toml"
            ]
        );
        assert_eq!(tree.selected(), None);
        assert!(!tree.is_expanded("users/admin"));
        assert_eq!(tree.request_count(), 4);

        tree.select("z.toml");
        tree.reload(&sample());
        assert_eq!(tree.selected_row(), Some(5));
    }

    #[test]
    fn a_pointer_over_a_row_picks_a_place() {
        assert_eq!(Place::at(false, 0.0), Place::Before);
        assert_eq!(Place::at(false, 0.49), Place::Before);
        assert_eq!(Place::at(false, 0.5), Place::After);
        assert_eq!(Place::at(true, 0.2), Place::Before);
        assert_eq!(Place::at(true, 0.25), Place::Into);
        assert_eq!(Place::at(true, 0.74), Place::Into);
        assert_eq!(Place::at(true, 0.75), Place::After);
    }

    fn to(dir: &str, index: Option<usize>) -> Option<Destination> {
        Some(Destination {
            dir: dir.into(),
            index,
        })
    }

    #[test]
    fn drops_within_a_folder_reorder_it() {
        let tree = Tree::new(&sample());
        // The top level: `a.toml`, `users`, `z.toml`.
        assert_eq!(
            tree.destination("z.toml", Some("a.toml"), Place::Before),
            to("", Some(0))
        );
        assert_eq!(
            tree.destination("a.toml", Some("z.toml"), Place::After),
            to("", Some(2))
        );
        assert_eq!(
            tree.destination("a.toml", Some("users"), Place::After),
            to("", Some(1))
        );
        // Below the last row: last.
        assert_eq!(
            tree.destination("a.toml", None, Place::After),
            to("", Some(2))
        );
        // Where it already is.
        assert_eq!(
            tree.destination("a.toml", Some("users"), Place::Before),
            None
        );
        assert_eq!(
            tree.destination("a.toml", Some("a.toml"), Place::After),
            None
        );
        assert_eq!(tree.destination("z.toml", None, Place::After), None);
    }

    #[test]
    fn drops_across_folders_move() {
        let mut tree = Tree::new(&sample());
        assert_eq!(
            tree.destination("a.toml", Some("users"), Place::Into),
            to("users", None)
        );
        // Below a collapsed folder: after it; below an expanded one: first
        // in it.
        assert_eq!(
            tree.destination("users/admin", Some("users"), Place::After),
            to("", Some(2))
        );
        tree.set_expanded("users", true);
        assert_eq!(
            tree.destination("z.toml", Some("users"), Place::After),
            to("users", Some(0))
        );
        assert_eq!(
            tree.destination("users/log-in.toml", Some("z.toml"), Place::Before),
            to("", Some(2))
        );
        assert_eq!(
            tree.destination("users/log-in.toml", None, Place::After),
            to("", None)
        );
        assert_eq!(
            tree.destination("a.toml", Some("users/admin/purge.toml"), Place::Before),
            to("users/admin", Some(0))
        );
        // A request's row is never `Into`: after it.
        assert_eq!(
            tree.destination("a.toml", Some("users/log-in.toml"), Place::Into),
            to("users", Some(1))
        );
    }

    #[test]
    fn some_drops_go_nowhere() {
        let tree = Tree::new(&sample());
        // A folder into itself or one of its folders.
        assert_eq!(tree.destination("users", Some("users"), Place::Into), None);
        assert_eq!(
            tree.destination("users", Some("users/admin"), Place::Into),
            None
        );
        assert_eq!(
            tree.destination("users", Some("users/log-in.toml"), Place::Before),
            None
        );
        // Into the folder it is in.
        assert_eq!(
            tree.destination("users/log-in.toml", Some("users"), Place::Into),
            None
        );
        // A broken entry, or none.
        assert_eq!(tree.destination("users/bad.toml", None, Place::After), None);
        assert_eq!(tree.destination("nope.toml", None, Place::After), None);
        assert_eq!(tree.destination("a.toml", Some("nope"), Place::Into), None);
    }

    #[test]
    fn new_entries_go_in_the_selected_folder() {
        let mut tree = Tree::new(&sample());
        assert_eq!(tree.new_entry_dir(), "");
        tree.select("users/admin");
        assert_eq!(tree.new_entry_dir(), "users/admin");
        tree.select("users/log-in.toml");
        assert_eq!(tree.new_entry_dir(), "users");
        tree.select("z.toml");
        assert_eq!(tree.new_entry_dir(), "");
    }

    #[test]
    fn five_hundred_requests_flatten_quickly() {
        // 5 × 5 × 4 folders with 5 requests each.
        let leaf = |a, b, c| {
            let requests = (0..5)
                .map(|n| entry(&format!("r{n}.toml"), request("R", "GET", "/"), b""))
                .collect();
            folder(&format!("set-{a}-{b}-{c}"), None, requests)
        };
        let items = (0..5)
            .map(|a| {
                let groups = (0..5)
                    .map(|b| {
                        folder(
                            &format!("g{b}"),
                            None,
                            (0..4).map(|c| leaf(a, b, c)).collect(),
                        )
                    })
                    .collect();
                folder(&format!("a{a}"), None, groups)
            })
            .collect();
        let mut tree = Tree::new(&collection(items));
        assert_eq!(tree.request_count(), 500);
        tree.expand_all();
        assert_eq!(tree.len(), 5 + 25 + 100 + 500);
        let last = tree.row(tree.len() - 1).unwrap().node;
        assert_eq!(last.path, "a4/g4/set-4-4-3/r4.toml");
        assert_eq!(last.depth, 3);
    }
}
