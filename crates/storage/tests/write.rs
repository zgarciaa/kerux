//! `FolderStorage`'s writes (Phase 1, milestone 6): every file of
//! `examples/` saves back byte for byte, a one-value change is a one-line
//! diff in every file kind, the canonical layout reads back as the same
//! model, and a file that changed on disk is never overwritten.

use std::fs;
use std::path::{Path, PathBuf};

use kerux_core::model::{Auth, Collection, Environment, Item, Param, Revision};
use kerux_core::storage::{Expect, FileRef, WriteError};
use kerux_core::{CommandError, Commands, Storage};
use kerux_storage::{FolderStorage, Permanent};

fn basic() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/basic")
}

/// A fresh copy of `examples/basic` for one test.
fn copy_of_basic(test: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("write")
        .join(test);
    if dir.exists() {
        fs::remove_dir_all(&dir).unwrap();
    }
    copy_dir(&basic(), &dir);
    dir
}

fn copy_dir(from: &Path, to: &Path) {
    fs::create_dir_all(to).unwrap();
    for entry in fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_dir(&entry.path(), &target);
        } else {
            fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn open(dir: &Path) -> Collection {
    let collection = FolderStorage.open(dir).unwrap();
    assert!(collection.errors().is_empty(), "{:?}", collection.errors());
    collection
}

/// Every file of the collection that the format knows, with its model.
fn files(collection: &Collection) -> Vec<(String, FileRef<'_>)> {
    fn walk<'c>(items: &'c [Item], prefix: &str, out: &mut Vec<(String, FileRef<'c>)>) {
        for item in items {
            match item {
                Item::Request(entry) => {
                    out.push((
                        format!("{prefix}{}", entry.file_name),
                        FileRef::Request(&entry.request),
                    ));
                }
                Item::Folder(folder) => {
                    let dir = format!("{prefix}{}/", folder.dir_name);
                    if folder.revision.is_some() {
                        out.push((format!("{dir}folder.toml"), FileRef::Folder(&folder.file)));
                    }
                    walk(&folder.items, &dir, out);
                }
                Item::Broken(_) => panic!("examples have no broken files"),
            }
        }
    }
    let mut out = vec![(
        "collection.toml".to_owned(),
        FileRef::Collection(&collection.file),
    )];
    walk(&collection.items, "", &mut out);
    for (stem, environment) in &collection.environments {
        out.push((
            format!("environments/{stem}.toml"),
            FileRef::Environment(&environment.file),
        ));
    }
    out
}

fn read(dir: &Path, path: &str) -> String {
    fs::read_to_string(dir.join(path)).unwrap()
}

#[test]
fn every_file_saves_back_byte_for_byte() {
    let dir = copy_of_basic("saves-back");
    let collection = open(&dir);
    let files = files(&collection);
    assert_eq!(
        files.len(),
        14,
        "{:?}",
        files.iter().map(|f| &f.0).collect::<Vec<_>>()
    );
    for (path, file) in files {
        let before = fs::read(dir.join(&path)).unwrap();
        let revision = FolderStorage
            .write(&dir, &path, file, Expect::Unchanged(Revision::of(&before)))
            .unwrap();
        assert_eq!(revision, Revision::of(&before), "{path}");
        assert_eq!(fs::read(dir.join(&path)).unwrap(), before, "{path}");
    }
}

/// Lines of `after` that differ from `before`, as (before, after); both
/// must have the same number of lines.
fn changed_lines<'a>(before: &'a str, after: &'a str) -> Vec<(&'a str, &'a str)> {
    assert_eq!(before.lines().count(), after.lines().count(), "{after}");
    before
        .lines()
        .zip(after.lines())
        .filter(|(a, b)| a != b)
        .collect()
}

