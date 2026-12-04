//! Editing a file on disk instead of re-serializing it (spec v1, "How Kerux
//! writes files"; [ADR 0001](../../../docs/adr/0001-collection-format.md)).
//!
//! A three-way merge: `old` and `new` are the canonical texts
//! ([`crate::render`]) of the model as it was loaded and as it is to be
//! saved. Whatever differs between them is applied to the document on disk
//! with `toml_edit`; everything else in it (comments, blank lines, the
//! user's key order and spelling, defaults written by hand such as
//! `enabled = true`) stays byte for byte. Comparing two canonical texts,
//! not the disk text with the model, is what makes defaults and formatting
//! choices invisible: they render the same on both sides.
//!
//! - A changed value is replaced in place, keeping the whitespace and
//!   comment around it. Inline tables and arrays are merged element by
//!   element, so a changed param rewrites one line.
//! - Arrays (params, parts, `order`, asserts) are diffed with a longest
//!   common subsequence: a reorder or an insert touches only the elements
//!   that moved.
//! - A key that is gone is removed with the comment above it; a new key
//!   goes after the keys that precede it in the spec's order, a new table
//!   after the tables that precede it.

use toml_edit::{Array, ArrayOfTables, DocumentMut, InlineTable, Item, Table, TableLike, Value};

/// `existing` edited from `old` to `new`, or `existing` unchanged when the
/// two are the same. `order` is the spec's key order of the file kind.
pub fn edit(
    existing: &str,
    old: &str,
    new: &str,
    order: &[&str],
) -> Result<String, toml_edit::TomlError> {
    if old == new {
        return Ok(existing.to_owned());
    }
    let mut doc: DocumentMut = existing.parse()?;
    let old: DocumentMut = old.parse().expect("canonical text parses");
    let new: DocumentMut = new.parse().expect("canonical text parses");
    merge_root(doc.as_table_mut(), old.as_table(), new.as_table(), order);
    place_tables(&mut doc);
    let text = doc.to_string();
    // A file checked out with CRLF keeps CRLF in the lines Kerux adds.
    Ok(if existing.contains("\r\n") {
        crlf(&text)
    } else {
        text
    })
}

/// The top level: like [`merge_table`], but new keys go in the spec's order.
fn merge_root(existing: &mut Table, old: &Table, new: &Table, order: &[&str]) {
    for key in keys(old, new) {
        match (old.get(&key), new.get(&key)) {
            (Some(o), Some(n)) if same(o, n) => {}
            (Some(_), None) => {
                existing.remove(&key);
            }
            (o, Some(n)) => match existing.get_mut(&key) {
                Some(e) => merge_item(e, o, n),
                None => insert_in_order(existing, &key, fresh(n), order),
            },
            (None, None) => unreachable!("the key comes from `old` or `new`"),
        }
    }
}

/// Applies the change from `old` to `new` to a table or inline table.
/// Returns whether keys were added or removed.
fn merge_table(existing: &mut dyn TableLike, old: &dyn TableLike, new: &dyn TableLike) -> bool {
    let mut reshaped = false;
    let old_keys: Vec<String> = old.iter().map(|(k, _)| k.to_owned()).collect();
    let mut all = old_keys.clone();
    all.extend(
        new.iter()
            .map(|(k, _)| k.to_owned())
            .filter(|k| !old_keys.contains(k)),
    );
    for key in all {
        match (old.get(&key), new.get(&key)) {
            (Some(o), Some(n)) if same(o, n) => {}
            (Some(_), None) => {
                reshaped |= existing.remove(&key).is_some();
            }
            (o, Some(n)) => match existing.get_mut(&key) {
                Some(e) => merge_item(e, o, n),
                None => {
                    existing.insert(&key, fresh(n));
                    reshaped = true;
                }
            },
            (None, None) => unreachable!("the key comes from `old` or `new`"),
        }
    }
    reshaped
}

