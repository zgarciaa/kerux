//! A request's body, by its `mode`.

use kerux_core::model::{Body, Param, Part, PartContent};
use serde_json::Value;

use super::{Importer, array, is_true, text};
use crate::media::{self, FORM, JSON, Kind, MULTIPART, TEXT, XML};
use crate::template::form_fields;

impl Importer {
    /// The body, and `headers` without the `Content-Type` that it sends
    /// anyway.
    pub(super) fn body(
        &mut self,
        at: &str,
        body: &Value,
        headers: &mut Vec<Param>,
    ) -> Option<Body> {
        let mode = body["mode"].as_str()?;
        if is_true(&body["disabled"]) {
            self.note(at, "the disabled body is left out");
            return None;
        }
        let content = &body[mode];
        match mode {
            "raw" => {
                let language = body["options"]["raw"]["language"].as_str();
                self.raw(at, content, language.unwrap_or_default(), headers)
            }
            "graphql" => {
                let content = self.graphql(at, content)?;
                drop_type(headers, JSON);
                Some(Body::Json { content })
            }
            "urlencoded" => {
                let fields = if content.is_string() {
                    let content = self.template(at, content);
                    match form_fields(&content) {
                        Some(fields) => fields,
                        None => {
                            drop_type(headers, FORM);
                            return Some(Body::Text {
                                content,
                                content_type: Some(FORM.to_owned()),
                            });
                        }
                    }
                } else {
                    self.params(at, content)
                };
                if fields.is_empty() {
                    return None;
                }
                drop_type(headers, FORM);
                Some(Body::Form { fields })
            }
            "formdata" => {
                let parts: Vec<Part> = array(content)
                    .flat_map(|part| self.parts(at, part))
                    .collect();
                if parts.is_empty() {
                    return None;
                }
                drop_type(headers, MULTIPART);
                Some(Body::Multipart { parts })
            }
            "file" => {
                let source = match content {
                    Value::String(_) => content,
                    content => &content["src"],
                };
                if text(source).is_empty() {
                    self.note(at, "the body is left out: no file was chosen");
                    return None;
                }
                Some(Body::File {
                    path: self.file(at, source),
                    content_type: None,
                })
            }
            mode => {
                self.note(at, format!("the `{mode}` body is not supported"));
                None
            }
        }
    }

    fn raw(
        &mut self,
        at: &str,
        content: &Value,
        language: &str,
        headers: &mut Vec<Param>,
    ) -> Option<Body> {
        let content = self.template(at, content);
        if content.is_empty() {
            return None;
        }
        let default = match language {
            "json" => JSON,
            "xml" => XML,
            "html" => "text/html",
            "javascript" => "application/javascript",
            _ => TEXT,
        };
        let header = content_type(headers);
        let content_type = header.unwrap_or(default).to_owned();
        match media::kind(&content_type) {
            Kind::Json => {
                let has_comments = content
                    .lines()
                    .map(str::trim_start)
                    .any(|line| line.starts_with("//") || line.starts_with("/*"));
                if has_comments {
                    self.note(
                        at,
                        "the comments in its JSON are sent: Postman takes them out",
                    );
                }
                drop_type(headers, JSON);
                Some(Body::Json {
                    content: content.replace("\r\n", "\n"),
                })
            }
            Kind::Xml => {
                drop_type(headers, XML);
                Some(Body::Xml {
                    content: content.replace("\r\n", "\n"),
                })
            }
            kind => {
                if kind == Kind::Form
                    && let Some(fields) = form_fields(&content)
                {
                    drop_type(headers, FORM);
                    return Some(Body::Form { fields });
                }
                drop_type(headers, &content_type);
                Some(Body::Text {
                    content,
                    content_type: (content_type != TEXT).then_some(content_type),
                })
            }
        }
    }

    /// The JSON that a GraphQL query is sent as.
    fn graphql(&mut self, at: &str, graphql: &Value) -> Option<String> {
        let query = self.template(at, &graphql["query"]).replace("\r\n", "\n");
        if query.trim().is_empty() {
            return None;
        }
        let mut members = vec![format!("\"query\": {}", Value::from(query))];
        let operation = self.template(at, &graphql["operationName"]);
        if !operation.is_empty() {
            members.push(format!("\"operationName\": {}", Value::from(operation)));
        }
        // JSON as text, which can have `{{name}}` where a value goes.
        let variables = self.template(at, &graphql["variables"]);
        let variables = variables.trim().replace("\r\n", "\n");
        if !variables.is_empty() {
            let indented = variables.replace('\n', "\n  ");
            members.push(format!("\"variables\": {indented}"));
        }
        Some(format!("{{\n  {}\n}}\n", members.join(",\n  ")))
    }

    /// The parts of a `formdata` field: one, or one per file.
    fn parts(&mut self, at: &str, field: &Value) -> Vec<Part> {
        let name = self.template(at, &field["key"]);
        let enabled = !is_true(&field["disabled"]);
        let content_type = Some(self.template(at, &field["contentType"]));
        let content_type = content_type.filter(|text| !text.is_empty());
        self.count_description(field);
        let part = |content, enabled| Part {
            name: name.clone(),
            content,
            content_type: content_type.clone(),
            enabled,
        };
        if field["type"] != "file" {
            let value = self.template(at, &field["value"]);
            if name.is_empty() && value.is_empty() {
                return Vec::new();
            }
            return vec![part(PartContent::Text(value), enabled)];
        }
        let sources: Vec<&Value> = match &field["src"] {
            Value::Array(sources) => sources.iter().collect(),
            source => vec![source],
        };
        let files: Vec<Part> = sources
            .into_iter()
            .filter(|source| !text(source).is_empty())
            .map(|source| part(PartContent::File(self.file(at, source)), enabled))
            .collect();
        if files.is_empty() {
            self.note(
                at,
                format!("the part `{name}` is disabled: no file was chosen"),
            );
            return vec![part(PartContent::File(String::new()), false)];
        }
        files
    }

    /// The path of a file, which stays where it is.
    fn file(&mut self, at: &str, source: &Value) -> String {
        let mut path = self.template(at, source);
        // Postman writes `/C:/Users/…`.
        let drive = path.trim_start_matches('/').as_bytes();
        if drive.len() > 1 && drive[0].is_ascii_alphabetic() && drive[1] == b':' {
            path = path.trim_start_matches('/').replace('\\', "/");
        }
        self.note(
            at,
            format!("the file `{path}` is not copied into the collection"),
        );
        path
    }
}

/// The `Content-Type` that is sent, if it is set once.
fn content_type(headers: &[Param]) -> Option<&str> {
    let mut values = headers.iter().filter(|h| is_content_type(h));
    values
        .next()
        .filter(|_| values.next().is_none())
        .map(|h| h.value.as_str())
}

fn is_content_type(header: &Param) -> bool {
    header.enabled && header.name.eq_ignore_ascii_case("content-type")
}

/// Takes out the `Content-Type` that the body sends by itself.
fn drop_type(headers: &mut Vec<Param>, sent: &str) {
    if content_type(headers) == Some(sent) {
        headers.retain(|h| !is_content_type(h));
    }
}
