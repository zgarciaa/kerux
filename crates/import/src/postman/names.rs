//! Postman's variable names, which can be any text, as Kerux's.

use std::collections::{BTreeMap, HashSet};
use std::ops::Range;

use kerux_core::model::is_valid_name;
use kerux_core::vars::{Piece, parse};
use serde_json::Value;

/// The names of a collection.
#[derive(Default)]
pub(super) struct Names {
    /// Names in use: those of `{{name}}` and of the variables of the
    /// collection and its folders.
    taken: HashSet<String>,
    /// The new name of each one that is not valid.
    renamed: BTreeMap<String, String>,
}

/// What [`Names::template`] cannot say.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Problem {
    /// `{{$guid}}`: Postman makes up a value.
    Dynamic(String),
    /// `\{{name}}`: the value after a backslash in Postman, text in Kerux.
    Backslash(String),
}

impl Names {
    /// The names in use in `collection`.
    pub(super) fn of(collection: &Value) -> Self {
        let mut names = Names::default();
        names.add_used(collection);
        names.add_defined(collection);
        names
    }

    fn add_used(&mut self, value: &Value) {
        match value {
            Value::String(text) => {
                self.taken.extend(
                    parse(text)
                        .into_iter()
                        .filter_map(|(_, piece)| match piece {
                            Piece::Variable(name) => Some(name.to_owned()),
                            Piece::Text(_) => None,
                        }),
                );
            }
            Value::Array(values) => values.iter().for_each(|value| self.add_used(value)),
            Value::Object(object) => object.values().for_each(|value| self.add_used(value)),
            Value::Null | Value::Bool(_) | Value::Number(_) => {}
        }
    }

    /// `scope`: the collection or a folder.
    fn add_defined(&mut self, scope: &Value) {
        let array = |key: &str| scope[key].as_array().into_iter().flatten();
        self.taken.extend(
            array("variable")
                .filter_map(|variable| variable["key"].as_str())
                .map(|name| name.trim().to_owned()),
        );
        array("item").for_each(|item| self.add_defined(item));
    }

    /// The name of Postman's variable `name`.
    pub(super) fn name(&mut self, name: &str) -> String {
        let name = name.trim();
        if is_valid_name(name) {
            return name.to_owned();
        }
        if let Some(new) = self.renamed.get(name) {
            return new.clone();
        }
        let new = self.free_name(&valid(name));
        self.renamed.insert(name.to_owned(), new.clone());
        new
    }

    /// The name for a variable of one request, which must not hide another
    /// one from it.
    pub(super) fn request_name(&self, name: &str) -> String {
        let name = valid(name.trim());
        if self.taken.contains(&name) {
            numbered(&format!("path_{name}"))
                .find(|name| !self.taken.contains(name))
                .expect("there is always a next number")
        } else {
            name
        }
    }

    fn free_name(&mut self, base: &str) -> String {
        numbered(base)
            .find(|name| self.taken.insert(name.clone()))
            .expect("there is always a next number")
    }

    /// The names that changed, with the new ones.
    pub(super) fn renamed(&self) -> impl Iterator<Item = (&str, &str)> {
        self.renamed.iter().map(|(k, v)| (k.as_str(), v.as_str()))
    }

    /// Postman's `text` as a Kerux template.
    pub(super) fn template(&mut self, text: &str, problems: &mut Vec<Problem>) -> String {
        let mut out = String::with_capacity(text.len());
        let mut end = 0;
        for (range, name) in placeholders(text) {
            out.push_str(&text[end..range.start]);
            end = range.end;
            if name.trim_start().starts_with('$') {
                problems.push(Problem::Dynamic(text[range.clone()].to_owned()));
            }
            if !is_name(name) {
                out.push_str(&text[range]);
                continue;
            }
            let variable = format!("{{{{{}}}}}", self.name(name));
            if out.ends_with('\\') && !out.ends_with(r"\\") {
                problems.push(Problem::Backslash(format!("\\{variable}")));
            }
            out.push_str(&variable);
        }
        out.push_str(&text[end..]);
        out
    }
}

/// `base`, `base_2`, `base_3`, …
fn numbered(base: &str) -> impl Iterator<Item = String> {
    std::iter::once(base.to_owned()).chain((2u32..).map(move |n| format!("{base}_{n}")))
}

/// `name` with `_` for what a name cannot have.
fn valid(name: &str) -> String {
    let mut out: String = name
        .chars()
        .map(|c| match c {
            '.' | '-' => c,
            c if c.is_ascii_alphanumeric() => c,
            _ => '_',
        })
        .collect();
    if !is_valid_name(&out) {
        out.insert(0, '_');
    }
    out
}

/// Whether the text between `{{` and `}}` names a variable. `{{#each a}}`
/// is the text of some other template language.
fn is_name(text: &str) -> bool {
    text.contains(char::is_alphanumeric)
        && text
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, ' ' | '_' | '-' | '.'))
}

/// What Postman reads as a variable: `{{`, text without braces, `}}`.
fn placeholders(text: &str) -> Vec<(Range<usize>, &str)> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(start) = text[at..].find("{{").map(|found| at + found) {
        let name = &text[start + 2..];
        let len = name.find(['{', '}']).unwrap_or(name.len());
        if name[len..].starts_with("}}") {
            at = start + 2 + len + 2;
            out.push((start..at, &name[..len]));
        } else {
            at = start + 1;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn names_that_kerux_cannot_have_are_changed() {
        let mut names = Names::of(&json!({
            "variable": [{"key": "base_url"}],
            "item": [{"name": "{{a_b}}", "variable": [{"key": "folder"}]}],
        }));
        let mut problems = Vec::new();
        for (text, template) in [
            ("{{ok}} {{ ok }}", "{{ok}} {{ok}}"),
            // `base_url` is another variable.
            ("{{base url}}/{{base url}}", "{{base_url_2}}/{{base_url_2}}"),
            ("{{a b}}{{1st}}{{ñ}}", "{{a_b_2}}{{_1st}}{{_}}"),
            ("{{{x}}} {{}} {{ }} {{x", "{{{x}}} {{}} {{ }} {{x"),
            ("{{#each a}}{{/each}}", "{{#each a}}{{/each}}"),
            ("{\"a\":{\"b\":{{n}}}}", "{\"a\":{\"b\":{{n}}}}"),
            (r"\\{{x}}", r"\\{{x}}"),
        ] {
            assert_eq!(names.template(text, &mut problems), template);
        }
        assert_eq!(problems, []);
        let renamed: Vec<_> = names.renamed().collect();
        assert_eq!(renamed[0], ("1st", "_1st"));
        assert_eq!(renamed.len(), 4);

        assert_eq!(names.request_name("id"), "id");
        assert_eq!(names.request_name("folder"), "path_folder");
    }

    #[test]
    fn what_cannot_be_said_is_a_problem() {
        let mut problems = Vec::new();
        let template = Names::default().template(r"{{$guid}} \{{x}}", &mut problems);
        assert_eq!(template, r"{{$guid}} \{{x}}");
        assert_eq!(
            problems,
            [
                Problem::Dynamic("{{$guid}}".into()),
                Problem::Backslash(r"\{{x}}".into())
            ]
        );
    }
}
