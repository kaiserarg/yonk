//! A new Rust use of a crate the other side removed from `Cargo.toml` (bead
//! yonk-heuc5).
use std::cell::RefCell;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};

const PACKAGE: &str = "[package]
name = \"x\"
version = \"0.1.0\"
edition = \"2021\"
";
const B: &str = "pub fn b() -> anyhow::Result<()> {
    Ok(())
}
";

/// One file: its path, and its text in base, on the side that removes the
/// crate and on the side that adds the use (`""`: no such file).
#[derive(Clone)]
struct File {
    path: String,
    base: String,
    remover: String,
    adder: String,
    /// The merged text, if not Git's own merge.
    merged: Option<String>,
}

impl File {
    fn sides(&mut self) -> [&mut String; 3] {
        [&mut self.base, &mut self.remover, &mut self.adder]
    }
}

fn file(path: &str, base: &str, remover: &str, adder: &str) -> File {
    let [base, remover, adder] = [base, remover, adder].map(str::to_string);
    File {
        path: path.to_string(),
        base,
        remover,
        adder,
        merged: None,
    }
}

/// A file only the adding side has.
fn added(path: &str, text: &str) -> File {
    file(path, "", "", text)
}

/// A `Cargo.toml` of package `x` with these lines after `[package]`.
fn cargo(lines: &str) -> String {
    format!("{PACKAGE}\n{lines}")
}

/// A `Cargo.toml` that goes from `base` to `remover`, and a new `src/b.rs`.
fn deps(base: &str, remover: &str, b: &str) -> Vec<File> {
    let base = cargo(base);
    vec![
        file("Cargo.toml", &base, &cargo(remover), &base),
        added("src/b.rs", b),
    ]
}

const DEPS: &str = "[dependencies]\nanyhow = \"1\"\nserde = \"1\"\n";
const DEPS_REMOVED: &str = "[dependencies]\nserde = \"1\"\n";

/// The bead's example.
fn example() -> Vec<File> {
    example_adding(B)
}

/// The bead's example with another new file `src/b.rs`.
fn example_adding(b: &str) -> Vec<File> {
    let files = deps(DEPS, DEPS_REMOVED, b);
    with(files, [file("src/a.rs", "pub fn k() {}\n", "pub fn k() {}\n", "pub fn k() {}\n")])
}

/// The bead's example with this text after both versions' dependencies.
fn example_and(more: &str) -> Vec<File> {
    deps(&format!("{DEPS}\n{more}"), &format!("{DEPS_REMOVED}\n{more}"), B)
}

fn with(mut files: Vec<File>, more: impl IntoIterator<Item = File>) -> Vec<File> {
    files.extend(more);
    files
}

/// The same text in every version.
fn same(path: &str, text: &str) -> File {
    file(path, text, text, text)
}

/// The repository's unchanged files, recording what is read.
struct Repo<'a> {
    files: &'a [(&'a str, &'a str)],
    reads: RefCell<Vec<Vec<String>>>,
}

impl<'a> Repo<'a> {
    fn new(files: &'a [(&'a str, &'a str)]) -> Self {
        let reads = RefCell::default();
        Repo { files, reads }
    }

    /// Whether a crate root or a `Cargo.toml` was asked for.
    fn asked(&self) -> bool {
        let late = ["src/lib.rs", "src/main.rs", "Cargo.toml"];
        let reads = self.reads.borrow();
        let mut paths = reads.iter().flatten();
        paths.any(|p| late.iter().any(|l| p.ends_with(l)))
    }
}

impl RepoFiles for Repo<'_> {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        self.reads.borrow_mut().push(paths.to_vec());
        let text = |p: &String| self.files.iter().find(|(path, _)| path == p);
        paths
            .iter()
            .map(|p| text(p).map(|(_, text)| text.to_string()))
            .collect()
    }
}

