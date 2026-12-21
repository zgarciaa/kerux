//! The auth editor: which kind of auth is set and its fields, the auths of
//! the other kinds kept while the editor switches between them, when a
//! credential is hidden, and what the editor says of the place it is in:
//! where an inherited auth comes from and which variables are secrets.

use std::collections::BTreeMap;
use std::fmt;

use crate::model::{ApiKeyLocation, Auth, Collection, Item, Sensitive};
use crate::vars::{Binding, Piece, Scope, Source, parse};
use crate::view::editor::Resolvable;

/// The kinds of auth the editor offers, by the spec's `type`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Inherit,
    None,
    Bearer,
    Basic,
    ApiKey,
}

impl Kind {
    /// In the selector's order. The collection's own auth goes without the
    /// first: it has nothing to inherit from.
    pub const ALL: [Kind; 5] = [
        Kind::Inherit,
        Kind::None,
        Kind::Bearer,
        Kind::Basic,
        Kind::ApiKey,
    ];

    pub fn of(auth: &Auth) -> Kind {
        match auth {
            Auth::Inherit => Kind::Inherit,
            Auth::None => Kind::None,
            Auth::Bearer { .. } => Kind::Bearer,
            Auth::Basic { .. } => Kind::Basic,
            Auth::ApiKey { .. } => Kind::ApiKey,
        }
    }

    /// What the selector shows.
    pub fn label(self) -> &'static str {
        match self {
            Kind::Inherit => "Inherit",
            Kind::None => "No auth",
            Kind::Bearer => "Bearer token",
            Kind::Basic => "Basic",
            Kind::ApiKey => "API key",
        }
    }

    /// The text fields of this kind, in order.
    pub fn fields(self) -> &'static [Field] {
        match self {
            Kind::Inherit | Kind::None => &[],
            Kind::Bearer => &[Field::Token],
            Kind::Basic => &[Field::Username, Field::Password],
            Kind::ApiKey => &[Field::Name, Field::Value],
        }
    }

    /// An auth of this kind with nothing filled in.
    pub fn empty(self) -> Auth {
        match self {
            Kind::Inherit => Auth::Inherit,
            Kind::None => Auth::None,
            Kind::Bearer => Auth::Bearer {
                token: Sensitive::default(),
            },
            Kind::Basic => Auth::Basic {
                username: String::new(),
                password: Sensitive::default(),
            },
            Kind::ApiKey => Auth::ApiKey {
                name: String::new(),
                value: Sensitive::default(),
                location: ApiKeyLocation::Header,
            },
        }
    }
}

/// A text field of an auth.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Field {
    Token,
    Username,
    Password,
    /// The header or query param of an API key.
    Name,
    /// The API key.
    Value,
}

impl Field {
    pub const ALL: [Field; 5] = [
        Field::Token,
        Field::Username,
        Field::Password,
        Field::Name,
        Field::Value,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Field::Token => "Token",
            Field::Username => "Username",
            Field::Password => "Password",
            Field::Name => "Name",
            Field::Value => "Key",
        }
    }

    /// Whether the field holds the credential: hidden, and kept in the
    /// keychain when it is typed as text.
    pub fn is_credential(self) -> bool {
        matches!(self, Field::Token | Field::Password | Field::Value)
    }

    /// The field's text; `None` when `auth` is of another kind.
    pub fn get(self, auth: &Auth) -> Option<&str> {
        match (self, auth) {
            (Field::Token, Auth::Bearer { token }) => Some(token.expose()),
            (Field::Username, Auth::Basic { username, .. }) => Some(username),
            (Field::Password, Auth::Basic { password, .. }) => Some(password.expose()),
            (Field::Name, Auth::ApiKey { name, .. }) => Some(name),
            (Field::Value, Auth::ApiKey { value, .. }) => Some(value.expose()),
            _ => None,
        }
    }

    /// Sets the field's text. Returns whether it changed; an auth of another
    /// kind does not.
    pub fn set(self, auth: &mut Auth, text: &str) -> bool {
        if self.get(auth).is_none_or(|was| was == text) {
            return false;
        }
        match (self, auth) {
            (Field::Token, Auth::Bearer { token: field })
            | (
                Field::Password,
                Auth::Basic {
                    password: field, ..
                },
            )
            | (Field::Value, Auth::ApiKey { value: field, .. }) => *field = Sensitive::new(text),
            (
                Field::Username,
                Auth::Basic {
                    username: field, ..
                },
            )
            | (Field::Name, Auth::ApiKey { name: field, .. }) => *field = text.to_owned(),
            _ => return false,
        }
        true
    }
}

