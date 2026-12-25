//! `Ts{{1, 2}}` in Go, after `type Ts []T`, written for the old fields of the
//! struct `T` while the other side changes them (bead yonk-1lp83.126).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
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

const OLD: &str = "type T struct {\n\tA int\n\tB int\n}";
const ADDED: &str = "type T struct {\n\tA int\n\tB int\n\tC int\n}";
const REMOVED: &str = "type T struct {\n\tA int\n}";
const TS: &str = "type Ts []T";
const STALE: &str = "var X = Ts{{1, 2}}";

/// A file of `package m` with these bodies; an empty body has no text but the
/// `package` clause.
fn file(path: &str, base: &str, fields: &str, user: &str) -> File {
    let text = |body: &str| match body {
        "" => "package m\n".to_string(),
        _ => format!("package m\n\n{body}\n"),
    };
    File {
        path: path.to_string(),
        base: text(base),
        fields: text(fields),
        user: text(user),
    }
}

/// A file that neither side changes.
fn same(path: &str, body: &str) -> File {
    file(path, body, body, body)
}

/// A file where the side with the literal adds `body`.
fn adds(path: &str, body: &str) -> File {
    file(path, "", "", body)
}

/// `a.go`: the struct, which one side changes from `old` to `new`, and `rest`.
fn change(old: &str, new: &str, rest: &str) -> File {
    let old = format!("{old}\n\n{rest}");
    file("a.go", &old, &format!("{new}\n\n{rest}"), &old)
}

/// `f` with every version's text changed by `edit`.
fn edit(f: File, edit: impl Fn(&str) -> String) -> File {
    File {
        base: edit(&f.base),
        fields: edit(&f.fields),
        user: edit(&f.user),
        ..f
    }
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

const ADDED_C: &str = "added field `C` to `T`";
const ONE: &str = "1 `T` literal";
const IN_TS: &str = " (in a literal of `Ts`)";

/// `found` for one stale literal in `b.go` after the field `C` was added.
fn found_one(name: &str, files: &[File]) {
    found(name, files, "b.go", ADDED_C, ONE, IN_TS);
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
    let go_mod = "module m\n\ngo 1.21\n".to_string();
    let go_mod = File {
        path: "go.mod".to_string(),
        base: go_mod.clone(),
        fields: go_mod.clone(),
        user: go_mod,
    };
    let files = [go_mod, change(OLD, ADDED, TS), adds("b.go", STALE)];
    found_one("bead", &files);
    assert_eq!(
        findings("bead", &files, MergeSide::Ours)[0].message,
        "ours added field `C` to `T`, but theirs added 1 `T` literal written for the old fields \
         that the merge kept (in a literal of `Ts`)"
    );
}

#[test]
fn every_kind_of_container_and_literal_is_followed() {
    for (ts, literal) in [
        ("type Ts []*T", "Ts{{1, 2}}"),
        ("type Ts [2]T", "Ts{{1, 2}}"),
        ("type Ts map[string]T", "Ts{\"a\": {1, 2}}"),
        ("type Ts map[string]*T", "Ts{\"a\": {1, 2}}"),
        ("type Ts [](T)", "Ts{{1, 2}}"),
        ("type Ts ([]T)", "Ts{{1, 2}}"),
        ("type (\n\tN  int\n\tTs []T\n)", "Ts{{1, 2}}"),
        (TS, "&Ts{{1, 2}}"),
        (TS, "[]Ts{{{1, 2}}}"),
        (TS, "map[string]Ts{\"a\": {{1, 2}}}"),
        (TS, "Ts{0: {1, 2}}"),
        (TS, "Ts{ /* c */ {1, 2}, // d\n}"),
    ] {
        let literal = adds("b.go", &format!("var X = {literal}"));
        let name = format!("{ts}: {}", literal.user);
        found_one(&name, &[change(OLD, ADDED, ts), literal]);
    }
}

#[test]
fn the_container_may_be_in_any_file_of_the_package() {
    let t = change(OLD, ADDED, "");
    let lit = adds("b.go", STALE);
    found_one("own file", &[t.clone(), same("c.go", TS), lit]);
    // The side with the literal adds the type too.
    let both = adds("b.go", &format!("{TS}\n\n{STALE}"));
    found_one("new type", &[t, both]);
    let in_dir = |f: File| File {
        path: format!("x/y/{}", f.path),
        ..f
    };
    let files = [change(OLD, ADDED, TS), adds("b.go", STALE)].map(in_dir);
    found("directory", &files, "x/y/b.go", ADDED_C, ONE, IN_TS);
}

#[test]
fn a_removed_field_is_reported() {
    let did = "removed field `B` of `T`";
    let with = |literal| [change(OLD, REMOVED, TS), adds("b.go", literal)];
    found("unkeyed", &with(STALE), "b.go", did, ONE, IN_TS);
    // A key names the field, so the check of removed names reports it too.
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let mut all = findings("keyed", &with("var X = Ts{{B: 1}}"), side);
        all.retain(|f| f.kind == FindingKind::MissingField);
        assert_eq!(all.len(), 1, "{side:?}: {all:?}");
        assert_eq!(all[0].side, Some(side));
        assert!(all[0].message.contains(did), "{all:?}");
        assert!(all[0].message.ends_with(IN_TS), "{all:?}");
    }
}