/// The findings with the removing side as ours, then as theirs.
fn run(name: &str, files: &[File], repo: Option<&Repo>) -> [(MergeSide, Vec<Finding>); 2] {
    [MergeSide::Ours, MergeSide::Theirs].map(|remover| {
        let sides: Vec<(&str, &str)> = files
            .iter()
            .map(|f| match remover {
                MergeSide::Ours => (f.remover.as_str(), f.adder.as_str()),
                MergeSide::Theirs => (f.adder.as_str(), f.remover.as_str()),
            })
            .collect();
        let merged: Vec<String> = files
            .iter()
            .zip(&sides)
            .map(|(f, (ours, theirs))| {
                f.merged.clone().unwrap_or_else(|| {
                    let m = merge_lines(&f.base, ours, theirs, &Labels::default());
                    assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
                    m.text
                })
            })
            .collect();
        let versions: Vec<FileVersions> = files
            .iter()
            .zip(&sides)
            .zip(&merged)
            .map(|((f, (ours, theirs)), merged)| FileVersions {
                path: &f.path,
                base: &f.base,
                ours,
                theirs,
                merged,
            })
            .collect();
        let found = match repo {
            Some(repo) => check_merge_in(&versions, repo),
            None => check_merge(&versions),
        };
        (remover, found)
    })
}

/// The one finding, when `remover` removed `key` and the other side's `path`
/// has the new path `used`. `yonk check` exits 2 for every kind but
/// `BothEdited`.
fn finding(remover: MergeSide, path: &str, key: &str, used: &str) -> Finding {
    let (x, y) = match remover {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: Some(path.to_string()),
        kind: FindingKind::BrokenReference,
        symbol: key.to_string(),
        side: Some(remover),
        message: format!("{x} removed `{key}` from Cargo.toml, but {y} added `{used}`."),
    }
}

/// Asserts that both side orders give exactly the one finding, with and
/// without a repository.
fn assert_found(name: &str, files: &[File], path: &str, key: &str, used: &str) {
    let repo = Repo::new(&[]);
    for repo in [None, Some(&repo)] {
        for (remover, found) in run(name, files, repo) {
            let want = vec![finding(remover, path, key, used)];
            assert_eq!(found, want, "{name}, {remover:?} removes");
        }
    }
    assert!(repo.asked(), "{name}: the repository was not asked");
}

/// No finding, with these unchanged files in the repository.
fn assert_quiet(name: &str, files: &[File], repo: &[(&str, &str)]) {
    let repo = Repo::new(repo);
    for (remover, found) in run(name, files, Some(&repo)) {
        assert_eq!(found, [], "{name}, {remover:?} removes");
    }
}

/// [`assert_quiet`], and the repository is never asked for this check.
fn assert_quiet_early(name: &str, files: &[File]) {
    let repo = Repo::new(&[]);
    for (remover, found) in run(name, files, Some(&repo)) {
        assert_eq!(found, [], "{name}, {remover:?} removes");
    }
    assert!(!repo.asked(), "{name}: {:?}", repo.reads.borrow());
}

#[test]
fn reports_the_beads_example() {
    assert_found("example", &example(), "src/b.rs", "anyhow", "anyhow::Result");
    let [_, (_, found)] = run("example", &example(), None);
    assert_eq!(
        found[0].message,
        "theirs removed `anyhow` from Cargo.toml, but ours added `anyhow::Result`."
    );
}

#[test]
fn reports_every_form_of_use() {
    for (b, used) in [
        ("use anyhow::Result;\n", "anyhow::Result"),
        ("use anyhow::{anyhow, Result};\n", "anyhow"),
        ("use anyhow::anyhow;\n", "anyhow::anyhow"),
        ("use anyhow::*;\n", "anyhow"),
        ("use anyhow;\n", "anyhow"),
        ("use anyhow as other;\n", "anyhow"),
        ("use {anyhow::Result, std::fmt};\n", "anyhow::Result"),
        ("use ::anyhow::Result;\n", "::anyhow::Result"),
        ("fn f() { anyhow::bail!(\"x\") }\n", "anyhow::bail"),
        ("fn f() -> ::anyhow::Result<()> { g() }\n", "::anyhow::Result"),
        ("fn f() -> r#anyhow::Result<()> { g() }\n", "r#anyhow::Result"),
        ("fn f() { anyhow::Error::msg(\"x\"); }\n", "anyhow::Error::msg"),
        ("#[anyhow::main]\nfn f() {}\n", "anyhow::main"),
        // Globs that cannot bring in the name.
        ("use std::fmt::*;\nuse anyhow::Error;\n", "anyhow::Error"),
        (
            "use anyhow::Error;\n#[cfg(test)]\nmod tests {\n    use super::*;\n}\n",
            "anyhow::Error",
        ),
    ] {
        assert_found(b, &example_adding(b), "src/b.rs", "anyhow", used);
    }
}

