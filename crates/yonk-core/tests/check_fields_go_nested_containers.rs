//! `Tss{{{1}}}` in Go, after `type Tss [][]T`, written for the old fields of
//! the struct `T` while the other side changes them (bead yonk-1lp83.288).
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

const OLD: &str = "type T struct {\n\tA int\n}";
const ADDED: &str = "type T struct {\n\tA int\n\tB int\n}";
const TSS: &str = "type Tss [][]T";
const STALE: &str = "var X = Tss{{{1}}}";

/// A file of `package b` with these bodies; an empty body has no text but the
/// `package` clause.
fn file(path: &str, base: &str, fields: &str, user: &str) -> File {
    let text = |body: &str| match body {
        "" => "package b\n".to_string(),
        _ => format!("package b\n\n{body}\n"),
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

/// `b/h.go`: the struct, which one side changes from `old` to `new`, and `rest`.
fn change(old: &str, new: &str, rest: &str) -> File {
    let old = format!("{old}\n\n{rest}");
    file("b/h.go", &old, &format!("{new}\n\n{rest}"), &old)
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

/// Exactly one finding of any kind, in both side orders, in `path`: field `B`
/// was added, and the other side added `added`. `yonk check` exits 2 for every
/// kind but `BothEdited`.
fn found(name: &str, files: &[File], path: &str, added: &str, suffix: &str) {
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
                "{x} added field `B` to `T`, but {y} added {added} written for the old fields \
                 that the merge kept{suffix}"
            ),
        };
        assert_eq!(findings(name, files, side), [want], "{name} ({side:?})");
    }
}

const ONE: &str = "1 `T` literal";
const IN_TSS: &str = " (in a literal of `Tss`)";

/// `found` for one stale literal in `b/b.go`.
fn found_one(name: &str, files: &[File]) {
    found(name, files, "b/b.go", ONE, IN_TSS);
}

/// No finding, of any kind, in either side order.
fn quiet(name: &str, files: &[File]) {
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_eq!(findings(name, files, side), [], "{name} ({side:?})");
    }
}

/// `quiet` for `var X = {literal}`, added next to the changed `T` and `types`.
fn quiet_literal(types: &str, literal: &str) {
    let lit = adds("b/b.go", &format!("var X = {literal}"));
    let name = format!("{types}: {literal}");
    quiet(&name, &[change(OLD, ADDED, types), lit]);
}

// -------------------------------------------------------------- Reported

#[test]
fn the_beads_case_is_reported_once() {
    let raw = |path: &str, base: &str, fields: &str, user: &str| File {
        path: path.to_string(),
        base: base.to_string(),
        fields: fields.to_string(),
        user: user.to_string(),
    };
    let go_mod = "module m\n\ngo 1.22\n";
    let main = "package main\n\nimport \"m/b\"\n\nfunc main() { b.Z() }\n";
    let h = "package b\n\ntype T struct {\n\tA int\n}\n\ntype M map[string]T\n\ntype Tss [][]T\n";
    let b = "package b\n\nfunc Z() int { return 0 }\n";
    let files = [
        raw("go.mod", go_mod, go_mod, go_mod),
        raw("b/h.go", h, &h.replace("\tA int\n", "\tA int\n\tB int\n"), h),
        raw(
            "b/b.go",
            b,
            b,
            "package b\n\nvar X = Tss{{{1}}}\n\nfunc Z() int { return len(X) }\n",
        ),
        raw("main.go", main, main, main),
    ];
    found_one("bead", &files);
    assert_eq!(
        findings("bead", &files, MergeSide::Ours)[0].message,
        "ours added field `B` to `T`, but theirs added 1 `T` literal written for the old fields \
         that the merge kept (in a literal of `Tss`)"
    );
}

