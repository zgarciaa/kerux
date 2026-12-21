//! A collection that is not on disk yet: what an importer gives, and
//! [`Commands::create_collection`](crate::Commands::create_collection)
//! writes.
//!
//! Its credentials can be text, as the imported file had them. No file may
//! hold one, so [`NewCollection::move_secrets`] turns them into secrets
//! before anything is written
//! ([Q32](../../../docs/open-questions.md#q32)).

use std::collections::{BTreeMap, BTreeSet, HashSet};

use crate::model::{
    Auth, Body, Collection, FolderFile, Item, Param, PartContent, Request, Scripts, SecretRef,
    Sensitive, Variable, VariableDecls, Variables,
};
use crate::vars::{Piece, env_var_name, parse};

/// Between the names of a place in the tree: `Users / Log in`.
pub const PLACE_SEPARATOR: &str = " / ";

/// The place of what belongs to the collection itself.
pub const TOP: &str = "collection";

/// The shortest secret value that is looked for in the rest of the
/// collection.
const MIN_DISTINCT: usize = 8;

#[derive(Clone, Debug, PartialEq)]
pub struct NewCollection {
    pub name: String,
    pub description: Option<String>,
    pub variables: VariableDecls,
    pub auth: Auth,
    pub scripts: Scripts,
    /// In display order.
    pub items: Vec<NewItem>,
    /// Variables, of any scope, that are known to hold a secret.
    pub secret_names: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum NewItem {
    Request(Request),
    Folder(NewFolder),
}

#[derive(Clone, Debug, PartialEq)]
pub struct NewFolder {
    /// With a name. Its `order` is ignored: `items` gives it.
    pub file: FolderFile,
    pub items: Vec<NewItem>,
}

/// What to do with the text that [`NewCollection::possible_secrets`] lists.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PossibleSecrets {
    /// Into secrets, as the credentials of an auth.
    Move,
    /// It stays in the files.
    Keep,
}

/// What [`NewCollection::move_secrets`] took out.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct MovedSecrets {
    /// Every secret that is now declared, by name. `None`: the imported file
    /// had no value for it.
    pub values: BTreeMap<String, Option<Sensitive>>,
    /// Where `{{name}}` took the place of a value but is only text, mostly
    /// descriptions and scripts: the place and the name.
    pub as_text: Vec<String>,
}

