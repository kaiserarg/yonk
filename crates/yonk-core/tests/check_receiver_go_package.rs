//! A Go method one side gives a pointer receiver, and a value the other side
//! assigns to an interface with that method in another package (bead
//! yonk-1lp83.142). `check_receiver_go.rs` has the cases in one package.
use std::path::Path;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that changes the
/// receiver and on the side that adds the assignment.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    changer: String,
    user: String,
}

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];
const GO_MOD: &str = "module m\n\ngo 1.21\n";
const VALUE: &str = "package a\n\ntype I interface{ Run() }\n\ntype C struct{}\n\n\
                     func (c C) Run() {}\n";
const VAR: &str = "import \"m/a\"\n\nvar X a.I = a.C{}";
const ADDED: &str = "var X a.I = a.C{}";

fn file(path: &'static str, base: &str, changer: &str, user: &str) -> File {
    File {
        path,
        base: base.to_string(),
        changer: changer.to_string(),
        user: user.to_string(),
    }
}

/// A file that neither side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

fn go_mod() -> File {
    same("go.mod", GO_MOD)
}

/// A file with a value receiver that one side makes a pointer.
fn changes(path: &'static str, value: &str) -> File {
    let pointer = value.replace("(c C) Run", "(c *C) Run");
    assert_ne!(value, pointer);
    file(path, value, &pointer, value)
}

/// `a/a.go`, where one side gives `C.Run` a pointer receiver.
fn receiver() -> File {
    changes("a/a.go", VALUE)
}

/// `a/a.go` with `from` replaced by `to` in every version.
fn receiver_with(from: &str, to: &str) -> File {
    assert!(VALUE.contains(from), "{from}");
    changes("a/a.go", &VALUE.replace(from, to))
}

/// A `package b` to which one side adds `body`.
fn adds(path: &'static str, body: &str) -> File {
    let base = "package b\n";
    file(path, base, base, &format!("{base}\n{body}\n"))
}

/// The bead's case with `body` as what the other side adds.
fn using(body: &str) -> Vec<File> {
    vec![go_mod(), receiver(), adds("b/b.go", body)]
}

/// Git's merged text, the same in both side orders.
fn merged(name: &str, f: &File) -> String {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(&f.base, ours, theirs, &Labels::default());
        assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
        m.text
    };
    let text = merge(&f.changer, &f.user);
    assert_eq!(text, merge(&f.user, &f.changer), "{name}");
    text
}

