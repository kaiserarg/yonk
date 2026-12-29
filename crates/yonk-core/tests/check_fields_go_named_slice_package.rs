//! `a.Ts{{1}}` in Go, where the package `a` has `type Ts []T`, written for the
//! old fields of the struct `T` while the other side changes them (bead
//! yonk-1lp83.250). `check_fields_go_named_slice.rs` has the cases in one package.
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that changes the
/// struct and on the side that adds the literal.
#[derive(Clone)]
struct File {
    path: String,
    base: String,
    fields: String,
    user: String,
}

const OLD: &str = "type T struct {\n\tX int\n}";
const ADDED: &str = "type T struct {\n\tX int\n\tY int\n}";
const TS: &str = "type Ts []T";
const IMPORT: &str = "import \"t/a\"";
const Z: &str = "func Z() int { return 0 }";

fn file(path: &str, base: &str, fields: &str, user: &str) -> File {
    File {
        path: path.to_string(),
        base: base.to_string(),
        fields: fields.to_string(),
        user: user.to_string(),
    }
}

/// A file that neither side changes.
fn same(path: &str, text: &str) -> File {
    file(path, text, text, text)
}

/// The file at `path` of `package`: the struct, which one side changes from
/// `old` to `new`, and `rest`.
fn change(path: &str, package: &str, old: &str, new: &str, rest: &str) -> File {
    let text = |t: &str| format!("package {package}\n\n{t}\n\n{rest}\n");
    file(path, &text(old), &text(new), &text(old))
}

/// `a/a.go`, where one side adds the field `Y` to `T`.
fn a(rest: &str) -> File {
    change("a/a.go", "a", OLD, ADDED, rest)
}

/// `b/b.go`, where the other side adds `import` and a use of `literal`.
fn b(import: &str, literal: &str) -> File {
    let base = format!("package b\n\n{Z}\n");
    let user = format!("package b\n\n{import}\n\nfunc Z() int {{ return len({literal}) }}\n");
    file("b/b.go", &base, &base, &user)
}

fn stale() -> File {
    b(IMPORT, "a.Ts{{1}}")
}

/// Git's merged texts, clean and the same in both side orders, after checking
/// that every version of a Go file parses.
fn merged_all(name: &str, files: &[File]) -> Vec<String> {
    let merge = |f: &File, ours: &str, theirs: &str| {
        let m = merge_lines(&f.base, ours, theirs, &Labels::default());
        assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
        m.text
    };
    files
        .iter()
        .map(|f| {
            let merged = merge(f, &f.fields, &f.user);
            assert_eq!(merged, merge(f, &f.user, &f.fields), "{name}");
            if let Some(lang) = Language::from_path(Path::new(&f.path)) {
                for src in [&f.base, &f.fields, &f.user, &merged] {
                    let parsed = parse_entities(lang, src);
                    assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
                }
            }
            merged
        })
        .collect()
}

/// Every finding, of any kind, when `side` changes the struct.
fn findings(name: &str, files: &[File], side: MergeSide) -> Vec<Finding> {
    let merged = merged_all(name, files);
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(&merged)
        .map(|(f, merged)| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.fields, &f.user),
                MergeSide::Theirs => (&f.user, &f.fields),
            };
            FileVersions {
                path: &f.path,
                base: &f.base,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    check_merge(&versions)
}

/// Exactly one finding of any kind, in both side orders, in `path`, with the
/// message `{x} {did}, but {y} added {added} that the merge kept{suffix}`.
/// `yonk check` exits 2 for every kind but `BothEdited`.
fn found(name: &str, files: &[File], path: &str, did: &str, added: &str, suffix: &str) {
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let (x, y) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::MissingField,
            symbol: "T".to_string(),
            side: Some(side),
            message: format!(
                "{x} {did}, but {y} added {added} written for the old fields that the merge \
                 kept{suffix}"
            ),
        };
        assert_eq!(findings(name, files, side), [want], "{name} ({side:?})");
    }
}

const ADDED_Y: &str = "added field `Y` to `T`";
const ONE: &str = "1 `T` literal";
const IN_TS: &str = " (in a literal of `a.Ts`)";

/// `found` for one stale literal in `b/b.go` after the field `Y` was added.
fn found_one(name: &str, files: &[File]) {
    found(name, files, "b/b.go", ADDED_Y, ONE, IN_TS);
}

/// No finding, of any kind, in either side order.
fn quiet(name: &str, files: &[File]) {
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_eq!(findings(name, files, side), [], "{name} ({side:?})");
    }
}

/// No finding of this check. For merges that another check may report.
fn not_ours(name: &str, files: &[File]) {
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let all = findings(name, files, side);
        let ours = |f: &Finding| f.kind == FindingKind::MissingField;
        assert!(!all.iter().any(ours), "{name} ({side:?}): {all:?}");
    }
}

// -------------------------------------------------------------- Reported

