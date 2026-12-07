//! `kerux import postman`: a Postman collection becomes a collection folder.
//!
//! Exit codes: 0 when it was written, whatever the report says; 1 when
//! writing it failed; 2 for bad input, with nothing written.

use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use kerux_core::commands::{Created, SecretValue};
use kerux_core::model::{CollectionId, Item};
use kerux_core::vars::{Keychain, env_var_name};
use kerux_core::{CommandError, Commands, PossibleSecrets};
use kerux_import::postman::{self, Note};
use kerux_storage::{FolderStorage, OsKeychain, Permanent};

use crate::human::{count, print};

pub fn command() -> Command {
    Command::new("import")
        .about("Turns a collection of another tool into a collection folder")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(
            Command::new("postman")
                .about("Imports a Postman collection exported as \"Collection v2.1\"")
                .after_help(
                    "Passwords, tokens and keys go to the system's keychain and the files get \
                     {{name}} in their place.\n\n\
                     Exit codes: 0 imported; 1 the collection could not be written; 2 bad \
                     input, nothing was written.",
                )
                .arg(
                    Arg::new("file")
                        .required(true)
                        .value_parser(value_parser!(PathBuf))
                        .help("The exported .json file"),
                )
                .arg(
                    Arg::new("folder")
                        .required(true)
                        .value_parser(value_parser!(PathBuf))
                        .help("The folder of the new collection: a new one, or empty"),
                )
                .arg(
                    Arg::new("possible-secrets")
                        .long("possible-secrets")
                        .value_name("action")
                        .value_parser(["move", "keep"])
                        .help(
                            "What to do with text that may be a secret, such as a Cookie \
                             header: move it to secrets, or keep it in the files",
                        ),
                )
                .arg(
                    Arg::new("no-keychain")
                        .long("no-keychain")
                        .action(ArgAction::SetTrue)
                        .help("Do not save the values of the secrets"),
                ),
        )
}

/// `kerux import postman`. An error is bad input: nothing was written.
pub fn postman(args: &ArgMatches) -> Result<ExitCode, String> {
    let file: &PathBuf = args.get_one("file").expect("required");
    let folder: &PathBuf = args.get_one("folder").expect("required");
    let cannot_import =
        |error: &dyn std::fmt::Display| format!("cannot import {}: {error}", file.display());

    let json = fs::read_to_string(file).map_err(|error| cannot_import(&error))?;
    let import = postman::parse(&json).map_err(|error| cannot_import(&error))?;
    let action = args
        .get_one::<String>("possible-secrets")
        .map(String::as_str);
    let possible = match action {
        Some("move") => PossibleSecrets::Move,
        Some(_) => PossibleSecrets::Keep,
        None => {
            let places = import.collection.possible_secrets();
            if !places.is_empty() {
                return Err(cannot_import(&undecided(&places)));
            }
            PossibleSecrets::Keep
        }
    };

    let keychain = (!args.get_flag("no-keychain")).then(OsKeychain::new);
    let created = Commands::new(&FolderStorage, &Permanent).create_collection(
        folder,
        CollectionId::random(),
        import.collection,
        possible,
        keychain.as_ref().map(|keychain| keychain as &dyn Keychain),
    );
    match created {
        Ok(created) => {
            print(&summary(&created, &import.report));
            Ok(ExitCode::SUCCESS)
        }
        Err(error @ CommandError::NotEmpty { .. }) => Err(cannot_import(&error)),
        Err(error) => {
            eprintln!("kerux: {}", cannot_import(&error));
            Ok(ExitCode::FAILURE)
        }
    }
}

/// The question that only the user can answer.
fn undecided(places: &[String]) -> String {
    let mut out = "this text may be secret, and would be in the files:\n".to_owned();
    for place in places {
        let _ = writeln!(out, "  {}", one_line(place));
    }
    out += "Say what to do with it: --possible-secrets move (to secrets) or keep (in the files)";
    out
}

fn summary(created: &Created, report: &[Note]) -> String {
    let collection = &created.collection;
    let mut out = format!(
        "{}: {} and {} in {}\n",
        one_line(&collection.file.name),
        count(collection.requests().len(), "request"),
        count(folders(&collection.items), "folder"),
        collection.root.display()
    );
    if !created.secrets.is_empty() {
        out += "\nSecrets, whose values are not in the files:\n";
    }
    for (name, value) in &created.secrets {
        let variable = env_var_name(name);
        let state = match value {
            SecretValue::Kept => "in the keychain".to_owned(),
            SecretValue::Missing => format!("has no value: set {variable}"),
            SecretValue::NotKept(None) => format!("not saved: set {variable}"),
            SecretValue::NotKept(Some(why)) => format!("not saved ({why}): set {variable}"),
        };
        let _ = writeln!(out, "  {name}: {}", one_line(&state));
    }
    if !created.as_text.is_empty() {
        out += "\nThe value of a secret was here; {{name}} in its place is only text:\n";
    }
    for place in &created.as_text {
        let _ = writeln!(out, "  {}", one_line(place));
    }
    if !created.undefined.is_empty() {
        let names: Vec<&str> = created.undefined.iter().map(String::as_str).collect();
        let _ = write!(
            out,
            "\nVariables to define in an environment, or with --var:\n  {}\n",
            names.join(", ")
        );
    }
    if !report.is_empty() {
        out += "\nNot the same as in Postman:\n";
    }
    for note in report {
        let _ = writeln!(out, "  {}", one_line(&note.to_string()));
    }
    out
}

fn folders(items: &[Item]) -> usize {
    items
        .iter()
        .map(|item| match item {
            Item::Folder(folder) => 1 + folders(&folder.items),
            Item::Request(_) | Item::Broken(_) => 0,
        })
        .sum()
}

/// Text of the imported file, which could hold a terminal's control codes.
fn one_line(text: &str) -> String {
    text.replace(char::is_control, " ")
}