#[test]
fn every_kind_of_nesting_and_literal_is_followed() {
    for (tss, literal) in [
        (TSS, "Tss{{{1}}}"),
        ("type Tss [2][]T", "Tss{{{1}}}"),
        ("type Tss [][]*T", "Tss{{{1}}}"),
        ("type Tss []([]T)", "Tss{{{1}}}"),
        ("type Tss [][][]T", "Tss{{{{1}}}}"),
        ("type Tss map[string][]T", "Tss{\"a\": {{1}}}"),
        ("type Tss []map[string]T", "Tss{{\"a\": {1}}}"),
        (TSS, "[]Tss{{{{1}}}}"),
        (TSS, "Tss{0: {{1}}}"),
        (TSS, "Tss{ /* c */ { /* d */ {1}}, // e\n}"),
    ] {
        let lit = adds("b/b.go", &format!("var X = {literal}"));
        let name = format!("{tss}: {literal}");
        found_one(&name, &[change(OLD, ADDED, tss), lit]);
    }
}

#[test]
fn a_literal_in_another_package_is_reported() {
    let user = "package c\n\nimport \"m/b\"\n\nvar X = b.Tss{{{1}}}\n".to_string();
    let lit = File {
        path: "c/c.go".to_string(),
        base: "package c\n".to_string(),
        fields: "package c\n".to_string(),
        user,
    };
    let files = [change(OLD, ADDED, TSS), lit];
    found("b.Tss", &files, "c/c.go", ONE, " (in a literal of `b.Tss`)");
}

#[test]
fn literals_are_counted_once() {
    for (literal, added, suffix) in [
        ("Tss{{{1}, {2}}, {{3}}}", "3 `T` literals", IN_TSS),
        // One literal is not in a literal of `Tss`: the message names none.
        ("Tss{[]T{{1}}, {{2}}}", "2 `T` literals", ""),
        ("Tss{{T{1}, {2}}}", "2 `T` literals", ""),
        ("Tss{{{1}, {A: 1}, {}}}", ONE, IN_TSS),
    ] {
        let lit = adds("b/b.go", &format!("var X = {literal}"));
        let files = [change(OLD, ADDED, TSS), lit];
        found(literal, &files, "b/b.go", added, suffix);
    }
}

// ---------------------------------------------------- Silent: do not flag

#[test]
fn literals_that_still_compile_are_quiet() {
    for literal in ["Tss{{{A: 1}}}", "Tss{{{}}}", "Tss{{}}", "Tss{}"] {
        quiet_literal(TSS, literal);
    }
}

#[test]
fn aliases_are_quiet() {
    quiet_literal("type Tss = [][]T", "Tss{{{1}}}");
    quiet_literal("type U = T\n\ntype Tss [][]U", "Tss{{{1}}}");
    let alias = |ty: &str| ty.replace("type T struct", "type T = struct");
    let t = change(&alias(OLD), &alias(ADDED), TSS);
    quiet("alias of a struct", &[t, adds("b/b.go", STALE)]);
}

#[test]
fn generic_types_are_quiet() {
    quiet_literal("type Tss[P any] [][]T", "Tss[int]{{{1}}}");
    let generic = |ty: &str| ty.replace("type T struct", "type T[P any] struct");
    let t = change(&generic(OLD), &generic(ADDED), "type Tss [][]T[int]");
    quiet("generic element", &[t, adds("b/b.go", STALE)]);
}

#[test]
fn an_element_type_of_another_package_is_quiet() {
    let in_c = |f: File| File {
        path: "c/c.go".to_string(),
        ..edit(f, |s| s.replace("package b", "package c"))
    };
    let tss = "import \"m/c\"\n\ntype Tss [][]c.T";
    let files = [
        in_c(change(OLD, ADDED, "")),
        same("b/h.go", tss),
        adds("b/b.go", STALE),
    ];
    quiet("c.T", &files);
}