/// Applies the change from `old` (`None`: absent from the canonical text,
/// so a default or a hand-written empty value) to `new` to one item.
fn merge_item(existing: &mut Item, old: Option<&Item>, new: &Item) {
    let empty = Table::new();
    let old_table: &dyn TableLike = old.and_then(Item::as_table_like).unwrap_or(&empty);
    match (existing, new) {
        (Item::Value(Value::InlineTable(e)), n) if n.is_table_like() => {
            merge_inline(e, old_table, n.as_table_like().expect("checked"));
        }
        (e, n) if e.is_table() && n.is_table_like() => {
            let e = e.as_table_like_mut().expect("checked");
            merge_table(e, old_table, n.as_table_like().expect("checked"));
        }
        (Item::Value(e), Item::Value(n)) => match old {
            Some(Item::Value(o)) => merge_value(e, o, n),
            _ => replace(e, n),
        },
        (Item::ArrayOfTables(e), Item::ArrayOfTables(n)) => match old {
            Some(Item::ArrayOfTables(o)) if o.len() == e.len() => merge_tables(e, o, n),
            _ => *e = fresh_tables(n),
        },
        (e, n) => *e = fresh(n),
    }
}

fn merge_value(existing: &mut Value, old: &Value, new: &Value) {
    if text(old) == text(new) {
        return;
    }
    match (existing, old, new) {
        (Value::InlineTable(e), Value::InlineTable(o), Value::InlineTable(n)) => {
            merge_inline(e, o, n);
        }
        (Value::Array(e), Value::Array(o), Value::Array(n)) if e.len() == o.len() => {
            merge_array(e, o, n);
        }
        (e, _, n) => replace(e, n),
    }
}

/// An inline table that gained or lost keys is laid out again
/// (`{ name = "a", value = "b" }`): its old spacing belonged to the old
/// last key.
fn merge_inline(existing: &mut InlineTable, old: &dyn TableLike, new: &dyn TableLike) {
    if merge_table(existing, old, new) {
        existing.fmt();
    }
}

/// One step of a diff between `old` and `new` elements.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// The old element, as it is (also one that moved here).
    Keep(usize),
    Delete(usize),
    Insert(usize),
    /// An old element changed into a new one: merged in place.
    Change(usize, usize),
}

/// The longest-common-subsequence diff of two sequences. An element that
/// is deleted in one place and inserted in another moved: it is kept,
/// with its comments, where it lands. A deletion next to an insertion is a
/// change.
fn diff(old: &[String], new: &[String]) -> Vec<Step> {
    let (n, m) = (old.len(), new.len());
    // lcs[i][j]: the LCS length of old[i..] and new[j..].
    let mut lcs = vec![vec![0usize; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            lcs[i][j] = if old[i] == new[j] {
                lcs[i + 1][j + 1] + 1
            } else {
                lcs[i + 1][j].max(lcs[i][j + 1])
            };
        }
    }
    let mut raw = Vec::with_capacity(n + m);
    let (mut i, mut j) = (0, 0);
    while i < n || j < m {
        if i < n && j < m && old[i] == new[j] {
            raw.push(Step::Keep(i));
            i += 1;
            j += 1;
        } else if j < m && (i == n || lcs[i][j + 1] >= lcs[i + 1][j]) {
            raw.push(Step::Insert(j));
            j += 1;
        } else {
            raw.push(Step::Delete(i));
            i += 1;
        }
    }
    let deleted: Vec<usize> = raw
        .iter()
        .filter_map(|s| match s {
            Step::Delete(i) => Some(*i),
            _ => None,
        })
        .collect();
    let mut moved = vec![false; n];
    for step in &mut raw {
        if let Step::Insert(j) = *step
            && let Some(&i) = deleted.iter().find(|&&i| !moved[i] && old[i] == new[j])
        {
            moved[i] = true;
            *step = Step::Keep(i);
        }
    }
    raw.retain(|s| !matches!(s, Step::Delete(i) if moved[*i]));
    // Pair each run of deletions with the run of insertions next to it.
    let mut steps = Vec::with_capacity(raw.len());
    let mut k = 0;
    while k < raw.len() {
        if matches!(raw[k], Step::Keep(_)) {
            steps.push(raw[k]);
            k += 1;
            continue;
        }
        let run_end = raw[k..]
            .iter()
            .position(|s| matches!(s, Step::Keep(_)))
            .map_or(raw.len(), |p| k + p);
        let run = &raw[k..run_end];
        let deletes: Vec<usize> = run
            .iter()
            .filter_map(|s| match s {
                Step::Delete(i) => Some(*i),
                _ => None,
            })
            .collect();
        let inserts: Vec<usize> = run
            .iter()
            .filter_map(|s| match s {
                Step::Insert(j) => Some(*j),
                _ => None,
            })
            .collect();
        let paired = deletes.len().min(inserts.len());
        for p in 0..paired {
            steps.push(Step::Change(deletes[p], inserts[p]));
        }
        steps.extend(deletes[paired..].iter().map(|&i| Step::Delete(i)));
        steps.extend(inserts[paired..].iter().map(|&j| Step::Insert(j)));
        k = run_end;
    }
    steps
}