/// Git's merged texts, after checking that every version of a Go file parses.
fn merged_all(name: &str, files: &[File]) -> Vec<String> {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        let Some(lang) = Language::from_path(Path::new(f.path)) else {
            continue;
        };
        for src in [&f.base, &f.changer, &f.user, m] {
            let parsed = parse_entities(lang, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    merged
}

/// The versions of `files` when `side` changes the receiver.
fn versions<'f>(files: &'f [File], merged: &'f [String], side: MergeSide) -> Vec<FileVersions<'f>> {
    let version = |(f, merged): (&'f File, &'f String)| {
        let (ours, theirs) = match side {
            MergeSide::Ours => (&f.changer, &f.user),
            MergeSide::Theirs => (&f.user, &f.changer),
        };
        FileVersions {
            path: f.path,
            base: &f.base,
            ours,
            theirs,
            merged,
        }
    };
    files.iter().zip(merged).map(version).collect()
}

/// The finding on `C.Run` in `path`, where `package` is the import's name and
/// `added` what the other side added.
fn finding(path: &str, package: &str, added: &str, side: MergeSide) -> Finding {
    let (changer, user) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: Some(path.to_string()),
        kind: FindingKind::MissingField,
        symbol: "C.Run".to_string(),
        side: Some(side),
        message: format!(
            "{changer} gave `C.Run` a pointer receiver, so `{package}.C{{}}` no longer \
             implements `{package}.I`, but {user} added `{added}`"
        ),
    }
}

/// Exactly one finding, of any kind, in both side orders.
fn found(name: &str, files: &[File], path: &str, package: &str, added: &str) {
    let merged = merged_all(name, files);
    for side in SIDES {
        let all = check_merge(&versions(files, &merged, side));
        assert_eq!(all, [finding(path, package, added, side)], "{name} ({side:?})");
    }
}

/// No finding, of any kind, in either side order.
fn quiet(name: &str, files: &[File]) {
    let merged = merged_all(name, files);
    for side in SIDES {
        let all = check_merge(&versions(files, &merged, side));
        assert_eq!(all, [], "{name} ({side:?})");
    }
}

#[test]
fn the_beads_case_is_reported_once() {
    let files = using(VAR);
    found("bead", &files, "b/b.go", "a", ADDED);
    let merged = merged_all("bead", &files);
    let all = check_merge(&versions(&files, &merged, MergeSide::Ours));
    assert_eq!(
        all[0].message,
        "ours gave `C.Run` a pointer receiver, so `a.C{}` no longer implements `a.I`, \
         but theirs added `var X a.I = a.C{}`"
    );
    // `yonk check` exits 2 for every kind but this one.
    assert_ne!(all[0].kind, FindingKind::BothEdited);
}

#[test]
fn every_way_to_write_the_assignment_is_reported() {
    for (body, package, added) in [
        ("import x \"m/a\"\n\nvar X x.I = x.C{}", "x", "var X x.I = x.C{}"),
        ("import `m/a`\n\nvar X a.I = a.C{}", "a", ADDED),
        ("import (\n\t\"fmt\"\n\n\t\"m/a\"\n)\n\nvar X a.I = a.C{}\n\nvar _ = fmt.Sprint", "a", ADDED),
        ("import \"m/a\"\n\nvar (\n\tn int\n\tX a.I = (a.C{})\n)", "a", ADDED),
        ("import \"m/a\"\n\nfunc f() {\n\tvar x a.I = a.C{}\n\tx.Run()\n}", "a", "var x a.I = a.C{}"),
        // Two are one finding.
        ("import \"m/a\"\n\nvar X a.I = a.C{}\n\nvar Y a.I = a.C{}", "a", ADDED),
        // Hidden in another function only.
        (
            "import \"m/a\"\n\nfunc g(a int) int { return a }\n\nvar X a.I = a.C{}",
            "a",
            ADDED,
        ),
    ] {
        found(body, &using(body), "b/b.go", package, added);
    }
    let fields = receiver_with("C struct{}", "C struct{ N int }");
    let body = "import \"m/a\"\n\nvar X a.I = a.C{\n\tN: 1,\n}";
    let files = [go_mod(), fields, adds("b/b.go", body)];
    found("fields", &files, "b/b.go", "a", "var X a.I = a.C{...}");
}

#[test]
fn the_package_may_be_anywhere_in_the_module() {
    let sub = [
        same("svc/go.mod", GO_MOD),
        changes("svc/a/a.go", VALUE),
        adds("svc/b/b.go", VAR),
    ];
    found("a module in a directory", &sub, "svc/b/b.go", "a", ADDED);
    let root = [
        go_mod(),
        changes("a.go", VALUE),
        adds("b/b.go", "import \"m\"\n\nvar X a.I = a.C{}"),
    ];
    found("the root, by its package name", &root, "b/b.go", "a", ADDED);
    let mut two = using(VAR);
    two.push(adds("c/c.go", VAR));
    found("two importers", &two, "b/b.go", "a", ADDED);
    // One finding for the type and the interface, in the package itself first.
    let mut both = using(VAR);
    both.push(file("a/b.go", "", "", "package a\n\nvar X I = C{}\n"));
    let merged = merged_all("both", &both);
    let all = check_merge(&versions(&both, &merged, MergeSide::Ours));
    assert_eq!(all.len(), 1, "{all:?}");
    assert_eq!(all[0].path.as_deref(), Some("a/b.go"));
}

struct Repo(Vec<(&'static str, &'static str)>);

impl RepoFiles for Repo {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        let text = |p: &String| self.0.iter().find(|(path, _)| path == p);
        paths
            .iter()
            .map(|p| text(p).map(|(_, text)| text.to_string()))
            .collect()
    }
}