#[test]
fn reports_every_form_of_dependency() {
    for dep in [
        "[dependencies]\nanyhow = { version = \"1\", features = [\"a\", \"b\"] } # why\n",
        "[dependencies]\nanyhow = {\n  version = \"1\", # why\n}\n",
        "[dependencies]\nanyhow.workspace = true\n",
        "[dependencies]\n\"anyhow\" = '1'\n",
        "[dependencies.anyhow]\nversion = \"1\"\n",
        "[ dependencies . 'anyhow' ]\nversion = \"1\"\noptional = false\n",
    ] {
        let files = deps(&format!("{dep}\n[features]\n"), "[features]\n", B);
        assert_found(dep, &files, "src/b.rs", "anyhow", "anyhow::Result");
    }
    // The key names the crate, not the package.
    let files = deps(
        "[dependencies]\nerr = { package = \"anyhow\", version = \"1\" }\n",
        "[dependencies]\n",
        "use err::Result;\n",
    );
    assert_found("renamed", &files, "src/b.rs", "err", "err::Result");
    // Tables that give the package nothing.
    for more in [
        "[workspace.dependencies]\nanyhow = \"1\"\n",
        "[patch.crates-io]\nanyhow = { path = \"../anyhow\" }\n",
        "[features]\nx = [\"anyhow/std\"]\n",
        "[[bin]]\nname = \"anyhow\"\n",
    ] {
        assert_found(more, &example_and(more), "src/b.rs", "anyhow", "anyhow::Result");
    }
}

#[test]
fn reports_a_name_with_a_dash_as_the_code_writes_it() {
    let files = deps(
        "[dependencies]\nserde-json = \"1\"\n",
        "[dependencies]\n",
        "pub fn b(_: serde_json::Value) {}\n",
    );
    assert_found("dash", &files, "src/b.rs", "serde-json", "serde_json::Value");
}

#[test]
fn reports_in_every_place_cargo_builds() {
    for path in [
        "src/bin/b.rs",
        "src/x/y/b.rs",
        "tests/b.rs",
        "examples/b/main.rs",
        "benches/b.rs",
    ] {
        let mut files = example();
        files[1].path = path.to_string();
        assert_found(path, &files, path, "anyhow", "anyhow::Result");
    }
    let mut files = example();
    for f in &mut files {
        f.path = format!("crates/x/{}", f.path);
    }
    // Another crate's own dependencies and modules do not matter.
    let files = with(
        files,
        [
            same("Cargo.toml", &cargo(DEPS)),
            same("src/lib.rs", "mod anyhow;\n"),
        ],
    );
    assert_found("nested", &files, "crates/x/src/b.rs", "anyhow", "anyhow::Result");
}

#[test]
fn reports_a_use_added_to_an_existing_file() {
    let old = "pub fn k() {}\n";
    let mut files = example();
    files[1] = file("src/b.rs", old, old, &format!("{old}\n{B}"));
    assert_found("existing file", &files, "src/b.rs", "anyhow", "anyhow::Result");
}

#[test]
fn reports_with_other_text_in_the_crate_roots() {
    let repo = Repo::new(&[("src/lib.rs", "mod a;\nmod b;\n"), ("src/main.rs", "fn main() {}\n")]);
    for (remover, found) in run("roots", &example(), Some(&repo)) {
        assert_eq!(found, [finding(remover, "src/b.rs", "anyhow", "anyhow::Result")]);
    }
}

#[test]
fn quiet_for_a_dash_against_an_underscore() {
    let b = "pub fn b(_: serde_json::Value) {}\n";
    for (base, remover) in [("serde-json", "serde_json"), ("serde_json", "serde-json")] {
        let dep = |key: &str| format!("[dependencies]\n{key} = \"1\"\n");
        assert_quiet_early(base, &deps(&dep(base), &dep(remover), b));
    }
}

#[test]
fn quiet_for_a_package_rename() {
    for remover in [
        "err = { package = \"anyhow\", version = \"1\" }",
        "anyhow = { package = \"anyhow-fork\", version = \"1\" }",
        "err.package = \"anyhow\"",
    ] {
        let files = deps(DEPS, &format!("[dependencies]\n{remover}\n"), B);
        assert_quiet_early(remover, &files);
    }
    // Code never knew the package under its own name.
    let base = "[dependencies]\nerr = { package = \"anyhow\", version = \"1\" }\n";
    assert_quiet_early("renamed in base", &deps(base, "[dependencies]\n", B));
}

