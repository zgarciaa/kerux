//! What the desktop app keeps between runs: the user's [`Settings`] and the
//! [`State`] of the window. Both live in the platform's config folder, never
//! in a collection (Q20); `kerux-storage` reads and writes the files.

use std::collections::BTreeMap;
use std::ops::{Range, RangeInclusive};

use serde::Deserialize;

use crate::model::{Auth, Method, Param, Request, Sensitive};
use crate::new_collection::is_possible_name;
use crate::vars::{Piece, parse};

/// The smallest and largest [`Settings::font_size`] the app uses.
pub const FONT_SIZES: RangeInclusive<u16> = 10..=24;

/// The narrowest and widest sidebar, in logical pixels.
pub const SIDEBAR_WIDTHS: RangeInclusive<f32> = 160.0..=480.0;

/// The smallest and largest share of a tab's height its request editor takes.
pub const EDITOR_RATIOS: RangeInclusive<f32> = 0.15..=0.85;

/// How many collections [`State::recent_collections`] keeps.
pub const RECENT_COLLECTIONS: usize = 8;

/// Which theme the app uses.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    /// Follow the OS setting, also while the app runs.
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeChoice {
    /// The name in the settings file.
    pub fn name(self) -> &'static str {
        match self {
            ThemeChoice::System => "system",
            ThemeChoice::Light => "light",
            ThemeChoice::Dark => "dark",
        }
    }
}

/// What the user chooses. The file can be edited by hand: a key that is
/// missing has its default, and one this version does not know is ignored.
#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: ThemeChoice,
    /// The size of the UI's text, in logical pixels; everything else scales
    /// with it.
    pub font_size: u16,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            theme: ThemeChoice::default(),
            font_size: 14,
        }
    }
}

impl Settings {
    /// [`font_size`](Self::font_size) within [`FONT_SIZES`].
    pub fn effective_font_size(&self) -> u16 {
        self.font_size.clamp(*FONT_SIZES.start(), *FONT_SIZES.end())
    }
}

/// The window as the user left it.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(default)]
pub struct State {
    /// The folder of the collection to reopen at start.
    pub last_collection: Option<String>,
    /// Collection folders opened before, the latest first, at most
    /// [`RECENT_COLLECTIONS`].
    pub recent_collections: Vec<String>,
    /// The file stem of the active environment of each recent collection
    /// that has one, by the collection's folder
    /// ([Q20](../../../docs/open-questions.md#q20)).
    pub environments: BTreeMap<String, String>,
    /// In logical pixels.
    pub sidebar_width: f32,
    /// The share of a tab's height its request editor takes.
    pub editor_ratio: f32,
    /// Index in `tabs`.
    pub active_tab: usize,
    pub tabs: Vec<Draft>,
}

impl Default for State {
    fn default() -> Self {
        State {
            last_collection: None,
            recent_collections: Vec::new(),
            environments: BTreeMap::new(),
            sidebar_width: 240.0,
            editor_ratio: 0.4,
            active_tab: 0,
            tabs: Vec::new(),
        }
    }
}

impl State {
    /// The state with every number in its range, whatever the file said.
    pub fn sane(mut self) -> Self {
        let default = State::default();
        let fix = |value: f32, range: RangeInclusive<f32>, default: f32| {
            if value.is_finite() {
                value.clamp(*range.start(), *range.end())
            } else {
                default
            }
        };
        self.sidebar_width = fix(self.sidebar_width, SIDEBAR_WIDTHS, default.sidebar_width);
        self.editor_ratio = fix(self.editor_ratio, EDITOR_RATIOS, default.editor_ratio);
        self.active_tab = self.active_tab.min(self.tabs.len().saturating_sub(1));
        self.keep_recent();
        self
    }

    /// The collection in `folder` was opened: it is the one to reopen, and
    /// the first of the recent ones.
    pub fn opened(&mut self, folder: &str) {
        self.recent_collections.retain(|recent| recent != folder);
        self.recent_collections.insert(0, folder.to_owned());
        self.keep_recent();
        self.last_collection = Some(folder.to_owned());
    }