/// What a string of the collection is.
#[derive(Clone, Copy)]
enum Kind<'a> {
    /// A credential for certain, and what to call its secret.
    Credential(&'a str),
    /// The value of a header, param, field or part, and its name.
    Named(&'static str, &'a str),
    /// The value of a folder's or request's variable.
    Variable(&'a str),
    Template,
    /// Not a template.
    Text(&'static str),
}

type Visit<'v> = dyn FnMut(&str, Kind<'_>, &mut String) + 'v;

/// Every variable of every scope, with the values it has.
type Definitions = BTreeMap<String, Vec<String>>;

impl NewCollection {
    /// Where there is text that may be a secret, going by its name: a
    /// `Cookie` header, a `password` field, an `api_key` variable. Nobody
    /// but the user can tell.
    pub fn possible_secrets(&self) -> Vec<String> {
        // The walk is written once, for changes.
        let mut new = self.clone();
        let definitions = new.definitions();
        let sure = new.credential_names(&definitions, PossibleSecrets::Keep);
        let mut places = Vec::new();
        let mut listed = BTreeSet::new();
        for (name, variable) in self.variables.iter() {
            if let Variable::Value(value) = variable
                && is_possible_variable(name, value)
                && !sure.contains(name)
            {
                places.push(format!("{TOP}: variable `{name}`"));
                listed.insert(name.to_owned());
            }
        }
        let mut used = BTreeSet::new();
        new.walk(&mut |at, kind, value| match kind {
            Kind::Named(what, name) if is_possible_name(name) => {
                let shape = Shape::of(value);
                if shape.is_text() {
                    places.push(format!("{at}: {what} `{name}`"));
                } else if shape.is_variables() {
                    used.extend(shape.names);
                }
            }
            Kind::Variable(name) if is_possible_variable(name, value) && !sure.contains(name) => {
                places.push(format!("{at}: variable `{name}`"));
                listed.insert(name.to_owned());
            }
            _ => {}
        });
        // `X-Api-Key: {{value}}`: the variable may hold a key, whatever its
        // name.
        for name in closure(used, &definitions) {
            let has_text = definitions
                .get(&name)
                .is_some_and(|values| values.iter().any(|value| Shape::of(value).text));
            if has_text && !sure.contains(&name) && !listed.contains(&name) {
                places.push(format!("variable `{name}`"));
            }
        }
        places
    }

    /// Takes the credentials out of the collection: each one becomes
    /// `{{name}}`, with `name` declared as a secret of the collection. The
    /// same value becomes the same secret.
    ///
    /// Credentials are those of every auth, an `Authorization` header and
    /// [`secret_names`](NewCollection::secret_names), and the variables they
    /// use. One of those that the collection does not define is declared
    /// too: its value is a secret wherever it comes from.
    pub fn move_secrets(&mut self, possible: PossibleSecrets) -> MovedSecrets {
        let definitions = self.definitions();
        let names = self.credential_names(&definitions, possible);
        // The variables of folders and requests.
        let mut inner = BTreeSet::new();
        let mut taken: HashSet<String> = definitions.keys().map(|n| env_var_name(n)).collect();
        self.walk(&mut |_, kind, value| {
            if let Kind::Variable(name) = kind {
                inner.insert(name.to_owned());
            }
            if !matches!(kind, Kind::Text(_)) {
                taken.extend(Shape::of(value).names.iter().map(|n| env_var_name(n)));
            }
        });
        for value in definitions.values().flatten() {
            taken.extend(Shape::of(value).names.iter().map(|n| env_var_name(n)));
        }
        let mut mover = Mover {
            taken,
            by_value: BTreeMap::new(),
            values: BTreeMap::new(),
        };

        // The collection's own variables can be secrets themselves.
        let mut variables = self.variables.clone();
        for name in &names {
            match variables.get(name) {
                Some(Variable::Value(value)) if Shape::of(value).names.is_empty() => {
                    let value = plain(value);
                    // A folder's variable would hide it from its requests.
                    if !value.is_empty() && !inner.contains(name) {
                        mover.by_value.insert(value.clone(), name.clone());
                    }
                    let value = (!value.is_empty()).then(|| Sensitive::new(value));
                    mover.values.insert(name.clone(), value);
                }
                Some(Variable::Value(value)) => {
                    let value = mover.replace(name, value);
                    variables.insert(name, Variable::Value(value));
                }
                None if !inner.contains(name) => {
                    mover.values.insert(name.clone(), None);
                }
                Some(Variable::Secret(_)) | None => {}
            }
        }
        self.walk(&mut |_, kind, value| {
            let hint = match kind {
                Kind::Credential(hint) => hint,
                Kind::Variable(name) if names.contains(name) => name,
                Kind::Named(_, name)
                    if possible == PossibleSecrets::Move
                        && is_possible_name(name)
                        && Shape::of(value).is_text() =>
                {
                    name
                }
                _ => return,
            };
            *value = mover.replace(hint, value);
        });
        for name in mover.values.keys() {
            variables.insert(name, Variable::Secret(SecretRef::default()));
        }

        // The same values elsewhere: a token pasted in a URL or a body.
        let mut known: Vec<(&String, &String)> = mover
            .by_value
            .iter()
            .filter(|(value, _)| is_distinct(value))
            .collect();
        // One can be part of another.
        known.sort_by_key(|(value, _)| std::cmp::Reverse(value.len()));
        let mut as_text = Vec::new();
        let mut without_known = |at: &str, what: &str, is_template: bool, value: &mut String| {
            for (secret, name) in &known {
                if !value.contains(secret.as_str()) {
                    continue;
                }
                // After a backslash, `{{` is text.
                if !is_template || value.contains(&format!("\\{secret}")) {
                    as_text.push(format!("{at}: {what}, `{name}`"));
                }
                *value = value.replace(secret.as_str(), &variable(name));
            }
        };
        for (name, mut value) in variables
            .iter()
            .filter_map(|(name, variable)| match variable {
                Variable::Value(value) => Some((name.to_owned(), value.clone())),
                Variable::Secret(_) => None,
            })
            .collect::<Vec<_>>()
        {
            without_known(TOP, "a variable", true, &mut value);
            variables.insert(name, Variable::Value(value));
        }
        self.variables = variables;
        self.walk(&mut |at, kind, value| match kind {
            Kind::Text(what) => without_known(at, what, false, value),
            _ => without_known(at, "a field", true, value),
        });
        MovedSecrets {
            values: mover.values,
            as_text,
        }
    }

    /// The variables that the collection uses and does not define.
    pub fn undefined(&self) -> BTreeSet<String> {
        let mut new = self.clone();
        let definitions = new.definitions();
        let mut used: BTreeSet<String> = definitions
            .values()
            .flatten()
            .flat_map(|value| Shape::of(value).names)
            .collect();
        new.walk(&mut |_, kind, value| {
            if !matches!(kind, Kind::Text(_)) {
                used.extend(Shape::of(value).names);
            }
        });
        used.retain(|name| !definitions.contains_key(name));
        used
    }

    fn definitions(&mut self) -> Definitions {
        let mut out = Definitions::new();
        for (name, variable) in self.variables.iter() {
            let values = out.entry(name.to_owned()).or_default();
            if let Variable::Value(value) = variable {
                values.push(value.clone());
            }
        }
        self.walk(&mut |_, kind, value| {
            if let Kind::Variable(name) = kind {
                out.entry(name.to_owned()).or_default().push(value.clone());
            }
        });
        out
    }

    /// The variables that hold a credential. Scopes are not told apart: a
    /// name that is a credential in one request is one everywhere.
    fn credential_names(
        &mut self,
        definitions: &Definitions,
        possible: PossibleSecrets,
    ) -> BTreeSet<String> {
        let mut names = self.secret_names.clone();
        let possible = possible == PossibleSecrets::Move;
        if possible {
            names.extend(
                definitions
                    .iter()
                    .filter(|(name, values)| values.iter().any(|v| is_possible_variable(name, v)))
                    .map(|(name, _)| name.clone()),
            );
        }
        self.walk(&mut |_, kind, value| match kind {
            Kind::Credential(_) => names.extend(Shape::of(value).names),
            Kind::Named(_, name) if possible && is_possible_name(name) => {
                let shape = Shape::of(value);
                if shape.is_variables() {
                    let defined = |name: &String| definitions.contains_key(name);
                    names.extend(shape.names.into_iter().filter(defined));
                }
            }
            _ => {}
        });
        closure(names, definitions)
    }

    /// Every string but the collection's own variables.
    fn walk(&mut self, visit: &mut Visit<'_>) {
        if let Some(text) = &mut self.description {
            visit(TOP, Kind::Text("the description"), text);
        }
        walk_auth(TOP, &mut self.auth, visit);
        walk_scripts(TOP, &mut self.scripts, visit);
        walk_items("", &mut self.items, visit);
    }
}

fn walk_items(prefix: &str, items: &mut [NewItem], visit: &mut Visit<'_>) {
    for item in items {
        match item {
            NewItem::Request(request) => {
                let at = format!("{prefix}{}", request.name);
                walk_request(&at, request, visit);
            }
            NewItem::Folder(NewFolder { file, items }) => {
                let at = format!("{prefix}{}", file.name.as_deref().unwrap_or_default());
                if let Some(text) = &mut file.description {
                    visit(&at, Kind::Text("the description"), text);
                }
                walk_variables(&at, &mut file.variables, visit);
                walk_auth(&at, &mut file.auth, visit);
                walk_scripts(&at, &mut file.scripts, visit);
                walk_items(&format!("{at}{PLACE_SEPARATOR}"), items, visit);
            }
        }
    }
}

fn walk_request(at: &str, request: &mut Request, visit: &mut Visit<'_>) {
    if let Some(text) = &mut request.description {
        visit(at, Kind::Text("the description"), text);
    }
    visit(at, Kind::Template, &mut request.url);
    walk_params(at, "query param", &mut request.query, visit);
    for header in &mut request.headers {
        visit(at, Kind::Template, &mut header.name);
        let lower = header.name.to_ascii_lowercase();
        let kind = match lower.as_str() {
            "authorization" | "proxy-authorization" => Kind::Credential(&lower),
            _ => Kind::Named("header", &header.name),
        };
        visit(at, kind, &mut header.value);
    }
    walk_variables(at, &mut request.variables, visit);
    walk_auth(at, &mut request.auth, visit);
    walk_scripts(at, &mut request.scripts, visit);
    match &mut request.body {
        None => {}
        Some(Body::Json { content } | Body::Xml { content } | Body::Text { content, .. }) => {
            visit(at, Kind::Template, content);
        }
        Some(Body::Form { fields }) => walk_params(at, "form field", fields, visit),
        Some(Body::Multipart { parts }) => {
            for part in parts {
                visit(at, Kind::Template, &mut part.name);
                match &mut part.content {
                    PartContent::Text(text) => visit(at, Kind::Named("part", &part.name), text),
                    PartContent::File(path) => visit(at, Kind::Template, path),
                }
            }
        }
        Some(Body::File { path, .. }) => visit(at, Kind::Template, path),
    }
}

fn walk_params(at: &str, what: &'static str, params: &mut [Param], visit: &mut Visit<'_>) {
    for param in params {
        visit(at, Kind::Template, &mut param.name);
        visit(at, Kind::Named(what, &param.name), &mut param.value);
    }
}

fn walk_variables(at: &str, variables: &mut Variables, visit: &mut Visit<'_>) {
    for (name, value) in variables.iter_mut() {
        visit(at, Kind::Variable(name), value);
    }
}

fn walk_auth(at: &str, auth: &mut Auth, visit: &mut Visit<'_>) {
    let mut credential = |hint: &str, value: &mut Sensitive| {
        let mut text = value.expose().to_owned();
        visit(at, Kind::Credential(hint), &mut text);
        *value = Sensitive::new(text);
    };
    match auth {
        Auth::Inherit | Auth::None => {}
        Auth::Bearer { token } => credential("token", token),
        Auth::Basic { username, password } => {
            credential("password", password);
            visit(at, Kind::Template, username);
        }
        Auth::ApiKey { name, value, .. } => {
            credential(name, value);
            visit(at, Kind::Template, name);
        }
    }
}

fn walk_scripts(at: &str, scripts: &mut Scripts, visit: &mut Visit<'_>) {
    if let Some(script) = &mut scripts.pre_request {
        visit(at, Kind::Text("the pre-request script"), script);
    }
    if let Some(script) = &mut scripts.tests {
        visit(at, Kind::Text("the test script"), script);
    }
}

/// Takes the credential typed in `auth` out of it: the text becomes
/// `{{name}}`, and the value of each new name is returned. A credential with
/// no variables is one secret, whole; around variables, text that can be a
/// credential is one, as in [`NewCollection::move_secrets`]. `taken`: the
/// names not to use ([`names_in_use`]).
pub(crate) fn move_credential(
    auth: &mut Auth,
    taken: &HashSet<String>,
) -> BTreeMap<String, Sensitive> {
    let hint = match auth {
        Auth::ApiKey { name, .. } => name.clone(),
        _ => auth.credential().map_or("", |(field, _)| field).to_owned(),
    };
    let Some(credential) = auth.credential_mut() else {
        return BTreeMap::new();
    };
    let mut mover = Mover {
        taken: taken.clone(),
        by_value: BTreeMap::new(),
        values: BTreeMap::new(),
    };
    let text = credential.expose();
    let moved = if text.is_empty() {
        String::new()
    } else if Shape::of(text).names.is_empty() {
        variable(&mover.secret(&hint, &plain(text)))
    } else {
        mover.replace(&hint, text)
    };
    *credential = Sensitive::new(moved);
    mover
        .values
        .into_iter()
        .filter_map(|(name, value)| Some((name, value?)))
        .collect()
}

/// Every variable name that `collection` defines, in any scope, or uses, as
/// [`env_var_name`] gives them.
pub(crate) fn names_in_use(collection: &Collection) -> HashSet<String> {
    let mut names = HashSet::new();
    let mut declared = |variables: &VariableDecls| {
        for (name, variable) in variables.iter() {
            names.insert(env_var_name(name));
            if let Variable::Value(value) = variable {
                names.extend(Shape::of(value).names.iter().map(|n| env_var_name(n)));
            }
        }
    };
    declared(&collection.file.variables);
    for environment in collection.environments.values() {
        declared(&environment.file.variables);
    }
    let mut visit = |_: &str, kind: Kind<'_>, value: &mut String| {
        if let Kind::Variable(name) = kind {
            names.insert(env_var_name(name));
        }
        if !matches!(kind, Kind::Text(_)) {
            names.extend(Shape::of(value).names.iter().map(|n| env_var_name(n)));
        }
    };
    // The walk is written once, for changes: it gets copies.
    walk_auth(TOP, &mut collection.file.auth.clone(), &mut visit);
    walk_loaded(&collection.items, &mut visit);
    names
}

