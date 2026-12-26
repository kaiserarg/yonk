//! A new use of a crate in `tests/`, `benches/` or `examples/` after the other
//! side removed it from `[dev-dependencies]` (bead yonk-1lp83.394).
use std::cell::Cell;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};

const PACKAGE: &str = "[package]
name=\"z\"
version=\"0.1.0\"
edition=\"2021\"
";
const DEV: &str = "[dev-dependencies]\nd = { path = \"d\" }\n";
const D_TOML: &str = "[package]\nname=\"d\"\nversion=\"0.1.0\"\nedition=\"2021\"\n";
const LIB: &str = "pub fn z() {}\n";
const T: &str = "#[test]\nfn a() {}\n";
const T_USES: &str = "#[test]\nfn a() {}\n\n#[test]\nfn b() { d::f() }\n";

/// One file in base, on the side that removes the crate, on the side that adds
/// the use, and in the merge if that is not Git's own.
#[derive(Clone)]
struct File {
    path: String,
    base: String,
    remover: String,
    adder: String,
    merged: Option<String>,
}

fn file(path: &str, base: &str, remover: &str, adder: &str) -> File {
    let [path, base, remover, adder] = [path, base, remover, adder].map(str::to_string);
    File {
        path,
        base,
        remover,
        adder,
        merged: None,
    }
}

fn same(path: &str, text: &str) -> File {
    file(path, text, text, text)
}

/// The package's `Cargo.toml` with these tables.
fn cargo(tables: &str) -> String {
    format!("{PACKAGE}\n[dependencies]\n\n{tables}\n[workspace]\nmembers = [\"d\"]\n")
}

/// The remover turns the tables `old` into `new`; the adder puts `text` into
/// the file at `path`, which was `base`.
fn case(old: &str, new: &str, path: &str, base: &str, text: &str) -> Vec<File> {
    let (old, new) = (cargo(old), cargo(new));
    vec![
        file("Cargo.toml", &old, &new, &old),
        file(path, base, base, text),
    ]
}

/// The bead's case with this text as the adding side's `path`.
fn adding_at(path: &str, text: &str) -> Vec<File> {
    case(DEV, "", path, T, text)
}

fn adding(text: &str) -> Vec<File> {
    adding_at("tests/a.rs", text)
}

fn with(mut files: Vec<File>, more: File) -> Vec<File> {
    files.push(more);
    files
}

/// Edits every version of the `Cargo.toml`.
fn manifests(mut files: Vec<File>, edit: impl Fn(&str) -> String) -> Vec<File> {
    let f = &mut files[0];
    for text in [&mut f.base, &mut f.remover, &mut f.adder] {
        *text = edit(text);
    }
    files
}

/// The repository's unchanged files, noting whether it was asked for a
/// `Cargo.toml` or a crate root.
struct Repo<'a> {
    files: &'a [(&'a str, &'a str)],
    asked: Cell<bool>,
}

impl RepoFiles for Repo<'_> {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        let late = ["src/lib.rs", "src/main.rs", "Cargo.toml"];
        if paths.iter().any(|p| late.iter().any(|l| p.ends_with(l))) {
            self.asked.set(true);
        }
        let text = |p: &String| self.files.iter().find(|(path, _)| path == p);
        paths
            .iter()
            .map(|p| text(p).map(|(_, text)| text.to_string()))
            .collect()
    }
}

/// The findings when `remover` is the side that removed the crate.
fn check(name: &str, files: &[File], remover: MergeSide, repo: Option<&Repo>) -> Vec<Finding> {
    let texts: Vec<[String; 3]> = files
        .iter()
        .map(|f| {
            let (ours, theirs) = match remover {
                MergeSide::Ours => (f.remover.clone(), f.adder.clone()),
                MergeSide::Theirs => (f.adder.clone(), f.remover.clone()),
            };
            let merged = f.merged.clone().unwrap_or_else(|| {
                let m = merge_lines(&f.base, &ours, &theirs, &Labels::default());
                assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
                m.text
            });
            [ours, theirs, merged]
        })
        .collect();
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(&texts)
        .map(|(f, [ours, theirs, merged])| FileVersions {
            path: &f.path,
            base: &f.base,
            ours,
            theirs,
            merged,
        })
        .collect();
    match repo {
        Some(repo) => check_merge_in(&versions, repo),
        None => check_merge(&versions),
    }
}