    /// Forgets the collections that are no longer recent.
    fn keep_recent(&mut self) {
        self.recent_collections.truncate(RECENT_COLLECTIONS);
        let recent = &self.recent_collections;
        self.environments
            .retain(|folder, _| recent.contains(folder));
    }

    /// The environment chosen for the collection in `folder`. It may not be
    /// in the collection any more
    /// ([`active`](crate::view::environments::active)).
    pub fn environment(&self, folder: &str) -> Option<&str> {
        self.environments.get(folder).map(String::as_str)
    }

    /// Makes `stem` the active environment of the collection in `folder`,
    /// or none.
    pub fn choose_environment(&mut self, folder: &str, stem: Option<&str>) {
        match stem {
            Some(stem) => {
                self.environments.insert(folder.to_owned(), stem.to_owned());
            }
            None => {
                self.environments.remove(folder);
            }
        }
    }
}

/// An open tab: the part of its request the editor shows, and the request
/// of the collection it shows, if any.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Draft {
    pub method: String,
    /// The request's `url`, without its params. A draft of an earlier
    /// version has its whole URL here, params and all.
    pub url: String,
    pub query: Vec<Param>,
    pub headers: Vec<Param>,
    /// Without the credential and the user name, unless they are only
    /// `{{variables}}`.
    pub auth: Auth,
    /// The path of its request in [`State::last_collection`]; `None` for a
    /// request that is not in the collection.
    pub request: Option<String>,
}

impl Draft {
    /// A draft of a method and a URL as typed, without the text that may be
    /// a secret ([Q34](../../../docs/open-questions.md#q34)): the
    /// `user:password@` and the value of a param with a name like `api_key`.
    pub fn new(method: &str, url: &str) -> Self {
        Draft {
            method: method.to_owned(),
            url: without_secrets(url),
            ..Draft::default()
        }
    }

    /// What is kept of `request` (Q34): its method, its URL as for
    /// [`Draft::new`], and its params and headers, each with its value
    /// dropped when its name may be a secret's. `{{name}}` stays a name, and
    /// what is only variables is kept. An auth keeps its credential, and the
    /// user name of a Basic one (some APIs take their key there), only when
    /// they are variables.
    pub fn of(request: &Request) -> Self {
        let rows = |rows: &[Param]| {
            rows.iter()
                .map(|row| Param {
                    value: if is_possible_name(&row.name) && !is_only_variables(&row.value) {
                        String::new()
                    } else {
                        row.value.clone()
                    },
                    ..row.clone()
                })
                .collect()
        };
        Draft {
            query: rows(&request.query),
            headers: rows(&request.headers),
            auth: auth_without_secrets(&request.auth),
            ..Draft::new(request.method.as_str(), &request.url)
        }
    }

    /// The request the editor shows for this draft, named `name`: its
    /// method (`GET` if it is not a method), URL, params, headers and
    /// auth.
    pub fn to_request(&self, name: &str) -> Request {
        Request {
            method: Method::try_from(self.method.clone())
                .unwrap_or_else(|_| Request::new("").method),
            url: self.url.clone(),
            query: self.query.clone(),
            headers: self.headers.clone(),
            auth: self.auth.clone(),
            ..Request::new(name)
        }
    }
}

/// `url` without the text that may be a secret; what is only variables stays.
fn without_secrets(url: &str) -> String {
    let url = match userinfo(url) {
        Some(range) if !is_only_variables(&url[range.start..range.end - 1]) => {
            without_userinfo(url)
        }
        _ => url.to_owned(),
    };
    let (base, params) = url.split_at(url.find(['?', '#']).unwrap_or(url.len()));
    let mut out = base.to_owned();
    // A fragment can have params too: `#access_token=...`.
    for param in params.split_inclusive(['&', '#']) {
        let end = param.find(['&', '#']).unwrap_or(param.len());
        match param[..end].find('=') {
            Some(at)
                if is_possible_name(&param[..at]) && !is_only_variables(&param[at + 1..end]) =>
            {
                out.push_str(&param[..=at]);
                out.push_str(&param[end..]);
            }
            _ => out.push_str(param),
        }
    }
    out
}