#[test]
fn quiet_when_another_table_still_lists_it() {
    for table in [
        "[dev-dependencies]",
        "[dev_dependencies]",
        "[build-dependencies]",
        "[target.'cfg(unix)'.dependencies]",
        "[target.x86_64-unknown-linux-gnu.dev-dependencies]",
    ] {
        let moved = format!("{DEPS_REMOVED}\n{table}\nanyhow = \"1\"\n");
        assert_quiet_early(table, &deps(DEPS, &moved, B));
    }
}

#[test]
fn quiet_for_workspace_inheritance() {
    for dep in ["anyhow.workspace = true", "anyhow = { workspace = true }"] {
        let files = deps(DEPS, &format!("[dependencies]\n{dep}\nserde = \"1\"\n"), B);
        assert_quiet_early(dep, &files);
    }
}

#[test]
fn quiet_when_the_name_is_bound_otherwise() {
    for bind in [
        "mod anyhow;",
        "mod anyhow { pub type Result<T> = Option<T>; }",
        "extern crate anyhow;",
        "extern crate other as anyhow;",
        "use crate::anyhow;",
        "use other::{x, anyhow};",
        "use other::anyhow::{self, x};",
        "use other as anyhow;",
        "struct anyhow;",
        "enum anyhow {}",
        "make! { mod anyhow; }",
        "use crate::prelude::*;",
        "use super::*;",
    ] {
        assert_quiet_early(bind, &example_adding(&format!("{bind}\n{B}")));
    }
    // In another file of the crate.
    for (path, text) in [
        ("src/lib.rs", "extern crate other as anyhow;\n"),
        ("src/lib.rs", "mod anyhow;\n"),
        ("src/anyhow.rs", "pub fn f() {}\n"),
        ("src/x/anyhow/mod.rs", "pub fn f() {}\n"),
    ] {
        assert_quiet_early(path, &with(example(), [same(path, text)]));
    }
    // In an unchanged crate root.
    for path in ["src/lib.rs", "src/main.rs"] {
        for text in ["extern crate other as anyhow;\n", "mod anyhow;\n"] {
            assert_quiet(path, &example(), &[(path, text)]);
        }
    }
}

#[test]
fn quiet_when_the_path_does_not_start_at_the_crate() {
    for b in [
        "use other::{anyhow::Result};\n",
        "use other::anyhow::Result;\n",
        "fn f() -> crate::anyhow::Result<()> { g() }\n",
        "fn f(anyhow: u8) -> u8 { anyhow }\n",
        "// anyhow::Result\nconst S: &str = \"anyhow::Result\";\n",
    ] {
        assert_quiet_early(b, &example_adding(b));
    }
}

#[test]
fn quiet_when_one_side_did_both_or_it_was_broken_before() {
    let mut files = example();
    files[1] = file("src/b.rs", "", B, "");
    assert_quiet_early("one side", &files);
    // The use was there before.
    let mut files = example();
    files[1] = file("src/b.rs", B, B, &format!("{B}\npub fn c() {{}}\n"));
    assert_quiet_early("use in base", &files);
    // The removing side still uses it, also where only a macro sees it.
    for text in [
        "use anyhow::Error;\n",
        "#[derive(anyhow::Error)]\nstruct E;\n",
        "use anyhow::Error;\nfn {\n",
    ] {
        assert_quiet_early(text, &with(example(), [same("src/c.rs", text)]));
    }
    assert_quiet("unchanged lib.rs", &example(), &[("src/lib.rs", "use anyhow::Error;\n")]);
    // The adding side never declared it.
    let mut files = example();
    files[0] = same("Cargo.toml", &cargo(DEPS_REMOVED));
    assert_quiet_early("never declared", &files);
    let mut files = example();
    files[0].adder = cargo(DEPS_REMOVED);
    assert_quiet_early("both removed it", &files);
}

#[test]
fn quiet_when_the_merge_kept_the_dependency_or_dropped_the_use() {
    let mut files = example();
    files[0].merged = Some(cargo(DEPS));
    assert_quiet_early("dependency kept", &files);
    let mut files = example();
    files[1].merged = Some("pub fn b() {}\n".to_string());
    assert_quiet_early("use dropped", &files);
}

