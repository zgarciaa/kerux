//! Imports a Postman collection, format v2.1: [`parse`] gives the
//! [`NewCollection`] that
//! [`Commands::create_collection`](kerux_core::Commands::create_collection)
//! writes, and a report of what Kerux does not have.
//!
//! The JSON is read field by field instead of into types: exports leave
//! fields out or set them to `null`, and one odd request must not cost the
//! rest.
//!
//! Credentials are in the result as the file has them: see
//! [Q32](../../../../docs/open-questions.md#q32). The report names
//! variables, settings and files, never the value of a credential.

mod body;
mod names;
mod url;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use kerux_core::model::{
    ApiKeyLocation, Auth, FolderFile, Method, Param, Request, Scripts, Sensitive, Variable,
    Variables,
};
use kerux_core::new_collection::{NewCollection, NewFolder, NewItem, PLACE_SEPARATOR, TOP};
use serde_json::Value;

use names::{Names, Problem};

/// An imported collection.
#[derive(Clone, Debug, PartialEq)]
pub struct Import {
    pub collection: NewCollection,
    /// What the file says that the collection does not, in file order.
    pub report: Vec<Note>,
}

/// A line of the report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Note {
    /// The request or folder, by its names: `Users / Log in`. `collection`
    /// for the collection itself.
    pub at: String,
    pub message: String,
}

impl fmt::Display for Note {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.at, self.message)
    }
}

/// Why a text is not a collection that can be imported.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PostmanError {
    /// Not JSON, and where.
    Json(String),
    /// Some other JSON: an environment, a collection v1.
    NotACollection,
    /// A collection of another version, by its schema.
    Version(String),
}

impl fmt::Display for PostmanError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            PostmanError::Json(error) => write!(f, "not JSON: {error}"),
            PostmanError::NotACollection => {
                f.write_str("not a Postman collection: export it as \"Collection v2.1\"")
            }
            PostmanError::Version(schema) => write!(
                f,
                "not a v2.1 collection ({schema}): export it again as \"Collection v2.1\""
            ),
        }
    }
}

impl std::error::Error for PostmanError {}

/// The collection in `json`, a file that Postman exports as "Collection
/// v2.1".
pub fn parse(json: &str) -> Result<Import, PostmanError> {
    let json = json.strip_prefix('\u{feff}').unwrap_or(json);
    let root: Value =
        serde_json::from_str(json).map_err(|error| PostmanError::Json(error.to_string()))?;
    // Postman's API wraps it.
    let root = if root["collection"].is_object() {
        &root["collection"]
    } else {
        &root
    };
    if !root["info"].is_object() || !root["item"].is_array() {
        return Err(PostmanError::NotACollection);
    }
    if let Some(schema) = root["info"]["schema"].as_str()
        && !schema.contains("/v2.1")
    {
        return Err(PostmanError::Version(schema.to_owned()));
    }
    let importer = Importer {
        names: Names::of(root),
        ..Importer::default()
    };
    Ok(importer.collection(root))
}

#[derive(Default)]
struct Importer {
    names: Names,
    report: Vec<Note>,
    secret_names: BTreeSet<String>,
    /// The collection's variables, for the URLs that start with one.
    variables: BTreeMap<String, String>,
    /// What the format has no place for, counted.
    descriptions: usize,
    examples: usize,
}

impl Importer {
    fn collection(mut self, root: &Value) -> Import {
        let info = &root["info"];
        self.variables = self.variables(TOP, root);
        let auth = match self.auth(TOP, &root["auth"]) {
            Auth::Inherit => Auth::None,
            auth => auth,
        };
        let scripts = self.scripts(TOP, root);
        let keeps_body = self.settings(TOP, root, false);
        let items = self.items("", &root["item"], keeps_body);

        let renamed: Vec<String> = self
            .names
            .renamed()
            .map(|(old, new)| format!("the variable `{old}` is now `{new}`"))
            .collect();
        for message in renamed {
            self.note(TOP, message);
        }
        for (count, what) in [
            (self.examples, "saved responses"),
            (
                self.descriptions,
                "descriptions of variables, params, headers and fields",
            ),
        ] {
            if count > 0 {
                self.note(TOP, format!("{what} are left out: {count}"));
            }
        }
        Import {
            collection: NewCollection {
                name: name(&info["name"], "Imported collection"),
                description: description(&info["description"]),
                variables: self
                    .variables
                    .into_iter()
                    .map(|(name, value)| (name, Variable::Value(value)))
                    .collect(),
                auth,
                scripts,
                items,
                secret_names: self.secret_names,
            },
            report: self.report,
        }
    }

    fn note(&mut self, at: &str, message: impl Into<String>) {
        let note = Note {
            at: at.to_owned(),
            message: message.into(),
        };
        // `{{$guid}}` ten times in a request is one line.
        let same_place = self.report.iter().rev().take_while(|n| n.at == note.at);
        if !same_place.into_iter().any(|n| *n == note) {
            self.report.push(note);
        }
    }