fn walk_loaded(items: &[Item], visit: &mut Visit<'_>) {
    for item in items {
        match item {
            Item::Request(entry) => walk_request("", &mut entry.request.clone(), visit),
            Item::Folder(folder) => {
                walk_variables("", &mut folder.file.variables.clone(), visit);
                walk_auth("", &mut folder.file.auth.clone(), visit);
                walk_loaded(&folder.items, visit);
            }
            Item::Broken(_) => {}
        }
    }
}

/// `names` and the variables that their values use.
fn closure(names: BTreeSet<String>, definitions: &Definitions) -> BTreeSet<String> {
    let mut todo: Vec<String> = names.iter().cloned().collect();
    let mut out = names;
    while let Some(name) = todo.pop() {
        for value in definitions.get(&name).into_iter().flatten() {
            for used in Shape::of(value).names {
                if out.insert(used.clone()) {
                    todo.push(used);
                }
            }
        }
    }
    out
}

/// What a template is made of.
struct Shape {
    /// The variables it uses.
    names: Vec<String>,
    /// It has text that can be a credential.
    text: bool,
}

impl Shape {
    fn of(template: &str) -> Self {
        let mut shape = Shape {
            names: Vec::new(),
            text: false,
        };
        for (i, run) in runs(template).into_iter().enumerate() {
            match run {
                Run::Variable(name) => shape.names.push(name.to_owned()),
                Run::Text { text, .. } => shape.text |= !split_text(&text, i == 0).1.is_empty(),
            }
        }
        shape
    }