/// `auth` without its credential and its user name; what is only variables
/// stays.
fn auth_without_secrets(auth: &Auth) -> Auth {
    let mut auth = auth.clone();
    if let Some(credential) = auth.credential_mut()
        && !is_only_variables(credential.expose())
    {
        *credential = Sensitive::default();
    }
    if let Auth::Basic { username, .. } = &mut auth
        && !is_only_variables(username)
    {
        username.clear();
    }
    auth
}

/// Whether `template` has no text of its own, but for the `:` between a user
/// and a password.
fn is_only_variables(template: &str) -> bool {
    parse(template)
        .iter()
        .all(|(_, piece)| matches!(piece, Piece::Variable(_) | Piece::Text(":")))
}

/// `url` without its `user:password@`.
pub fn without_userinfo(url: &str) -> String {
    match userinfo(url) {
        Some(range) => format!("{}{}", &url[..range.start], &url[range.end..]),
        None => url.to_owned(),
    }
}

/// Where the `user:password@` of `url` is, with its `@`.
fn userinfo(url: &str) -> Option<Range<usize>> {
    // The first `/` is the scheme's only if it is the first of `//`: a later
    // `://` belongs to a path or a query.
    let start = match url.find(['/', '?', '#']) {
        Some(at) if url[at..].starts_with("//") => at + 2,
        _ => 0,
    };
    let authority = url[start..].split(['/', '?', '#']).next().unwrap_or("");
    authority.rfind('@').map(|at| start..start + at + 1)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drafts_drop_the_userinfo() {
        let kept = |url| Draft::new("GET", url).url;
        assert_eq!(kept("https://ana:s3cret@host/a?b=1"), "https://host/a?b=1");
        assert_eq!(kept("ana:p@ss@host:8080"), "host:8080");
        assert_eq!(kept("https://token@host#f"), "https://host#f");
        assert_eq!(kept("//ana:pw@host/a"), "//host/a");
        assert_eq!(kept("ana:pw@host?next=http://x"), "host?next=http://x");
        for url in [
            "",
            "{{base}}/users?mail=ana@example.com",
            "https://host/@ana",
            "https://host?next=http://a@b",
            "host?next=http://a@b",
            "https://{{user}}:{{password}}@host/a",
        ] {
            assert_eq!(kept(url), url);
        }
        assert_eq!(kept("https://ana:{{password}}@host"), "https://host");
        assert_eq!(kept(r"https://\{{user}}@host"), "https://host");
    }

    #[test]
    fn drafts_drop_the_params_that_may_be_secrets() {
        let kept = |url| Draft::new("GET", url).url;
        for (url, left) in [
            ("host?api_key=abc123&page=2", "host?api_key=&page=2"),
            (
                "host?page=2&X-Amz-Signature=a=b?c#top",
                "host?page=2&X-Amz-Signature=#top",
            ),
            ("{{base}}?token=abc{{id}}", "{{base}}?token="),
            ("host?token=!!", "host?token="),
            (
                "host/cb#access_token=abc&state=1",
                "host/cb#access_token=&state=1",
            ),
            (
                "https://ana:pw@host?password=ñ&q=ñ",
                "https://host?password=&q=ñ",
            ),
        ] {
            assert_eq!(kept(url), left);
        }
        for url in [
            "host?api_key={{key}}&page=2",
            "host?token&token=&&q=1",
            "host/token=a?token_type=bearer&max_tokens=5",
            "host?",
        ] {
            assert_eq!(kept(url), url);
        }
    }

    #[test]
    fn drafts_keep_an_auth_without_its_credential() {
        let basic = |username: &str, password: &str| Auth::Basic {
            username: username.into(),
            password: Sensitive::new(password),
        };
        let key = |value: &str| Auth::ApiKey {
            name: "X-Api-Key".into(),
            value: Sensitive::new(value),
            location: crate::model::ApiKeyLocation::Query,
        };
        for (auth, kept) in [
            (Auth::Inherit, Auth::Inherit),
            (Auth::None, Auth::None),
            (basic("ada", "{{password}}"), basic("", "{{password}}")),
            (basic("{{user}}", "s3cr3t"), basic("{{user}}", "")),
            (key("s3cr3t"), key("")),
            (key("s3cr3t{{x}}"), key("")),
            (key("{{key}}"), key("{{key}}")),
        ] {
            let request = Request {
                auth,
                ..Request::new("R")
            };
            let draft = Draft::of(&request);
            assert_eq!(draft.auth, kept);
            assert_eq!(draft.to_request("R").auth, kept);
        }
    }

    #[test]
    fn drafts_keep_params_and_headers_without_what_may_be_secrets() {
        let request = Request {
            query: vec![
                Param::new("page", "2"),
                Param::new("api_key", "abc"),
                Param {
                    enabled: false,
                    ..Param::new("token", "{{token}}")
                },
            ],
            headers: vec![
                Param::new("Accept", "application/json"),
                Param::new("Authorization", "Bearer abc"),
                Param::new("X-Api-Key", "{{key}}"),
                Param::new("Cookie", "a=1"),
            ],
            url: "https://ana:pw@host/a".into(),
            ..Request::new("R")
        };
        let draft = Draft::of(&request);
        assert_eq!(draft.url, "https://host/a");
        let values = |rows: &[Param]| rows.iter().map(|r| r.value.clone()).collect::<Vec<_>>();
        assert_eq!(values(&draft.query), ["2", "", "{{token}}"]);
        assert!(!draft.query[2].enabled);
        assert_eq!(
            values(&draft.headers),
            ["application/json", "", "{{key}}", ""]
        );
        let back = draft.to_request("R");
        assert_eq!(
            (back.url.as_str(), back.headers.len()),
            ("https://host/a", 4)
        );
        assert_eq!(Draft::default().to_request("").method.as_str(), "GET");
    }

    #[test]
    fn a_state_out_of_range_is_fixed() {
        let state = State {
            sidebar_width: 9000.0,
            editor_ratio: f32::NAN,
            active_tab: 7,
            tabs: vec![Draft::default(); 2],
            ..State::default()
        }
        .sane();
        assert_eq!(state.sidebar_width, 480.0);
        assert_eq!(state.editor_ratio, State::default().editor_ratio);
        assert_eq!(state.active_tab, 1);
        assert_eq!(State::default().sane(), State::default());
    }

    #[test]
    fn opened_collections_are_recent() {
        let mut state = State::default();
        for folder in ["a", "b", "a"] {
            state.opened(folder);
        }
        assert_eq!(state.recent_collections, ["a", "b"]);
        assert_eq!(state.last_collection.as_deref(), Some("a"));
        for n in 0..20 {
            state.opened(&n.to_string());
        }
        assert_eq!(state.recent_collections.len(), RECENT_COLLECTIONS);
        assert_eq!(state.recent_collections[0], "19");
        let long = State {
            recent_collections: vec![String::new(); 30],
            ..State::default()
        };
        assert_eq!(long.sane().recent_collections.len(), RECENT_COLLECTIONS);
    }

    #[test]
    fn each_recent_collection_has_its_environment() {
        let mut state = State::default();
        for folder in ["a", "b"] {
            state.opened(folder);
            state.choose_environment(folder, Some("ci"));
        }
        state.choose_environment("a", Some("local"));
        state.choose_environment("b", None);
        assert_eq!(
            (state.environment("a"), state.environment("b")),
            (Some("local"), None)
        );
        // `a` is the second: it goes when these fill the rest of the list.
        for n in 1..RECENT_COLLECTIONS {
            assert_eq!(state.environment("a"), Some("local"));
            state.opened(&n.to_string());
        }
        assert_eq!(state.environment("a"), None);
        assert!(state.environments.is_empty());
    }

    #[test]
    fn the_font_size_stays_in_range() {
        let size = |font_size| {
            Settings {
                font_size,
                ..Settings::default()
            }
            .effective_font_size()
        };
        assert_eq!((size(0), size(14), size(900)), (10, 14, 24));
    }
}