#[test]
fn quiet_when_not_certain() {
    for b in [
        format!("{B}\nfn {{\n"),
        format!("#[cfg(feature = \"x\")]\n{B}"),
        format!("#[cfg(not(test))]\n{B}"),
    ] {
        assert_quiet_early(&b, &example_adding(&b));
    }
    let conflict = format!("<<<<<<< ours\n{B}=======\n>>>>>>> theirs\n");
    let mut files = example();
    files[1].merged = Some(conflict);
    assert_quiet_early("conflict in the Rust file", &files);
    let removed = cargo(DEPS_REMOVED);
    for merged in [
        format!("{removed}<<<<<<< ours\n=======\n>>>>>>> theirs\n"),
        removed.replace("2021", "2015"),
        removed.replace("edition = \"2021\"\n", ""),
        removed.replace("name = \"x\"", "name = \"anyhow\""),
        format!("{removed}\n[lib]\nname = \"anyhow\"\n"),
        format!("{removed}anyhow-fork = \"1\"\n"),
    ] {
        let mut files = example();
        files[0].merged = Some(merged.clone());
        assert_quiet_early(&merged, &files);
    }
    // The new package's library may keep the old name.
    let files = deps(
        "[dependencies]\nmd5 = \"1\"\n",
        "[dependencies]\nmd-5 = \"1\"\n",
        "use md5::Md5;\n",
    );
    assert_quiet_early("md-5", &files);
    for optional in [
        "[dependencies]\nanyhow = { version = \"1\", optional = true }\n",
        "[target.'cfg(unix)'.dependencies]\nanyhow = \"1\"\n",
        "[dev-dependencies]\nanyhow = \"1\"\n",
    ] {
        assert_quiet_early(optional, &deps(optional, "", B));
    }
}

#[test]
fn reports_an_inherited_edition() {
    let mut files = example();
    for text in files[0].sides() {
        *text = text.replace("edition = \"2021\"", "edition.workspace = true");
    }
    assert_found("edition", &files, "src/b.rs", "anyhow", "anyhow::Result");
}

#[test]
fn quiet_for_files_outside_the_package() {
    for path in [
        "build.rs",
        "tests/fixtures/b.rs",
        "src/testdata/b.rs",
        "tests/common/b.rs",
        "other/src/b.rs",
    ] {
        let mut files = example();
        files[1].path = path.to_string();
        assert_quiet_early(path, &files);
    }
    // A nested package has its own Cargo.toml, in the merge or unchanged.
    let mut files = example();
    files[1].path = "src/sub/b.rs".to_string();
    let nested = cargo(DEPS);
    assert_quiet("unchanged", &files, &[("src/sub/Cargo.toml", &nested)]);
    let files = with(files, [same("src/sub/Cargo.toml", &nested)]);
    assert_quiet_early("in the merge", &files);
}

#[test]
fn reads_nothing_without_a_removed_dependency_and_a_new_use() {
    let bumped = DEPS.replace("anyhow = \"1\"", "anyhow = \"2\"");
    assert_quiet_early("version bump", &deps(DEPS, &bumped, B));
    assert_quiet_early("no Cargo.toml", &example()[1..]);
    assert_quiet_early("no new use", &example()[..1]);
    assert_quiet_early("other code", &example_adding("pub fn b() {}\n"));
}

#[test]
fn odd_manifests_do_not_panic() {
    for text in [
        "", "\n", "[", "[]", "[[", "[[]]", "]", "\"", "'", "=", "a", "a =", "= 1", "a = {",
        "a = { b }", "a = [}", "a = \"\\", "a.\n", ".a = 1", "[dependencies.", "[dependencies.]",
        "[dependencies]\n[a", "[package]\nname = 1\n", "\u{e9} = \"", "\"\u{e9}\" = \"\u{e9}\"",
        "[\u{e9}]", "a = \"\"\"\n\"\"\"\n", "#", "a = 1 # \u{e9}",
    ] {
        for slot in 0..4 {
            let mut files = example();
            let f = &mut files[0];
            f.merged = Some(cargo(DEPS_REMOVED));
            match slot {
                0 => f.base = text.to_string(),
                1 => f.remover = format!("{}{text}", cargo("")),
                2 => f.adder = text.to_string(),
                _ => f.merged = Some(text.to_string()),
            }
            // Only that nothing panics: some of these are valid.
            run(text, &files, None);
        }
    }
    let deep = format!("[dependencies]\na = {}1{}\n", "{ a = ".repeat(5000), " }".repeat(5000));
    assert_quiet_early("deep", &deps(&deep, DEPS_REMOVED, B));
}

