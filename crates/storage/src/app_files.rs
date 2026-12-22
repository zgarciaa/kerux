//! The desktop app's two files in the user's config folder:
//!
//! - `settings.toml` ([`Settings`]) belongs to the user: Kerux changes the
//!   value that changed and keeps the rest of the file, comments included.
//!   A file it cannot read is an error, never overwritten.
//! - `state.toml` ([`State`]) belongs to Kerux, which rewrites it whole. On
//!   Unix only its owner can read it: it has the URLs of unsaved requests.

use std::fmt::{self, Write as _};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use kerux_core::app::{Settings, State};
use kerux_core::model::{ApiKeyLocation, Auth, Param};
use serde::de::DeserializeOwned;

use crate::history::create_private;
use crate::render::basic;
use crate::{atomic, edit};

/// The platform's config folder for Kerux (`%APPDATA%\kerux\config`,
/// `~/Library/Application Support/kerux`, `~/.config/kerux`). `None` when
/// the user has no home folder.
pub fn config_dir() -> Option<PathBuf> {
    let dirs = directories::ProjectDirs::from("", "", "kerux")?;
    Some(dirs.config_dir().to_owned())
}

/// A file that could not be read or written: its path and why.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AppFileError(pub String);

impl fmt::Display for AppFileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for AppFileError {}

/// The settings and state files of a folder, which is created by the first
/// save.
#[derive(Clone, Debug)]
pub struct AppFiles {
    settings: PathBuf,
    state: PathBuf,
}

impl AppFiles {
    pub fn new(dir: &Path) -> Self {
        AppFiles {
            settings: dir.join("settings.toml"),
            state: dir.join("state.toml"),
        }
    }

    /// The settings; the defaults when there is no file.
    pub fn load_settings(&self) -> Result<Settings, AppFileError> {
        load(&self.settings)
    }

    /// The state, with its numbers in range; the default when there is no
    /// file.
    pub fn load_state(&self) -> Result<State, AppFileError> {
        load(&self.state).map(State::sane)
    }

    /// Writes what differs from the file on disk.
    pub fn save_settings(&self, settings: &Settings) -> Result<(), AppFileError> {
        let path = &self.settings;
        let new = settings_text(settings);
        let text = match read(path)? {
            None => new,
            Some(existing) => {
                let old = settings_text(&parse(path, &existing)?);
                let text = edit::edit(&existing, &old, &new, &["theme", "font_size"])
                    .map_err(|err| error(path, err.message()))?;
                if text == existing {
                    return Ok(());
                }
                text
            }
        };
        save(path, &text)
    }

    pub fn save_state(&self, state: &State) -> Result<(), AppFileError> {
        save(&self.state, &state_text(state))
    }
}

fn settings_text(settings: &Settings) -> String {
    format!(
        "theme = {}\nfont_size = {}\n",
        basic(settings.theme.name()),
        settings.font_size
    )
}

fn state_text(state: &State) -> String {
    let mut out = String::from("# Written by Kerux: the window as it was left.\n");
    if let Some(folder) = &state.last_collection {
        let _ = writeln!(out, "last_collection = {}", basic(folder));
    }
    if !state.recent_collections.is_empty() {
        let recent: Vec<String> = state.recent_collections.iter().map(|f| basic(f)).collect();
        let _ = writeln!(out, "recent_collections = [{}]", recent.join(", "));
    }
    if !state.environments.is_empty() {
        let environments = state.environments.iter();
        let environments: Vec<String> = environments
            .map(|(folder, stem)| format!("{} = {}", basic(folder), basic(stem)))
            .collect();
        let _ = writeln!(out, "environments = {{ {} }}", environments.join(", "));
    }
    // `{:?}` always has a decimal point, which makes it a TOML float.
    let _ = writeln!(out, "sidebar_width = {:?}", state.sidebar_width);
    let _ = writeln!(out, "editor_ratio = {:?}", state.editor_ratio);
    let _ = writeln!(out, "active_tab = {}", state.active_tab);
    for tab in &state.tabs {
        let _ = write!(
            out,
            "\n[[tabs]]\nmethod = {}\nurl = {}\n",
            basic(&tab.method),
            basic(&tab.url)
        );
        rows(&mut out, "query", &tab.query);
        rows(&mut out, "headers", &tab.headers);
        auth(&mut out, &tab.auth);
        if let Some(request) = &tab.request {
            let _ = writeln!(out, "request = {}", basic(request));
        }
    }
    out
}

/// `key = [{ name = "…", value = "…" }, …]`, with `enabled = false` on the
/// disabled rows; nothing when there are none.
fn rows(out: &mut String, key: &str, rows: &[Param]) {
    if rows.is_empty() {
        return;
    }
    let rows: Vec<String> = rows
        .iter()
        .map(|row| {
            let off = if row.enabled { "" } else { ", enabled = false" };
            format!(
                "{{ name = {}, value = {}{off} }}",
                basic(&row.name),
                basic(&row.value)
            )
        })
        .collect();
    let _ = writeln!(out, "{key} = [{}]", rows.join(", "));
}

/// `auth = { type = "…", … }`, with the fields of a request file; nothing for
/// an inherited one.
fn auth(out: &mut String, auth: &Auth) {
    let fields = match auth {
        Auth::Inherit => return,
        Auth::None => "type = \"none\"".to_owned(),
        Auth::Bearer { token } => format!("type = \"bearer\", token = {}", basic(token.expose())),
        Auth::Basic { username, password } => format!(
            "type = \"basic\", username = {}, password = {}",
            basic(username),
            basic(password.expose())
        ),
        Auth::ApiKey {
            name,
            value,
            location,
        } => {
            let place = match location {
                ApiKeyLocation::Header => "header",
                ApiKeyLocation::Query => "query",
            };
            format!(
                "type = \"api_key\", name = {}, value = {}, in = \"{place}\"",
                basic(name),
                basic(value.expose())
            )
        }
    };
    let _ = writeln!(out, "auth = {{ {fields} }}");
}