    fn is_text(&self) -> bool {
        self.text && self.names.is_empty()
    }

    fn is_variables(&self) -> bool {
        !self.text && !self.names.is_empty()
    }
}

enum Run<'t> {
    Variable(&'t str),
    /// Text up to the next variable: as written, and without its escapes.
    Text {
        raw: &'t str,
        text: String,
    },
}

/// The pieces of `template`, with the text between two variables as one.
fn runs(template: &str) -> Vec<Run<'_>> {
    let mut out: Vec<Run<'_>> = Vec::new();
    let mut start = 0;
    for (range, piece) in parse(template) {
        match (piece, out.last_mut()) {
            (Piece::Variable(name), _) => out.push(Run::Variable(name)),
            (Piece::Text(more), Some(Run::Text { raw, text })) => {
                *raw = &template[start..range.end];
                text.push_str(more);
            }
            (Piece::Text(text), _) => {
                start = range.start;
                out.push(Run::Text {
                    raw: &template[range],
                    text: text.to_owned(),
                });
            }
        }
    }
    out
}

/// The scheme that text starts with (`Bearer `), if it is the `first` of
/// its template, and the credential after it: empty when there is none.
fn split_text(text: &str, first: bool) -> (&str, &str) {
    let scheme = text.split(' ').next().unwrap_or_default();
    let is_scheme = ["apikey", "basic", "bearer", "token"]
        .iter()
        .any(|known| scheme.eq_ignore_ascii_case(known));
    let at = if first && is_scheme {
        (scheme.len() + 1).min(text.len())
    } else {
        0
    };
    let (scheme, rest) = text.split_at(at);
    if rest.contains(char::is_alphanumeric) {
        (scheme, rest)
    } else {
        (text, "")
    }
}

