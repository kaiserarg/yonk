//! `yonk merge` of a TOML file or lockfile where both sides delete or change a
//! table header: a key that one side deleted never comes back under another
//! table, and no table is written twice.

use std::collections::BTreeSet;
use std::path::Path;
use yonk_core::{merge_files, MergeOptions, MergeOutcome};

fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> Option<String> {
    let opts = MergeOptions::default();
    match merge_files(Path::new(path), base, ours, theirs, &opts).unwrap() {
        MergeOutcome::Clean(text) => Some(text),
        MergeOutcome::Conflict { .. } => None,
    }
}

/// Every deletion of lines that stand together, every header renamed and a new
/// header above every line: what it does, and the file after it.
fn edits(base: &str, tag: &str) -> Vec<(String, String)> {
    let lines: Vec<&str> = base.split_inclusive('\n').collect();
    let mut out = Vec::new();
    let mut put = |what: String, from: usize, to: usize, new: &str| {
        let text = [&lines[..from].concat(), new, &lines[to..].concat()].concat();
        out.push((what, text));
    };
    for from in 0..lines.len() {
        for to in from + 1..=lines.len() {
            put(format!("delete {from}..{to}"), from, to, "");
        }
        if let Some(name) = lines[from].trim_end().strip_suffix(']') {
            if lines[from].starts_with('[') && !lines[from].contains('=') {
                let close = if name.ends_with(']') { "]]" } else { "]" };
                let name = name.trim_end_matches(']');
                let new = format!("{name}{tag}{close}\n");
                put(format!("rename {from}"), from, from + 1, &new);
            }
        }
        put(
            format!("header {from}"),
            from,
            from,
            &format!("[new{tag}]\n"),
        );
    }
    out
}

const PACKAGE: &str = "[package]\nname = \"paths\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";
const LOCK: &str = "version = 4\n\n[[package]]\nname = \"a\"\nversion = \"1.0.0\"\n\n\
    [[package]]\nname = \"b\"\nversion = \"2.0.0\"\n\n[[package]]\nname = \"c\"\nversion = \"3.0.0\"\n";

/// The merge is a conflict, whichever side is ours.
fn conflicts(path: &str, base: &str, ours: &str, theirs: &str) {
    for (a, b) in [(ours, theirs), (theirs, ours)] {
        assert_eq!(merge(path, base, a, b), None, "{a:?} {b:?}");
    }
}

/// The merge is this text, whichever side is ours.
fn merges(path: &str, base: &str, ours: &str, theirs: &str, want: &str) {
    for (a, b) in [(ours, theirs), (theirs, ours)] {
        assert_eq!(
            merge(path, base, a, b).as_deref(),
            Some(want),
            "{a:?} {b:?}"
        );
    }
}

#[test]
fn a_header_that_both_sides_change_is_a_conflict() {
    let no_header = PACKAGE.strip_prefix("[package]\n").unwrap();
    let renamed = |to: &str| PACKAGE.replace("[package]", to);
    for (ours, theirs) in [
        // The table deleted, and only its header.
        (String::new(), no_header.to_owned()),
        (String::new(), renamed("[project]")),
        (no_header.to_owned(), renamed("[project]")),
        (renamed("[project]"), renamed("[workspace.package]")),
        // Both give it another version too.
        (
            "[project]\nversion = \"0.2.0\"\n".to_owned(),
            "[tool]\nversion = \"0.3.0\"\n".to_owned(),
        ),
    ] {
        conflicts("Cargo.toml", PACKAGE, &ours, &theirs);
    }
    // A table with no keys.
    conflicts("a.toml", "x = 1\n[a]\n", "x = 1\n[b]\n", "x = 1\n[c]\n");
    // The same table, written another way by one side and deleted by the other.
    conflicts(
        "a.toml",
        "x = 1\n[a]\nb.c = 1\n",
        "x = 1\n[a.b]\nc = 1\n",
        "x = 1\n",
    );
}

