//! File and directory names from display names: the slug rule of spec v1
//! ([spec](../../../docs/collection-format.md#file-names)). Pure functions;
//! [`crate::commands`] applies them when it creates, renames or moves an
//! entry.

use std::borrow::Cow;

use icu_normalizer::ComposingNormalizerBorrowed;

use crate::model::EntryKind;

/// The longest slug in bytes, before a `-1` or `-N` suffix.
pub const MAX_BYTES: usize = 60;

/// Names Windows reserves for devices, with any extension.
const DEVICE_NAMES: [&str; 22] = [
    "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
    "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
];

/// The slug of `name` (steps 1 to 5 of the rule), without the `.toml` of a
/// request file: lowercased, NFC, runs of characters other than letters and
/// digits turned into one `-`, trimmed, cut to [`MAX_BYTES`], `request` or
/// `folder` when nothing is left, and `-1` after a reserved name. `top` says
/// whether the entry is at the top level of the collection.
pub fn slug(name: &str, kind: EntryKind, top: bool) -> String {
    let empty = match kind {
        EntryKind::Request => "request",
        EntryKind::Folder => "folder",
    };
    let mut out = words(name, empty);
    if is_reserved(&out, top) {
        out.push_str("-1");
    }
    out
}

/// The slug of an environment's `name`, the stem of its file: as [`slug`],
/// with `environment` when nothing is left. The layout reserves no name in
/// `environments/`.
pub fn environment_slug(name: &str) -> String {
    let mut out = words(name, "environment");
    if DEVICE_NAMES.contains(&out.as_str()) {
        out.push_str("-1");
    }
    out
}

/// Steps 1 to 4 of the rule; `empty` when nothing is left.
fn words(name: &str, empty: &str) -> String {
    let lower = name.to_lowercase();
    let mut out = String::with_capacity(lower.len());
    let mut dash = false;
    for c in nfc(&lower).chars() {
        if c.is_alphanumeric() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            dash = false;
            out.push(c);
        } else {
            dash = true;
        }
    }
    if out.len() > MAX_BYTES {
        let mut end = MAX_BYTES;
        while !out.is_char_boundary(end) {
            end -= 1;
        }
        out.truncate(end);
        out.truncate(out.trim_end_matches('-').len());
    }
    if out.is_empty() {
        out.push_str(empty);
    }
    out
}

/// Whether `slug` is a name the layout or Windows reserves at that level.
fn is_reserved(slug: &str, top: bool) -> bool {
    let layout = if top {
        ["collection", "environments"].contains(&slug)
    } else {
        slug == "folder"
    };
    layout || DEVICE_NAMES.contains(&slug)
}

/// Step 6: the names to try for an entry whose slug is `base`, in order:
/// `base`, `base-2`, `base-3`, …, each followed by `ext` (`.toml` for a
/// request, empty for a folder). The caller skips the ones a sibling
/// already uses ([`same_name`]) and, because a file can appear on disk at
/// any time, moves on to the next when the file system says the name is
/// taken.
pub fn candidates<'a>(base: &'a str, ext: &'a str) -> impl Iterator<Item = String> + 'a {
    std::iter::once(format!("{base}{ext}")).chain((2u32..).map(move |n| format!("{base}-{n}{ext}")))
}

/// Whether two names on disk collide: compared case-insensitively, as
/// macOS and Windows do.
pub fn same_name(a: &str, b: &str) -> bool {
    a == b || a.to_lowercase() == b.to_lowercase()
}

fn nfc(text: &str) -> Cow<'_, str> {
    ComposingNormalizerBorrowed::new_nfc().normalize(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(name: &str) -> String {
        format!("{}.toml", slug(name, EntryKind::Request, false))
    }

    #[test]
    fn the_spec_examples() {
        assert_eq!(request("Create user"), "create-user.toml");
        assert_eq!(request("Log in (Basic auth)"), "log-in-basic-auth.toml");
        assert_eq!(request("Crear sesión"), "crear-sesión.toml");
        assert_eq!(request("???"), "request.toml");
        assert_eq!(slug("", EntryKind::Folder, true), "folder");
        // Step 4 gives `folder`, which step 5 reserves inside a folder.
        assert_eq!(slug("", EntryKind::Folder, false), "folder-1");
    }

    #[test]
    fn environments_have_their_own_empty_name_and_no_layout_names() {
        for (name, stem) in [
            ("CI (staging)", "ci-staging"),
            ("???", "environment"),
            ("Folder", "folder"),
            ("Collection", "collection"),
            ("NUL", "nul-1"),
        ] {
            assert_eq!(environment_slug(name), stem);
        }
    }

    #[test]
    fn letters_and_digits_of_any_script_are_kept() {
        assert_eq!(request("  GET /users/{id}  "), "get-users-id.toml");
        assert_eq!(request("Ünïcödé — ΑΒΓ 名前 ٣"), "ünïcödé-αβγ-名前-٣.toml");
        assert_eq!(request("a_b.c--d"), "a-b-c-d.toml");
        assert_eq!(request("v2.1"), "v2-1.toml");
    }

    #[test]
    fn names_are_normalized_to_nfc() {
        // `o` + U+0301 COMBINING ACUTE ACCENT, as macOS file names and some
        // keyboards write it: one letter, not `o` and a separator.
        let decomposed = "Crear sesio\u{301}n";
        assert_eq!(request(decomposed), "crear-sesión.toml");
        assert_eq!(request(decomposed), request("Crear sesión"));
    }

    #[test]
    fn long_names_are_cut_at_a_character_boundary() {
        let name = "a".repeat(59) + "é" + "b";
        let cut = slug(&name, EntryKind::Request, false);
        assert_eq!(cut, "a".repeat(59));
        let name = format!("{} {}", "a".repeat(59), "b".repeat(10));
        // Cut right after the `-`, which is trimmed.
        assert_eq!(slug(&name, EntryKind::Request, false), "a".repeat(59));
        let name = "x".repeat(200);
        assert_eq!(slug(&name, EntryKind::Folder, true).len(), MAX_BYTES);
    }

    #[test]
    fn reserved_names_get_a_suffix() {
        assert_eq!(slug("Collection", EntryKind::Request, true), "collection-1");
        assert_eq!(slug("Collection", EntryKind::Request, false), "collection");
        assert_eq!(
            slug("environments", EntryKind::Folder, true),
            "environments-1"
        );
        assert_eq!(slug("Folder", EntryKind::Request, false), "folder-1");
        assert_eq!(slug("Folder", EntryKind::Folder, true), "folder");
        for device in ["CON", "nul", "Com1", "LPT9", "aux!"] {
            assert!(
                slug(device, EntryKind::Request, false).ends_with("-1"),
                "{device}"
            );
        }
        assert_eq!(slug("com10", EntryKind::Request, false), "com10");
        assert_eq!(slug("console", EntryKind::Request, true), "console");
    }

    #[test]
    fn collisions_take_the_first_free_suffix() {
        let taken = ["create-user.toml", "Create-User-2.toml"];
        let free = candidates("create-user", ".toml")
            .find(|name| !taken.iter().any(|t| same_name(t, name)))
            .unwrap();
        assert_eq!(free, "create-user-3.toml");
        let first: Vec<String> = candidates("users", "").take(3).collect();
        assert_eq!(first, ["users", "users-2", "users-3"]);
        assert!(same_name("Users", "users"));
        assert!(!same_name("users", "users-2"));
    }
}
