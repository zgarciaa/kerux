//! The tables where the variables of an environment, a folder or the
//! collection are edited: rows with a name, a value and whether it is a
//! secret, and [`Drafts`], the files being edited in one dialog until they
//! are saved.
//!
//! The value of a secret is never read back: its row starts empty, and what
//! is typed in it replaces the value the keychain has. An empty one leaves
//! that value as it is.

use std::collections::BTreeMap;
use std::fmt;

use crate::commands::{EditedVariables, VariablesFile, VariablesPlace};
use crate::model::{Collection, SecretRef, Sensitive, Variable, VariableDecls, is_valid_name};

/// A row of a table.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Row {
    pub name: String,
    /// The plain value, or the new value of a secret. `Debug` hides it: it
    /// can be typed before the row is made a secret.
    pub value: Sensitive,
    pub secret: bool,
    /// The secret that this row is in the file.
    declared: Option<Declared>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Declared {
    name: String,
    reference: SecretRef,
}

impl Row {
    /// Added and never filled: not saved, not an edit.
    fn is_blank(&self) -> bool {
        self.name.is_empty() && self.value.expose().is_empty() && self.declared.is_none()
    }

    /// What the value's input says while it is empty.
    pub fn placeholder(&self) -> String {
        let env = self
            .declared
            .as_ref()
            .and_then(|d| d.reference.env.as_ref());
        match (self.secret, &self.declared, env) {
            (false, ..) => "Value".to_owned(),
            (true, None, _) => "Goes to the keychain".to_owned(),
            (true, Some(_), None) => "Not shown; type a new value".to_owned(),
            (true, Some(_), Some(env)) => format!("Not shown; type a new value, or set {env}"),
        }
    }
}

/// Why a row cannot be saved.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Problem {
    Unnamed,
    InvalidName,
    Repeated,
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Problem::Unnamed => "This variable has no name.",
            Problem::InvalidName => {
                "A name has only letters without accents, digits, `_`, `.` and `-`, and starts \
                 with a letter or `_`."
            }
            Problem::Repeated => "Another variable has this name.",
        })
    }
}

/// One change to a table. A row that is not there changes nothing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Edit {
    Name(usize, String),
    Value(usize, Sensitive),
    /// The text typed stays, as a plain value or as the secret's.
    Secret(usize, bool),
    /// An empty row at the end.
    Add,
    Remove(usize),
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Table {
    rows: Vec<Row>,
}

impl Table {
    /// The rows of `variables`, in name order.
    pub fn new(variables: &VariableDecls) -> Self {
        let rows = variables.iter().map(|(name, variable)| match variable {
            Variable::Value(value) => Row {
                name: name.to_owned(),
                value: Sensitive::new(value.clone()),
                ..Row::default()
            },
            Variable::Secret(reference) => Row {
                name: name.to_owned(),
                secret: true,
                declared: Some(Declared {
                    name: name.to_owned(),
                    reference: reference.clone(),
                }),
                ..Row::default()
            },
        });
        Table {
            rows: rows.collect(),
        }
    }

    pub fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub fn apply(&mut self, edit: Edit) {
        match edit {
            Edit::Name(index, name) => {
                if let Some(row) = self.rows.get_mut(index) {
                    row.name = name;
                }
            }
            Edit::Value(index, value) => {
                if let Some(row) = self.rows.get_mut(index) {
                    row.value = value;
                }
            }
            Edit::Secret(index, secret) => {
                if let Some(row) = self.rows.get_mut(index) {
                    row.secret = secret;
                }
            }
            Edit::Add => self.rows.push(Row::default()),
            Edit::Remove(index) => {
                if index < self.rows.len() {
                    self.rows.remove(index);
                }
            }
        }
    }

    /// Why the row at `index` cannot be saved, if it cannot. Of two rows with
    /// one name, the problem is the second's.
    pub fn problem(&self, index: usize) -> Option<Problem> {
        let row = self.rows.get(index).filter(|row| !row.is_blank())?;
        if row.name.is_empty() {
            Some(Problem::Unnamed)
        } else if !is_valid_name(&row.name) {
            Some(Problem::InvalidName)
        } else if self.rows[..index].iter().any(|r| r.name == row.name) {
            Some(Problem::Repeated)
        } else {
            None
        }
    }