#[test]
fn the_beads_case_is_reported_once() {
    let files = [same("go.mod", "module t\n\ngo 1.21\n"), a(TS), stale()];
    found_one("bead", &files);
    assert_eq!(
        findings("bead", &files, MergeSide::Theirs)[0].message,
        "theirs added field `Y` to `T`, but ours added 1 `T` literal written for the old fields \
         that the merge kept (in a literal of `a.Ts`)"
    );
}

#[test]
fn every_kind_of_container_and_literal_is_followed() {
    for (ts, literal) in [
        ("type Ts []*T", "a.Ts{{1}}"),
        ("type Ts [1]T", "a.Ts{{1}}"),
        ("type Ts map[string]T", "a.Ts{\"k\": {1}}"),
        ("type Ts map[string]*T", "a.Ts{\"k\": {1}}"),
        (TS, "[]a.Ts{{{1}}}"),
        (TS, "a.Ts{0: {1}, 1: {X: 2}}"),
    ] {
        found_one(&format!("{ts}: {literal}"), &[a(ts), b(IMPORT, literal)]);
    }
}

#[test]
fn an_unexported_type_or_new_field_is_reported() {
    let new = "type T struct {\n\tX int\n\ty int\n}";
    let files = [change("a/a.go", "a", OLD, new, TS), stale()];
    let did = "added field `y` to `T`";
    found("new field", &files, "b/b.go", did, ONE, IN_TS);

    let [old, new] = [OLD, ADDED].map(|t| t.replace("type T ", "type t "));
    let files = [change("a/a.go", "a", &old, &new, "type Ts []t"), stale()];
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let all = findings("element type", &files, side);
        assert_eq!(all.len(), 1, "{all:?}");
        assert_eq!(all[0].kind, FindingKind::MissingField);
        assert_eq!(all[0].symbol, "t");
    }
}

#[test]
fn a_removed_field_is_reported() {
    let files = [change("a/a.go", "a", ADDED, OLD, TS), b(IMPORT, "a.Ts{{1, 2}}")];
    let did = "removed field `Y` of `T`";
    found("unkeyed", &files, "b/b.go", did, ONE, IN_TS);
}

#[test]
fn imports_are_resolved() {
    for import in [
        "import (\n\t\"fmt\"\n\n\t\"t/a\"\n)\n\nvar _ = fmt.Sprint",
        "import \"fmt\"\nimport \"t/a\"\n\nvar _ = fmt.Sprint",
        "import a \"t/a\"",
        "import `t/a`",
        "import \"example.com/t/a\"",
    ] {
        found_one(import, &[a(TS), b(import, "a.Ts{{1}}")]);
    }
    let in_m_ts = " (in a literal of `m.Ts`)";
    let files = [a(TS), b("import m \"t/a\"", "m.Ts{{1}}")];
    found("alias", &files, "b/b.go", ADDED_Y, ONE, in_m_ts);
    // The package is named by its clause, not by its directory.
    let m = change("a/a.go", "m", OLD, ADDED, TS);
    let files = [m.clone(), b(IMPORT, "m.Ts{{1}}")];
    found("package clause", &files, "b/b.go", ADDED_Y, ONE, in_m_ts);
    not_ours("directory name", &[m, stale()]);
    let nested = change("x/a/a.go", "a", OLD, ADDED, TS);
    found_one("x/a", &[nested, b("import \"t/x/a\"", "a.Ts{{1}}")]);
}

#[test]
fn the_external_test_package_is_another_package() {
    let user = format!("package a_test\n\n{IMPORT}\n\nvar V = a.Ts{{{{1}}}}\n");
    let files = [a(TS), file("a/a_test.go", "", "", &user)];
    found("a_test", &files, "a/a_test.go", ADDED_Y, ONE, IN_TS);
}

// ---------------------------------------------------- Silent: do not flag

#[test]
fn literals_that_still_compile_are_quiet() {
    for literal in ["a.Ts{{X: 1}}", "a.Ts{{}}", "a.Ts{}", "a.Ts{0: {X: 1}}"] {
        quiet(literal, &[a(TS), b(IMPORT, literal)]);
    }
}

#[test]
fn generic_types_and_aliases_are_quiet() {
    let [generic, generic_new] = [OLD, ADDED].map(|t| t.replace("T struct", "T[P any] struct"));
    let [alias, alias_new] = [OLD, ADDED].map(|t| t.replace("T struct", "T = struct"));
    for (name, old, new, ts, literal) in [
        ("generic Ts", OLD, ADDED, "type Ts[P any] []T", "a.Ts[int]{{1}}"),
        ("generic T", &generic, &generic_new, "type Ts []T[int]", "a.Ts{{1}}"),
        ("alias Ts", OLD, ADDED, "type Ts = []T", "a.Ts{{1}}"),
        ("alias T", &alias, &alias_new, TS, "a.Ts{{1}}"),
    ] {
        let t = change("a/a.go", "a", old, new, ts);
        quiet(name, &[t, b(IMPORT, literal)]);
    }
}