/// The auths of the kinds that are not selected, kept until the auth is
/// saved, as [`super::body::Kept`] keeps the bodies.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Kept {
    /// At most one per kind.
    auths: Vec<Auth>,
}

/// Makes `auth` one of `kind`: the one kept for it, or an empty one, and
/// keeps the one it was. Returns whether the kind changed.
pub fn switch(auth: &mut Auth, kept: &mut Kept, kind: Kind) -> bool {
    if Kind::of(auth) == kind {
        return false;
    }
    let new = match kept.auths.iter().position(|auth| Kind::of(auth) == kind) {
        Some(index) => kept.auths.remove(index),
        None => kind.empty(),
    };
    kept.auths.push(std::mem::replace(auth, new));
    true
}

/// Whether the text of a credential field is hidden: always, but when it is
/// only `{{variables}}`, which say where the credential is and not what it
/// is.
pub fn is_hidden(text: &str) -> bool {
    let pieces = parse(text);
    pieces.is_empty()
        || pieces
            .iter()
            .any(|(_, piece)| matches!(piece, Piece::Text(_)))
}

/// What the editor knows of where the auth is: at a request, a folder or
/// the collection.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AuthPlace {
    /// `None` when no collection is open.
    inherited: Option<Inherited>,
    /// The variables that are secrets here, each with the environment that
    /// declares it (`None`: the collection).
    secrets: BTreeMap<String, Option<String>>,
}

/// The auth that `inherit` stands for, and where it is set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inherited {
    pub kind: Kind,
    pub from: From,
}

/// Where an inherited auth is set, by the name the tree shows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum From {
    Folder(String),
    Collection(String),
}

impl fmt::Display for From {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            From::Folder(name) => write!(f, "the folder “{name}”"),
            From::Collection(name) => write!(f, "the collection “{name}”"),
        }
    }
}

impl fmt::Display for Inherited {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.kind {
            Kind::None | Kind::Inherit => write!(f, "No auth is sent: {} has none.", self.from),
            kind => write!(f, "{}, set in {}.", kind.label(), self.from),
        }
    }
}

impl AuthPlace {
    /// The place of what `scope` was narrowed to, in `collection`.
    pub fn new(scope: &Scope<'_>, collection: &Collection) -> Self {
        let (source, auth) = scope.inherited_auth();
        let from = match source {
            Source::Folder(path) => {
                let path = path.trim_end_matches('/');
                From::Folder(match collection.item(path) {
                    Some(Item::Folder(folder)) => folder
                        .file
                        .name
                        .clone()
                        .unwrap_or_else(|| folder.dir_name.clone()),
                    _ => path.to_owned(),
                })
            }
            _ => From::Collection(collection.file.name.clone()),
        };
        let secrets = scope
            .names()
            .into_iter()
            .filter_map(|name| match scope.get(name)? {
                (Source::Environment(stem), Binding::Secret(_)) => {
                    Some((name.to_owned(), Some(stem.clone())))
                }
                (_, Binding::Secret(_)) => Some((name.to_owned(), None)),
                _ => None,
            })
            .collect();
        AuthPlace {
            inherited: Some(Inherited {
                kind: Kind::of(auth),
                from,
            }),
            secrets,
        }
    }

    /// What `inherit` stands for here; `None` when no collection is open.
    pub fn inherited(&self) -> Option<&Inherited> {
        self.inherited.as_ref()
    }

    /// The secret whose value the credential `text` is: the only variable in
    /// it, when that is a secret here. Its name, and the environment that
    /// declares it (`None`: the collection).
    pub fn secret_in<'a>(&'a self, text: &str) -> Option<(&'a str, Option<&'a str>)> {
        let mut names = parse(text)
            .into_iter()
            .filter_map(|(_, piece)| match piece {
                Piece::Variable(name) => Some(name),
                Piece::Text(_) => None,
            });
        let name = names.next()?;
        if names.next().is_some() {
            return None;
        }
        let (name, environment) = self.secrets.get_key_value(name)?;
        Some((name, environment.as_deref()))
    }
}

/// What the editor shows of the place of an auth or a request: which
/// variables resolve, and what [`AuthPlace`] holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EditorPlace {
    pub resolvable: Resolvable,
    pub auth: AuthPlace,
}