fn merge_array(existing: &mut Array, old: &Array, new: &Array) {
    let old_text: Vec<String> = old.iter().map(text).collect();
    let new_text: Vec<String> = new.iter().map(text).collect();
    if !is_multiline(existing) {
        // `[200, 201]`: merged, then laid out on one line again.
        let mut values = Vec::with_capacity(new.len());
        for step in diff(&old_text, &new_text) {
            match step {
                Step::Keep(i) => values.push(existing.get(i).expect("same length").clone()),
                Step::Delete(_) => {}
                Step::Change(i, j) => {
                    let mut value = existing.get(i).expect("same length").clone();
                    merge_value(
                        &mut value,
                        old.get(i).expect("index"),
                        new.get(j).expect("index"),
                    );
                    values.push(value);
                }
                Step::Insert(j) => values.push(new.get(j).expect("index").clone()),
            }
        }
        existing.clear();
        for value in values {
            existing.push_formatted(value);
        }
        existing.fmt();
        return;
    }

    // One element per line. `toml_edit` keeps the comment at the end of a
    // line in the prefix of the next element (or in the array's trailing
    // text): give it back to its own element, so that it moves with it.
    let (head, mut elements, trailing_rest) = lines(existing);
    let indent = elements
        .first()
        .map_or_else(|| "\n  ".to_owned(), |e| e.lead.clone());
    let mut out = Vec::with_capacity(new.len());
    let mut taken: Vec<Option<Line>> = elements.drain(..).map(Some).collect();
    for step in diff(&old_text, &new_text) {
        match step {
            Step::Keep(i) => out.push(taken[i].take().expect("each element once")),
            Step::Delete(_) => {}
            Step::Change(i, j) => {
                let mut line = taken[i].take().expect("each element once");
                merge_value(
                    &mut line.value,
                    old.get(i).expect("index"),
                    new.get(j).expect("index"),
                );
                out.push(line);
            }
            Step::Insert(j) => {
                let mut value = new.get(j).expect("index").clone();
                value.decor_mut().clear();
                out.push(Line {
                    lead: indent.clone(),
                    value,
                    comment: String::new(),
                });
            }
        }
    }
    let trailing_comma = existing.trailing_comma();
    existing.clear();
    let mut before = head;
    for line in out {
        let mut value = line.value;
        value
            .decor_mut()
            .set_prefix(format!("{before}{}", line.lead));
        existing.push_formatted(value);
        before = line.comment;
    }
    existing.set_trailing(format!("{before}{trailing_rest}"));
    existing.set_trailing_comma(trailing_comma);
}

/// An element of a one-per-line array with the text around it that is
/// its own.
struct Line {
    /// From the newline before it to the element: blank lines, comment
    /// lines above it, the indent.
    lead: String,
    /// Its prefix cleared; its suffix (space before the comma) kept.
    value: Value,
    /// After its comma, up to the end of its line: ` # note`.
    comment: String,
}

/// Splits a one-per-line array into the text after `[` on its line, the
/// elements, and the rest of the trailing text (from the last newline).
fn lines(array: &Array) -> (String, Vec<Line>, String) {
    let raw =
        |s: Option<&toml_edit::RawString>| s.and_then(|s| s.as_str()).unwrap_or("").to_owned();
    let mut prefixes: Vec<String> = array.iter().map(|v| raw(v.decor().prefix())).collect();
    prefixes.push(raw(Some(array.trailing())));
    // Each prefix: the end of the previous line, then the rest.
    let split = |s: &str| match s.find('\n') {
        Some(i) => (s[..i].to_owned(), s[i..].to_owned()),
        None => (s.to_owned(), String::new()),
    };
    let parts: Vec<(String, String)> = prefixes.iter().map(|p| split(p)).collect();
    let head = parts[0].0.clone();
    let elements = array
        .iter()
        .enumerate()
        .map(|(i, value)| {
            let mut value = value.clone();
            value.decor_mut().set_prefix("");
            Line {
                lead: parts[i].1.clone(),
                value,
                comment: parts[i + 1].0.clone(),
            }
        })
        .collect();
    let rest = parts.last().expect("the trailing text").1.clone();
    (head, elements, rest)
}