    /// Postman's `value` as a template.
    fn template(&mut self, at: &str, value: &Value) -> String {
        let mut problems = Vec::new();
        let template = self.names.template(&text(value), &mut problems);
        for problem in problems {
            self.note(
                at,
                match problem {
                    Problem::Dynamic(name) => {
                        format!("`{name}` is sent as text: Kerux does not make up values")
                    }
                    Problem::Backslash(text) => {
                        format!("`{text}` is sent as text: `\\` before `{{{{` escapes it")
                    }
                },
            );
        }
        template
    }

    /// `keeps_body`: see [`Importer::settings`].
    fn items(&mut self, prefix: &str, items: &Value, keeps_body: bool) -> Vec<NewItem> {
        let mut out = Vec::new();
        for item in array(items) {
            if item["item"].is_array() {
                let name = name(&item["name"], "Folder");
                let at = format!("{prefix}{name}");
                let file = FolderFile {
                    name: Some(name),
                    description: description(&item["description"]),
                    order: Vec::new(),
                    variables: self.variables(&at, item).into_iter().collect(),
                    auth: self.auth(&at, &item["auth"]),
                    scripts: self.scripts(&at, item),
                };
                let keeps_body = self.settings(&at, item, keeps_body);
                let prefix = format!("{at}{PLACE_SEPARATOR}");
                let items = self.items(&prefix, &item["item"], keeps_body);
                out.push(NewItem::Folder(NewFolder { file, items }));
            } else {
                let name = name(&item["name"], "Request");
                let at = format!("{prefix}{name}");
                let request = self.request(&at, name, item, keeps_body);
                out.extend(request.map(NewItem::Request));
            }
        }
        out
    }

    fn request(
        &mut self,
        at: &str,
        name: String,
        item: &Value,
        keeps_body: bool,
    ) -> Option<Request> {
        let json = &item["request"];
        self.examples += array(&item["response"]).count();
        // A request can be just its URL.
        let url = match json {
            Value::String(_) => json,
            Value::Object(_) => &json["url"],
            _ => {
                self.note(at, "left out: it has no request");
                return None;
            }
        };
        let method = match text(&json["method"]).trim() {
            "" => "GET".to_owned(),
            method => method.to_owned(),
        };
        let method = match Method::try_from(method) {
            Ok(method) => method,
            Err(error) => {
                self.note(at, format!("left out: {error}"));
                return None;
            }
        };
        let keeps_body = self.settings(at, item, keeps_body);
        let mut variables = self.variables(at, item);
        let url = self.url(at, url, &mut variables);
        let mut auth = self.auth(at, &json["auth"]);
        match (url.auth, &auth) {
            (None, _) => {}
            (Some(url_auth), Auth::Inherit | Auth::None) => auth = url_auth,
            (Some(_), _) => self.note(at, "the URL's user and password are left out"),
        }
        let mut headers = self.headers(at, &json["header"]);
        let mut body = self.body(at, &json["body"], &mut headers);
        let no_body = ["GET", "HEAD", "COPY", "PURGE", "UNLOCK"].contains(&method.as_str());
        if body.is_some() && no_body && !keeps_body {
            self.note(
                at,
                format!("the body is left out: Postman does not send one with {method}"),
            );
            body = None;
        }
        Some(Request {
            name,
            description: description(&json["description"])
                .or_else(|| description(&item["description"])),
            method,
            url: url.base,
            query: url.query,
            headers,
            variables: variables.into_iter().collect::<Variables>(),
            auth,
            body,
            scripts: self.scripts(at, item),
            asserts: Vec::new(),
        })
    }

    /// The `variable` of the collection, a folder or a request.
    fn variables(&mut self, at: &str, scope: &Value) -> BTreeMap<String, String> {
        let mut out = BTreeMap::new();
        for variable in array(&scope["variable"]) {
            let key = match text(&variable["key"]) {
                key if key.trim().is_empty() => text(&variable["id"]),
                key => key,
            };
            if key.trim().is_empty() {
                continue;
            }
            if is_true(&variable["disabled"]) {
                self.note(at, format!("the disabled variable `{key}` is left out"));
                continue;
            }
            self.count_description(variable);
            let name = self.names.name(&key);
            if variable["type"] == "secret" {
                self.secret_names.insert(name.clone());
            }
            let value = self.template(at, &variable["value"]);
            out.insert(name, value);
        }
        out
    }

