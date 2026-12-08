//! Generated fixtures: a large collection of spec v1 for
//! `perf-bench --scenario load-collection` (Phase 1, milestone 5) and the
//! test that loads it, one of equal requests for `cli-overhead` (milestone
//! 14), and for Phase 2's scenarios a collection with nested folders and a
//! large JSON body.

use std::fs;
use std::io;
use std::path::Path;

/// Requests per generated folder.
pub const REQUESTS_PER_FOLDER: usize = 50;

/// Writes a collection of `requests` requests to `dir`, in folders of
/// [`REQUESTS_PER_FOLDER`]: each folder has a `folder.toml` with an `order`
/// list (in reverse file-name order, so ordering does real work), variables
/// and, for every third one, its own auth. Requests mix methods, params,
/// headers, JSON bodies and asserts, like hand-written ones.
///
/// `dir` is replaced if it holds a collection; any other non-empty `dir` is
/// an error, so a wrong path cannot delete someone's files.
pub fn collection(dir: &Path, requests: usize) -> io::Result<()> {
    clear(dir)?;
    fs::create_dir_all(dir.join("environments"))?;
    let folders = requests.div_ceil(REQUESTS_PER_FOLDER);
    let folder_names: Vec<String> = (1..=folders).map(|f| format!("area-{f:02}")).collect();

    let mut text = String::from(
        "version = 1\n\
         id = \"6c1f2a9e-0d4b-4c7a-8e3f-5b2d9a1c7e40\"\n\
         name = \"Generated\"\n\
         description = \"A generated collection for perf-bench.\"\n",
    );
    push_order(
        &mut text,
        folder_names.iter().map(|name| format!("{name}/")),
    );
    text.push_str(
        "\n[variables]\n\
         base_url = \"http://127.0.0.1:8787\"\n\
         api_token = { secret = true }\n\
         \n[auth]\n\
         type = \"bearer\"\n\
         token = \"{{api_token}}\"\n",
    );
    fs::write(dir.join("collection.toml"), text)?;
    fs::write(
        dir.join("environments/local.toml"),
        "name = \"Local\"\n\n[variables]\nbase_url = \"http://127.0.0.1:8787\"\n",
    )?;

    for (f, folder) in folder_names.iter().enumerate() {
        let path = dir.join(folder);
        fs::create_dir(&path)?;
        let first = f * REQUESTS_PER_FOLDER;
        let count = REQUESTS_PER_FOLDER.min(requests - first);
        let files: Vec<String> = (first..first + count)
            .map(|r| format!("request-{:04}.toml", r + 1))
            .collect();
        let mut meta = format!("name = \"Area {}\"\n", f + 1);
        push_order(&mut meta, files.iter().rev().cloned());
        meta.push_str(&format!("\n[variables]\narea = \"{folder}\"\n"));
        if f % 3 == 2 {
            meta.push_str(
                "\n[auth]\ntype = \"api_key\"\nname = \"X-Api-Key\"\nvalue = \"{{api_token}}\"\nin = \"header\"\n",
            );
        }
        fs::write(path.join("folder.toml"), meta)?;
        for (i, file) in files.iter().enumerate() {
            fs::write(path.join(file), request(first + i + 1))?;
        }
    }
    Ok(())
}

/// Writes a collection of `requests` copies of `GET <url>`, with no asserts
/// and no auth, to `dir`, which is replaced as in [`collection`].
pub fn copies(dir: &Path, requests: usize, url: &str) -> io::Result<()> {
    clear(dir)?;
    fs::create_dir_all(dir)?;
    fs::write(
        dir.join("collection.toml"),
        "version = 1\nid = \"d1f6a3b8-2c47-4e0b-9b5d-7a8c3e6f1290\"\nname = \"Copies\"\n",
    )?;
    let request = format!("name = \"Copy\"\nmethod = \"GET\"\nurl = \"{url}\"\n");
    for n in 1..=requests {
        fs::write(dir.join(format!("copy-{n:04}.toml")), &request)?;
    }
    Ok(())
}

/// Folders at each level of [`nested`]: 5 areas, 5 groups in each, 4 sets in
/// each group.
const NESTED_FOLDERS: [usize; 3] = [5, 5, 4];