/// `template`, which has no variables, as it is sent.
fn plain(template: &str) -> String {
    parse(template)
        .into_iter()
        .map(|(_, piece)| match piece {
            Piece::Text(text) | Piece::Variable(text) => text,
        })
        .collect()
}

/// Turns text into secrets.
struct Mover {
    /// The names in use, as [`env_var_name`] gives them: two secrets must
    /// not read the same environment variable.
    taken: HashSet<String>,
    /// The secret of each value.
    by_value: BTreeMap<String, String>,
    values: BTreeMap<String, Option<Sensitive>>,
}

impl Mover {
    /// `template` with its text in secrets.
    fn replace(&mut self, hint: &str, template: &str) -> String {
        let mut out = String::new();
        for (i, run) in runs(template).into_iter().enumerate() {
            match run {
                Run::Variable(name) => out.push_str(&variable(name)),
                Run::Text { raw, text } => match split_text(&text, i == 0) {
                    (_, "") => out.push_str(raw),
                    (scheme, credential) => {
                        out.push_str(scheme);
                        out.push_str(&variable(&self.secret(hint, credential)));
                    }
                },
            }
        }
        out
    }

    /// The secret that holds `value`.
    fn secret(&mut self, hint: &str, value: &str) -> String {
        if let Some(name) = self.by_value.get(value) {
            return name.clone();
        }
        let hint: String = hint
            .chars()
            .map(|c| match c.to_ascii_lowercase() {
                c if c.is_ascii_alphanumeric() => c,
                _ => '_',
            })
            .collect();
        let base = match hint.trim_matches('_') {
            "" => "secret".to_owned(),
            hint if hint.starts_with(|c: char| c.is_ascii_digit()) => format!("_{hint}"),
            hint => hint.to_owned(),
        };
        let name = std::iter::once(base.clone())
            .chain((2u32..).map(|n| format!("{base}_{n}")))
            .find(|name| self.taken.insert(env_var_name(name)))
            .expect("there is always a next number");
        self.by_value.insert(value.to_owned(), name.clone());
        self.values
            .insert(name.clone(), Some(Sensitive::new(value)));
        name
    }
}