/// Whether an array has one element per line (a newline before an element
/// or before `]`).
fn is_multiline(array: &Array) -> bool {
    let has_newline = |s: Option<&toml_edit::RawString>| {
        s.and_then(|s| s.as_str()).is_some_and(|s| s.contains('\n'))
    };
    has_newline(Some(array.trailing())) || array.iter().any(|v| has_newline(v.decor().prefix()))
}

/// `[[asserts]]`: diffed like an array, each table merged in place.
fn merge_tables(existing: &mut ArrayOfTables, old: &ArrayOfTables, new: &ArrayOfTables) {
    let old_text: Vec<String> = old.iter().map(table_text).collect();
    let new_text: Vec<String> = new.iter().map(table_text).collect();
    let mut tables = Vec::with_capacity(new.len());
    for step in diff(&old_text, &new_text) {
        match step {
            Step::Keep(i) => tables.push(existing.get(i).expect("same length").clone()),
            Step::Delete(_) => {}
            Step::Change(i, j) => {
                let mut table = existing.get(i).expect("same length").clone();
                merge_table(
                    &mut table,
                    old.get(i).expect("index"),
                    new.get(j).expect("index"),
                );
                tables.push(table);
            }
            Step::Insert(j) => tables.push(fresh_table(new.get(j).expect("index"))),
        }
    }
    let mut out = ArrayOfTables::new();
    for table in tables {
        out.push(table);
    }
    *existing = out;
}

/// Inserts `key` before the first existing key that comes after it in the
/// spec's `order` (keys the user wrote out of order stay where they are).
fn insert_in_order(table: &mut Table, key: &str, item: Item, order: &[&str]) {
    let rank = |k: &str| order.iter().position(|o| *o == k).unwrap_or(order.len());
    let own = rank(key);
    let keys: Vec<String> = table.iter().map(|(k, _)| k.to_owned()).collect();
    let at = keys
        .iter()
        .position(|k| rank(k) > own)
        .unwrap_or(keys.len());
    let tail: Vec<_> = keys[at..]
        .iter()
        .filter_map(|k| table.remove_entry(k))
        .collect();
    table.insert(key, item);
    for (k, v) in tail {
        table.insert_formatted(&k, v);
    }
}

/// Orders the tables of the document for printing: those that were there
/// keep their order; a new one goes right after the table before it in the
/// document's key order. `toml_edit` prints tables by position, so new
/// tables get none until here.
fn place_tables(doc: &mut DocumentMut) {
    let mut tables: Vec<&mut Table> = Vec::new();
    for (_, item) in doc.as_table_mut().iter_mut() {
        match item {
            Item::Table(table) if !table.is_dotted() => tables.push(table),
            Item::ArrayOfTables(array) => tables.extend(array.iter_mut()),
            _ => {}
        }
    }
    // Room for new tables between two old ones.
    const GAP: isize = 1000;
    let mut old: Vec<(isize, usize)> = tables
        .iter()
        .enumerate()
        .filter_map(|(i, t)| t.position().map(|p| (p, i)))
        .collect();
    old.sort();
    for (rank, (_, i)) in old.into_iter().enumerate() {
        let rank = isize::try_from(rank).unwrap_or(isize::MAX / GAP - 1);
        tables[i].set_position(Some((rank + 1) * GAP));
    }
    let mut previous = 0;
    for table in tables {
        match table.position() {
            Some(p) => previous = p,
            None => {
                previous += 1;
                table.set_position(Some(previous));
            }
        }
    }
}