#[test]
fn an_unchanged_go_mod_is_read_from_the_repository() {
    let files = [receiver(), adds("b/b.go", VAR)];
    let merged = merged_all("repo", &files);
    let nested = ("a/go.mod", "module m/a\n");
    for side in SIDES {
        let found = |repo: Repo| check_merge_in(&versions(&files, &merged, side), &repo);
        let want = [finding("b/b.go", "a", ADDED, side)];
        assert_eq!(found(Repo(vec![("go.mod", GO_MOD)])), want);
        assert_eq!(found(Repo(vec![("go.mod", GO_MOD), nested])), []);
        assert_eq!(found(Repo(vec![])), []);
    }
}

#[test]
fn a_shadowed_import_is_quiet() {
    for body in [
        "func f(a int) {\n\tvar x a.I = a.C{}\n\t_ = x\n}",
        "func f() (a int) {\n\tvar x a.I = a.C{}\n\t_ = x\n\treturn\n}",
        "func f() {\n\ta := 1\n\tvar x a.I = a.C{}\n\t_ = x\n}",
        "func f() {\n\tvar a int\n\tvar x a.I = a.C{}\n\t_ = x\n}",
        "func f() {\n\ttype a int\n\tvar x a.I = a.C{}\n\t_ = x\n}",
        "func f[a any]() {\n\tvar x a.I = a.C{}\n\t_ = x\n}",
    ] {
        quiet(body, &using(&format!("import \"m/a\"\n\n{body}")));
    }
}

#[test]
fn a_build_constraint_is_quiet() {
    let tag = "//go:build linux\n\n";
    let a = changes("a/a.go", &format!("{tag}{VALUE}"));
    quiet("the type's file", &[go_mod(), a, adds("b/b.go", VAR)]);
    let linux = changes("a/a_linux.go", VALUE);
    quiet("a platform", &[go_mod(), linux, adds("b/b.go", VAR)]);
    let tagged = format!("{tag}package b\n");
    let b = file("b/b.go", &tagged, &tagged, &format!("{tagged}\n{VAR}\n"));
    quiet("the importer", &[go_mod(), receiver(), b]);
    for (path, package) in [("a/x.go", "a"), ("b/x.go", "b")] {
        let mut files = using(VAR);
        files.push(same(path, &format!("{tag}package {package}\n")));
        quiet(path, &files);
    }
}

#[test]
fn a_file_that_cannot_be_read_is_quiet() {
    for (path, broken) in [
        ("a/x.go", "package a\n\nfunc {{{\n"),
        ("b/x.go", "package b\n\nfunc {{{\n"),
    ] {
        let mut files = using(VAR);
        files.push(same(path, broken));
        let merged: Vec<String> = files.iter().map(|f| merged(path, f)).collect();
        for side in SIDES {
            let all = check_merge(&versions(&files, &merged, side));
            assert_eq!(all, [], "{path} ({side:?})");
        }
    }
}

#[test]
fn an_import_that_may_be_another_package_is_quiet() {
    quiet("no go.mod", &[receiver(), adds("b/b.go", VAR)]);
    for path in ["x/a", "m/other/a", "m/a/v2", "x/m/a", "a"] {
        quiet(path, &using(&VAR.replace("m/a", path)));
    }
    let mut nested = using(VAR);
    nested.push(same("a/go.mod", "module m/a\n"));
    quiet("a nested module", &nested);
    let renamed = GO_MOD.replace("module m", "module n");
    for (name, go_mod) in [
        ("renamed by the user", file("go.mod", GO_MOD, GO_MOD, &renamed)),
        ("renamed by the changer", file("go.mod", GO_MOD, &renamed, GO_MOD)),
        ("a new go.mod", file("go.mod", "", GO_MOD, GO_MOD)),
    ] {
        quiet(name, &[go_mod, receiver(), adds("b/b.go", VAR)]);
    }
    let vendored = [
        go_mod(),
        changes("vendor/m/a/a.go", VALUE),
        adds("b/b.go", VAR),
    ];
    quiet("vendor", &vendored);
    let main = changes("a/a.go", &VALUE.replace("package a", "package main"));
    let body = "import a \"m/a\"\n\nvar X a.I = a.C{}";
    quiet("package main", &[go_mod(), main, adds("b/b.go", body)]);
}