fn error(path: &Path, why: impl fmt::Display) -> AppFileError {
    AppFileError(format!("{}: {why}", path.display()))
}

fn read(path: &Path) -> Result<Option<String>, AppFileError> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(err) => Err(error(path, err)),
    }
}

fn parse<T: DeserializeOwned>(path: &Path, text: &str) -> Result<T, AppFileError> {
    toml::from_str(text).map_err(|err| {
        let line = err
            .span()
            .map(|span| text[..span.start].matches('\n').count() + 1);
        let why = err.message().trim_end();
        match line {
            Some(line) => error(path, format_args!("line {line}: {why}")),
            None => error(path, why),
        }
    })
}

fn load<T: DeserializeOwned + Default>(path: &Path) -> Result<T, AppFileError> {
    match read(path)? {
        Some(text) => parse(path, &text),
        None => Ok(T::default()),
    }
}

/// An atomic write that keeps the file's permissions; a new file is its
/// owner's only.
fn save(path: &Path, text: &str) -> Result<(), AppFileError> {
    create_private(path)
        .and_then(|()| atomic::write(path, text.as_bytes()))
        .map_err(|err| error(path, err))
}

#[cfg(test)]
mod tests {
    use kerux_core::app::{Draft, ThemeChoice};
    use kerux_core::model::Sensitive;

    use super::*;

    /// A folder that does not exist yet.
    fn scratch(test: &str) -> PathBuf {
        let dir = std::env::temp_dir()
            .join("kerux-storage-app-files")
            .join(format!("{test}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn missing_files_are_the_defaults() {
        let files = AppFiles::new(&scratch("missing"));
        assert_eq!(files.load_settings(), Ok(Settings::default()));
        assert_eq!(files.load_state(), Ok(State::default()));
    }

    #[test]
    fn both_files_round_trip() {
        let dir = scratch("round-trip");
        let files = AppFiles::new(&dir);
        let settings = Settings {
            theme: ThemeChoice::Dark,
            font_size: 16,
        };
        files.save_settings(&settings).unwrap();
        assert_eq!(files.load_settings(), Ok(settings));
        assert_eq!(
            fs::read_to_string(dir.join("settings.toml")).unwrap(),
            "theme = \"dark\"\nfont_size = 16\n"
        );

        let with_auth = |auth| Draft {
            auth,
            ..Draft::new("GET", "{{base}}")
        };
        let state = State {
            last_collection: Some(r#"C:\apis\"one""#.into()),
            recent_collections: vec![r#"C:\apis\"one""#.into(), "/srv/two".into()],
            environments: [
                (r#"C:\apis\"one""#.to_owned(), "ci".to_owned()),
                ("/srv/two".to_owned(), "crear-sesión".to_owned()),
            ]
            .into(),
            sidebar_width: 300.0,
            editor_ratio: 0.333,
            active_tab: 1,
            tabs: vec![
                with_auth(Auth::None),
                with_auth(Auth::Bearer {
                    token: Sensitive::new("{{token}}"),
                }),
                with_auth(Auth::Basic {
                    username: "{{user}}".into(),
                    password: Sensitive::default(),
                }),
                with_auth(Auth::ApiKey {
                    name: "X-\"Key\"".into(),
                    value: Sensitive::new("{{key}}"),
                    location: ApiKeyLocation::Query,
                }),
                Draft::new("GET", "{{base}}/users?q=ñ"),
                Draft::new("POST", "line\nbreak"),
                Draft {
                    request: Some("users/get-user.toml".into()),
                    ..Draft::new("GET", "{{base}}/users/1")
                },
                Draft {
                    query: vec![
                        Param::new("q", "a \"b\""),
                        Param {
                            enabled: false,
                            ..Param::new("page", "")
                        },
                    ],
                    headers: vec![Param::new("Accept", "*/*")],
                    ..Draft::new("GET", "{{base}}/search")
                },
            ],
        };
        files.save_state(&state).unwrap();
        assert_eq!(files.load_state(), Ok(state));
        // Saving again replaces it.
        files.save_state(&State::default()).unwrap();
        assert_eq!(files.load_state(), Ok(State::default()));
    }

    #[test]
    fn saving_settings_keeps_what_the_user_wrote() {
        let dir = scratch("keeps");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.toml");
        let text = "# mine\ntheme = 'light' # for now\nfuture = [1, 2]\n";
        fs::write(&path, text).unwrap();
        let files = AppFiles::new(&dir);

        let mut settings = files.load_settings().unwrap();
        files.save_settings(&settings).unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), text);

        settings.theme = ThemeChoice::Dark;
        files.save_settings(&settings).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            text.replace("'light'", "\"dark\"")
        );
    }

    #[test]
    fn broken_settings_are_reported_and_left_alone() {
        let dir = scratch("broken");
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.toml");
        let files = AppFiles::new(&dir);
        for text in ["font_size = 14\ntheme = \"blue\"\n", "\ntheme = \n"] {
            fs::write(&path, text).unwrap();
            let err = files.load_settings().unwrap_err();
            assert!(err.0.contains("settings.toml: line 2: "), "{err}");
            files.save_settings(&Settings::default()).unwrap_err();
            assert_eq!(fs::read_to_string(&path).unwrap(), text);
        }
    }

    #[cfg(unix)]
    #[test]
    fn only_the_owner_reads_the_state() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = scratch("mode");
        AppFiles::new(&dir).save_state(&State::default()).unwrap();
        let mode = fs::metadata(dir.join("state.toml"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}