#[test]
fn a_one_value_change_is_a_one_line_diff_in_every_file() {
    let dir = copy_of_basic("one-line");
    let collection = open(&dir);
    for (path, file) in files(&collection) {
        let before = read(&dir, &path);
        let renamed = |name: &str| format!("{name} (renamed)");
        let expect = Expect::Unchanged(Revision::of(before.as_bytes()));
        match file {
            FileRef::Collection(file) => {
                let mut file = file.clone();
                file.name = renamed(&file.name);
                FolderStorage
                    .write(&dir, &path, FileRef::Collection(&file), expect)
                    .unwrap();
            }
            FileRef::Folder(file) => {
                let mut file = file.clone();
                file.name = Some(renamed(file.name.as_deref().unwrap()));
                FolderStorage
                    .write(&dir, &path, FileRef::Folder(&file), expect)
                    .unwrap();
            }
            FileRef::Request(request) => {
                let mut request = request.clone();
                request.url.push_str("/v2");
                FolderStorage
                    .write(&dir, &path, FileRef::Request(&request), expect)
                    .unwrap();
            }
            FileRef::Environment(environment) => {
                let mut environment = environment.clone();
                environment.name = renamed(&environment.name);
                FolderStorage
                    .write(&dir, &path, FileRef::Environment(&environment), expect)
                    .unwrap();
            }
        }
        let after = read(&dir, &path);
        let changed = changed_lines(&before, &after);
        assert_eq!(changed.len(), 1, "{path}: {changed:?}");
        assert!(
            changed[0].1.contains("(renamed)") || changed[0].1.contains("/v2\""),
            "{path}: {changed:?}"
        );
    }
}

#[test]
fn the_canonical_layout_reads_back_as_the_same_model() {
    let dir = copy_of_basic("canonical-source");
    let collection = open(&dir);
    let target = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("write")
        .join("canonical");
    if target.exists() {
        fs::remove_dir_all(&target).unwrap();
    }
    for (path, file) in files(&collection) {
        let parent = target.join(&path);
        fs::create_dir_all(parent.parent().unwrap()).unwrap();
        FolderStorage
            .write(&target, &path, file, Expect::New)
            .unwrap();
        let text = read(&target, &path);
        assert!(
            !text.contains('\r') && text.ends_with('\n'),
            "{path}: {text}"
        );
        assert!(!text.contains("\n\n\n"), "{path}: {text}");
    }
    fs::create_dir_all(target.join("files")).unwrap();
    fs::copy(
        basic().join("files/report.csv"),
        target.join("files/report.csv"),
    )
    .unwrap();
    let written = open(&target);
    assert_eq!(written.file, collection.file);
    assert_eq!(written.items.len(), collection.items.len());
    assert_eq!(written.requests(), collection.requests());
    let files = |c: &Collection| {
        c.environments
            .iter()
            .map(|(stem, entry)| (stem.clone(), entry.file.clone()))
            .collect::<Vec<_>>()
    };
    assert_eq!(files(&written), files(&collection));
    assert!(written.warnings.is_empty(), "{:?}", written.warnings);

    // Files that hold no comment and no hand-written layout are already
    // canonical: written fresh, they come out the same.
    for path in [
        "get-items.toml",
        "users/folder.toml",
        "users/upload-report.toml",
    ] {
        assert_eq!(read(&target, path), read(&basic(), path), "{path}");
    }
}

#[test]
fn a_file_changed_on_disk_is_not_overwritten() {
    let dir = copy_of_basic("conflict");
    let mut collection = open(&dir);
    let commands = Commands::new(&FolderStorage, &Permanent);
    let mut request = collection.request("get-items.toml").unwrap().clone();
    request.query.push(Param::new("sort", "name"));

    // Edited behind the model's back.
    let edited = read(&dir, "get-items.toml").replace("per_page", "page_size");
    fs::write(dir.join("get-items.toml"), &edited).unwrap();
    assert_eq!(
        commands.save_request(&mut collection, "get-items.toml", request.clone()),
        Err(CommandError::Conflict {
            path: "get-items.toml".into()
        })
    );
    assert_eq!(read(&dir, "get-items.toml"), edited);

    // Removed behind its back.
    fs::remove_file(dir.join("users/log-in.toml")).unwrap();
    let mut log_in = collection.request("users/log-in.toml").unwrap().clone();
    log_in.auth = Auth::None;
    assert_eq!(
        commands.save_request(&mut collection, "users/log-in.toml", log_in),
        Err(CommandError::Conflict {
            path: "users/log-in.toml".into()
        })
    );
    assert!(!dir.join("users/log-in.toml").exists());

    // Deleting a folder with an edited file deletes nothing.
    let note = read(&dir, "admin/send-note.toml") + "# edited\n";
    fs::write(dir.join("admin/send-note.toml"), &note).unwrap();
    assert_eq!(
        commands.delete(&mut collection, "admin/"),
        Err(CommandError::Conflict {
            path: "admin/send-note.toml".into()
        })
    );
    assert_eq!(read(&dir, "admin/send-note.toml"), note);

    // A folder.toml that appeared since the load is not replaced. `extra/`
    // had none when the collection loaded.
    let dir2 = copy_of_basic("conflict-appeared");
    fs::create_dir(dir2.join("extra")).unwrap();
    for name in ["a", "b"] {
        fs::write(
            dir2.join(format!("extra/{name}.toml")),
            format!("name = \"{name}\"\nmethod = \"GET\"\nurl = \"{{{{base_url}}}}/echo\"\n"),
        )
        .unwrap();
    }
    let mut other = open(&dir2);
    fs::write(dir2.join("extra/folder.toml"), "name = \"Mine\"\n").unwrap();
    assert_eq!(
        commands.reorder(&mut other, "extra/b.toml", 0),
        Err(CommandError::Conflict {
            path: "extra/folder.toml".into()
        })
    );
    assert_eq!(read(&dir2, "extra/folder.toml"), "name = \"Mine\"\n");

    // After a reload the save goes through.
    let mut collection = open(&dir);
    let mut request = collection.request("get-items.toml").unwrap().clone();
    request.query.push(Param::new("sort", "name"));
    commands
        .save_request(&mut collection, "get-items.toml", request)
        .unwrap();
    assert!(read(&dir, "get-items.toml").contains("page_size"));
    assert!(read(&dir, "get-items.toml").contains("\"sort\""));
}