#[test]
fn literals_are_counted_once_and_named_by_their_containers() {
    let types = format!("{TS}\n\ntype M map[string]T");
    for (literal, added, suffix) in [
        // One literal is not in a container: the message names none.
        ("var X = Ts{{1, 2}, T{3, 4}}", "2 `T` literals", ""),
        ("var X = Ts{T{3, 4}}", ONE, ""),
        ("var X = Ts{{1, 2}, {3, 4}}", "2 `T` literals", IN_TS),
        (
            "var X = Ts{{1, 2}}\nvar Y = M{\"a\": {3, 4}}",
            "2 `T` literals",
            " (in a literal of `M`, `Ts`)",
        ),
        ("var X = Ts{{1, 2}, {A: 1}, {}}", ONE, IN_TS),
    ] {
        let files = [change(OLD, ADDED, &types), adds("b.go", literal)];
        found(literal, &files, "b.go", ADDED_C, added, suffix);
    }
}

// ---------------------------------------------------- Silent: do not flag

#[test]
fn literals_that_still_compile_are_quiet() {
    for literal in ["Ts{{A: 1}}", "Ts{{}}", "Ts{}", "Ts{0: {A: 1, B: 2}}"] {
        let lit = adds("b.go", &format!("var X = {literal}"));
        quiet(literal, &[change(OLD, ADDED, TS), lit]);
    }
}

#[test]
fn a_type_declared_twice_is_quiet() {
    for other in [
        "func f() {\n\ttype Ts []int\n\t_ = Ts{}\n}",
        "func f() {\n\ttype T struct{ A, B int }\n\t_ = T{}\n}",
        "func f() {\n\ttype Ts = []int\n\t_ = Ts{}\n}",
        "func f[Ts any](v Ts) {}",
        "func f[T any](v T) {}",
        "func f[K comparable, Ts any](k K, v Ts) {}",
        "type L[P any] struct{}\n\nfunc (l *L[Ts]) f(v Ts) {}",
        "type L[P any] struct{}\n\nfunc (l L[T]) f(v T) {}",
        // Not valid Go, unless a build constraint this check can't see helps.
        "type Ts []T",
        "type T struct {\n\tA int\n\tB int\n}",
    ] {
        let files = [
            change(OLD, ADDED, TS),
            adds("b.go", STALE),
            same("c.go", other),
        ];
        not_ours(other, &files);
    }
}

#[test]
fn other_kinds_of_types_are_quiet() {
    let generic = "type T[P any] struct {\n\tA int\n\tB int\n}";
    let generic_new = "type T[P any] struct {\n\tA int\n\tB int\n\tC int\n}";
    for (old, new, ts, literal) in [
        (OLD, ADDED, "type Ts[P any] []T", "Ts[int]{{1, 2}}"),
        (generic, generic_new, "type Ts []T[int]", "Ts{{1, 2}}"),
        (OLD, ADDED, "type Ts = []T", "Ts{{1, 2}}"),
        (OLD, ADDED, "type Ts [][]T", "Ts{{{1, 2}}}"),
        (OLD, ADDED, "type Us []T\n\ntype Ts []Us", "Ts{{{1, 2}}}"),
        (OLD, ADDED, "type Us []T\n\ntype Ts Us", "Ts{{1, 2}}"),
        (OLD, ADDED, "type Ts map[T]int", "Ts{{1, 2}: 3}"),
        (OLD, ADDED, "type Ts map[T][]int", "Ts{{}: {1, 2}}"),
        (OLD, ADDED, "type Ts []struct{ T, U int }", "Ts{{1, 2}}"),
        // Go elides one pointer only: this never compiled.
        (OLD, ADDED, "type Ts []**T", "Ts{{1, 2}}"),
    ] {
        let lit = adds("b.go", &format!("var X = {literal}"));
        quiet(ts, &[change(old, new, ts), lit]);
    }
}

