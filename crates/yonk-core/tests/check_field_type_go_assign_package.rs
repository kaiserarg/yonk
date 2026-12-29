//! A Go field one side changes to another basic type, after which the other
//! side assigns it a literal of the old type (`t.N = 1`), or uses it with one in
//! another package (bead yonk-1lp83.284).
use std::cell::Cell;
use std::path::Path;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that changes the
/// field and on the side that adds the use.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    shape: String,
    user: String,
}

/// Unchanged lines, so that both sides can edit one file.
const PAD: &str = "\nfunc pad() {\n\tprintln(1)\n\tprintln(2)\n}\n";

fn file(path: &'static str, base: &str, shape: &str, user: &str) -> File {
    File {
        path,
        base: base.to_string(),
        shape: shape.to_string(),
        user: user.to_string(),
    }
}

/// `a/a.go`, where one side replaces `old` with `new`.
fn change(old: &str, new: &str) -> File {
    let old = format!("package a\n\n{old}\n");
    file("a/a.go", &old, &format!("package a\n\n{new}\n"), &old)
}

/// The struct `T` with a field `N` of the type `ty`.
fn with(ty: &str) -> String {
    format!("type T struct {{\n\tN {ty}\n}}")
}

/// The field `N` of `T` changes from the type `old` to `new`.
fn retyped(old: &str, new: &str) -> File {
    change(&with(old), &with(new))
}

/// A new file of the side that adds the use: `package a` and `body`.
fn new(path: &'static str, body: &str) -> File {
    file(path, "", "", &format!("package a\n\n{body}\n"))
}

/// A file of `package a` that neither side changes.
fn same(path: &'static str, body: &str) -> File {
    let text = format!("package a\n\n{body}\n");
    file(path, &text, &text, &text)
}

/// Git's merged text, the same in both side orders.
fn merged(name: &str, f: &File) -> String {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(&f.base, ours, theirs, &Labels::default());
        assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
        m.text
    };
    let text = merge(&f.shape, &f.user);
    assert_eq!(text, merge(&f.user, &f.shape), "{name}");
    text
}

