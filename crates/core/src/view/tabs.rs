//! The open tabs: which there are, which one is active, and which one takes
//! over when it closes. There is always at least one. A tab that shows a
//! request of the collection is [`Linked`] to its file.

use crate::app::Draft;
use crate::model::{Collection, FileError, Item, Request, RequestEntry, Revision};

/// A list of tabs that is never empty.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tabs<T> {
    items: Vec<T>,
    active: usize,
}

impl<T> Tabs<T> {
    pub fn new(first: T) -> Self {
        Tabs {
            items: vec![first],
            active: 0,
        }
    }

    /// The tabs of an earlier run, or `None` when there were none.
    pub fn restore(items: Vec<T>, active: usize) -> Option<Self> {
        let last = items.len().checked_sub(1)?;
        Some(Tabs {
            items,
            active: active.min(last),
        })
    }

    /// Adds a tab at the end and makes it the active one.
    pub fn open(&mut self, item: T) {
        self.items.push(item);
        self.active = self.items.len() - 1;
    }

    /// Closes the tab at `index` and returns it. The active tab stays
    /// active; if it is the one that closes, the tab after it takes over, or
    /// the one before it at the end. The last tab left is replaced by
    /// `blank()`.
    pub fn close(&mut self, index: usize, blank: impl FnOnce() -> T) -> Option<T> {
        if index >= self.items.len() {
            return None;
        }
        if self.items.len() == 1 {
            return Some(std::mem::replace(&mut self.items[0], blank()));
        }
        let closed = self.items.remove(index);
        if index < self.active || self.active == self.items.len() {
            self.active -= 1;
        }
        Some(closed)
    }

    /// Puts `item` in the place of the tab at `index` and returns that one;
    /// the active tab stays the active one. `None` when there is no tab
    /// there, and `item` is dropped.
    pub fn replace(&mut self, index: usize, item: T) -> Option<T> {
        let slot = self.items.get_mut(index)?;
        Some(std::mem::replace(slot, item))
    }

    /// Makes the tab at `index` active. Returns whether there is one.
    pub fn activate(&mut self, index: usize) -> bool {
        let exists = index < self.items.len();
        if exists {
            self.active = index;
        }
        exists
    }

    pub fn active(&self) -> &T {
        &self.items[self.active]
    }

    pub fn active_index(&self) -> usize {
        self.active
    }

    pub fn items(&self) -> &[T] {
        &self.items
    }

    pub fn items_mut(&mut self) -> &mut [T] {
        &mut self.items
    }
}

/// The URL the editor shows for `request`: its `url` with its enabled
/// `query` params after it, as written (`{{name}}` stays, nothing is
/// encoded), before a `#fragment`.
pub fn request_url(request: &Request) -> String {
    let (base, fragment) = request
        .url
        .split_at(request.url.find('#').unwrap_or(request.url.len()));
    let mut out = base.to_owned();
    let mut separator = match base.find('?') {
        None => Some('?'),
        Some(_) if base.ends_with(['?', '&']) => None,
        Some(_) => Some('&'),
    };
    for param in request.query.iter().filter(|param| param.enabled) {
        if let Some(separator) = separator {
            out.push(separator);
        }
        separator = Some('&');
        out.push_str(&param.name);
        if !param.value.is_empty() {
            out.push('=');
            out.push_str(&param.value);
        }
    }
    out.push_str(fragment);
    out
}

/// Why a tab's request no longer matches its file, when its edits were kept
/// instead of being replaced by what is on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiskFlag {
    /// The file changed while the tab had edits.
    Changed,
    /// The file is gone: deleted, renamed or moved.
    Removed,
    /// The file changed and no longer loads: why.
    Broken(String),
}

/// What a tab that shows a request of the collection knows of its file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Linked {
    /// Relative to the collection folder, with `/` separators.
    pub path: String,
    /// The request's name; its file name until the file is read.
    pub name: String,
    /// The file as the tab read it; `None` until then (a tab restored at
    /// start, before the collection loaded).
    revision: Option<Revision>,
    /// The method and URL the file has, as the editor shows them.
    saved: (String, String),
    flag: Option<DiskFlag>,
}