fn variable(name: &str) -> String {
    format!("{{{{{name}}}}}")
}

/// Whether finding `value` somewhere else means that it is the same secret,
/// and not a common word.
fn is_distinct(value: &str) -> bool {
    value.len() >= MIN_DISTINCT
        && value.contains(char::is_alphabetic)
        && value.contains(|c: char| c.is_ascii_digit())
}

/// Whether something with this name may hold a secret.
pub(crate) fn is_possible_name(name: &str) -> bool {
    const WHOLE: &[&str] = &[
        "auth",
        "cookie",
        "key",
        "pass",
        "passphrase",
        "pin",
        "pwd",
        "session",
        "xauth",
    ];
    const PART: &[&str] = &[
        "accesskey",
        "apikey",
        "authorization",
        "credential",
        "jwt",
        "passwd",
        "password",
        "privatekey",
        "secret",
        "sessionid",
        "signature",
        "token",
    ];
    // `token_type`, `tokenUrl`, `max_tokens`.
    const NOT: &[&str] = &["type", "url", "uri", "expiresin", "tokens"];
    let name: String = name
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect();
    WHOLE.contains(&name.as_str())
        || (PART.iter().any(|part| name.contains(part))
            && !NOT.iter().any(|end| name.ends_with(end)))
}

/// Whether a variable may hold a secret: by its name, or because it is a
/// URL with a password.
fn is_possible_variable(name: &str, value: &str) -> bool {
    let has_password = value.split_once("://").is_some_and(|(_, rest)| {
        let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
        authority
            .rsplit_once('@')
            .is_some_and(|(user, _)| user.contains(':') && Shape::of(user).text)
    });
    has_password || (is_possible_name(name) && Shape::of(value).is_text())
}

#[cfg(test)]
mod tests;