    /// What the table says now, for the file named `name`; `None` while a
    /// row has a [`problem`](Self::problem).
    fn edited(&self, name: &str) -> Option<EditedVariables> {
        let mut out = EditedVariables {
            name: name.to_owned(),
            ..EditedVariables::default()
        };
        for (index, row) in self.rows.iter().enumerate() {
            if row.is_blank() {
                continue;
            }
            if self.problem(index).is_some() {
                return None;
            }
            let name = &row.name;
            if !row.secret {
                let value = row.value.expose().to_owned();
                out.variables.insert(name, Variable::Value(value));
                continue;
            }
            let declared = row.declared.as_ref();
            let reference = declared.map(|d| d.reference.clone()).unwrap_or_default();
            out.variables.insert(name, Variable::Secret(reference));
            if !row.value.expose().is_empty() {
                out.values.insert(name.clone(), row.value.clone());
            } else if let Some(declared) = declared.filter(|d| d.name != *name) {
                out.renamed.insert(name.clone(), declared.name.clone());
            }
        }
        Some(out)
    }
}

/// A file being edited.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    /// The name as typed; only an environment's can change.
    pub name: String,
    pub table: Table,
    base: VariablesFile,
    changed_on_disk: bool,
}

impl Draft {
    fn new(file: VariablesFile) -> Self {
        Draft {
            name: file.name.clone(),
            table: Table::new(&file.variables),
            base: file,
            changed_on_disk: false,
        }
    }

    pub fn is_edited(&self) -> bool {
        self.name != self.base.name
            || self.table.edited("").is_none_or(|edited| {
                edited.variables != self.base.variables
                    || !edited.values.is_empty()
                    || !edited.renamed.is_empty()
            })
    }

    /// The file got something else while the draft had edits: saving writes
    /// the draft over it.
    pub fn changed_on_disk(&self) -> bool {
        self.changed_on_disk
    }

    pub fn name_is_empty(&self) -> bool {
        self.name.trim().is_empty()
    }

    /// The collection has `now` in the file: the draft shows it, unless it
    /// has edits.
    fn follow(&mut self, now: VariablesFile) {
        if self.base == now {
            // Nothing to follow; a row just added, still blank, stays.
        } else if !self.is_edited() {
            *self = Draft::new(now);
        } else {
            self.base = now;
            self.changed_on_disk = true;
        }
    }
}

/// A draft to save.
#[derive(Clone, Debug, PartialEq)]
pub struct Save {
    pub place: VariablesPlace,
    pub was: VariablesFile,
    pub edited: EditedVariables,
}

/// The files edited in one dialog: every environment, or one folder or the
/// collection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Drafts {
    /// `None`: every environment of the collection.
    only: Option<VariablesPlace>,
    drafts: BTreeMap<VariablesPlace, Draft>,
    selected: Option<VariablesPlace>,
}

impl Drafts {
    /// The environments of `collection`, with `selected` (a file stem) on
    /// show, or the first.
    pub fn environments(collection: &Collection, selected: Option<&str>) -> Self {
        let mut drafts = Drafts {
            only: None,
            drafts: BTreeMap::new(),
            selected: selected.map(|stem| VariablesPlace::Environment(stem.to_owned())),
        };
        drafts.reload(collection);
        drafts
    }

    /// The variables at `place`; `None` when `collection` does not have it.
    pub fn of(collection: &Collection, place: VariablesPlace) -> Option<Self> {
        let draft = Draft::new(place.read(collection)?);
        Some(Drafts {
            only: Some(place.clone()),
            drafts: BTreeMap::from([(place.clone(), draft)]),
            selected: Some(place),
        })
    }

    /// Whether these are the environments, of which there may be none.
    pub fn lists_environments(&self) -> bool {
        self.only.is_none()
    }

    /// The collection changed: the drafts follow their files, and those of
    /// files that are gone go too.
    pub fn reload(&mut self, collection: &Collection) {
        let places: Vec<VariablesPlace> = match &self.only {
            Some(place) => vec![place.clone()],
            None => super::environments::choices(collection)
                .into_iter()
                .filter(|choice| choice.error.is_none())
                .map(|choice| VariablesPlace::Environment(choice.stem))
                .collect(),
        };
        let mut before = std::mem::take(&mut self.drafts);
        for place in &places {
            let Some(now) = place.read(collection) else {
                continue;
            };
            let draft = match before.remove(place) {
                Some(mut draft) => {
                    draft.follow(now);
                    draft
                }
                None => Draft::new(now),
            };
            self.drafts.insert(place.clone(), draft);
        }
        let there = |place: &VariablesPlace| self.drafts.contains_key(place);
        if !self.selected.as_ref().is_some_and(there) {
            self.selected = places.into_iter().find(there);
        }
    }