#[test]
fn a_key_under_a_new_header_that_the_other_side_deletes_is_a_conflict() {
    let base = "[a]\nx = 1\ny = 2\n";
    conflicts("a.toml", base, "[a]\nx = 1\n[b]\ny = 2\n", "[a]\nx = 1\n");
}

#[test]
fn a_lockfile_package_without_its_header_is_a_conflict_when_the_other_side_deletes_it() {
    let block = "[[package]]\nname = \"a\"\nversion = \"1.0.0\"\n\n";
    let deleted = LOCK.replace(block, "");
    let renamed = |to: &str| LOCK.replacen("[[package]]", to, 1);
    conflicts(
        "Cargo.lock",
        LOCK,
        &deleted,
        &LOCK.replacen("[[package]]\n", "", 1),
    );
    conflicts("Cargo.lock", LOCK, &deleted, &renamed("[[packages]]"));
    // Its version alone is left, in the place of the lockfile's own.
    let lone = LOCK
        .strip_prefix("version = 4\n\n[[package]]\nname = \"a\"\n")
        .unwrap();
    conflicts("Cargo.lock", LOCK, &deleted, lone);
}

#[test]
fn a_lockfile_package_that_both_sides_rename_or_delete_is_a_conflict() {
    let block = "[[package]]\nname = \"a\"\nversion = \"1.0.0\"\n\n";
    let renamed = |to: &str| LOCK.replace("\"a\"", to);
    let deleted = LOCK.replace(block, "");
    for path in ["Cargo.lock", "uv.lock"] {
        conflicts(path, LOCK, &renamed("\"a1\""), &deleted);
        conflicts(path, LOCK, &renamed("\"a1\""), &renamed("\"a2\""));
    }
    // Both rename it alike, and one deletes another package.
    let c = "\n[[package]]\nname = \"c\"\nversion = \"3.0.0\"\n";
    let same = renamed("\"a1\"");
    merges(
        "Cargo.lock",
        LOCK,
        &same,
        &same.replace(c, ""),
        &same.replace(c, ""),
    );
    // Both delete it, and one adds a package that is not it.
    let other = LOCK.replace(block, "[[package]]\nname = \"a1\"\nversion = \"1.5.0\"\n\n");
    merges("Cargo.lock", LOCK, &other, &deleted, &other);
}

/// A lockfile of three packages. The second one has an array, whose end stands
/// alone when the lines above it are deleted.
fn lock_with_dependencies(checksums: bool) -> String {
    let package = |name: &str, hash: &str, deps: &str| {
        let sum = format!("source = \"registry+x\"\nchecksum = \"{}\"\n", hash.repeat(64));
        let sum = if checksums { sum.as_str() } else { "" };
        format!("\n[[package]]\nname = \"{name}\"\nversion = \"1.0.0\"\n{sum}{deps}")
    };
    [
        "version = 4\n".to_string(),
        package("a", "1", ""),
        package("m", "2", "dependencies = [\n \"a\",\n \"z\",\n]\n"),
        package("z", "3", ""),
    ]
    .concat()
}