#[test]
fn build_constraints_are_quiet() {
    let files = [
        change(OLD, ADDED, ""),
        same("c.go", TS),
        adds("b.go", STALE),
    ];
    found_one("no constraint", &files);
    for i in 0..files.len() {
        let mut tagged = files.clone();
        tagged[i] = edit(tagged[i].clone(), |s| format!("//go:build linux\n\n{s}"));
        quiet("go:build", &tagged);
        let mut named = files.clone();
        named[i].path = named[i].path.replace(".go", "_linux.go");
        quiet("_linux.go", &named);
    }
}

#[test]
fn types_of_another_package_are_quiet() {
    let t = change(OLD, ADDED, TS);
    let own = "type U struct{ A, B int }\n\ntype Ts []U\n\nvar X = Ts{{1, 2}}";
    // `Ts` in another directory, or in the test package of this one.
    quiet("directory", &[t.clone(), adds("n/b.go", own)]);
    let test = File {
        path: "b_test.go".to_string(),
        base: String::new(),
        fields: String::new(),
        user: format!("package m_test\n\n{own}\n"),
    };
    quiet("m_test", &[t.clone(), test]);
    // Declared here, but the literal's package has no such type in the merge.
    quiet("undeclared", &[t.clone(), adds("n/b.go", STALE)]);
    let import = "import m \"m/a\"\n\nvar X = m.Ts{{1, 2}}";
    let t = File {
        path: "a/a.go".to_string(),
        ..t
    };
    let in_m_ts = " (in a literal of `m.Ts`)";
    let files = [t, adds("n/b.go", import)];
    found("pkg.Ts", &files, "n/b.go", ADDED_C, ONE, in_m_ts);
}

// ----------------------------------------- Silent: not made by the merge

#[test]
fn one_side_alone_is_quiet() {
    let both = |old: &str, new: &str| file("b.go", old, new, old);
    let t = change(OLD, ADDED, TS);
    let idle = change(OLD, OLD, TS);
    quiet("only the literal", &[idle, adds("b.go", STALE)]);
    quiet("only the field", &[t.clone(), same("b.go", "")]);
    let fixed = "var X = Ts{{1, 2, 3}}";
    quiet("the field's side fixes it", &[t.clone(), both(STALE, fixed)]);
    quiet("the field's side breaks it", &[t, both("", STALE)]);
}

#[test]
fn code_already_broken_is_quiet() {
    let t = change(OLD, ADDED, TS);
    let old = |body: &str| {
        let with = format!("{body}\n\nfunc pad() {{}}");
        file("b.go", &with, &with, &format!("{with}\n\nvar Y = Ts{{{{3, 4}}}}"))
    };
    found_one("sound base", &[t.clone(), old("var X = Ts{{A: 1}}")]);
    quiet("in base", &[t.clone(), old("var X = Ts{{1, 2, 3}}")]);
    let for_new = adds("b.go", "var X = Ts{{1, 2, 3}}");
    quiet("written for the new fields", &[t.clone(), for_new]);
    // The side with the new field left a stale literal of its own.
    let own = file("c.go", "", "var W = Ts{{1, 2}}", "");
    quiet("own stale literal", &[t, own, adds("b.go", STALE)]);
}

#[test]
fn a_container_with_another_element_type_is_quiet() {
    let u = "type U struct {\n\tA int\n\tB int\n}";
    let ts = file(
        "c.go",
        &format!("{u}\n\n{TS}"),
        &format!("{u}\n\ntype Ts []U"),
        &format!("{u}\n\n{TS}"),
    );
    let files = [change(OLD, ADDED, ""), ts, adds("b.go", STALE)];
    quiet("changed by the field's side", &files);
}

#[test]
fn a_file_without_a_path_is_quiet() {
    let go = Language::from_path(Path::new("a.go")).unwrap();
    let text = |t: &str, x: &str| format!("package m\n\n{t}\n\n{TS}\n\n{x}\n");
    let (base, fields) = (text(OLD, ""), text(ADDED, ""));
    let (user, merged) = (text(OLD, STALE), text(ADDED, STALE));
    assert_eq!(check(go, &base, &fields, &user, &merged), []);
    assert_eq!(check(go, &base, &user, &fields, &merged), []);
}

#[test]
fn deep_nesting_does_not_overflow() {
    let n = 300;
    let literal = format!("var X = Ts{}1, 2{}", "{".repeat(n), "}".repeat(n));
    quiet("deep", &[change(OLD, ADDED, TS), adds("b.go", &literal)]);
}