impl Linked {
    /// A tab that shows `entry`, the request at `path`. Its editor shows
    /// [`Linked::editor`].
    pub fn new(path: &str, entry: &RequestEntry) -> Self {
        Linked {
            path: path.to_owned(),
            name: entry.request.name.clone(),
            revision: Some(entry.revision),
            saved: editor_text(&entry.request),
            flag: None,
        }
    }

    /// A tab of an earlier run, whose editor shows what was kept of it.
    /// [`Linked::reload`] reads the file once the collection loads.
    pub fn restored(path: &str) -> Self {
        let file_name = path.rsplit('/').next().unwrap_or(path);
        Linked {
            path: path.to_owned(),
            name: file_name.trim_end_matches(".toml").to_owned(),
            revision: None,
            saved: Default::default(),
            flag: None,
        }
    }

    /// The method and URL of the file, for the editor.
    pub fn editor(&self) -> (&str, &str) {
        (&self.saved.0, &self.saved.1)
    }

    /// Whether the editor's method and URL differ from the file's.
    pub fn is_edited(&self, method: &str, url: &str) -> bool {
        self.revision.is_none() || (method, url) != self.editor()
    }

    /// Why the edits were kept over the file; `None` when the tab matches
    /// its file, edited or not.
    pub fn flag(&self) -> Option<&DiskFlag> {
        self.flag.as_ref()
    }

    /// Whether the tab shows the request at `path`, or one inside the
    /// folder at `path` (`users` or `users/`).
    pub fn is_in(&self, path: &str) -> bool {
        let path = path.trim_end_matches('/');
        self.path
            .strip_prefix(path)
            .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
    }

    /// A command renamed or moved the entry at `from` to `to`, paths of the
    /// collection `before` and `after` it: the tab's request, or a folder
    /// it is in. The tab follows it. A tab that had read its file as it was
    /// `before` takes the file as the command wrote it, without a flag:
    /// the change is the command's (a new `name`), not someone else's.
    /// Returns whether the tab moved.
    pub fn moved(&mut self, from: &str, to: &str, before: &Collection, after: &Collection) -> bool {
        if !self.is_in(from) {
            return false;
        }
        let (from, to) = (from.trim_end_matches('/'), to.trim_end_matches('/'));
        let path = format!("{to}{}", &self.path[from.len()..]);
        let old = std::mem::replace(&mut self.path, path);
        if let (Found::Request(was), Found::Request(now)) =
            (find(before, &old), find(after, &self.path))
            && self.revision == Some(was.revision)
        {
            self.name = now.request.name.clone();
            self.revision = Some(now.revision);
            self.saved = editor_text(&now.request);
            self.flag = None;
        }
        true
    }

    /// The collection was loaded again. A tab without edits follows its file;
    /// one with edits keeps them and is flagged, and keeps the revision it
    /// read, so that the flag goes only if the file comes back to it.
    /// Returns the method and URL the editor must show now, when they
    /// change.
    ///
    /// A restored tab whose editor shows what was kept of its file (the
    /// same, but for the text a [`Draft`] leaves out) takes the whole file;
    /// one that shows something else was edited before the app quit, and
    /// is not flagged.
    pub fn reload(
        &mut self,
        collection: &Collection,
        method: &str,
        url: &str,
    ) -> Option<(String, String)> {
        let entry = match find(collection, &self.path) {
            Found::Request(entry) => entry,
            Found::Broken(error) => {
                self.flag = Some(DiskFlag::Broken(error.to_string()));
                return None;
            }
            Found::Nothing => {
                self.flag = Some(DiskFlag::Removed);
                return None;
            }
        };
        if self.revision == Some(entry.revision) {
            self.flag = None;
            return None;
        }
        let file = editor_text(&entry.request);
        let restored = self.revision.is_none();
        let follows = if restored {
            Draft::new(method, url) == Draft::new(&file.0, &file.1)
        } else {
            !self.is_edited(method, url) || (method, url) == (file.0.as_str(), file.1.as_str())
        };
        if !follows && !restored {
            self.flag = Some(DiskFlag::Changed);
            return None;
        }
        self.name = entry.request.name.clone();
        self.revision = Some(entry.revision);
        self.saved = file;
        self.flag = None;
        follows.then(|| self.saved.clone())
    }
}