#[test]
fn reads_a_byte_order_mark_and_windows_line_ends() {
    let mut files = example();
    for text in files[0].sides() {
        *text = format!("{}{}", '\u{feff}', text.replace('\n', "\r\n"));
    }
    assert_found("BOM and CRLF", &files, "src/b.rs", "anyhow", "anyhow::Result");
}

// ---------------------------------------------------------------- Derives

const DERIVE: &str = "#[derive(anyhow::Error, Debug)]\npub struct B;\n";

/// The derive bead's case, its manifests with this line after the version.
fn derive_example(edition: &str) -> Vec<File> {
    let package = format!("[package]\nname = \"x\"\nversion = \"0.1.0\"\n{edition}");
    let base = format!("{package}\n[dependencies]\nthiserror = \"1\"\nserde = \"1\"\n");
    let removed = format!("{package}\n[dependencies]\nserde = \"1\"\n");
    let a = "#[derive(thiserror::Error, Debug)]\n#[error(\"a\")]\npub struct A;\n";
    let b = "pub struct B;\n";
    let new = "#[derive(thiserror::Error, Debug)]\n#[error(\"b\")]\npub struct B;\n";
    vec![
        file("Cargo.toml", &base, &removed, &base),
        file("src/a.rs", a, "#[derive(Debug)]\npub struct A;\n", a),
        file("src/b.rs", b, b, new),
    ]
}

#[test]
fn reports_a_new_derive() {
    for edition in ["", "edition = \"2015\"\n", "edition = \"2021\"\n"] {
        let files = derive_example(edition);
        assert_found(edition, &files, "src/b.rs", "thiserror", "thiserror::Error");
        let repo = Repo::new(&[("src/lib.rs", "pub mod a;\npub mod b;\n")]);
        for (remover, found) in run(edition, &files, Some(&repo)) {
            let want = finding(remover, "src/b.rs", "thiserror", "thiserror::Error");
            assert_eq!(found, [want], "{edition}, {remover:?} removes");
        }
    }
}

#[test]
fn reports_every_form_of_derive() {
    for (b, used) in [
        ("#[derive(Debug, anyhow::Error)]\nstruct B;\n", "anyhow::Error"),
        ("#[derive(anyhow::a::Error)]\nstruct B;\n", "anyhow::a::Error"),
        ("#[derive(::anyhow::Error)]\nstruct B;\n", "::anyhow::Error"),
        ("#[derive(r#anyhow::Error)]\nstruct B;\n", "r#anyhow::Error"),
        ("#[derive(\n    Debug,\n    anyhow::Error,\n)]\nstruct B;\n", "anyhow::Error"),
        ("#[derive(anyhow :: Error)]\nstruct B;\n", "anyhow"),
        ("mod m {\n    #[derive(anyhow::Error)]\n    struct B;\n}\n", "anyhow::Error"),
        (
            "#[derive(anyhow::Error)]\nstruct B;\n\n#[cfg(test)]\nmod tests {}\n",
            "anyhow::Error",
        ),
        (
            "#[cfg(test)]\nmod tests {}\n\n#[derive(anyhow::Error)]\nstruct B;\n",
            "anyhow::Error",
        ),
        // One finding for a file with both kinds of use.
        (
            "#[derive(anyhow::Error)]\nstruct B;\nfn f() -> anyhow::Result<()> { g() }\n",
            "anyhow::Result",
        ),
    ] {
        assert_found(b, &example_adding(b), "src/b.rs", "anyhow", used);
    }
}

#[test]
fn quiet_when_a_derive_does_not_start_at_the_crate() {
    for first in ["crate", "self", "super", "other", "::other"] {
        let b = format!("#[derive({first}::anyhow::Error)]\nstruct B;\n");
        assert_quiet_early(&b, &example_adding(&b));
    }
    for bind in [
        "mod anyhow {}",
        "use other::anyhow;",
        "extern crate other as anyhow;",
        "use other::*;",
    ] {
        assert_quiet_early(bind, &example_adding(&format!("{bind}\n{DERIVE}")));
    }
    assert_quiet("root", &example_adding(DERIVE), &[("src/lib.rs", "mod anyhow;\n")]);
}

