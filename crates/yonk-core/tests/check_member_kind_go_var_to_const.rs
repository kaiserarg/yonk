//! A Go package variable one side turns into a constant, and an assignment to
//! it that the other side adds, in the package or through an import (bead
//! yonk-1lp83.302).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that makes the
/// constant and on the side that adds the assignment.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    shape: String,
    user: String,
}

fn file(path: &'static str, base: &str, shape: &str, user: &str) -> File {
    File {
        path,
        base: base.to_string(),
        shape: shape.to_string(),
        user: user.to_string(),
    }
}

/// A file neither side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

const VAR: &str = "package a\n\nvar Max = 3\n";
const CONST: &str = "package a\n\nconst Max = 3\n";
const SET: &str = "func F() { a.Max = 4 }";
const IMPORT: &str = "import \"ex.com/m/a\"";

fn go_mod() -> File {
    same("go.mod", "module ex.com/m\n\ngo 1.22\n")
}

/// `a/a.go`, where the variable becomes a constant.
fn def() -> File {
    file("a/a.go", VAR, CONST, VAR)
}

/// `b/b.go`, which gains `import` and `body`, from line 5.
fn user(import: &str, body: &str) -> File {
    let base = "package b\n\nvar B = 0\n";
    let text = format!("package b\n\n{import}\n\n{body}\n");
    file("b/b.go", base, base, &text)
}

fn b(body: &str) -> File {
    user(IMPORT, body)
}

/// `a/b.go`, a new file of the package itself, with `body` from line 3.
fn inside(body: &str) -> File {
    file("a/b.go", "", "", &format!("package a\n\n{body}\n"))
}

/// Git's merged texts, the same in both side orders, after checking that every
/// version of a Go file parses.
fn merged_all(name: &str, files: &[File]) -> Vec<String> {
    let one = |f: &File| {
        let merge = |ours: &str, theirs: &str| {
            let m = merge_lines(&f.base, ours, theirs, &Labels::default());
            assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
            m.text
        };
        let text = merge(&f.shape, &f.user);
        assert_eq!(text, merge(&f.user, &f.shape), "{name}");
        if let Some(lang) = Language::from_path(Path::new(f.path)) {
            for src in [&f.base, &f.shape, &f.user, &text] {
                let parsed = parse_entities(lang, src);
                assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
            }
        }
        text
    };
    files.iter().map(one).collect()
}

/// Every finding, of any kind, when `side` makes the constant.
fn findings(files: &[File], merged: &[String], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(merged)
        .map(|(f, merged)| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.shape, &f.user),
                MergeSide::Theirs => (&f.user, &f.shape),
            };
            FileVersions {
                path: f.path,
                base: &f.base,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    check_merge(&versions)
}

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// Exactly one finding, in both side orders.
fn found(name: &str, files: &[File], path: &str, text: &str, line: usize) {
    let merged = merged_all(name, files);
    for side in SIDES {
        let (shape, user) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::ArityMismatch,
            symbol: "Max".to_string(),
            side: Some(side),
            message: format!(
                "{shape} made the variable `Max` a constant, but {user} assigns to it: \
                 `{text}` (line {line})"
            ),
        };
        assert_eq!(findings(files, &merged, side), [want], "{name} ({side:?})");
    }
}

/// No finding, of any kind, in either side order.
fn quiet(name: &str, files: &[File]) {
    let merged = merged_all(name, files);
    for side in SIDES {
        assert_eq!(findings(files, &merged, side), [], "{name} ({side:?})");
    }
}

fn tagged(f: &File) -> File {
    let one = |s: &String| match s.is_empty() {
        true => String::new(),
        false => format!("//go:build linux\n\n{s}"),
    };
    file(f.path, &one(&f.base), &one(&f.shape), &one(&f.user))
}

// -------------------------------------------------------------- Reported

#[test]
fn the_beads_case_is_reported() {
    let files = [go_mod(), def(), b(SET)];
    assert_eq!(
        files[2].user,
        "package b\n\nimport \"ex.com/m/a\"\n\nfunc F() { a.Max = 4 }\n"
    );
    found("bead", &files, "b/b.go", "a.Max = 4", 5);
}

#[test]
fn every_assignment_is_reported() {
    for text in [
        "a.Max += 1",
        "a.Max <<= 1",
        "a.Max++",
        "a.Max--",
        "(a.Max) = 4",
        "a.Max, x = 1, 2",
        "x, a.Max = 1, 2",
        "a.Max = a.Max + 1",
    ] {
        let body = format!("func F(x int) {{\n\t_ = x\n\t{text}\n}}");
        found(text, &[go_mod(), def(), b(&body)], "b/b.go", text, 7);
        let (own, text) = (body.replace("a.Max", "Max"), text.replace("a.Max", "Max"));
        found(&text, &[def(), inside(&own)], "a/b.go", &text, 5);
    }
    let aliased = user("import z \"ex.com/m/a\"", "func F() { z.Max = 4 }");
    found("alias", &[go_mod(), def(), aliased], "b/b.go", "z.Max = 4", 5);
}