/// The keys of `old`, then those only `new` has.
fn keys(old: &Table, new: &Table) -> Vec<String> {
    let mut keys: Vec<String> = old.iter().map(|(k, _)| k.to_owned()).collect();
    for (k, _) in new.iter() {
        if !old.contains_key(k) {
            keys.push(k.to_owned());
        }
    }
    keys
}

/// Whether two items of canonical texts are equal.
fn same(a: &Item, b: &Item) -> bool {
    match (a, b) {
        (Item::Value(a), Item::Value(b)) => text(a) == text(b),
        (Item::Table(a), Item::Table(b)) => table_text(a) == table_text(b),
        (Item::ArrayOfTables(a), Item::ArrayOfTables(b)) => {
            a.len() == b.len()
                && a.iter()
                    .zip(b.iter())
                    .all(|(a, b)| table_text(a) == table_text(b))
        }
        _ => false,
    }
}

/// A value as written, without the whitespace and comments around it.
fn text(value: &Value) -> String {
    let mut value = value.clone();
    value.decor_mut().clear();
    value.to_string()
}

/// A table's keys and values as written (its header and position aside).
fn table_text(table: &Table) -> String {
    let mut out = String::new();
    for (key, item) in table.iter() {
        out.push_str(key);
        out.push('=');
        match item {
            Item::Value(value) => out.push_str(&text(value)),
            Item::Table(table) => out.push_str(&table_text(table)),
            Item::ArrayOfTables(array) => {
                for table in array.iter() {
                    out.push_str(&table_text(table));
                }
            }
            Item::None => {}
        }
        out.push('\n');
    }
    out
}

/// Replaces a value, keeping the whitespace and comment around it.
fn replace(existing: &mut Value, new: &Value) {
    let decor = existing.decor().clone();
    *existing = new.clone();
    *existing.decor_mut() = decor;
}

/// An item of the new canonical text, ready to go into the document: its
/// tables get their place from [`place_tables`].
fn fresh(item: &Item) -> Item {
    match item {
        Item::Table(table) => Item::Table(fresh_table(table)),
        Item::ArrayOfTables(array) => Item::ArrayOfTables(fresh_tables(array)),
        item => item.clone(),
    }
}

fn fresh_table(table: &Table) -> Table {
    let mut table = table.clone();
    table.set_position(None);
    table
}

fn fresh_tables(array: &ArrayOfTables) -> ArrayOfTables {
    let mut out = ArrayOfTables::new();
    for table in array.iter() {
        out.push(fresh_table(table));
    }
    out
}