#[test]
fn quiet_for_a_derive_of_a_crate_still_listed() {
    for table in [
        "[dev-dependencies]\nanyhow = \"1\"\n",
        "[build-dependencies]\nanyhow = \"1\"\n",
        "[target.'cfg(unix)'.dependencies]\nanyhow = \"1\"\n",
        "[dependencies.err]\npackage = \"anyhow\"\nversion = \"1\"\n",
    ] {
        let kept = format!("{DEPS_REMOVED}\n{table}");
        assert_quiet_early(table, &deps(DEPS, &kept, DERIVE));
    }
    let kept = "[dependencies]\nerr = { package = \"anyhow\", version = \"1\" }\n";
    assert_quiet_early("renamed key", &deps(DEPS, kept, DERIVE));
}

#[test]
fn quiet_for_a_derive_behind_a_cfg() {
    let derive = "#[derive(anyhow::Error)]";
    for b in [
        format!("#[cfg(feature = \"x\")]\n{derive}\nstruct B;\n"),
        format!("{derive}\n#[cfg(feature = \"x\")]\nstruct B;\n"),
        format!("#[cfg(test)]\n{derive}\nstruct B;\n"),
        format!("#[cfg(test)]\n/// Doc.\n#[error(\"b\")]\n{derive}\nstruct B;\n"),
        format!("{derive}\n// Why.\n#[error(\"b\")]\n#[cfg(test)]\nstruct B;\n"),
        format!("#[cfg(test)]\nmod t {{\n    {derive}\n    struct B;\n}}\n"),
        format!("#[cfg(test)]\nmod t {{\n    mod u {{\n        {derive}\n        struct B;\n    }}\n}}\n"),
        format!("#![cfg(test)]\n{derive}\nstruct B;\n"),
        "#[cfg_attr(feature = \"x\", derive(anyhow::Error))]\nstruct B;\n".to_string(),
        "#[cfg_attr(test, derive(anyhow::Error))]\nstruct B;\n".to_string(),
    ] {
        assert_quiet_early(&b, &example_adding(&b));
    }
}

#[test]
fn quiet_for_the_arguments_of_other_macros() {
    for b in [
        "fn f() { println!(\"{}\", anyhow::f()) }\n",
        "make! {\n    #[derive(anyhow::Error)]\n    struct B;\n}\n",
        "macro_rules! m {\n    () => { #[derive(anyhow::Error)] struct B; };\n}\n",
        "#[other(anyhow::Error)]\nstruct B;\n",
        "#[other::derive(anyhow::Error)]\nstruct B;\n",
    ] {
        assert_quiet_early(b, &example_adding(b));
    }
}

#[test]
fn quiet_for_a_derive_of_one_side_or_broken_before() {
    let mut files = example();
    files[1] = file("src/b.rs", "", DERIVE, "");
    assert_quiet_early("the remover's own", &files);
    let mut files = example();
    files[1] = file("src/b.rs", DERIVE, DERIVE, &format!("{DERIVE}\npub fn c() {{}}\n"));
    assert_quiet_early("derive in base", &files);
    let files = example_adding(DERIVE);
    assert_quiet_early(
        "the remover still derives",
        &with(files.clone(), [same("src/c.rs", "#[derive(anyhow::Error)]\nstruct C;\n")]),
    );
    let mut files = files;
    files[1].merged = Some("pub struct B;\n".to_string());
    assert_quiet_early("derive dropped", &files);
}

#[test]
fn quiet_for_a_derive_without_a_removed_dependency_or_a_path_in_an_old_edition() {
    let bumped = DEPS.replace("anyhow = \"1\"", "anyhow = \"2\"");
    assert_quiet_early("version bump", &deps(DEPS, &bumped, DERIVE));
    for b in [
        B.to_string(),
        format!("#[derive(Debug)]\nstruct S;\n{B}"),
        // Did not compile before the merge either.
        "#[derive(::anyhow::Error)]\nstruct S;\n".to_string(),
    ] {
        for edition in ["", "edition = \"2015\"\n"] {
            let mut files = example_adding(&b);
            for text in files[0].sides() {
                *text = text.replace("edition = \"2021\"\n", edition);
            }
            assert_quiet_early(&format!("{edition}{b}"), &files);
        }
    }
}