#[test]
fn every_form_of_declaration_is_reported() {
    let grouped = |k: &str| format!("package a\n\n{k} (\n\tMin = 1\n\tMax = 3\n)\n");
    let documented = |k: &str| format!("package a\n\n// Max is the var limit.\n{k} Max = 3\n");
    let typed = |k: &str| format!("package a\n\n{k} Max int = 3\n");
    for form in [&grouped as &dyn Fn(&str) -> String, &documented, &typed] {
        let base = form("var");
        let def = file("a/a.go", &base, &form("const"), &base);
        found(&base, &[go_mod(), def, b(SET)], "b/b.go", "a.Max = 4", 5);
    }
    // A group with `iota` stays one entity, named after its first constant.
    let iota = "package a\n\nconst (\n\tMax = iota\n\tMore\n)\n";
    let def = file("a/a.go", VAR, iota, VAR);
    found("iota", &[go_mod(), def, b(SET)], "b/b.go", "a.Max = 4", 5);
    // From one group into another that stays.
    let two = |vars: &str, consts: &str| {
        format!("package a\n\nvar (\n\tx = 1\n{vars})\n\nconst (\n\ty = 1\n{consts})\n")
    };
    let (base, moved) = (two("\tMax = 3\n", ""), two("", "\tMax = 3\n"));
    let def = file("a/a.go", &base, &moved, &base);
    found("moved", &[go_mod(), def, b(SET)], "b/b.go", "a.Max = 4", 5);
    // The second of two groups.
    let second = |k: &str| format!("package a\n\nvar (\n\tx = 1\n)\n\n{k} (\n\tMax = 3\n)\n");
    let base = second("var");
    let def = file("a/a.go", &base, &second("const"), &base);
    found("second", &[go_mod(), def, b(SET)], "b/b.go", "a.Max = 4", 5);
}

#[test]
fn the_line_is_that_of_the_merge() {
    let base = "package a\n\nvar Max = 3\n\nfunc pad() {\n\tone()\n}\n";
    let shape = base.replace("var Max = 3", "// Max is fixed.\n//\n// Really.\nconst Max = 3");
    let text = format!("{base}\nfunc set() {{ Max = 4 }}\n");
    let one = file("a/a.go", base, &shape, &text);
    found("one file", &[one], "a/a.go", "Max = 4", 12);
}

// ----------------------------------------------------------------- Quiet

#[test]
fn a_read_is_quiet() {
    for text in [
        "_ = a.Max",
        "_ = a.Max + 1",
        "x = a.Max",
        "x += a.Max",
        "f(a.Max)",
        "y := a.Max; _ = y",
        "all[a.Max] = 1",
        "all[a.Max]++",
        "if a.Max == x { x++ }",
    ] {
        let body = format!("func f(int) {{}}\n\nfunc F(x int, all []int) {{ {text} }}");
        quiet(text, &[go_mod(), def(), b(&body)]);
        quiet(text, &[def(), inside(&body.replace("a.Max", "Max"))]);
    }
}

#[test]
fn another_max_is_quiet() {
    for body in [
        "func F() {\n\tMax := 4\n\t_ = Max\n}",
        "func F() {\n\tMax := 4\n\tMax = 5\n\t_ = Max\n}",
        "func F() {\n\tvar Max int\n\tMax++\n}",
        "func F(Max int) { Max = 4 }",
        "func F() (Max int) {\n\tMax = 4\n\treturn\n}",
        "func F() {\n\tfor Max := 0; Max < 3; Max++ {\n\t}\n}",
        "func F() { _ = func(Max int) { Max += 1 } }",
        "func F() {\n\tif Max := 1; Max > 0 {\n\t\tMax = 4\n\t}\n}",
        "func F(all []int) {\n\tfor _, Max := range all {\n\t\tMax++\n\t}\n}",
        "func F(c chan int) {\n\tselect {\n\tcase Max := <-c:\n\t\tMax = 4\n\t}\n}",
        "func F(v any) {\n\tswitch Max := v.(type) {\n\tcase int:\n\t\tMax = 4\n\t}\n}",
        "type S struct{ Max int }\n\nfunc F(s *S) { s.Max = 4 }",
        "type S struct{ Max int }\n\nfunc (s *S) F() { s.Max++ }",
        "type S struct{ Max int }\n\nvar s = S{Max: 4}",
    ] {
        quiet(body, &[go_mod(), def(), inside(body)]);
        let beside = format!("var _ = a.Max\n\n{body}");
        quiet(&beside, &[go_mod(), def(), b(&beside)]);
    }
    let s = "type S struct{ Max int }\n\nvar _ = a.Max\n\n";
    for body in [
        "func F(a *S) { a.Max = 4 }",
        "func F() {\n\ta := &S{}\n\ta.Max = 4\n}",
        "func F(all []*S) {\n\tfor _, a := range all {\n\t\ta.Max++\n\t}\n}",
    ] {
        quiet(body, &[go_mod(), def(), b(&format!("{s}{body}"))]);
    }
}

