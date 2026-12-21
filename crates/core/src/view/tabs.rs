//! The open tabs: which there are, which one is active, and which one takes
//! over when it closes. There is always at least one. A tab that shows a
//! request of the collection is [`Linked`] to its file.

use crate::app::Draft;
use crate::model::{Collection, FileError, Item, Request, RequestEntry, Revision};
use crate::view::editor;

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
/// `query` params after it ([`editor::editor_url`]).
pub fn request_url(request: &Request) -> String {
    editor::editor_url(request)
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
#[derive(Clone, Debug, PartialEq)]
pub struct Linked {
    /// Relative to the collection folder, with `/` separators.
    pub path: String,
    /// The request's name; its file name until the file is read.
    pub name: String,
    /// The file as the tab read it; `None` until then (a tab restored at
    /// start, before the collection loaded).
    revision: Option<Revision>,
    /// The request in the file; `None` until the file is read.
    saved: Option<Request>,
    flag: Option<DiskFlag>,
}

impl Linked {
    /// A tab that shows `entry`, the request at `path`. Its editor shows
    /// [`Linked::saved`].
    pub fn new(path: &str, entry: &RequestEntry) -> Self {
        Linked {
            path: path.to_owned(),
            name: entry.request.name.clone(),
            revision: Some(entry.revision),
            saved: Some(entry.request.clone()),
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
            saved: None,
            flag: None,
        }
    }

    /// The request in the file, once read.
    pub fn saved(&self) -> Option<&Request> {
        self.saved.as_ref()
    }

    /// Whether the editor's `request` differs from the file's
    /// ([`editor::is_edited`]); always, before the file is read.
    pub fn is_edited(&self, request: &Request) -> bool {
        self.saved
            .as_ref()
            .is_none_or(|saved| editor::is_edited(request, saved))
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
            self.saved = Some(now.request.clone());
            self.flag = None;
        }
        true
    }

    /// The collection was loaded again; `request` is what the editor shows.
    /// A tab without edits follows its file; one with edits keeps them and
    /// is flagged, and keeps the revision it read, so that the flag goes only
    /// if the file comes back to it. Returns the request the editor must
    /// show now, when it changes.
    ///
    /// A restored tab whose editor shows what was kept of its file (the
    /// same, but for the text a [`Draft`] leaves out) takes the whole file.
    /// One that shows something else was edited before the app quit, and is
    /// not flagged: it takes the file with its edits (method, URL, params,
    /// headers, auth) over it.
    pub fn reload(&mut self, collection: &Collection, request: &Request) -> Option<Request> {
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
        let file = &entry.request;
        let restored = self.saved.is_none();
        let show = if restored {
            if Draft::of(request) == Draft::of(file) {
                Some(file.clone())
            } else {
                Some(Request {
                    method: request.method.clone(),
                    url: request.url.clone(),
                    query: request.query.clone(),
                    headers: request.headers.clone(),
                    // The file's, unless another was set: the draft left its
                    // credential out.
                    auth: if Draft::of(request).auth == Draft::of(file).auth {
                        file.auth.clone()
                    } else {
                        request.auth.clone()
                    },
                    ..file.clone()
                })
            }
        } else if !self.is_edited(request) || !editor::is_edited(request, file) {
            Some(file.clone())
        } else {
            self.flag = Some(DiskFlag::Changed);
            return None;
        };
        self.name = file.name.clone();
        self.revision = Some(entry.revision);
        self.saved = Some(file.clone());
        self.flag = None;
        show
    }
}

impl Linked {
    /// The app saved `sent`, what the editor showed when it was asked to, as
    /// `entry`: the same request, but for a credential typed in its auth,
    /// which the file has as the `{{name}}` of a secret. `request` is what
    /// the editor shows now. Returns the request it must show instead, when
    /// that changes: the file's, with what was typed since over it.
    pub fn saved_as(
        &mut self,
        sent: &Request,
        entry: &RequestEntry,
        request: &Request,
    ) -> Option<Request> {
        let file = &entry.request;
        self.name = file.name.clone();
        self.revision = Some(entry.revision);
        self.saved = Some(file.clone());
        self.flag = None;
        if !editor::is_edited(request, sent) {
            return Some(file.clone());
        }
        (request.auth == sent.auth && request.auth != file.auth).then(|| Request {
            auth: file.auth.clone(),
            ..request.clone()
        })
    }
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

    /// What the editor shows for a method and a URL.
    fn shown(method: &str, url: &str) -> Request {
        request("Get", method, url)
    }

    #[test]
    fn a_tab_without_edits_follows_its_file() {
        let mut tab = linked(&one("GET", "/a", b"1"));
        assert_eq!(tab.saved(), Some(&shown("GET", "/a")));
        assert!(!tab.is_edited(&shown("GET", "/a")));
        // Nothing changed on disk.
        assert_eq!(
            tab.reload(&one("GET", "/a", b"1"), &shown("GET", "/a")),
            None
        );
        let changed = one("POST", "/b", b"2");
        assert_eq!(
            tab.reload(&changed, &shown("GET", "/a")),
            Some(shown("POST", "/b"))
        );
        assert_eq!(
            (tab.saved(), tab.flag()),
            (Some(&shown("POST", "/b")), None)
        );
    }