/// The method and URL the editor shows for `request`.
fn editor_text(request: &Request) -> (String, String) {
    (request.method.as_str().to_owned(), request_url(request))
}

enum Found<'a> {
    Request(&'a RequestEntry),
    Broken(&'a FileError),
    Nothing,
}

/// The request at `path`, or the error of the broken file or folder it is
/// in.
fn find<'a>(collection: &'a Collection, path: &str) -> Found<'a> {
    let mut items = &collection.items;
    let mut parts = path.split('/').peekable();
    while let Some(part) = parts.next() {
        let Some(item) = items.iter().find(|item| item.disk_name() == part) else {
            return Found::Nothing;
        };
        match (item, parts.peek().is_none()) {
            (Item::Broken(entry), _) => return Found::Broken(&entry.error),
            (Item::Request(entry), true) => return Found::Request(entry),
            (Item::Folder(folder), false) => items = &folder.items,
            _ => return Found::Nothing,
        }
    }
    Found::Nothing
}

/// What a tab shows for an unsaved request: its URL without scheme,
/// credentials, query or fragment. Empty when there is nothing to show.
pub fn draft_title(url: &str) -> String {
    let url = crate::app::without_userinfo(url.trim());
    let end = url.find(['?', '#']).unwrap_or(url.len());
    let url = &url[..end];
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    rest.trim_end_matches('/').to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tabs(items: &[char], active: usize) -> Tabs<char> {
        Tabs::restore(items.to_vec(), active).unwrap()
    }

    #[test]
    fn a_new_tab_goes_last_and_is_active() {
        let mut tabs = tabs(&['a', 'b'], 0);
        tabs.open('c');
        assert_eq!(tabs.items(), ['a', 'b', 'c']);
        assert_eq!(*tabs.active(), 'c');
    }

    #[test]
    fn closing_picks_the_next_active_tab() {
        for (active, close, left) in [
            (1, 1, 'c'), // the active one: the next
            (2, 2, 'b'), // the active one, at the end: the previous
            (2, 0, 'c'), // one before it
            (0, 2, 'a'), // one after it
        ] {
            let mut tabs = tabs(&['a', 'b', 'c'], active);
            assert_eq!(
                tabs.close(close, || unreachable!()),
                Some(['a', 'b', 'c'][close])
            );
            assert_eq!(*tabs.active(), left, "active {active}, closed {close}");
        }
    }

    #[test]
    fn the_last_tab_is_replaced() {
        let mut tabs = Tabs::new('a');
        assert_eq!(tabs.close(0, || 'z'), Some('a'));
        assert_eq!(tabs.items(), ['z']);
        assert_eq!(tabs.active_index(), 0);
        assert_eq!(tabs.close(5, || unreachable!()), None);
    }

    #[test]
    fn activating_and_restoring_stay_in_range() {
        let mut tabs = tabs(&['a', 'b'], 9);
        assert_eq!(*tabs.active(), 'b');
        assert!(tabs.activate(0));
        assert!(!tabs.activate(2));
        assert_eq!(*tabs.active(), 'a');
        assert_eq!(Tabs::<char>::restore(Vec::new(), 0), None);
        assert_eq!(tabs.replace(1, 'c'), Some('b'));
        assert_eq!(tabs.replace(2, 'd'), None);
        assert_eq!((tabs.items(), tabs.active_index()), (&['a', 'c'][..], 0));
    }

    use crate::model::{EntryKind, Param};
    use crate::view::tree::tests::{broken, collection, entry, folder, request};

    #[test]
    fn request_urls_carry_their_enabled_params() {
        let url = |url: &str, query: &[(&str, &str, bool)]| {
            let mut request = request("R", "GET", url);
            request.query = query
                .iter()
                .map(|(name, value, enabled)| Param {
                    enabled: *enabled,
                    ..Param::new(*name, *value)
                })
                .collect();
            request_url(&request)
        };
        let page = [("page", "2", true), ("off", "x", false), ("flag", "", true)];
        assert_eq!(url("{{base}}/a", &page), "{{base}}/a?page=2&flag");
        assert_eq!(url("/a?b=1#top", &page), "/a?b=1&page=2&flag#top");
        assert_eq!(url("/a?", &[("q", "a b", true)]), "/a?q=a b");
        assert_eq!(url("/a", &[]), "/a");
    }

    /// `users/get.toml`, saved as `bytes`.
    fn one(method: &str, url: &str, bytes: &[u8]) -> crate::model::Collection {
        collection(vec![folder(
            "users",
            None,
            vec![entry("get.toml", request("Get", method, url), bytes)],
        )])
    }

    fn linked(collection: &crate::model::Collection) -> Linked {
        let Some(Item::Request(entry)) = collection.item("users/get.toml") else {
            unreachable!()
        };
        Linked::new("users/get.toml", entry)
    }

    #[test]
    fn a_tab_without_edits_follows_its_file() {
        let mut tab = linked(&one("GET", "/a", b"1"));
        assert_eq!(tab.editor(), ("GET", "/a"));
        assert!(!tab.is_edited("GET", "/a"));
        // Nothing changed on disk.
        assert_eq!(tab.reload(&one("GET", "/a", b"1"), "GET", "/a"), None);
        let changed = one("POST", "/b", b"2");
        assert_eq!(
            tab.reload(&changed, "GET", "/a"),
            Some(("POST".into(), "/b".into()))
        );
        assert_eq!((tab.editor(), tab.flag()), (("POST", "/b"), None));
    }

    #[test]
    fn a_tab_with_edits_is_flagged_until_its_file_comes_back() {
        let mut tab = linked(&one("GET", "/a", b"1"));
        assert!(tab.is_edited("GET", "/a/x"));
        let changed = one("GET", "/b", b"2");
        assert_eq!(tab.reload(&changed, "GET", "/a/x"), None);
        assert_eq!(tab.flag(), Some(&DiskFlag::Changed));
        // Another reload keeps the flag; the file as it was clears it.
        assert_eq!(tab.reload(&changed, "GET", "/a/x"), None);
        assert_eq!(tab.flag(), Some(&DiskFlag::Changed));
        assert_eq!(tab.reload(&one("GET", "/a", b"1"), "GET", "/a/x"), None);
        assert_eq!(tab.flag(), None);
        // Edits that match the new file are not a conflict.
        assert_eq!(
            tab.reload(&one("GET", "/a/x", b"3"), "GET", "/a/x"),
            Some(("GET".into(), "/a/x".into()))
        );
        assert_eq!(tab.flag(), None);
    }

    #[test]
    fn a_tab_whose_file_goes_or_breaks_is_flagged() {
        let mut tab = linked(&one("GET", "/a", b"1"));
        assert_eq!(tab.reload(&collection(Vec::new()), "GET", "/a"), None);
        assert_eq!(tab.flag(), Some(&DiskFlag::Removed));
        let bad = collection(vec![folder(
            "users",
            None,
            vec![broken(EntryKind::Request, "get.toml", "users/get.toml")],
        )]);
        tab.reload(&bad, "GET", "/a");
        assert_eq!(
            tab.flag(),
            Some(&DiskFlag::Broken("users/get.toml: expected `=`".into()))
        );
        // A broken folder breaks what is in it.
        let bad = collection(vec![broken(
            EntryKind::Folder,
            "users",
            "users/folder.toml",
        )]);
        tab.reload(&bad, "GET", "/a");
        assert_eq!(
            tab.flag(),
            Some(&DiskFlag::Broken("users/folder.toml: expected `=`".into()))
        );
        assert_eq!(tab.reload(&one("GET", "/a", b"1"), "GET", "/a"), None);
        assert_eq!(tab.flag(), None);
    }

    #[test]
    fn a_restored_tab_takes_its_file_unless_it_was_edited() {
        let mut tab = Linked::restored("users/get.toml");
        assert_eq!(tab.name, "get");
        assert!(tab.is_edited("GET", ""));
        // What a draft kept of the URL: the password is not there.
        let file = one("GET", "https://ana:pw@host/a", b"1");
        assert_eq!(
            tab.reload(&file, "GET", "https://host/a"),
            Some(("GET".into(), "https://ana:pw@host/a".into()))
        );
        assert_eq!((tab.name.as_str(), tab.flag()), ("Get", None));

        let mut tab = Linked::restored("users/get.toml");
        assert_eq!(tab.reload(&file, "GET", "https://host/b"), None);
        assert_eq!(tab.flag(), None);
        assert!(tab.is_edited("GET", "https://host/b"));
        assert!(!tab.is_edited("GET", "https://ana:pw@host/a"));
    }

    #[test]
    fn a_tab_follows_its_request_when_a_command_renames_or_moves_it() {
        let before = one("GET", "/a", b"1");
        let mut tab = linked(&before);
        assert!(tab.is_in("users/get.toml") && tab.is_in("users/") && tab.is_in("users"));
        assert!(!tab.is_in("use") && !tab.is_in("users/get"));

        // The rename wrote the new name in the file.
        let mut renamed = collection(vec![folder(
            "users",
            None,
            vec![entry("fetch.toml", request("Fetch", "GET", "/a"), b"2")],
        )]);
        assert!(!tab.moved("other.toml", "x.toml", &before, &renamed));
        assert!(tab.moved("users/get.toml", "users/fetch.toml", &before, &renamed));
        assert_eq!(
            (tab.path.as_str(), tab.name.as_str()),
            ("users/fetch.toml", "Fetch")
        );
        // The reload after it finds the file as the tab read it.
        assert_eq!(tab.reload(&renamed, "GET", "/a/edited"), None);
        assert_eq!(tab.flag(), None);
        assert!(tab.is_edited("GET", "/a/edited"));

        // A folder it is in moves.
        let moved = collection(vec![folder(
            "team",
            None,
            vec![folder(
                "users",
                None,
                vec![entry("fetch.toml", request("Fetch", "GET", "/a"), b"2")],
            )],
        )]);
        assert!(tab.moved("users/", "team/users/", &renamed, &moved));
        assert_eq!(tab.path, "team/users/fetch.toml");
        assert_eq!(tab.reload(&moved, "GET", "/a/edited"), None);
        assert_eq!(tab.flag(), None);

        // A tab that had not read the file as it was before keeps waiting
        // for the reload.
        renamed = collection(vec![entry(
            "fetch.toml",
            request("Fetch", "PUT", "/b"),
            b"3",
        )]);
        let mut stale = linked(&one("GET", "/a", b"0"));
        assert!(stale.moved("users/get.toml", "fetch.toml", &before, &renamed));
        assert_eq!(stale.reload(&renamed, "GET", "/a/x"), None);
        assert_eq!(stale.flag(), Some(&DiskFlag::Changed));
    }

    #[test]
    fn titles_of_drafts() {
        for (url, title) in [
            ("", ""),
            (
                " https://ana:pw@api.example.com/users/?page=2",
                "api.example.com/users",
            ),
            ("{{base}}/users#top", "{{base}}/users"),
            ("localhost:8787?next=http://x", "localhost:8787"),
            ("https://", ""),
        ] {
            assert_eq!(draft_title(url), title, "{url}");
        }
    }
}