/// Writes the collection of the idle budget (Q5) to `dir`, which is replaced
/// as in [`collection`]: `requests` requests spread over the 100 folders of
/// the third level (`area-1/group-1/set-1/`).
pub fn nested(dir: &Path, requests: usize) -> io::Result<()> {
    clear(dir)?;
    fs::create_dir_all(dir)?;
    fs::write(
        dir.join("collection.toml"),
        "version = 1
         id = \"2b7e4c10-93d5-4f68-a1c2-7d0e5f9b8a36\"
         name = \"Nested\"
         
[variables]
         base_url = \"http://127.0.0.1:8787\"
         area = \"none\"
",
    )?;
    let [areas, groups, sets] = NESTED_FOLDERS;
    let leaves = areas * groups * sets;
    for leaf in 0..leaves {
        let names = [
            ("area", leaf / (groups * sets) + 1),
            ("group", leaf / sets % groups + 1),
            ("set", leaf % sets + 1),
        ];
        let mut path = dir.to_path_buf();
        for (kind, n) in names {
            path.push(format!("{kind}-{n}"));
            if !path.exists() {
                fs::create_dir(&path)?;
                fs::write(
                    path.join("folder.toml"),
                    format!(
                        "name = \"{kind} {n}\"
"
                    ),
                )?;
            }
        }
        for n in (leaf..requests).step_by(leaves) {
            fs::write(
                path.join(format!("request-{:04}.toml", n + 1)),
                request(n + 1),
            )?;
        }
    }
    Ok(())
}

/// A pretty-printed JSON array of at least `bytes` bytes (and less than 200
/// more), as a user would have it in the body editor.
pub fn json_body(bytes: usize) -> String {
    let mut text = String::from("[");
    let mut n = 0;
    while text.len() < bytes {
        if n > 0 {
            text.push(',');
        }
        n += 1;
        text.push_str(&format!(
            "
  {{
    \"id\": {n},
    \"name\": \"item {n}\",
    \"active\": {},
    \"tags\": [\"generated\", \"perf\"]
  }}",
            n % 2 == 0
        ));
    }
    text.push_str(
        "
]
",
    );
    text
}

/// Removes the collection at `dir`, if any. Any other non-empty `dir` is an
/// error.
fn clear(dir: &Path) -> io::Result<()> {
    if !dir.exists() {
        return Ok(());
    }
    if dir.join("collection.toml").is_file() {
        fs::remove_dir_all(dir)?;
    } else if fs::read_dir(dir)?.next().is_some() {
        return Err(io::Error::other(format!(
            "{} is not empty and holds no collection: not replacing it",
            dir.display()
        )));
    }
    Ok(())
}

/// `order = [ … ]`, one entry per line.
fn push_order(text: &mut String, names: impl Iterator<Item = String>) {
    text.push_str("order = [\n");
    for name in names {
        text.push_str(&format!("  \"{name}\",\n"));
    }
    text.push_str("]\n");
}

/// Request number `n`: a GET with query params, or a POST with a JSON body.
fn request(n: usize) -> String {
    let mut text = format!(
        "# Generated request {n}.\n\
         name = \"Request {n}\"\n\
         description = \"Request number {n} of the generated collection.\"\n"
    );
    if !n.is_multiple_of(2) {
        text.push_str(&format!(
            "method = \"GET\"\n\
             url = \"{{{{base_url}}}}/json/{{{{size}}}}\"\n\
             query = [\n  {{ name = \"page\", value = \"{}\" }},\n  {{ name = \"per_page\", value = \"50\" }},\n  {{ name = \"debug\", value = \"true\", enabled = false }},\n]\n",
            n % 7 + 1
        ));
    } else {
        text.push_str("method = \"POST\"\nurl = \"{{base_url}}/echo\"\n");
    }
    text.push_str(
        "headers = [\n  { name = \"Accept\", value = \"application/json\" },\n  { name = \"X-Area\", value = \"{{area}}\" },\n]\n",
    );
    text.push_str(&format!(
        "\n[variables]\nsize = \"{}\"\n",
        1024 * (n % 8 + 1)
    ));
    if n.is_multiple_of(2) {
        text.push_str(&format!(
            "\n[body]\ntype = \"json\"\ncontent = '''\n{{\n  \"id\": {n},\n  \"name\": \"item {n}\",\n  \"tags\": [\"generated\", \"perf\"]\n}}\n'''\n"
        ));
    }
    text.push_str(
        "\n[[asserts]]\nstatus = 200\n\n[[asserts]]\nheader = \"Content-Type\"\ncontains = \"application/json\"\n\n[[asserts]]\nmax_duration_ms = 500\n",
    );
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_json_body_is_valid_and_about_the_size_asked() {
        let text = json_body(1024 * 1024);
        assert!((1024 * 1024..1024 * 1024 + 200).contains(&text.len()));
        let value: serde_json::Value = serde_json::from_str(&text).unwrap();
        assert!(value.as_array().unwrap().len() > 1000);
    }
}