    /// A missing auth is inherited. One that Kerux does not have is `none`:
    /// the request must not go out with the credentials of another.
    fn auth(&mut self, at: &str, auth: &Value) -> Auth {
        let kind = match auth["type"].as_str() {
            None => return Auth::Inherit,
            Some("noauth") => return Auth::None,
            Some(kind) => kind,
        };
        // v2.1 lists the fields; v2.0 has an object.
        let mut field = |name: &str| {
            let fields = &auth[kind];
            let value = match fields {
                Value::Array(fields) => fields
                    .iter()
                    .find(|field| field["key"] == name)
                    .map_or(&Value::Null, |field| &field["value"]),
                fields => &fields[name],
            };
            self.template(at, value)
        };
        match kind {
            "bearer" => Auth::Bearer {
                token: Sensitive::new(field("token")),
            },
            "basic" => Auth::Basic {
                username: field("username"),
                password: Sensitive::new(field("password")),
            },
            "apikey" => {
                let name = field("key");
                if name.trim().is_empty() {
                    self.note(at, "the API key auth is left out: the key has no name");
                    return Auth::None;
                }
                Auth::ApiKey {
                    name,
                    value: Sensitive::new(field("value")),
                    location: match field("in").as_str() {
                        "query" => ApiKeyLocation::Query,
                        _ => ApiKeyLocation::Header,
                    },
                }
            }
            kind => {
                self.note(
                    at,
                    format!("the `{kind}` auth is not supported: it sends none"),
                );
                Auth::None
            }
        }
    }

    /// The scripts of the collection, a folder or a request: kept, not run.
    fn scripts(&mut self, at: &str, scope: &Value) -> Scripts {
        let mut scripts = Scripts::default();
        for event in array(&scope["event"]) {
            let script = &event["script"];
            let code = match &script["exec"] {
                Value::Array(lines) => lines
                    .iter()
                    .map(|line| text(line).trim_end_matches(['\r', '\n']).to_owned())
                    .collect::<Vec<_>>()
                    .join("\n"),
                code => text(code).replace("\r\n", "\n"),
            };
            let (what, slot) = match event["listen"].as_str() {
                Some("prerequest") => ("pre-request", &mut scripts.pre_request),
                Some("test") => ("test", &mut scripts.tests),
                _ => continue,
            };
            let message = if !script["src"].is_null() {
                format!("the {what} script is left out: it is in another file")
            } else if code.trim().is_empty() {
                continue;
            } else if is_true(&event["disabled"]) {
                format!("the disabled {what} script is left out")
            } else {
                let slot = slot.get_or_insert_default();
                slot.push_str(code.trim_end());
                slot.push('\n');
                format!("the {what} script is kept in [scripts]; Kerux does not run it yet")
            };
            self.note(at, message);
        }
        scripts
    }

    /// Postman leaves the body out of a GET unless a setting, which is
    /// inherited, says otherwise: returns whether it does. The other
    /// settings go to the report, unless they ask for what Kerux does.
    fn settings(&mut self, at: &str, scope: &Value, inherited: bool) -> bool {
        let mut keeps_body = inherited;
        let settings = scope["protocolProfileBehavior"].as_object();
        for (name, value) in settings.into_iter().flatten() {
            match (name.as_str(), value) {
                ("disableBodyPruning", value) => keeps_body = is_true(value),
                ("followRedirects" | "strictSSL", Value::Bool(true)) => {}
                (name, _) => self.note(at, format!("the setting `{name}` is not supported")),
            }
        }
        keeps_body
    }

    fn headers(&mut self, at: &str, headers: &Value) -> Vec<Param> {
        let mut out = match headers {
            Value::String(lines) => lines
                .lines()
                .filter_map(|line| line.split_once(':'))
                .map(|(name, value)| {
                    let mut part = |text: &str| self.template(at, &Value::from(text.trim()));
                    Param::new(part(name), part(value))
                })
                .collect(),
            headers => self.params(at, headers),
        };
        for header in &mut out {
            header.name = header.name.trim().to_owned();
        }
        // Kerux counts the body itself.
        out.retain(|h| !h.name.is_empty() && !h.name.eq_ignore_ascii_case("content-length"));
        out
    }

    /// A list of `key`, `value` and `disabled`.
    fn params(&mut self, at: &str, params: &Value) -> Vec<Param> {
        let mut out = Vec::new();
        for param in array(params) {
            let name = self.template(at, &param["key"]);
            let value = self.template(at, &param["value"]);
            if name.is_empty() && value.is_empty() {
                continue;
            }
            self.count_description(param);
            out.push(Param {
                name,
                value,
                enabled: !is_true(&param["disabled"]),
            });
        }
        out
    }

    fn count_description(&mut self, value: &Value) {
        self.descriptions += usize::from(description(&value["description"]).is_some());
    }
}

fn array(value: &Value) -> impl Iterator<Item = &Value> {
    value.as_array().into_iter().flatten()
}

fn is_true(value: &Value) -> bool {
    value.as_bool() == Some(true)
}

/// A value that should be text: `null` is none, a number is its digits.
fn text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        value => value.to_string(),
    }
}

/// A display name on one line.
fn name(value: &Value, default: &str) -> String {
    let name = text(value).replace(char::is_control, " ");
    match name.trim() {
        "" => default.to_owned(),
        name => name.to_owned(),
    }
}

/// Text, or an object with the text in `content`.
fn description(value: &Value) -> Option<String> {
    let value = if value.is_object() {
        &value["content"]
    } else {
        value
    };
    let text = value.as_str()?.replace("\r\n", "\n");
    (!text.trim().is_empty()).then_some(text)
}