const ORDERS: [(MergeSide, &str, &str); 2] = [
    (MergeSide::Ours, "ours", "theirs"),
    (MergeSide::Theirs, "theirs", "ours"),
];

/// Asserts exactly the one finding in the file at `path`, in both side orders,
/// with and without a repository. `yonk check` exits 2 for a `BrokenReference`.
fn assert_found(name: &str, files: &[File], path: &str, used: &str) {
    let repo = Repo {
        files: &[("src/lib.rs", LIB)],
        asked: Cell::new(false),
    };
    for (remover, x, y) in ORDERS {
        let want = [Finding {
            path: Some(path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: "d".to_string(),
            side: Some(remover),
            message: format!(
                "{x} removed `d` from [dev-dependencies] in Cargo.toml, but {y} added `{used}`."
            ),
        }];
        for repo in [None, Some(&repo)] {
            let found = check(name, files, remover, repo);
            assert_eq!(found, want, "{name}, {x} removes");
        }
    }
}

/// Asserts no finding in both side orders; whether the repository was asked.
fn assert_quiet_in(name: &str, files: &[File], unchanged: &[(&str, &str)]) -> bool {
    let repo = Repo {
        files: unchanged,
        asked: Cell::new(false),
    };
    for (remover, x, _) in ORDERS {
        let found = check(name, files, remover, Some(&repo));
        assert_eq!(found, [], "{name}, {x} removes");
    }
    repo.asked.get()
}

/// No finding, and nothing that an unchanged file had to rule out.
fn assert_quiet(name: &str, files: &[File]) {
    assert!(
        !assert_quiet_in(name, files, &[]),
        "{name}: asked the repository"
    );
}

#[test]
fn reports_the_beads_case() {
    let base = "[package]\nname=\"z\"\nversion=\"0.1.0\"\nedition=\"2021\"\n\n[dependencies]\n\n\
                [dev-dependencies]\nd = { path = \"d\" }\n\n[workspace]\nmembers = [\"d\"]\n";
    let removed = "[package]\nname=\"z\"\nversion=\"0.1.0\"\nedition=\"2021\"\n\n\
                   [dependencies]\n\n[workspace]\nmembers = [\"d\"]\n";
    let files = [
        file("Cargo.toml", base, removed, base),
        same("d/Cargo.toml", D_TOML),
        same("d/src/lib.rs", "pub fn f() {}\n"),
        same("src/lib.rs", LIB),
        file("tests/a.rs", T, T, T_USES),
    ];
    assert_found("bead", &files, "tests/a.rs", "d::f");
    let found = check("bead", &files, MergeSide::Theirs, None);
    assert_eq!(
        found[0].message,
        "theirs removed `d` from [dev-dependencies] in Cargo.toml, but ours added `d::f`."
    );
}

#[test]
fn reports_every_kind_of_target() {
    for path in [
        "tests/a.rs",
        "tests/a/main.rs",
        "benches/a.rs",
        "examples/a.rs",
    ] {
        assert_found(path, &adding_at(path, T_USES), path, "d::f");
    }
    // A new file.
    let files = case(DEV, "", "tests/b.rs", "", T_USES);
    assert_found("new file", &files, "tests/b.rs", "d::f");
}

#[test]
fn reports_every_form_of_use_and_entry() {
    for (more, used) in [
        ("use d::f;\n", "d::f"),
        ("#[test]\nfn b() { assert_eq!(d::f(), ()); }\n", "d::f"),
        ("#[derive(d::K)]\nstruct S;\n", "d::K"),
        ("#[d::test]\nfn b() {}\n", "d::test"),
        ("#[cfg(test)]\nmod m {\n    fn b() { d::f() }\n}\n", "d::f"),
    ] {
        let files = adding(&format!("{T}\n{more}"));
        assert_found(more, &files, "tests/a.rs", used);
    }
    for entry in [
        "[dev-dependencies]\nd = \"1\"\n",
        "[dev-dependencies.d]\npath = \"d\"\n",
        "[dev-dependencies]\nd.path = \"d\"\n",
    ] {
        let files = case(entry, "", "tests/a.rs", T, T_USES);
        assert_found(entry, &files, "tests/a.rs", "d::f");
    }
}

#[test]
fn reports_in_a_package_below_the_root() {
    let mut files = adding(T_USES);
    for f in &mut files {
        f.path = format!("k/{}", f.path);
    }
    assert_found("k", &files, "k/tests/a.rs", "d::f");
}

#[test]
fn quiet_when_the_merge_still_lists_it() {
    for new in [
        "[build-dependencies]\nd = { path = \"d\" }\n",
        "[target.'cfg(unix)'.dev-dependencies]\nd = { path = \"d\" }\n",
        "[dev-dependencies]\ne = { package = \"d\", path = \"d\" }\n",
        "[dev-dependencies]\nd = { path = \"d2\" }\n",
    ] {
        assert_quiet(new, &case(DEV, new, "tests/a.rs", T, T_USES));
    }
    let mut files = adding(T_USES);
    let moved = "[dependencies]\nd = { path = \"d\" }\n";
    files[0].remover = cargo("").replace("[dependencies]\n", moved);
    assert_quiet("moved to [dependencies]", &files);
    let mut files = adding(T_USES);
    files[0].merged = Some(cargo(DEV));
    assert_quiet("kept by the merge", &files);
}

#[test]
fn quiet_when_it_was_not_only_a_plain_dev_dependency() {
    for old in [
        "[target.'cfg(unix)'.dev-dependencies]\nd = { path = \"d\" }\n",
        "[dev-dependencies]\nd = { path = \"d\", optional = true }\n",
        "[dev-dependencies]\nd = { path = \"d\" }\n\n[build-dependencies]\nd = { path = \"d\" }\n",
        "[dev-dependencies]\ne = { package = \"d\", path = \"d\" }\n",
        "[dev_dependencies]\nd = { path = \"d\" }\n",
    ] {
        assert_quiet(old, &case(old, "", "tests/a.rs", T, T_USES));
    }
    let optional = "[dependencies]\nd = { path = \"d\", optional = true }\n";
    let mut files = adding(T_USES);
    let old = cargo("").replace("[dependencies]\n", optional);
    files[0].base.clone_from(&old);
    files[0].adder = old;
    assert_quiet("optional", &files);
}

#[test]
fn quiet_outside_the_targets_that_get_it() {
    let in_tests = format!("{LIB}#[cfg(test)]\nmod t {{\n    fn b() {{ d::f() }}\n}}\n");
    for text in ["pub fn z() { d::f() }\n", &in_tests] {
        for path in ["src/b.rs", "src/lib.rs"] {
            assert_quiet(text, &case(DEV, "", path, LIB, text));
        }
    }
    for path in ["tests/common/mod.rs", "tests/fixtures/a.rs", "build.rs"] {
        assert_quiet(path, &adding_at(path, T_USES));
    }
}

#[test]
fn quiet_when_the_file_or_its_crate_declares_the_name() {
    for own in [
        "mod d;",
        "mod d { pub fn f() {} }",
        "use h::d;",
        "extern crate h as d;",
    ] {
        assert_quiet(own, &adding(&format!("{own}\n{T_USES}")));
    }
    let module = same("tests/a/d.rs", "pub fn f() {}\n");
    let main = file("tests/a/main.rs", T, T, &format!("mod d;\n{T_USES}"));
    let mut files = with(adding(T), main);
    assert_quiet("mod d;", &with(files.clone(), module.clone()));
    // The module's file alone is enough doubt.
    files[2].adder = T_USES.to_string();
    assert_quiet("d.rs", &with(files, module));
}

#[test]
fn quiet_when_it_was_broken_before() {
    // The remover still uses the crate: in the same file, or in another one.
    let mut files = adding(&format!("{T}\n\n\n{T_USES}"));
    files[1].remover = format!("fn c() {{ d::f() }}\n{T}");
    files[1].merged = Some(format!("fn c() {{ d::f() }}\n{T_USES}"));
    assert_quiet("same file", &files);
    for path in ["tests/c.rs", "src/c.rs"] {
        let other = file(path, "", "fn c() { d::f() }\n", "");
        assert_quiet(path, &with(adding(T_USES), other));
    }
    // The use is in base.
    let files = case(DEV, "", "tests/a.rs", T_USES, T_USES);
    assert_quiet("unchanged use", &files);
    let more = format!("{T_USES}\nfn c() {{}}\n");
    let files = case(DEV, "", "tests/a.rs", T_USES, &more);
    assert_quiet("other code", &files);
}

#[test]
fn quiet_when_one_side_did_it_alone() {
    let mut files = adding(T_USES);
    let f = &mut files[0];
    std::mem::swap(&mut f.adder, &mut f.remover);
    assert_quiet("the adder did both", &files);
    let mut files = adding(T_USES);
    files[1].remover = T_USES.to_string();
    assert_quiet("the same use on both sides", &files);
    files[1].adder = T.to_string();
    assert_quiet("the remover did both", &files);
}

#[test]
fn quiet_when_not_certain() {
    for text in [
        format!("use h::*;\n{T_USES}"),
        format!("#[cfg(unix)]\nfn c() {{}}\n{T_USES}"),
        format!("{T_USES}\nfn {{\n"),
    ] {
        assert_quiet(&text, &adding(&text));
    }
    let text = format!("{T}\n#[cfg(test)]\nfn b() {{ d::f() }}\n");
    assert_found("a test", &adding(&text), "tests/a.rs", "d::f");
    assert_quiet("an example", &adding_at("examples/a.rs", &text));

    let similar = "[dev-dependencies]\nd-2 = \"1\"\n";
    assert_quiet(similar, &case(DEV, similar, "tests/a.rs", T, T_USES));
    let mut files = adding(T_USES);
    files[0].merged = Some(format!("{}[", cargo("")));
    assert_quiet("broken Cargo.toml", &files);
}

#[test]
fn quiet_when_the_target_may_not_be_built() {
    for key in ["autotests", "autobenches", "autoexamples"] {
        for (value, quiet) in [("false", true), ("true", false)] {
            let line = format!("edition=\"2021\"\n{key} = {value}\n");
            let edit = |t: &str| t.replace("edition=\"2021\"\n", &line);
            let files = manifests(adding(T_USES), edit);
            match quiet {
                true => assert_quiet(&line, &files),
                false => assert_found(&line, &files, "tests/a.rs", "d::f"),
            }
        }
    }
    let target = |more: &str| {
        let more = format!("\n[[test]]\nname = \"a\"\n{more}\n");
        manifests(adding(T_USES), |t| format!("{t}{more}"))
    };
    assert_quiet("features", &target("required-features = [\"x\"]"));
    let files = target("harness = false");
    assert_found("harness", &files, "tests/a.rs", "d::f");
}

#[test]
fn quiet_when_an_unchanged_crate_root_uses_it() {
    let root = "#[cfg(test)]\nmod t {\n    fn b() { d::f() }\n}\n";
    let asked = assert_quiet_in("root", &adding(T_USES), &[("src/lib.rs", root)]);
    assert!(asked);
}

#[test]
fn quiet_without_a_removed_dependency() {
    let bumped = "[dev-dependencies]\nd = { path = \"d\", version = \"2\" }\n";
    assert_quiet("bumped", &case(DEV, bumped, "tests/a.rs", T, T_USES));
    assert_quiet("unchanged", &case(DEV, DEV, "tests/a.rs", T, T_USES));
    assert_quiet("no Cargo.toml", &adding(T_USES)[1..]);
    assert_quiet("no new use", &adding(T));
}