#[test]
fn a_pointer_or_interface_in_between_is_quiet() {
    for (tss, literal) in [
        ("type Tss []*[]T", "Tss{{{1}}}"),
        ("type Tss []interface{}", "Tss{[]int{1}}"),
        ("type Tss []any", "Tss{[]int{1}}"),
        // These never compiled.
        ("type Tss []interface{}", "Tss{{{1}}}"),
        ("type Tss []any", "Tss{{{1}}}"),
        ("type Tss [][]**T", "Tss{{{1}}}"),
    ] {
        quiet_literal(tss, literal);
    }
}

#[test]
fn a_named_container_in_between_is_quiet() {
    quiet_literal("type Ts []T\n\ntype Tss []Ts", "Tss{{{1}}}");
}

#[test]
fn map_keys_are_quiet() {
    quiet_literal("type Tss []map[T]int", "Tss{{{1}: 2}}");
    quiet_literal("type Tss map[T][]int", "Tss{{1}: {2}}");
}

#[test]
fn a_type_declared_twice_is_quiet() {
    for other in [
        "func f() {\n\ttype Tss []int\n\t_ = Tss{}\n}",
        "func f() {\n\ttype T struct{ A int }\n\t_ = T{}\n}",
        "func f[Tss any](v Tss) {}",
        "func f[T any](v T) {}",
    ] {
        let files = [
            change(OLD, ADDED, TSS),
            adds("b/b.go", STALE),
            same("b/c.go", other),
        ];
        quiet(other, &files);
    }
}

#[test]
fn build_constraints_are_quiet() {
    let files = [
        change(OLD, ADDED, ""),
        same("b/c.go", TSS),
        adds("b/b.go", STALE),
    ];
    found_one("no constraint", &files);
    for i in 0..files.len() {
        let mut tagged = files.clone();
        tagged[i] = edit(tagged[i].clone(), |s| format!("//go:build linux\n\n{s}"));
        quiet(&format!("go:build in {}", files[i].path), &tagged);
    }
}

#[test]
fn a_container_whose_depth_changed_is_quiet() {
    let tss = file("b/c.go", TSS, "type Tss []T", TSS);
    let files = [change(OLD, ADDED, ""), tss, adds("b/b.go", STALE)];
    quiet("changed by the field's side", &files);
}

// ----------------------------------------- Silent: not made by the merge

#[test]
fn one_side_alone_is_quiet() {
    let both = |old: &str, new: &str| file("b/b.go", old, new, old);
    let t = change(OLD, ADDED, TSS);
    let idle = change(OLD, OLD, TSS);
    quiet("only the literal", &[idle, adds("b/b.go", STALE)]);
    quiet("only the field", &[t.clone(), same("b/b.go", "")]);
    let fixed = "var X = Tss{{{1, 2}}}";
    quiet("the field's side fixes it", &[t.clone(), both(STALE, fixed)]);
    quiet("the field's side breaks it", &[t, both("", STALE)]);
}

#[test]
fn code_already_broken_is_quiet() {
    let t = change(OLD, ADDED, TSS);
    let old = |body: &str| {
        let with = format!("{body}\n\nfunc pad() {{}}");
        let user = format!("{with}\n\nvar Y = Tss{{{{{{3}}}}}}");
        file("b/b.go", &with, &with, &user)
    };
    found_one("sound base", &[t.clone(), old("var X = Tss{{{A: 1}}}")]);
    quiet("in base", &[t.clone(), old("var X = Tss{{{1, 2}}}")]);
    let for_new = adds("b/b.go", "var X = Tss{{{1, 2}}}");
    quiet("written for the new fields", &[t, for_new]);
}

#[test]
fn a_literal_of_the_wrong_depth_is_quiet() {
    for literal in ["Tss{{1}}", "Tss{{{{1}}}}"] {
        quiet_literal(TSS, literal);
    }
    quiet_literal("type Tss []T", "Tss{{{1}}}");
}

#[test]
fn deep_nesting_does_not_overflow() {
    let n = 300;
    let literal = format!("Tss{}1{}", "{".repeat(n), "}".repeat(n));
    quiet_literal(TSS, &literal);
}