    #[test]
    fn a_tab_with_edits_is_flagged_until_its_file_comes_back() {
        let mut tab = linked(&one("GET", "/a", b"1"));
        let edited = shown("GET", "/a/x");
        assert!(tab.is_edited(&edited));
        let changed = one("GET", "/b", b"2");
        assert_eq!(tab.reload(&changed, &edited), None);
        assert_eq!(tab.flag(), Some(&DiskFlag::Changed));
        // Another reload keeps the flag; the file as it was clears it.
        assert_eq!(tab.reload(&changed, &edited), None);
        assert_eq!(tab.flag(), Some(&DiskFlag::Changed));
        assert_eq!(tab.reload(&one("GET", "/a", b"1"), &edited), None);
        assert_eq!(tab.flag(), None);
        // Edits that match the new file are not a conflict.
        assert_eq!(
            tab.reload(&one("GET", "/a/x", b"3"), &edited),
            Some(edited.clone())
        );
        assert_eq!(tab.flag(), None);
        // A header is an edit too.
        let mut with_header = edited.clone();
        with_header.headers.push(Param::new("Accept", "*/*"));
        assert!(tab.is_edited(&with_header));
    }

    #[test]
    fn a_tab_whose_file_goes_or_breaks_is_flagged() {
        let mut tab = linked(&one("GET", "/a", b"1"));
        let editor = shown("GET", "/a");
        assert_eq!(tab.reload(&collection(Vec::new()), &editor), None);
        assert_eq!(tab.flag(), Some(&DiskFlag::Removed));
        let bad = collection(vec![folder(
            "users",
            None,
            vec![broken(EntryKind::Request, "get.toml", "users/get.toml")],
        )]);
        tab.reload(&bad, &editor);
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
        tab.reload(&bad, &editor);
        assert_eq!(
            tab.flag(),
            Some(&DiskFlag::Broken("users/folder.toml: expected `=`".into()))
        );
        assert_eq!(tab.reload(&one("GET", "/a", b"1"), &editor), None);
        assert_eq!(tab.flag(), None);
    }

    #[test]
    fn a_restored_tab_takes_its_file_unless_it_was_edited() {
        let mut tab = Linked::restored("users/get.toml");
        assert_eq!(tab.name, "get");
        assert!(tab.is_edited(&shown("GET", "")));
        // What a draft kept of the URL: the password is not there.
        let mut file = one("GET", "https://ana:pw@host/a", b"1");
        let Some(Item::Folder(users)) = file.items.first_mut() else {
            unreachable!()
        };
        let Item::Request(entry) = &mut users.items[0] else {
            unreachable!()
        };
        entry.request.headers = vec![Param::new("Authorization", "Bearer abc")];
        entry.request.description = Some("kept in the file".into());
        let whole = entry.request.clone();
        let draft = Draft::of(&whole).to_request("get");
        assert_eq!(tab.reload(&file, &draft), Some(whole.clone()));
        assert_eq!((tab.name.as_str(), tab.flag()), ("Get", None));

        // Edited before the app quit: the edits over the rest of the file.
        let mut tab = Linked::restored("users/get.toml");
        let mut edited = draft.clone();
        edited.url = "https://host/b".into();
        let shown = tab.reload(&file, &edited).unwrap();
        assert_eq!(shown.url, "https://host/b");
        assert_eq!(shown.description.as_deref(), Some("kept in the file"));
        assert_eq!(tab.flag(), None);
        assert!(tab.is_edited(&shown));
        assert!(!tab.is_edited(&whole));
    }

    fn bearer(token: &str) -> crate::model::Auth {
        crate::model::Auth::Bearer {
            token: crate::model::Sensitive::new(token),
        }
    }

    #[test]
    fn a_restored_tab_keeps_the_files_credential_and_a_new_auth() {
        let mut file = one("GET", "/a", b"1");
        let Some(Item::Folder(users)) = file.items.first_mut() else {
            unreachable!()
        };
        let Item::Request(entry) = &mut users.items[0] else {
            unreachable!()
        };
        entry.request.auth = bearer("by-hand");
        let mut draft = Draft::of(&entry.request).to_request("get");
        draft.url = "/b".into();
        assert_eq!(draft.auth, bearer(""));
        let restored = |draft: &Request| {
            Linked::restored("users/get.toml")
                .reload(&file, draft)
                .unwrap()
        };
        assert_eq!(restored(&draft).auth, bearer("by-hand"));
        draft.auth = bearer("{{token}}");
        assert_eq!(restored(&draft).auth, bearer("{{token}}"));
    }

    #[test]
    fn a_saved_tab_takes_the_secrets_name_and_keeps_what_was_typed_since() {
        let sent = Request {
            auth: bearer("s3cr3t"),
            ..shown("GET", "/b")
        };
        let entry = RequestEntry {
            file_name: "get.toml".into(),
            request: Request {
                auth: bearer("{{token}}"),
                ..sent.clone()
            },
            revision: Revision::of(b"2"),
        };
        let saved = |now: &Request| {
            let mut tab = linked(&one("GET", "/a", b"1"));
            let show = tab.saved_as(&sent, &entry, now);
            assert_eq!((tab.saved(), tab.flag()), (Some(&entry.request), None));
            show
        };
        assert_eq!(saved(&sent), Some(entry.request.clone()));
        let typed = Request {
            url: "/c".into(),
            ..sent.clone()
        };
        assert_eq!(
            saved(&typed),
            Some(Request {
                url: "/c".into(),
                ..entry.request.clone()
            })
        );
        // Another credential typed since is another edit.
        let typed = Request {
            auth: bearer("s3cr3t2"),
            ..sent.clone()
        };
        assert_eq!(saved(&typed), None);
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
        assert_eq!(tab.reload(&renamed, &shown("GET", "/a/edited")), None);
        assert_eq!(tab.flag(), None);
        assert!(tab.is_edited(&shown("GET", "/a/edited")));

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
        assert_eq!(tab.reload(&moved, &shown("GET", "/a/edited")), None);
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
        assert_eq!(stale.reload(&renamed, &shown("GET", "/a/x")), None);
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