/// Git's merged texts, after checking that every version of a Go file parses.
fn merged_all(name: &str, files: &[File]) -> Vec<String> {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        let Some(lang) = Language::from_path(Path::new(f.path)) else {
            continue;
        };
        for src in [&f.base, &f.shape, &f.user, m] {
            let parsed = parse_entities(lang, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    merged
}

/// Every finding, of any kind, when `side` changes the field.
fn findings(files: &[File], merged: &[String], side: MergeSide) -> Vec<Finding> {
    check_merge(&versions(files, merged, side))
}

/// The files' versions, when `side` changes the field.
fn versions<'f>(files: &'f [File], merged: &'f [String], side: MergeSide) -> Vec<FileVersions<'f>> {
    files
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
        .collect()
}

/// The findings on these uses, a path and a text each, of a field `N` of `T`
/// that `side` changed from the first type to the second.
fn expected(side: MergeSide, (old, new): (&str, &str), uses: &[(&str, &str)]) -> Vec<Finding> {
    let (shape, user) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    uses.iter()
        .map(|(path, text)| Finding {
            path: Some(path.to_string()),
            kind: FindingKind::ArityMismatch,
            symbol: "N".to_string(),
            side: Some(side),
            message: format!(
                "{shape} changed the field `N` of `T` from `{old}` to `{new}`, \
                 but {user} adds `{text}`"
            ),
        })
        .collect()
}

/// Exactly these findings in both side orders. `yonk check` exits 2 for every
/// kind but `BothEdited`.
fn found(name: &str, files: &[File], types: (&str, &str), uses: &[(&str, &str)]) {
    let merged = merged_all(name, files);
    for side in SIDES {
        let want = expected(side, types, uses);
        assert_eq!(findings(files, &merged, side), want, "{name} ({side:?})");
    }
}

/// No finding, of any kind, in either side order.
fn quiet(name: &str, files: &[File]) {
    let merged = merged_all(name, files);
    for side in SIDES {
        assert_eq!(findings(files, &merged, side), [], "{name} ({side:?})");
    }
}

/// No finding of this check. For merges that another check may report.
fn not_ours(name: &str, files: &[File]) {
    let merged = merged_all(name, files);
    for side in SIDES {
        let all = findings(files, &merged, side);
        let ours = |f: &Finding| f.message.contains("changed the field");
        assert!(!all.iter().any(ours), "{name} ({side:?}): {all:?}");
    }
}

/// The repository's unchanged files, and how often they were asked for a
/// `go.mod`.
struct Repo(Vec<(&'static str, &'static str)>, Cell<usize>);

impl RepoFiles for Repo {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        if paths.iter().any(|p| p.ends_with("go.mod")) {
            self.1.set(self.1.get() + 1);
        }
        let text = |p: &String| self.0.iter().find(|(path, _)| path == p);
        paths
            .iter()
            .map(|p| text(p).map(|(_, text)| text.to_string()))
            .collect()
    }
}

/// These findings, in both side orders, with files that only the repository has.
fn found_in(name: &str, repo: &[(&'static str, &'static str)], files: &[File], uses: &[(&str, &str)]) {
    let merged = merged_all(name, files);
    for side in SIDES {
        let repo = Repo(repo.to_vec(), Cell::new(0));
        let all = check_merge_in(&versions(files, &merged, side), &repo);
        assert_eq!(all, expected(side, TO_TEXT, uses), "{name} ({side:?})");
        // One for the checks together, and one for this check at most.
        assert!(repo.1.get() <= 2, "{name}: {} reads", repo.1.get());
    }
}

const TO_TEXT: (&str, &str) = ("int", "string");
const MOD: &str = "module m\n\ngo 1.22\n";
const EQUALS: &str = "func F(t a.T) bool { return t.N == 1 }";
const IN_B: (&str, &str) = ("b/b.go", "t.N == 1");

fn to_text() -> File {
    retyped("int", "string")
}

/// A file with its text, which neither side changes.
fn kept(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

/// A new file of the side that adds the use, with its whole text.
fn added(path: &'static str, text: &str) -> File {
    file(path, "", "", text)
}

fn go_mod() -> File {
    kept("go.mod", MOD)
}

/// A new `b/b.go` that imports `m/a`.
fn importer(body: &str) -> File {
    added("b/b.go", &importing("m/a", body))
}

fn importing(path: &str, body: &str) -> String {
    format!("package b\n\nimport \"{path}\"\n\n{body}\n")
}

// ------------------------------------------------------------- The bead's

const MAIN: &str = "package main\n\nimport \"m/b\"\n\nfunc main() { b.Z() }\n";
const Z: &str = "package b\n\nfunc Z() int { return 0 }\n";

/// go-fieldtype-assign, word for word.
fn assign_case() -> Vec<File> {
    let shape = "package b\n\ntype T struct {\n\tN int\n}\n";
    let user = "package b\n\nfunc Z() int {\n\tt := T{}\n\tt.N = 1\n\treturn 0\n}\n";
    vec![
        file("b/h.go", shape, &shape.replace("int", "string"), shape),
        file("b/b.go", Z, Z, user),
        kept("main.go", MAIN),
    ]
}

/// go-fieldtype-otherpkg, word for word.
fn other_package_case() -> Vec<File> {
    let shape = "package a\n\ntype T struct {\n\tN int\n}\n";
    let user = "package b\n\nimport \"m/a\"\n\nfunc F(t a.T) bool { return t.N == 1 }\n\n\
                func Z() int { return 0 }\n";
    vec![
        file("a/h.go", shape, &shape.replace("int", "string"), shape),
        file("b/b.go", Z, Z, user),
        kept("main.go", MAIN),
    ]
}

#[test]
fn the_beads_cases_are_reported_once() {
    for (name, files, text) in [
        ("go-fieldtype-assign", assign_case(), "t.N = 1"),
        ("go-fieldtype-otherpkg", other_package_case(), "t.N == 1"),
    ] {
        let uses = [("b/b.go", text)];
        let mut all = files.clone();
        all.push(go_mod());
        found(name, &all, TO_TEXT, &uses);
        // As `yonk check` runs it: the merge changed neither of these.
        let changed = &files[..2];
        found_in(name, &[("go.mod", MOD), ("main.go", MAIN)], changed, &uses);
    }
}

// ------------------------------------------------------------ Assignments

#[test]
fn an_assigned_literal_is_reported() {
    for (old, new_type, text) in [
        ("int", "string", "t.N = 1"),
        ("int", "bool", "t.N = 1"),
        ("string", "int", "t.N = \"x\""),
        ("bool", "string", "t.N = true"),
        ("float64", "string", "t.N = 1.5"),
        ("int", "string", "(t.N) = (1)"),
    ] {
        let files = [retyped(old, new_type), new("a/b.go", &format!("func use(t T) {{ {text} }}"))];
        found(text, &files, (old, new_type), &[("a/b.go", text)]);
    }
    for body in [
        "func use(t *T) { t.N = 1 }",
        "func (t *T) Use() { t.N = 1 }",
        "func use() {\n\tvar t T\n\tt.N = 1\n}",
        "func use() {\n\tt := T{}\n\tt.N = 1\n}",
        "func use() {\n\tt := &T{}\n\tt.N = 1\n}",
        "func use() {\n\tt := new(T)\n\tt.N = 1\n}",
        "func use(t T) {\n\tif t.N = 1; true {\n\t}\n}",
    ] {
        found(body, &[to_text(), new("a/b.go", body)], TO_TEXT, &[("a/b.go", "t.N = 1")]);
    }
}

#[test]
fn any_other_assignment_is_quiet() {
    for text in [
        "t.N += 1",
        "t.N, x = 1, 2",
        "x, t.N = 1, 2",
        "t.N = -1",
        "t.N = x",
        "t.N = \"x\"",
        "x = 1",
        "t.p().N = 1",
        "t.M = 1",
    ] {
        let body = format!("func use(t T, x int) {{ {text} }}");
        not_ours(text, &[to_text(), new("a/b.go", &body)]);
    }
}

// ---------------------------------------------------------- Other packages

#[test]
fn a_use_through_an_import_is_reported() {
    for text in ["t.N == 1", "1 + t.N", "t.N = 1", "(t.N) = (1)"] {
        let stmt = if text.contains(" = ") { text.to_string() } else { format!("_ = {text}") };
        for declared in [
            "func F(t a.T) { USE }",
            "func F(t *a.T) { USE }",
            "func F() (t a.T) {\n\tUSE\n\treturn\n}",
            "func F() {\n\tvar t a.T\n\tUSE\n}",
            "func F() {\n\tvar t *a.T\n\tUSE\n}",
            "func F() {\n\tt := a.T{}\n\tUSE\n}",
            "func F() {\n\tt := &a.T{}\n\tUSE\n}",
            "func F() {\n\tt := new(a.T)\n\tUSE\n}",
        ] {
            let body = declared.replace("USE", &stmt);
            let files = [go_mod(), to_text(), importer(&body)];
            found(&body, &files, TO_TEXT, &[("b/b.go", text)]);
        }
    }
}

#[test]
fn every_way_to_import_is_reported() {
    let alias = "package b\n\nimport x \"m/a\"\n\nfunc F(t x.T) bool { return t.N == 1 }\n";
    found("alias", &[go_mod(), to_text(), added("b/b.go", alias)], TO_TEXT, &[IN_B]);
    let raw = importing("m/a", EQUALS).replace("\"m/a\"", "(\n\t`m/a`\n)");
    found("raw path", &[go_mod(), to_text(), added("b/b.go", &raw)], TO_TEXT, &[IN_B]);
    // The package's name is not its directory's.
    let named = |path| {
        let f = to_text();
        let rename = |s: &String| s.replace("package a", "package other");
        file(path, &rename(&f.base), &rename(&f.shape), &rename(&f.user))
    };
    let body = EQUALS.replace("a.T", "other.T");
    found("name", &[go_mod(), named("a/a.go"), importer(&body)], TO_TEXT, &[IN_B]);
    let user = added("b/b.go", &importing("m", &body));
    found("module root", &[go_mod(), named("a.go"), user], TO_TEXT, &[IN_B]);
    // The external tests of the package itself.
    let test = importing("m/a", EQUALS).replace("package b", "package a_test");
    let files = [go_mod(), to_text(), added("a/x_test.go", &test)];
    found("external test", &files, TO_TEXT, &[("a/x_test.go", "t.N == 1")]);
}

#[test]
fn each_importing_file_is_reported_once() {
    let own = new("a/b.go", "func use(t T) { t.N = 1 }");
    let twice = importer(&format!("{EQUALS}\n\n{}", EQUALS.replace("F(", "G(")));
    let c = importing("m/a", EQUALS).replace("package b", "package c");
    let files = [go_mod(), to_text(), own, twice, added("c/c.go", &c)];
    let uses = [("a/b.go", "t.N = 1"), IN_B, ("c/c.go", "t.N == 1")];
    found("three files", &files, TO_TEXT, &uses);
}

#[test]
fn a_nested_modules_own_path_counts() {
    let shape = File { path: "x/a/a.go", ..to_text() };
    let user = |import| added("x/b/b.go", &importing(import, EQUALS));
    let mods = [("go.mod", MOD), ("x/go.mod", "module m/y\n")];
    let uses = [("x/b/b.go", "t.N == 1")];
    found_in("nested", &mods, &[shape.clone(), user("m/y/a")], &uses);
    found_in("not its path", &mods, &[shape.clone(), user("m/x/a")], &[]);
    // The package is in the nested module, and the use in the outer one.
    let outer = added("b/b.go", &importing("m/y/a", EQUALS));
    found_in("two modules", &mods, &[shape, outer], &[]);
    let broken = [("go.mod", MOD), ("b/go.mod", "go 1.22\n")];
    found_in("no module line", &broken, &[to_text(), importer(EQUALS)], &[]);
}

// ------------------------------------------------------------ Do not flag

#[test]
fn a_change_between_number_types_is_quiet() {
    for ty in ["int64", "float64"] {
        let own = new("a/b.go", "func use(t T) { t.N = 1 }");
        quiet(ty, &[go_mod(), retyped("int", ty), own, importer(EQUALS)]);
    }
}

#[test]
fn an_unclear_import_is_quiet() {
    let dot = "package b\n\nimport . \"m/a\"\n\nfunc F(t T) bool {\n\tt.N = 1\n\treturn t.N == 1\n}\n";
    not_ours("dot import", &[go_mod(), to_text(), added("b/b.go", dot)]);
    // `m/a` could be either directory.
    let second = File { path: "x/a/a.go", ..to_text() };
    not_ours("no go.mod", &[to_text(), second.clone(), importer(EQUALS)]);
    not_ours("no go.mod, one directory", &[to_text(), importer(EQUALS)]);
    let two = [go_mod(), kept("x/go.mod", "module n\n")];
    not_ours("two changed go.mod", &[&two[..], &[to_text(), importer(EQUALS)]].concat());
    for path in ["m/x/a", "x/a", "a", "m/a/v2", "n/a"] {
        let user = added("b/b.go", &importing(path, EQUALS));
        not_ours(path, &[go_mod(), to_text(), user]);
    }
    // Only the exact directory's.
    let unchanged = kept("a/a.go", &to_text().base);
    not_ours("another directory", &[go_mod(), unchanged, second, importer(EQUALS)]);
}

#[test]
fn a_variable_that_is_bound_again_is_quiet() {
    let d = "type D struct{ N int }\n\nfunc get() D { return D{} }";
    for body in [
        "func F(t Q) {\n\t{\n\t\tt := get()\n\t\tUSE\n\t}\n}",
        "func F(t Q) {\n\tfor _, t := range []*D{} {\n\t\tUSE\n\t}\n}",
        "func F(t Q) { _ = func(t *D) { USE } }",
        "func F(t Q) {\n\tif t := get(); true {\n\t\tUSE\n\t}\n}",
    ] {
        for text in ["t.N = 1", "_ = t.N == 1"] {
            let body = format!("{d}\n\n{}", body.replace("USE", text));
            not_ours(&body, &[to_text(), new("a/b.go", &body.replace('Q', "T"))]);
            let files = [go_mod(), to_text(), importer(&body.replace('Q', "a.T"))];
            not_ours(&body, &files);
        }
    }
}

#[test]
fn a_generic_struct_and_an_embedded_field_are_quiet() {
    for (name, before, after, ty) in [
        ("generic", "type T[X any] struct{ N int }", "type T[X any] struct{ N string }", "T[int]"),
        (
            "embedded struct",
            "type T struct{ E }\n\ntype E struct{ N int }",
            "type T struct{ E }\n\ntype E struct{ N string }",
            "T",
        ),
        (
            "embedded type",
            "type T struct{ N }\n\ntype N int",
            "type T struct{ N }\n\ntype N string",
            "T",
        ),
    ] {
        let own = new("a/b.go", &format!("func use(t {ty}) {{ t.N = 1 }}"));
        not_ours(name, &[change(before, after), own]);
        let user = importer(&EQUALS.replace("a.T", &format!("a.{ty}")));
        not_ours(name, &[go_mod(), change(before, after), user]);
    }
}

#[test]
fn a_file_or_package_that_builds_leave_out_is_quiet() {
    let text = importing("m/a", EQUALS);
    for (path, text) in [
        ("vendor/x/b.go", text.clone()),
        ("b/testdata/b.go", text.clone()),
        ("b/b_linux.go", text.clone()),
        ("b/b.go", format!("//go:build linux\n\n{text}")),
        ("b/b.go", text.replace("import", "import \"C\"\nimport")),
        ("b/b.go", text.replace("import \"m/a\"", "import (\n\t\"C\"\n\t\"m/a\"\n)")),
    ] {
        not_ours(&text, &[go_mod(), to_text(), added(path, &text)]);
    }
    let shape = |path, package: &str| {
        let f = to_text();
        let rename = |s: &String| s.replace("package a", package);
        file(path, &rename(&f.base), &rename(&f.shape), &rename(&f.user))
    };
    let main = importer(&EQUALS.replace("a.T", "main.T"));
    not_ours("package main", &[go_mod(), shape("a/a.go", "package main"), main]);
    for package in ["package a", "package a_test"] {
        let files = [go_mod(), shape("a/a_test.go", package), importer(EQUALS)];
        not_ours(package, &files);
    }
    let vendored = File { path: "vendor/a/a.go", ..to_text() };
    let user = added("b/b.go", &importing("m/vendor/a", EQUALS));
    not_ours("vendored struct", &[go_mod(), vendored, user]);
}

#[test]
fn an_importer_that_cannot_be_read_hides_only_the_imports() {
    let own = new("a/b.go", "func use(t T) { t.N = 1 }");
    let c = importing("m/a", EQUALS).replace("package b", "package c");
    let files = [go_mod(), to_text(), own, importer(EQUALS), added("c/c.go", &c)];
    let mut merged = merged_all("unparsable", &files);
    merged[4].push_str("func (\n");
    for side in SIDES {
        let want = expected(side, TO_TEXT, &[("a/b.go", "t.N = 1")]);
        assert_eq!(findings(&files, &merged, side), want, "{side:?}");
    }
    // Text of an unknown kind that may be such a file.
    let template = kept("c/c.go.tmpl", &c.replace("package c", "package {{.Name}}"));
    let files = [&files[..4], &[template]].concat();
    found("template", &files, TO_TEXT, &[("a/b.go", "t.N = 1")]);
}

// --------------------------------------------------- Not the merge's doing

#[test]
fn a_break_the_merge_did_not_make_is_quiet() {
    let assign = "func use(t T) { t.N = 1 }";
    let own = || new("a/b.go", assign);
    let one_side = |f: File| file(f.path, "", &f.user, "");
    let both = File { user: to_text().shape, ..to_text() };
    let left = same("a/c.go", &assign.replace("use", "left"));
    let left_in_c = importing("m/a", EQUALS).replace("package b", "package c");
    let left_in_c = kept("c/c.go", &left_in_c);
    for (name, files) in [
        ("one side, assign", vec![to_text(), one_side(own())]),
        ("one side, import", vec![to_text(), one_side(importer(EQUALS))]),
        ("both changed it", vec![both, own(), importer(EQUALS)]),
        ("broken, own package", vec![to_text(), left, own(), importer(EQUALS)]),
        ("broken, importer", vec![to_text(), left_in_c, own(), importer(EQUALS)]),
    ] {
        quiet(name, &[&[go_mod()], files.as_slice()].concat());
    }
}

#[test]
fn a_use_that_base_has_is_quiet_until_another_is_added() {
    let base = format!("{}{PAD}", importing("m/a", EQUALS));
    let fixed = base.replace("== 1", "== \"1\"");
    let more = |body: &str| file("b/b.go", &base, &fixed, &format!("{base}\n{body}\n"));
    quiet("in base", &[go_mod(), to_text(), more("func more() {}")]);
    let again = more(&EQUALS.replace("F(", "G("));
    found("one more", &[go_mod(), to_text(), again], TO_TEXT, &[IN_B]);
    let own = format!("package a\n\nfunc use(t T) {{ t.N = 1 }}\n{PAD}");
    let edited = format!("{own}\nfunc more() {{}}\n");
    let own = file("a/b.go", &own, &own.replace("= 1", "= \"1\""), &edited);
    quiet("assigned in base", &[to_text(), own]);
}