#[test]
fn a_type_that_embeds_another_is_quiet() {
    for embedded in ["B", "*B"] {
        let c = receiver_with(
            "type C struct{}",
            &format!("type B struct{{}}\n\ntype C struct{{ {embedded} }}"),
        );
        quiet(embedded, &[go_mod(), c, adds("b/b.go", VAR)]);
    }
}

#[test]
fn an_unclear_use_or_type_is_quiet() {
    for body in [
        "import . \"m/a\"\n\nvar X I = C{}",
        "import \"m/a\"\n\ntype I interface{ Run() }\n\nvar X I = a.C{}",
        "import \"m/a\"\n\ntype C struct{}\n\nfunc (C) Run() {}\n\nvar X a.I = C{}",
        "import (\n\t\"m/a\"\n\tx \"x/a\"\n)\n\nvar X a.I = x.C{}",
        "// import \"m/a\"\nvar s = \"var X a.I = a.C{}\"",
    ] {
        quiet(body, &using(body));
    }
    // These don't surely compile in another package.
    let fields = receiver_with("C struct{}", "C struct{ n, N int }");
    for literal in ["a.C{1, 2}", "a.C{n: 1}"] {
        let body = VAR.replace("a.C{}", literal);
        quiet(literal, &[go_mod(), fields.clone(), adds("b/b.go", &body)]);
    }
    let alias = receiver_with("type C struct{}", "type C = struct{}");
    quiet("alias", &[go_mod(), alias, adds("b/b.go", VAR)]);
    let generic = |text: &str| {
        text.replace("C struct{}", "C[T any] struct{}")
            .replace("C) Run", "C[T]) Run")
    };
    let c = receiver();
    let c = file("a/a.go", &generic(&c.base), &generic(&c.changer), &generic(&c.user));
    let body = VAR.replace("a.C{}", "a.C[int]{}");
    quiet("generic", &[go_mod(), c, adds("b/b.go", &body)]);
    let mut twice = using(VAR);
    twice.push(same("a/c.go", "package a\n\ntype C struct{}\n"));
    quiet("C declared twice", &twice);
    let test = changes("a/x_test.go", VALUE);
    quiet("C in a test file", &[go_mod(), test, adds("b/b.go", VAR)]);
}

#[test]
fn a_break_the_merge_did_not_make_is_quiet() {
    let used = format!("package b\n\n{VAR}\n");
    let one_side = [go_mod(), receiver(), file("b/b.go", "", &used, "")];
    quiet("one side did both", &one_side);
    let pointer = receiver().changer;
    let before = [go_mod(), same("a/a.go", &pointer), adds("b/b.go", VAR)];
    quiet("a pointer in base", &before);
    quiet("the use is in base", &[go_mod(), receiver(), same("b/b.go", &used)]);
    let mut left = using(VAR);
    left.push(same("c/c.go", &used.replace("package b", "package c")));
    quiet("the changing side has the use", &left);
    let two = receiver_with(
        "I interface{ Run() }",
        "I interface {\n\tRun()\n\tEnd()\n}\n\nfunc (c *C) End() {}",
    );
    quiet("another pointer method", &[go_mod(), two, adds("b/b.go", VAR)]);
}

#[test]
fn uses_that_still_work_are_quiet() {
    quiet("pointer", &using(&VAR.replace("a.C{}", "&a.C{}")));
    quiet("the type", &using(&VAR.replace("a.I", "a.C")));
    let other = receiver_with("type C", "type J interface{}\n\ntype C");
    let body = VAR.replace("a.I", "a.J");
    quiet("another interface", &[go_mod(), other, adds("b/b.go", &body)]);
}