#[test]
fn a_lockfile_package_renamed_and_edited_is_a_conflict_when_any_of_it_is_deleted() {
    let mut wrong = Vec::new();
    for checksums in [true, false] {
        for first in [true, false] {
            let mut base = lock_with_dependencies(checksums);
            if first {
                // The package is the first one: what is left of it stands
                // above every `[[package]]` line.
                let a = base.find("\n[[package]]\nname = \"a\"").unwrap();
                let m = base.find("\n[[package]]\nname = \"m\"").unwrap();
                base.replace_range(a..m, "");
            }
            let ours = base
                .replace("name = \"m\"", "name = \"n\"")
                .replace(" \"z\",\n", "");
            let lines: Vec<&str> = base.split_inclusive('\n').collect();
            let name = lines.iter().position(|l| *l == "name = \"m\"\n").unwrap();
            let end = lines.iter().position(|l| *l == "]\n").unwrap() + 1;
            for path in ["Cargo.lock", "uv.lock", "poetry.lock"] {
                for from in 0..end {
                    for to in from.max(name) + 1..=lines.len() {
                        let theirs = [&lines[..from], &lines[to..]].concat().concat();
                        for (a, b) in [(&ours, &theirs), (&theirs, &ours)] {
                            if let Some(m) = merge(path, &base, a, b) {
                                wrong.push(format!("{path} {checksums} {first}: {from}..{to} of {name}..{end}\n{m}"));
                            }
                        }
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{} clean: {}", wrong.len(), wrong.join("\n---\n"));
}

#[test]
fn tables_that_only_one_side_changes_still_merge() {
    let base = "[a]\nx = 1\n[b]\ny = 2\n[c]\nz = 3\n";
    // One side renames a table, the other deletes the next one.
    merges(
        "a.toml",
        base,
        "[n]\nx = 1\n[b]\ny = 2\n[c]\nz = 3\n",
        "[a]\nx = 1\n[c]\nz = 3\n",
        "[n]\nx = 1\n[c]\nz = 3\n",
    );
    // Both rename it to the same name, and one changes another table.
    merges(
        "a.toml",
        base,
        "[n]\nx = 1\n[b]\ny = 2\n[c]\nz = 3\n",
        "[n]\nx = 1\n[b]\ny = 2\n[c]\nz = 4\n",
        "[n]\nx = 1\n[b]\ny = 2\n[c]\nz = 4\n",
    );
    // Both delete a table, and one adds another with other keys.
    merges(
        "a.toml",
        base,
        "[a]\nx = 1\n[c]\nz = 3\n",
        "[a]\nx = 1\n[n]\nw = 2\n[c]\nz = 3\n",
        "[a]\nx = 1\n[n]\nw = 2\n[c]\nz = 3\n",
    );
    // A new first table and a new key above every table, in either order.
    merges(
        "a.toml",
        base,
        &format!("[n]\nw = 2\n{base}"),
        &format!("top = 1\n{base}"),
        &format!("top = 1\n[n]\nw = 2\n{base}"),
    );
}

#[test]
fn what_is_left_of_a_lockfile_package_is_a_conflict_when_the_other_side_deletes_it() {
    for checksums in [true, false] {
        let base = lock_with_dependencies(checksums);
        let start = base.find("[[package]]\nname = \"m\"").unwrap();
        let end = base.find("[[package]]\nname = \"z\"").unwrap();
        let deleted = [&base[..start], &base[end..]].concat();
        // From its first line to every other one.
        let inside: Vec<&str> = base[start..end].trim_end().split_inclusive('\n').collect();
        for n in 1..inside.len() {
            let cut = start + inside[..n].concat().len();
            let left = [&base[..start], &base[cut..]].concat();
            conflicts("Cargo.lock", &base, &deleted, &left);
        }
    }
}

#[test]
fn a_dependency_like_one_of_the_deleted_package_below_still_merges() {
    let base = lock_with_dependencies(true);
    let start = base.find("[[package]]\nname = \"m\"").unwrap();
    let end = base.find("[[package]]\nname = \"z\"").unwrap();
    let added = "\n[[package]]\nname = \"zz\"\nversion = \"1.0.0\"\n";
    // Package `a` depends on nothing, or on another version, and then on the
    // same as `m`, which is gone.
    let hash = format!("checksum = \"{}\"\n", "1".repeat(64));
    for (was, is) in [
        ("", "dependencies = [\n \"a\",\n \"z\",\n]\n"),
        (
            "dependencies = [\n \"z 0.9.0\",\n]\n",
            "dependencies = [\n \"z\",\n]\n",
        ),
    ] {
        let with = |deps: &str, text: &str| text.replace(&hash, &format!("{hash}{deps}"));
        let theirs = [&base[..start], &base[end..]].concat();
        merges(
            "Cargo.lock",
            &with(was, &base),
            &with(was, &format!("{base}{added}")),
            &with(is, &theirs),
            &with(is, &format!("{theirs}{added}")),
        );
    }
}

#[test]
fn lockfile_packages_that_only_look_alike_still_merge() {
    // Both sides delete `m`, and one adds a package of the same version with
    // the same dependencies, but another hash.
    let base = lock_with_dependencies(true);
    let start = base.find("[[package]]\nname = \"m\"").unwrap();
    let end = base.find("[[package]]\nname = \"z\"").unwrap();
    let deleted = [&base[..start], &base[end..]].concat();
    let other = base
        .replace("name = \"m\"", "name = \"n\"")
        .replace(&"2".repeat(64), &"4".repeat(64));
    merges("Cargo.lock", &base, &other, &deleted, &other);
}

/// Each key line with the header above it.
fn placed(text: &str) -> BTreeSet<(&str, &str)> {
    let mut header = "";
    let mut out = BTreeSet::new();
    for line in text.lines().filter(|l| !l.is_empty()) {
        if line.starts_with('[') {
            header = line;
        }
        out.insert((header, line));
    }
    out
}

/// What is wrong with a clean merge of two sides that only delete lines and
/// add or rename headers. (A key may follow an array's element that the other
/// side renamed, as the lockfile's packages are.)
fn wrong(base: &str, ours: &str, theirs: &str, merged: &str) -> Option<&'static str> {
    let count = |text: &str, line: &str| text.lines().filter(|l| *l == line).count();
    for line in merged.lines().filter(|l| !l.is_empty()) {
        let (n, o, t) = (count(merged, line), count(ours, line), count(theirs, line));
        if n > o.max(t) {
            return Some("a line stands twice");
        }
        if n > o.min(t) && n <= count(base, line) {
            return Some("a deleted line is back");
        }
    }
    let [o, t, m] = [ours, theirs, merged].map(placed);
    if base != LOCK
        && !m
            .iter()
            .all(|k| k.0.starts_with("[[") || o.contains(k) || t.contains(k))
    {
        return Some("a key is in a table where neither side has it");
    }
    // One that both sides kept, or that one side added. Of two like lines each
    // side may have deleted another.
    let lost = |line: &str| {
        let kept = count(ours, line) > 0 && count(theirs, line) > 0 && count(base, line) == 1;
        (kept || count(base, line) == 0) && count(merged, line) == 0
    };
    if ours
        .lines()
        .chain(theirs.lines())
        .any(|l| !l.is_empty() && lost(l))
    {
        return Some("a line is lost");
    }
    None
}

#[test]
fn changed_headers_never_bring_back_or_double_a_key() {
    let mut clean = 0;
    for (path, base) in [
        ("Cargo.toml", PACKAGE),
        ("Cargo.toml", "[package]\nname = \"p\"\n\n[features]\nfast = []\nslow = []\n\n[dependencies]\nserde = \"1\"\n"),
        ("a.toml", "top = 1\n[a]\n[b]\nx = 1\n[[bin]]\nbin_name = \"m\"\n[[bin]]\nbin_path = \"n\"\n[c.d]\ny = 2\n"),
        ("Cargo.lock", LOCK),
    ] {
        // Lines deleted from one package's version to the next one's name read
        // as a bump, to the version of a package that is gone.
        let bumped = |side: &str| {
            let holds = |name: &str, version: &str| {
                side.contains(&format!("name = \"{name}\"\nversion = \"{version}.0.0\""))
            };
            base == LOCK && (holds("a", "2") || holds("a", "3") || holds("b", "3"))
        };
        let theirs_all = edits(base, "Theirs");
        for (what_o, ours) in edits(base, "Ours") {
            for (what_t, theirs) in &theirs_all {
                let one = merge(path, base, &ours, theirs);
                let two = merge(path, base, theirs, &ours);
                let what = || format!("{path}: {what_o} / {what_t}\nours:\n{ours}\ntheirs:\n{theirs}");
                assert_eq!(one.is_some(), two.is_some(), "clean one way: {}", what());
                if bumped(&ours) || bumped(theirs) {
                    continue;
                }
                for merged in [one, two].into_iter().flatten() {
                    clean += 1;
                    let wrong = wrong(base, &ours, theirs, &merged);
                    assert_eq!(wrong, None, "{}\nmerged:\n{merged}", what());
                }
            }
        }
    }
    assert!(clean > 5000, "only {clean} clean merges");
}