#[test]
fn a_build_constraint_is_quiet() {
    let own = || inside("func F() { Max = 4 }");
    for using in [b(SET), own()] {
        quiet("tagged", &[go_mod(), tagged(&def()), using.clone()]);
        let linux = File {
            path: "a/a_linux.go",
            ..def()
        };
        quiet("for linux", &[go_mod(), linux, using.clone()]);
        // Not an entity of its own: `Max` is the second name.
        let again = same("a/c.go", "package a\n\nvar C, Max = 1, 2\n");
        for sibling in [
            tagged(&again),
            File {
                path: "a/c_linux.go",
                ..again
            },
        ] {
            quiet("again", &[go_mod(), def(), sibling, using.clone()]);
        }
        quiet("tagged use", &[go_mod(), def(), tagged(&using)]);
    }
    let again = tagged(&same("a/c.go", VAR));
    quiet("again", &[go_mod(), def(), again, b(SET)]);
    let tagged_sibling = tagged(&same("a/c.go", "package a\n"));
    quiet("sibling", &[go_mod(), def(), tagged_sibling, b(SET)]);
    for path in ["b/b_linux.go", "a/b_linux.go"] {
        let using = if path.starts_with('a') { own() } else { b(SET) };
        quiet(path, &[go_mod(), def(), File { path, ..using }]);
    }
}

#[test]
fn a_break_the_merge_did_not_make_is_quiet() {
    for (left, using) in [
        (same("a/c.go", "package a\n\nfunc G() { Max = 5 }\n"), b(SET)),
        (
            same("a/c.go", "package a\n\nfunc G() { Max = 5 }\n"),
            inside("func F() { Max = 4 }"),
        ),
        (
            same(
                "c/c.go",
                "package c\n\nimport \"ex.com/m/a\"\n\nfunc G() { a.Max = 5 }\n",
            ),
            b(SET),
        ),
    ] {
        quiet("left", &[go_mod(), def(), left, using]);
    }
    let using = b(SET);
    let did_both = file("b/b.go", &using.base, &using.user, &using.base);
    quiet("one side did both", &[go_mod(), def(), did_both]);
    let both = file("a/a.go", VAR, CONST, CONST);
    quiet("both made it constant", &[go_mod(), both, using.clone()]);
    quiet("always constant", &[go_mod(), same("a/a.go", CONST), using]);
}

#[test]
fn anything_else_is_quiet() {
    let edited = file("a/a.go", VAR, &VAR.replace('3', "5"), VAR);
    quiet("a new value", &[go_mod(), edited, b(SET)]);
    let back = file("a/a.go", CONST, VAR, CONST);
    quiet("constant to variable", &[go_mod(), back, b("var _ = a.Max")]);
    quiet("no go.mod", &[def(), b(SET)]);
    let dot = user("import . \"ex.com/m/a\"", "func F() { Max = 4 }");
    quiet("dot import", &[go_mod(), def(), dot]);
    let other = user("import \"ex.com/x/a\"", SET);
    quiet("another package", &[go_mod(), def(), other]);
    let cgo = user("import \"C\"\nimport \"ex.com/m/a\"", SET);
    quiet("cgo", &[go_mod(), def(), cgo]);
}

/// What the module's documentation says is missed. These do not compile.
#[test]
fn documented_misses_are_quiet() {
    for body in [
        "func F() { _ = &a.Max }",
        "func F(all []int) {\n\tfor a.Max = range all {\n\t}\n}",
        "func F(c chan int) {\n\tselect {\n\tcase a.Max = <-c:\n\t}\n}",
    ] {
        quiet(body, &[go_mod(), def(), b(body)]);
    }
    let base = "package a\n\nvar A, Max = 1, 2\n";
    let second = file("a/a.go", base, &base.replace("var", "const"), base);
    quiet("second name", &[go_mod(), second, b(SET)]);
}
