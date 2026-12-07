//! A request's URL: its query, its path variables (`/:id`) and the user and
//! password it may have.

use std::collections::BTreeMap;

use kerux_core::model::{Auth, Param, Sensitive};
use serde_json::Value;

use super::{Importer, array, text};
use crate::template::{decode, has_variables, query_params, take_userinfo};

pub(super) struct Url {
    /// Without the query.
    pub(super) base: String,
    pub(super) query: Vec<Param>,
    /// Of `user:password@host`.
    pub(super) auth: Option<Auth>,
}

impl Importer {
    /// `url` is text or an object. The path variables with a fixed value go
    /// to `variables`, the request's.
    pub(super) fn url(
        &mut self,
        at: &str,
        url: &Value,
        variables: &mut BTreeMap<String, String>,
    ) -> Url {
        let raw = match url {
            Value::Object(_) => match text(&url["raw"]) {
                raw if raw.trim().is_empty() => from_parts(url),
                raw => raw,
            },
            url => text(url),
        };
        let mut base = self.template(at, &Value::from(raw.trim()));
        // A fragment is never sent.
        base.truncate(base.find('#').unwrap_or(base.len()));
        let in_url = base.find('?').map(|at| base.split_off(at));

        // Its list has the disabled params too.
        let mut query = Vec::new();
        if url["query"].is_array() {
            query = self.params(at, &url["query"]);
            // Postman sends what is already encoded as it is.
            for part in query.iter_mut().flat_map(|p| [&mut p.name, &mut p.value]) {
                if let Some(decoded) = decode(part, true) {
                    *part = decoded;
                }
            }
        } else if let Some(in_url) = in_url.filter(|text| text.len() > 1) {
            match query_params(&in_url[1..]) {
                Some(params) => query = params,
                None => base.push_str(&in_url),
            }
        }

        if base.is_empty() {
            self.note(at, "it has no URL");
        } else if self.needs_scheme(&base) {
            base.insert_str(0, "http://");
        }
        let auth = take_userinfo(&mut base).map(|(username, password)| Auth::Basic {
            username,
            password: Sensitive::new(password),
        });
        let base = self.path_variables(at, &base, &url["variable"], variables);
        Url { base, query, auth }
    }

    /// Whether `url` has no scheme, which Postman takes as `http`. One that
    /// starts with a variable has the scheme in it, unless its value is
    /// known and does not.
    fn needs_scheme(&self, url: &str) -> bool {
        if let Some((name, _)) = url
            .strip_prefix("{{")
            .and_then(|rest| rest.split_once("}}"))
        {
            return self
                .variables
                .get(name)
                .is_some_and(|v| !v.is_empty() && !v.contains("://") && !has_variables(v));
        }
        url.split_once("://")
            .is_none_or(|(scheme, _)| scheme.contains(['/', '?']))
    }

    /// `url` with a variable for each `/:name`, or its value when that is
    /// made of variables: `/:id` with `{{id}}` cannot be a variable `id`.
    fn path_variables(
        &mut self,
        at: &str,
        url: &str,
        list: &Value,
        variables: &mut BTreeMap<String, String>,
    ) -> String {
        let mut values = BTreeMap::new();
        for variable in array(list) {
            self.count_description(variable);
            let value = self.template(at, &variable["value"]);
            values.insert(text(&variable["key"]), value);
        }
        let segments: Vec<String> = url
            .split('/')
            .map(|segment| {
                let name = segment.strip_prefix(':').unwrap_or_default();
                match values.get(name) {
                    Some(value) if !name.is_empty() => {
                        if has_variables(value) {
                            return value.clone();
                        }
                        let name = self.names.request_name(name);
                        variables.insert(name.clone(), value.clone());
                        format!("{{{{{name}}}}}")
                    }
                    _ => segment.to_owned(),
                }
            })
            .collect();
        segments.join("/")
    }
}

/// The URL of an object without `raw`.
fn from_parts(url: &Value) -> String {
    let joined = |value: &Value, separator: &str| match value {
        Value::Array(parts) => parts
            .iter()
            .map(|part| match part {
                Value::Object(_) => text(&part["value"]),
                part => text(part),
            })
            .collect::<Vec<_>>()
            .join(separator),
        value => text(value),
    };
    let mut out = joined(&url["host"], ".");
    let protocol = text(&url["protocol"]);
    if !protocol.is_empty() {
        out = format!("{}://{out}", protocol.trim_end_matches("://"));
    }
    let port = text(&url["port"]);
    if !port.is_empty() {
        out += &format!(":{port}");
    }
    let path = joined(&url["path"], "/");
    if !path.is_empty() {
        out += &format!("/{}", path.trim_start_matches('/'));
    }
    out
}