/// `text` with every LF that is not part of a CRLF turned into CRLF.
fn crlf(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + text.len() / 16);
    let mut previous = '\0';
    for c in text.chars() {
        if c == '\n' && previous != '\r' {
            out.push('\r');
        }
        out.push(c);
        previous = c;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn diffs_keep_the_common_elements() {
        use Step::*;
        // A move keeps the element.
        let d = diff(&strings(&["a", "b", "c"]), &strings(&["b", "c", "a"]));
        assert_eq!(d, [Keep(1), Keep(2), Keep(0)]);
        let d = diff(&strings(&["a", "b"]), &strings(&["b", "a"]));
        assert_eq!(d, [Keep(1), Keep(0)]);
        let d = diff(&strings(&["a", "b", "c"]), &strings(&["a", "x", "c"]));
        assert_eq!(d, [Keep(0), Change(1, 1), Keep(2)]);
        let d = diff(&strings(&["a"]), &strings(&["a", "b"]));
        assert_eq!(d, [Keep(0), Insert(1)]);
        let d = diff(&strings(&["a", "b"]), &strings(&[]));
        assert_eq!(d, [Delete(0), Delete(1)]);
        let d = diff(&strings(&[]), &strings(&["a"]));
        assert_eq!(d, [Insert(0)]);
    }

    fn apply(existing: &str, old: &str, new: &str) -> String {
        edit(
            existing,
            old,
            new,
            &["name", "query", "variables", "auth", "body"],
        )
        .unwrap()
    }

    #[test]
    fn a_reorder_moves_one_line() {
        let existing = "order = [ # display order\n  \"a.toml\", # first\n  # the users\n  \
                        \"b.toml\",\n  \"c.toml\", # last\n]\n";
        let old = "order = [\n  \"a.toml\",\n  \"b.toml\",\n  \"c.toml\",\n]\n";
        let new = "order = [\n  \"b.toml\",\n  \"c.toml\",\n  \"a.toml\",\n]\n";
        // Comments move with their element.
        assert_eq!(
            apply(existing, old, new),
            "order = [ # display order\n  # the users\n  \"b.toml\",\n  \"c.toml\", # last\n  \
             \"a.toml\", # first\n]\n"
        );
        let new = "order = [\n  \"a.toml\",\n  \"x.toml\",\n  \"b.toml\",\n]\n";
        assert_eq!(
            apply(existing, old, new),
            "order = [ # display order\n  \"a.toml\", # first\n  \"x.toml\",\n  # the users\n  \
             \"b.toml\",\n]\n"
        );
        // A one-line array stays on one line.
        let existing = "status = [200,201]\n";
        let old = "status = [200, 201]\n";
        let new = "status = [201, 202]\n";
        assert_eq!(apply(existing, old, new), "status = [201, 202]\n");
    }

    #[test]
    fn defaults_written_by_hand_survive_a_change() {
        let existing = "name = \"R\"\nquery = [\n  {name=\"a\", value=\"1\", enabled=true},\n]\n";
        let old = "name = \"R\"\nquery = [\n  { name = \"a\", value = \"1\" },\n]\n";
        let new = "name = \"R\"\nquery = [\n  { name = \"a\", value = \"2\" },\n]\n";
        assert_eq!(
            apply(existing, old, new),
            "name = \"R\"\nquery = [\n  {name=\"a\", value=\"2\", enabled=true},\n]\n"
        );
        // Disabling it: `enabled` is replaced in place, not added twice.
        let new =
            "name = \"R\"\nquery = [\n  { name = \"a\", value = \"1\", enabled = false },\n]\n";
        assert_eq!(
            apply(existing, old, new),
            "name = \"R\"\nquery = [\n  {name=\"a\", value=\"1\", enabled=false},\n]\n"
        );
        // Enabling a param disabled by hand drops the key: the inline table
        // is laid out again.
        let existing = "name = \"R\"\nquery = [\n  {name=\"a\", value=\"1\", enabled=false},\n]\n";
        assert_eq!(
            apply(existing, new, old),
            "name = \"R\"\nquery = [\n  { name = \"a\", value = \"1\" },\n]\n"
        );
    }

    #[test]
    fn new_keys_and_tables_go_in_the_spec_order() {
        let existing = "name = \"R\" # the name\n\n# Body comment\n[body]\ntype = \"json\"\n";
        let old = "name = \"R\"\n\n[body]\ntype = \"json\"\n";
        let new = "name = \"R\"\nquery = [\n  { name = \"a\", value = \"1\" },\n]\n\n\
                   [variables]\nx = \"1\"\n\n[auth]\ntype = \"none\"\n\n[body]\ntype = \"json\"\n";
        assert_eq!(
            apply(existing, old, new),
            "name = \"R\" # the name\nquery = [\n  { name = \"a\", value = \"1\" },\n]\n\n\
             [variables]\nx = \"1\"\n\n[auth]\ntype = \"none\"\n\n# Body comment\n[body]\n\
             type = \"json\"\n"
        );
    }

    #[test]
    fn removed_keys_take_their_comment_with_them() {
        let existing =
            "name = \"R\"\n\n# Auth\n[auth]\ntype = \"none\"\n\n[body]\ntype = \"json\"\n";
        let old = "name = \"R\"\n\n[auth]\ntype = \"none\"\n\n[body]\ntype = \"json\"\n";
        let new = "name = \"R\"\n\n[body]\ntype = \"json\"\n";
        assert_eq!(
            apply(existing, old, new),
            "name = \"R\"\n\n[body]\ntype = \"json\"\n"
        );
    }

    #[test]
    fn crlf_files_stay_crlf() {
        let existing = "name = \"R\"\r\n";
        let old = "name = \"R\"\n";
        let new = "name = \"S\"\nquery = [\n  { name = \"a\", value = \"1\" },\n]\n";
        assert_eq!(
            apply(existing, old, new),
            "name = \"S\"\r\nquery = [\r\n  { name = \"a\", value = \"1\" },\r\n]\r\n"
        );
    }
}
