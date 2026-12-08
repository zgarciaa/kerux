//! What the desktop app keeps between runs: the user's [`Settings`] and the
//! [`State`] of the window. Both live in the platform's config folder, never
//! in a collection (Q20); `kerux-storage` reads and writes the files.

use std::ops::RangeInclusive;

use serde::Deserialize;

/// The smallest and largest [`Settings::font_size`] the app uses.
pub const FONT_SIZES: RangeInclusive<u16> = 10..=24;

/// The narrowest and widest sidebar, in logical pixels.
pub const SIDEBAR_WIDTHS: RangeInclusive<f32> = 160.0..=480.0;

/// The smallest and largest share of a tab's height its request editor takes.
pub const EDITOR_RATIOS: RangeInclusive<f32> = 0.15..=0.85;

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
        self
    }
}

/// An open tab that is not a request of the collection.
#[derive(Clone, Debug, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Draft {
    pub method: String,
    pub url: String,
}

impl Draft {
    /// What is kept of a draft: its method and its URL as typed (`{{name}}`
    /// stays a name), without the user and password a URL can carry (Q34).
    pub fn new(method: &str, url: &str) -> Self {
        Draft {
            method: method.to_owned(),
            url: without_userinfo(url),
        }
    }
}

/// `url` without its `user:password@`.
pub fn without_userinfo(url: &str) -> String {
    // The first `/` is the scheme's only if it is the first of `//`: a later
    // `://` belongs to a path or a query.
    let start = match url.find(['/', '?', '#']) {
        Some(at) if url[at..].starts_with("//") => at + 2,
        _ => 0,
    };
    let authority = url[start..].split(['/', '?', '#']).next().unwrap_or("");
    match authority.rfind('@') {
        Some(at) => format!("{}{}", &url[..start], &url[start + at + 1..]),
        None => url.to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drafts_drop_the_userinfo_only() {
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
        ] {
            assert_eq!(kept(url), url);
        }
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