    /// The draft of `place` was saved: it starts over from the file.
    pub fn saved(&mut self, collection: &Collection, place: &VariablesPlace) {
        if let (Some(draft), Some(now)) = (self.drafts.get_mut(place), place.read(collection)) {
            *draft = Draft::new(now);
        }
    }

    pub fn select(&mut self, place: VariablesPlace) {
        if self.drafts.contains_key(&place) {
            self.selected = Some(place);
        }
    }

    pub fn selected(&self) -> Option<(&VariablesPlace, &Draft)> {
        self.drafts.get_key_value(self.selected.as_ref()?)
    }

    pub fn selected_mut(&mut self) -> Option<&mut Draft> {
        self.drafts.get_mut(self.selected.as_ref()?)
    }

    pub fn is_edited(&self, place: &VariablesPlace) -> bool {
        self.drafts.get(place).is_some_and(Draft::is_edited)
    }

    /// The drafts with edits, to save. `Err`: the first that cannot be, for a
    /// row with a problem or an environment with no name.
    pub fn to_save(&self) -> Result<Vec<Save>, VariablesPlace> {
        self.drafts
            .iter()
            .filter(|(_, draft)| draft.is_edited())
            .map(|(place, draft)| {
                let edited = draft.table.edited(draft.name.trim());
                let edited = edited.filter(|_| !draft.name_is_empty());
                Ok(Save {
                    place: place.clone(),
                    was: draft.base.clone(),
                    edited: edited.ok_or_else(|| place.clone())?,
                })
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Environment, EnvironmentEntry, Revision};
    use crate::view::tree::tests::collection;

    fn env(stem: &str) -> VariablesPlace {
        VariablesPlace::Environment(stem.into())
    }

    fn decls() -> VariableDecls {
        let reference = SecretRef {
            env: Some("CI_TOKEN".into()),
        };
        [
            ("base", Variable::Value("https://a.test".into())),
            ("token", Variable::Secret(reference)),
        ]
        .into_iter()
        .collect()
    }

    /// A collection with the environments `ci` ("CI") and `local` ("Local").
    fn two() -> Collection {
        let mut c = collection(vec![]);
        for (stem, name) in [("ci", "CI"), ("local", "Local")] {
            set(&mut c, stem, name, decls());
        }
        c
    }

    fn set(c: &mut Collection, stem: &str, name: &str, variables: VariableDecls) {
        let file = Environment {
            name: name.into(),
            variables,
        };
        let revision = Revision::of(b"");
        c.environments
            .insert(stem.into(), EnvironmentEntry { file, revision });
    }

    #[test]
    fn a_table_goes_back_to_what_it_came_from() {
        let mut table = Table::new(&decls());
        let same = table.edited("CI").unwrap();
        assert_eq!(same.variables, decls());
        assert!(same.values.is_empty() && same.renamed.is_empty());
        // Blank rows are not saved.
        table.apply(Edit::Add);
        table.apply(Edit::Secret(2, true));
        assert_eq!(table.edited("CI"), Some(same));
        assert_eq!(table.problem(2), None);
    }

    #[test]
    fn secrets_keep_their_reference_and_never_their_value() {
        let mut table = Table::new(&decls());
        let row = &table.rows()[1];
        assert_eq!((row.value.expose(), row.secret), ("", true));
        assert!(row.placeholder().contains("CI_TOKEN"));

        table.apply(Edit::Name(1, "api_token".into()));
        let renamed = table.edited("").unwrap();
        assert_eq!(renamed.renamed["api_token"], "token");
        assert_eq!(renamed.variables.get("api_token"), decls().get("token"));

        table.apply(Edit::Value(1, Sensitive::new("s3cr3t")));
        // Typed as text, then made a secret.
        table.apply(Edit::Secret(0, true));
        let typed = table.edited("").unwrap();
        assert!(typed.renamed.is_empty());
        assert_eq!(typed.values["api_token"].expose(), "s3cr3t");
        assert_eq!(typed.values["base"].expose(), "https://a.test");
        assert_eq!(
            typed.variables.get("base"),
            Some(&Variable::Secret(SecretRef::default()))
        );
        assert!(!format!("{table:?}{typed:?}").contains("s3cr3t"));
    }

    #[test]
    fn rows_that_cannot_be_saved_say_why() {
        let mut table = Table::default();
        for (index, name) in ["a", "a b", "a", ""].into_iter().enumerate() {
            table.apply(Edit::Add);
            table.apply(Edit::Name(index, name.into()));
            table.apply(Edit::Value(index, Sensitive::new("1")));
        }
        let problems: Vec<_> = (0..5).map(|index| table.problem(index)).collect();
        assert_eq!(
            problems,
            [
                None,
                Some(Problem::InvalidName),
                Some(Problem::Repeated),
                Some(Problem::Unnamed),
                None
            ]
        );
        assert_eq!(table.edited(""), None);
        for index in [3, 2, 1] {
            table.apply(Edit::Remove(index));
        }
        table.apply(Edit::Remove(9));
        assert_eq!(table.edited("").unwrap().variables.len(), 1);
    }

    #[test]
    fn every_edited_environment_is_saved() {
        let mut c = two();
        let mut drafts = Drafts::environments(&c, Some("local"));
        assert_eq!(drafts.selected().unwrap().0, &env("local"));
        assert_eq!(drafts.to_save(), Ok(vec![]));

        let edit = |drafts: &mut Drafts, value: &str| {
            let table = &mut drafts.selected_mut().unwrap().table;
            table.apply(Edit::Value(0, Sensitive::new(value)));
        };
        edit(&mut drafts, "http://localhost");
        drafts.select(env("ci"));
        drafts.selected_mut().unwrap().name = " ".into();
        // The other edits stay while another environment shows.
        assert!(drafts.is_edited(&env("local")));
        assert_eq!(drafts.to_save(), Err(env("ci")));
        drafts.selected_mut().unwrap().name = "Continuous ".into();
        let saves = drafts.to_save().unwrap();
        let places: Vec<_> = saves.iter().map(|save| save.place.clone()).collect();
        assert_eq!(places, [env("ci"), env("local")]);
        assert_eq!(saves[0].edited.name, "Continuous");
        assert_eq!(saves[0].was.name, "CI");

        set(&mut c, "ci", "Continuous", decls());
        drafts.saved(&c, &env("ci"));
        assert!(!drafts.is_edited(&env("ci")));
        assert!(drafts.is_edited(&env("local")));
    }

    #[test]
    fn drafts_follow_the_collection_and_keep_their_edits() {
        let mut c = two();
        let mut drafts = Drafts::environments(&c, None);
        assert_eq!(drafts.selected().unwrap().0, &env("ci"));
        let table = &mut drafts.selected_mut().unwrap().table;
        table.apply(Edit::Value(0, Sensitive::new("mine")));

        set(&mut c, "ci", "CI", VariableDecls::default());
        set(&mut c, "local", "Here", VariableDecls::default());
        set(&mut c, "prod", "Production", decls());
        drafts.reload(&c);
        let draft = drafts.selected().unwrap().1;
        assert!(draft.changed_on_disk() && draft.is_edited());
        assert_eq!(draft.table.rows()[0].value.expose(), "mine");
        // Saving starts from what the file has now.
        assert_eq!(
            drafts.to_save().unwrap()[0].was,
            env("ci").read(&c).unwrap()
        );
        drafts.select(env("local"));
        let local = drafts.selected().unwrap().1;
        assert_eq!((local.name.as_str(), local.table.rows().len()), ("Here", 0));
        assert!(!local.changed_on_disk());

        // A reload that changes nothing keeps the row just added.
        let table = &mut drafts.selected_mut().unwrap().table;
        table.apply(Edit::Add);
        drafts.reload(&c);
        assert_eq!(drafts.selected().unwrap().1.table.rows().len(), 1);

        // A deleted environment gives its place to the first.
        c.environments.remove("local");
        drafts.reload(&c);
        assert_eq!(drafts.selected().unwrap().0, &env("ci"));
        drafts.select(env("prod"));
        assert_eq!(drafts.selected().unwrap().0, &env("prod"));
        c.environments.clear();
        drafts.reload(&c);
        assert_eq!(drafts.selected(), None);
        assert_eq!(drafts.to_save(), Ok(vec![]));
    }

    #[test]
    fn the_collection_is_edited_alone() {
        let mut c = two();
        c.file.variables = decls();
        let mut drafts = Drafts::of(&c, VariablesPlace::Collection).unwrap();
        drafts.reload(&c);
        assert_eq!(drafts.selected().unwrap().0, &VariablesPlace::Collection);
        assert_eq!(drafts.selected().unwrap().1.table.rows().len(), 2);
        assert_eq!(Drafts::of(&c, VariablesPlace::Folder("x".into())), None);
    }
}