#[test]
fn a_new_file_never_replaces_one_on_disk() {
    let dir = copy_of_basic("new-file");
    let collection = open(&dir);
    let request = collection.request("get-items.toml").unwrap();
    assert_eq!(
        FolderStorage.write(
            &dir,
            "users/log-in.toml",
            FileRef::Request(request),
            Expect::New
        ),
        Err(WriteError::Exists {
            path: "users/log-in.toml".into()
        })
    );
    assert_eq!(
        FolderStorage.rename(&dir, "get-items.toml", "users/log-in.toml"),
        Err(WriteError::Exists {
            path: "users/log-in.toml".into()
        })
    );
    // An empty directory is not replaced either (Unix would).
    fs::create_dir(dir.join("empty")).unwrap();
    assert_eq!(
        FolderStorage.rename(&dir, "users", "empty"),
        Err(WriteError::Exists {
            path: "empty".into()
        })
    );
    assert_eq!(
        FolderStorage.create_dir(&dir, "users"),
        Err(WriteError::Exists {
            path: "users".into()
        })
    );
    // A change of case only is a rename of the same entry.
    FolderStorage
        .rename(&dir, "get-items.toml", "Get-Items.toml")
        .unwrap();
    let names: Vec<String> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(names.contains(&"Get-Items.toml".to_owned()), "{names:?}");
    assert!(!names.contains(&"get-items.toml".to_owned()), "{names:?}");
}

#[test]
fn crlf_files_are_edited_in_place() {
    let dir = copy_of_basic("crlf");
    let path = "users/delete-user.toml";
    let crlf = read(&dir, path).replace('\n', "\r\n");
    fs::write(dir.join(path), &crlf).unwrap();
    let mut collection = open(&dir);
    let commands = Commands::new(&FolderStorage, &Permanent);
    let mut request = collection.request(path).unwrap().clone();
    request.query[0].value = "43".into();
    request
        .headers
        .push(Param::new("Accept", "application/json"));
    commands
        .save_request(&mut collection, path, request)
        .unwrap();
    let after = read(&dir, path);
    assert!(!after.replace("\r\n", "").contains('\n'), "{after:?}");
    assert!(after.contains("{ name = \"id\", value = \"43\" },\r\n"));
    assert!(after.contains(
        "headers = [\r\n  { name = \"Accept\", value = \"application/json\" },\r\n]\r\n"
    ));
    assert!(after.contains("# bench-server echoes the request"));
}

#[test]
fn saved_environments_keep_their_comments() {
    let dir = copy_of_basic("environment");
    let collection = open(&dir);
    let path = "environments/ci.toml";
    let before = read(&dir, path);
    let ci: &Environment = &collection.environments["ci"].file;
    let mut ci = ci.clone();
    ci.variables = ci
        .variables
        .iter()
        .filter(|(name, _)| *name != "api_token")
        .map(|(name, v)| (name, v.clone()))
        .collect();
    FolderStorage
        .write(
            &dir,
            path,
            FileRef::Environment(&ci),
            Expect::Unchanged(Revision::of(before.as_bytes())),
        )
        .unwrap();
    let after = read(&dir, path);
    // The comment lines above `api_token` belonged to it.
    assert_eq!(
        after,
        "name = \"CI\"\n\n[variables]\nbase_url = \"http://127.0.0.1:8787\"\n\
         admin_password = { secret = true, env = \"CI_ADMIN_PASSWORD\" }\n"
    );
}