#[test]
fn build_constraints_are_quiet() {
    let files = [a(""), same("a/ts.go", "package a\n\ntype Ts []T\n"), stale()];
    found_one("no constraint", &files);
    for i in 0..files.len() {
        let mut tagged = files.clone();
        let f = &mut tagged[i];
        for text in [&mut f.base, &mut f.fields, &mut f.user] {
            text.insert_str(0, "//go:build linux\n\n");
        }
        quiet("go:build", &tagged);
        let mut named = files.clone();
        named[i].path = named[i].path.replace(".go", "_linux.go");
        quiet("_linux.go", &named);
    }
}

#[test]
fn an_import_path_to_two_directories_is_quiet() {
    // The other directory needs no types to make the path unclear.
    let other = |path| same(path, "package a\n\nfunc F() {}\n");
    let nested = change("x/a/a.go", "a", OLD, ADDED, TS);
    let user = b("import \"t/x/a\"", "a.Ts{{1}}");
    found_one("x/a", &[nested.clone(), user.clone()]);
    quiet("a and x/a", &[nested, other("a/o.go"), user]);
    quiet("vendor", &[a(TS), other("vendor/t/a/o.go"), stale()]);
    // It counts in whichever version it exists.
    let gone = file("vendor/t/a/o.go", "package a\n", "", "package a\n");
    quiet("removed", &[a(TS), gone, stale()]);
    // Another end of the path is no candidate.
    found_one("unrelated", &[a(TS), other("xa/o.go"), stale()]);
}

#[test]
fn an_unclear_import_is_quiet() {
    for (import, literal) in [
        ("import \"t/c\"", "a.Ts{{1}}"),
        ("import \"t/xa\"", "a.Ts{{1}}"),
        ("import a \"t/c\"", "a.Ts{{1}}"),
        ("import c \"t/a\"\n\nvar _ c.T", "a.Ts{{1}}"),
        ("import . \"t/a\"", "Ts{{1}}"),
        ("import . \"t/a\"", "a.Ts{{1}}"),
        ("import _ \"t/a\"", "a.Ts{{1}}"),
        // The directory alone may be a package of Go itself.
        ("import \"a\"", "a.Ts{{1}}"),
        ("", "a.Ts{{1}}"),
    ] {
        not_ours(import, &[a(TS), b(import, literal)]);
    }
    let root = change("a.go", "a", OLD, ADDED, TS);
    not_ours("root", &[root, b("import \"t\"", "a.Ts{{1}}")]);
}

#[test]
fn an_unclear_type_is_quiet() {
    not_ours("undeclared", &[a(""), stale()]);
    let twice = same("a/c.go", "package a\n\ntype Ts []T\n");
    not_ours("twice", &[a(TS), twice, stale()]);
    let local = same("a/c.go", "package a\n\nfunc f() {\n\ttype Ts []int\n}\n");
    not_ours("in a function", &[a(TS), local, stale()]);
    let ts = |body: &str| {
        let text = format!("package c\n\nimport \"t/a\"\n\ntype Ts {body}\n");
        same("c/c.go", &text)
    };
    let user = b("import \"t/c\"", "c.Ts{{1}}");
    quiet("element of another package", &[a(""), ts("[]a.T"), user]);
    let [ts, literal] = ["type ts []T", "a.ts{{1}}"];
    not_ours("unexported Ts", &[a(ts), b(IMPORT, literal)]);
}

#[test]
fn fields_the_literal_can_not_set_are_quiet() {
    // Neither literal compiled before the merge.
    let [old, new] = [OLD, ADDED].map(|t| t.replace("X int", "x int"));
    let t = change("a/a.go", "a", &old, &new, TS);
    quiet("unkeyed", &[t, stale()]);
    let new = "type T struct {\n\tY int\n}";
    let t = change("a/a.go", "a", &old, new, TS);
    not_ours("keyed", &[t, b(IMPORT, "a.Ts{{x: 1}}")]);
}

// ----------------------------------------- Silent: not made by the merge

#[test]
fn one_side_alone_is_quiet() {
    let idle = change("a/a.go", "a", OLD, OLD, TS);
    quiet("only the literal", &[idle, stale()]);
    let base = stale().base;
    quiet("only the field", &[a(TS), same("b/b.go", &base)]);
    let with = stale().user;
    let own = file("b/b.go", &base, &with, &base);
    quiet("the field's side breaks it", &[a(TS), own]);
    let fixed = b(IMPORT, "a.Ts{{1, 2}}").user;
    let fixes = file("b/b.go", &with, &fixed, &with);
    quiet("the field's side fixes it", &[a(TS), fixes]);
}

#[test]
fn code_already_broken_is_quiet() {
    let old = |literal: &str| {
        let base = format!("package b\n\n{IMPORT}\n\nvar X = {literal}\n\n{Z}\n");
        file("b/b.go", &base, &base, &format!("{base}\nvar W = a.Ts{{{{1}}}}\n"))
    };
    found_one("sound base", &[a(TS), old("a.Ts{{X: 1}}")]);
    quiet("in base", &[a(TS), old("a.Ts{{1, 2}}")]);
    quiet("written for the new fields", &[a(TS), b(IMPORT, "a.Ts{{1, 2}}")]);
}
