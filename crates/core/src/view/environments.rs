//! The environment selector: the environments of a collection as it lists
//! them, and which one is active. The choice is local app state
//! ([`crate::app::State::environment`]), so it can name an environment that
//! the collection no longer has.

use crate::model::Collection;

/// An environment in the selector.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    /// Its file stem, which identifies it.
    pub stem: String,
    /// Its name; with the stem when another one has the same name.
    pub label: String,
    /// Why its file does not load: it cannot be chosen.
    pub error: Option<String>,
}

/// The environments of `collection`, by name; those that do not load are
/// last, under their file stem.
pub fn choices(collection: &Collection) -> Vec<Choice> {
    let environments = &collection.environments;
    let mut loaded: Vec<Choice> = environments
        .iter()
        .map(|(stem, entry)| {
            let name = &entry.file.name;
            let same = environments.values().filter(|e| e.file.name == *name);
            Choice {
                stem: stem.clone(),
                label: if same.count() > 1 {
                    format!("{name} ({stem})")
                } else {
                    name.clone()
                },
                error: None,
            }
        })
        .collect();
    // The map is in stem order, which a stable sort keeps for equal names.
    loaded.sort_by_key(|choice| choice.label.to_lowercase());
    loaded.extend(
        collection
            .broken_environments
            .iter()
            .map(|(stem, error)| Choice {
                stem: stem.clone(),
                label: stem.clone(),
                error: Some(error.to_string()),
            }),
    );
    loaded
}

/// The environment that variables resolve with when `chosen` is the choice:
/// that one, if `collection` has it and it loads.
pub fn active<'a>(collection: &'a Collection, chosen: Option<&str>) -> Option<&'a str> {
    let (stem, _) = collection.environments.get_key_value(chosen?)?;
    Some(stem)
}

/// What the selector says of the choice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Current {
    /// No environment was chosen.
    None,
    /// The label of the active one.
    Active(String),
    /// The chosen one, by its stem, is not there or does not load, and why:
    /// none is active.
    Unavailable { stem: String, why: String },
}

pub fn current(collection: &Collection, chosen: Option<&str>) -> Current {
    let Some(chosen) = chosen else {
        return Current::None;
    };
    match choices(collection).into_iter().find(|c| c.stem == chosen) {
        Some(Choice {
            error: None, label, ..
        }) => Current::Active(label),
        Some(Choice {
            error: Some(why), ..
        }) => Current::Unavailable {
            stem: chosen.to_owned(),
            why,
        },
        None => Current::Unavailable {
            stem: chosen.to_owned(),
            why: format!("The collection has no environment `{chosen}` now."),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Environment, EnvironmentEntry, FileError, Revision, VariableDecls};
    use crate::view::tree::tests::collection;

    #[test]
    fn environments_are_listed_by_name_and_the_broken_last() {
        let mut c = collection(vec![]);
        for (stem, name) in [
            ("ci", "Staging"),
            ("local", "local"),
            ("prod", "Production"),
            ("staging-2", "Staging"),
        ] {
            let file = Environment {
                name: name.into(),
                variables: VariableDecls::default(),
            };
            let revision = Revision::of(b"");
            c.environments
                .insert(stem.into(), EnvironmentEntry { file, revision });
        }
        c.broken_environments
            .insert("bad".into(), FileError::new("environments/bad.toml", "no"));
        let choices = choices(&c);
        let labels: Vec<&str> = choices.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "local",
                "Production",
                "Staging (ci)",
                "Staging (staging-2)",
                "bad"
            ]
        );
        assert_eq!(
            choices[4].error.as_deref(),
            Some("environments/bad.toml: no")
        );

        assert_eq!(active(&c, Some("ci")), Some("ci"));
        for not_active in [None, Some("bad"), Some("gone")] {
            assert_eq!(active(&c, not_active), None);
        }
        assert_eq!(current(&c, None), Current::None);
        assert_eq!(
            current(&c, Some("prod")),
            Current::Active("Production".into())
        );
        for chosen in ["bad", "gone"] {
            assert!(matches!(
                current(&c, Some(chosen)),
                Current::Unavailable { stem, .. } if stem == chosen
            ));
        }
    }
}
