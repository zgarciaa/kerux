//! `kerux`: runs collections from the command line, and imports them.
//!
//! The run loop is `kerux_core::run`. This binary parses the arguments,
//! wires the crates that do the work and prints what the loop emits.
//!
//! Exit codes of a run: 0 when every request passed, 1 when one failed (an assert,
//! or no response) or the report could not be written, 2 for bad input,
//! with nothing sent.

mod human;
mod import;
mod junit;
mod terminal;

use std::fs::File;
use std::io::{self, Write as _};
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::pin::pin;
use std::process::ExitCode;
use std::sync::Arc;
use std::task::{Context, Poll, Wake, Waker};
use std::thread::{self, Thread};

use clap::{Arg, ArgAction, ArgMatches, Command, value_parser};
use kerux_core::model::{Variables, is_valid_name};
use kerux_core::vars::{OnUnresolved, SecretChain};
use kerux_core::{CookieJar, Run, RunOptions, SendOptions, Storage};
use kerux_http::{Flavor, HttpEngine};
use kerux_storage::{FolderStorage, OsKeychain};

/// Bad input, as clap exits for a bad option.
const BAD_INPUT: u8 = 2;

fn command() -> Command {
    Command::new("kerux")
        .version(env!("CARGO_PKG_VERSION"))
        .about("Runs HTTP request collections, and imports them from other tools")
        .subcommand_required(true)
        .arg_required_else_help(true)
        .subcommand(
            Command::new("run")
                .about("Sends the requests of a collection in order and checks their asserts")
                .after_help(
                    "Exit codes: 0 every request passed; 1 an assert failed or a request got \
                     no response, or the report could not be written; 2 bad input, nothing \
                     was sent.",
                )
                .arg(
                    Arg::new("collection")
                        .required(true)
                        .value_parser(value_parser!(PathBuf))
                        .help("The collection folder, or its collection.toml"),
                )
                .arg(
                    Arg::new("env")
                        .long("env")
                        .value_name("name")
                        .help("Environment: `ci` for environments/ci.toml"),
                )
                .arg(
                    Arg::new("folder")
                        .long("folder")
                        .value_name("path")
                        .help("Run only this folder of the collection: `users/admin`"),
                )
                .arg(
                    Arg::new("var")
                        .long("var")
                        .value_name("key=value")
                        .action(ArgAction::Append)
                        .value_parser(variable)
                        .help("Set a variable, over every other value it has; repeatable"),
                )
                .arg(
                    Arg::new("bail")
                        .long("bail")
                        .action(ArgAction::SetTrue)
                        .help("Stop after the first request that fails"),
                )
                .arg(
                    Arg::new("allow-unresolved")
                        .long("allow-unresolved")
                        .action(ArgAction::SetTrue)
                        .help("Send {{name}} as written when no variable has that name"),
                )
                .arg(
                    Arg::new("reporter")
                        .long("reporter")
                        .value_name("format")
                        .value_parser(["junit"])
                        .help("Write a report: to --output, or to stdout in place of the results"),
                )
                .arg(
                    Arg::new("output")
                        .long("output")
                        .value_name("file")
                        .requires("reporter")
                        .value_parser(value_parser!(PathBuf))
                        .help("The report's file, replaced if it exists"),
                ),
        )
        .subcommand(import::command())
}

/// `key=value`; the value may be empty or hold more `=`.
fn variable(text: &str) -> Result<(String, String), String> {
    let (name, value) = text.split_once('=').ok_or("write it as key=value")?;
    if !is_valid_name(name) {
        return Err(format!("`{name}` is not a variable name"));
    }
    Ok((name.to_owned(), value.to_owned()))
}

fn main() -> ExitCode {
    let matches = command().get_matches();
    let result = match matches.subcommand() {
        Some(("run", args)) => run(args),
        Some(("import", args)) => match args.subcommand() {
            Some(("postman", args)) => import::postman(args),
            _ => unreachable!("clap requires a known subcommand"),
        },
        _ => unreachable!("clap requires a known subcommand"),
    };
    result.unwrap_or_else(|error| {
        eprintln!("kerux: {error}");
        ExitCode::from(BAD_INPUT)
    })
}