impl EditorPlace {
    pub fn new(scope: &Scope<'_>, collection: &Collection) -> Self {
        EditorPlace {
            resolvable: Resolvable::new(scope),
            auth: AuthPlace::new(scope, collection),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{SecretRef, Variable, Variables};
    use crate::view::tree::tests::{collection, entry, folder, request};

    fn bearer(token: &str) -> Auth {
        Auth::Bearer {
            token: Sensitive::new(token),
        }
    }

    #[test]
    fn switching_keeps_each_kind() {
        let mut auth = bearer("{{token}}");
        let mut kept = Kept::default();
        assert!(!switch(&mut auth, &mut kept, Kind::Bearer));
        assert!(switch(&mut auth, &mut kept, Kind::Basic));
        assert_eq!(auth, Kind::Basic.empty());
        assert!(Field::Username.set(&mut auth, "ada"));
        assert!(switch(&mut auth, &mut kept, Kind::Inherit));
        assert_eq!(auth, Auth::Inherit);
        assert!(switch(&mut auth, &mut kept, Kind::Bearer));
        assert_eq!(auth, bearer("{{token}}"));
        assert!(switch(&mut auth, &mut kept, Kind::Basic));
        assert_eq!(Field::Username.get(&auth), Some("ada"));
    }

    #[test]
    fn fields_read_and_change_their_kind_only() {
        for kind in Kind::ALL {
            let mut auth = kind.empty();
            assert_eq!(Kind::of(&auth), kind);
            for field in Field::ALL {
                let has = kind.fields().contains(&field);
                assert_eq!(field.get(&auth), has.then_some(""), "{kind:?} {field:?}");
                assert_eq!(field.set(&mut auth, "x"), has, "{kind:?} {field:?}");
                assert_eq!(field.get(&auth), has.then_some("x"), "{kind:?} {field:?}");
                // The same text again is no change.
                assert!(!field.set(&mut auth, "x"));
            }
        }
    }

    #[test]
    fn only_variables_are_not_hidden() {
        for text in ["", "s3cr3t", "a{{b}}", "{{ b }}", r"\{{b}}", "{{b"] {
            assert!(is_hidden(text), "{text}");
        }
        for text in ["{{b}}", "{{a}}{{b}}"] {
            assert!(!is_hidden(text), "{text}");
        }
    }

    #[test]
    fn a_place_says_where_the_auth_comes_from_and_which_names_are_secrets() {
        let mut c = collection(vec![
            entry("a.toml", request("A", "GET", "/"), b"a"),
            folder(
                "users",
                Some("Users"),
                vec![folder(
                    "admin",
                    None,
                    vec![entry("b.toml", request("B", "GET", "/"), b"b")],
                )],
            ),
        ]);
        c.file.name = "Demo".into();
        c.file
            .variables
            .insert("token", Variable::Secret(SecretRef::default()));
        c.file
            .variables
            .insert("host", Variable::Value("a.test".into()));
        let cli = Variables::default();
        let inherited = |c: &Collection, path: &str| {
            let scope = Scope::new(c, None, &cli).unwrap();
            let scope = scope.for_request(path).unwrap().0;
            AuthPlace::new(&scope, c).inherited().unwrap().to_string()
        };
        let none = "No auth is sent: the collection “Demo” has none.";
        assert_eq!(inherited(&c, "a.toml"), none);
        let Item::Folder(users) = &mut c.items[1] else {
            unreachable!()
        };
        users.file.auth = Kind::Basic.empty();
        assert_eq!(inherited(&c, "a.toml"), none);
        assert_eq!(
            inherited(&c, "users/admin/b.toml"),
            "Basic, set in the folder “Users”."
        );

        let scope = Scope::new(&c, None, &cli).unwrap();
        // A folder does not inherit from itself.
        let of = |path| AuthPlace::new(&scope.for_folder(path).unwrap(), &c);
        assert_eq!(of("users").inherited().unwrap().to_string(), none);
        assert_eq!(
            of("users/admin/").inherited().unwrap().to_string(),
            "Basic, set in the folder “Users”."
        );
        assert!(scope.for_folder("a.toml").is_none());

        let place = AuthPlace::new(&scope, &c);
        assert_eq!(place.secret_in("{{token}}"), Some(("token", None)));
        assert_eq!(place.secret_in("Key {{token}}"), Some(("token", None)));
        for text in ["", "token", "{{host}}", "{{other}}", "{{token}}{{host}}"] {
            assert_eq!(place.secret_in(text), None, "{text}");
        }
    }
}