/// `kerux run`. An error is bad input: nothing was sent.
fn run(args: &ArgMatches) -> Result<ExitCode, String> {
    let path: &PathBuf = args.get_one("collection").expect("required");
    let variables: Variables = args
        .get_many::<(String, String)>("var")
        .unwrap_or_default()
        .cloned()
        .collect();
    let options = RunOptions {
        environment: args.get_one("env").cloned(),
        folder: args.get_one("folder").map(|path: &String| folder(path)),
        bail: args.get_flag("bail"),
        on_unresolved: if args.get_flag("allow-unresolved") {
            OnUnresolved::Keep
        } else {
            OnUnresolved::Error
        },
        send: SendOptions {
            cookies: Some(CookieJar::new()),
            ..SendOptions::default()
        },
    };

    let collection = FolderStorage
        .open(path)
        .map_err(|error| cannot_run(path, &error))?;
    let run =
        Run::new(&collection, &variables, options).map_err(|error| cannot_run(path, &error))?;
    for warning in &collection.warnings {
        eprintln!("{warning}");
    }
    // The run needs none of these files, or it would not start.
    for error in collection.errors() {
        eprintln!("warning: not part of this run: {error}");
    }
    let scripts = run.ignored_scripts();
    if let Some(first) = scripts.first() {
        let more = match scripts.len() {
            1 => String::new(),
            n => format!(" and {} more", n - 1),
        };
        eprintln!("warning: this version does not run scripts: {first}{more}");
    }

    // Before anything is sent: a run whose report has nowhere to go is bad
    // input.
    let output: Option<&PathBuf> = args.get_one("output");
    let file = output
        .map(|path| File::create(path).map_err(|error| cannot_write(path, &error)))
        .transpose()?;
    // `junit` is the only format.
    let mut junit = args.contains_id("reporter").then(junit::Reporter::new);
    // A report on stdout goes alone.
    let mut human =
        (junit.is_none() || file.is_some()).then(|| human::Reporter::new(terminal::stdout_color()));

    let engine = HttpEngine::start(Flavor::default())
        .map_err(|error| format!("cannot start the HTTP engine: {error}"))?;
    // Not dropped: that waits for a DNS lookup that a timeout left behind,
    // and the process is about to end.
    let engine = ManuallyDrop::new(engine);
    let secrets = SecretChain::new(OsKeychain::new());
    let summary = block_on(run.execute(&*engine, &secrets, |event| {
        if let Some(human) = &mut human {
            human.event(&event);
        }
        if let Some(junit) = &mut junit {
            junit.event(&event);
        }
    }));
    if let Some(human) = &human {
        human.summary(&summary);
    }
    if let Some(junit) = &junit {
        let xml = junit.xml(&collection.file.name, &run, &summary);
        let written = match file {
            Some(mut file) => file.write_all(xml.as_bytes()),
            None => {
                let mut stdout = io::stdout().lock();
                stdout
                    .write_all(xml.as_bytes())
                    .and_then(|()| stdout.flush())
            }
        };
        if let Err(error) = written {
            let path = output.map_or(Path::new("stdout"), PathBuf::as_path);
            eprintln!("kerux: {}", cannot_write(path, &error));
            return Ok(ExitCode::FAILURE);
        }
    }
    Ok(if summary.success() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}

/// One line for an error, or a line per file that does not load.
fn cannot_run(path: &Path, error: &dyn std::error::Error) -> String {
    format!("cannot run {}:\n{error}", path.display())
}

fn cannot_write(path: &Path, error: &io::Error) -> String {
    format!("cannot write the report to {}: {error}", path.display())
}

/// `--folder` as the collection names it: a Windows shell completes
/// `users\admin\`.
fn folder(path: &str) -> String {
    if cfg!(windows) {
        path.replace('\\', "/")
    } else {
        path.to_owned()
    }
}

/// Runs `future` on this thread, which sleeps while it waits for the HTTP
/// engine.
fn block_on<F: Future>(future: F) -> F::Output {
    struct Unpark(Thread);
    impl Wake for Unpark {
        fn wake(self: Arc<Self>) {
            self.0.unpark();
        }
    }
    let mut future = pin!(future);
    let waker = Waker::from(Arc::new(Unpark(thread::current())));
    let mut cx = Context::from_waker(&waker);
    loop {
        if let Poll::Ready(out) = future.as_mut().poll(&mut cx) {
            return out;
        }
        thread::park();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_command_is_well_formed() {
        command().debug_assert();
    }

    #[test]
    fn variables_split_at_the_first_equals_sign() {
        let pair = |name: &str, value: &str| Ok((name.to_owned(), value.to_owned()));
        assert_eq!(variable("a=b"), pair("a", "b"));
        assert_eq!(variable("a="), pair("a", ""));
        assert_eq!(variable("a.b=c=d"), pair("a.b", "c=d"));
        assert!(variable("a").is_err());
        assert!(variable("=b").is_err());
        assert!(variable("1a=b").is_err());
    }
}
