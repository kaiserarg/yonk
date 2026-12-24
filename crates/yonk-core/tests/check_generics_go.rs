//! A Go type one side makes generic, and a use without type arguments that the
//! other side adds (bead yonk-maii8).
use std::path::Path;
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that makes the type
/// generic and on the side that adds the use.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    generic: String,
    user: String,
}

const PLAIN: &str = "package a\n\ntype Set struct{ M map[string]bool }\n";
const GENERIC: &str = "package a\n\ntype Set[T comparable] struct{ M map[T]bool }\n";
const USE: &str = "package a\n\nfunc use(s Set) int { return len(s.M) }\n";
/// Unchanged lines, so that both sides can edit one file.
const PAD: &str = "\nfunc pad() {\n\tone()\n\ttwo()\n}\n";

fn file(path: &'static str, base: &str, generic: &str, user: &str) -> File {
    File {
        path,
        base: base.to_string(),
        generic: generic.to_string(),
        user: user.to_string(),
    }
}

/// `a/a.go`, where one side makes `Set` generic.
fn set() -> File {
    file("a/a.go", PLAIN, GENERIC, PLAIN)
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
    let text = merge(&f.generic, &f.user);
    assert_eq!(text, merge(&f.user, &f.generic), "{name}");
    text
}

/// Git's merged texts, after checking that every version of a Go file parses.
fn merged_all(name: &str, files: &[File]) -> Vec<String> {
    let merged: Vec<String> = files.iter().map(|f| merged(name, f)).collect();
    for (f, m) in files.iter().zip(&merged) {
        let Some(lang) = Language::from_path(Path::new(f.path)) else {
            continue;
        };
        for src in [&f.base, &f.generic, &f.user, m] {
            let parsed = parse_entities(lang, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
    }
    merged
}

/// Every finding, of any kind, when `side` makes the type generic.
fn findings(files: &[File], merged: &[String], side: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(merged)
        .map(|(f, merged)| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.generic, &f.user),
                MergeSide::Theirs => (&f.user, &f.generic),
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

fn finding(path: &str, name: &str, side: MergeSide) -> Finding {
    let (generic, user) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: Some(path.to_string()),
        kind: FindingKind::BrokenReference,
        symbol: name.to_string(),
        side: Some(side),
        message: format!(
            "{generic} made `{name}` generic, but {user} added a use of `{name}` with no type \
             arguments"
        ),
    }
}

/// Exactly one finding on `Set` in each of `paths`, in both side orders.
fn found(name: &str, files: &[File], paths: &[&str]) {
    let merged = merged_all(name, files);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let want: Vec<Finding> = paths.iter().map(|p| finding(p, "Set", side)).collect();
        assert_eq!(findings(files, &merged, side), want, "{name} ({side:?})");
    }
}

/// No finding, of any kind, in either side order.
fn quiet(name: &str, files: &[File]) {
    let merged = merged_all(name, files);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_eq!(findings(files, &merged, side), [], "{name} ({side:?})");
    }
}

#[test]
fn the_beads_case_is_reported_once() {
    let files = [set(), file("a/b.go", "", "", USE)];
    found("bead", &files, &["a/b.go"]);
    let all = findings(&files, &merged_all("bead", &files), MergeSide::Theirs);
    assert_eq!(
        all[0].message,
        "theirs made `Set` generic, but ours added a use of `Set` with no type arguments"
    );
}

#[test]
fn every_kind_of_type_use_is_reported() {
    for body in [
        "func use(s *Set) {}",
        "func use(s []Set) {}",
        "func use(s ...Set) {}",
        "func use() Set { panic(1) }",
        "func use(m map[string]Set) {}",
        "func use() { _ = Set{} }",
        "func use() { _ = &Set{M: nil} }",
        "func use() { _ = new(Set) }",
        "func use() { _ = make([]Set, 1) }",
        "func use(x any) { _ = x.(Set) }",
        "func use(x any) {\n\tswitch x.(type) {\n\tcase *Set:\n\t}\n}",
        "var use Set",
        "type Use struct{ Set }",
        "type Use struct {\n\tall Set\n}",
        "type Use = Set",
        "type Use Set",
        // Two uses in one file are one finding.
        "func use(a Set) {}\n\nfunc use2(a Set) {}",
        // A new method of the type is left out, another use is not.
        "func (s Set) Len() int { return 0 }\n\nfunc use(s Set) {}",
        // Calls of generic functions and other packages' types are no uses.
        "func use(s Set) { Map(s); _ = other.Set{} }",
    ] {
        let files = [set(), new("a/b.go", body)];
        found(body, &files, &["a/b.go"]);
    }
}

#[test]
fn every_way_to_make_a_type_generic_is_seen() {
    let body = |spec: &str| format!("package a\n\n{spec}\n");
    for (name, plain, generic) in [
        (
            "two parameters",
            "type Set struct{ n int }",
            "type Set[K comparable, V any] struct{ n int }",
        ),
        (
            "two names, one constraint",
            "type Set struct{ n int }",
            "type Set[K, V any] struct{ n int }",
        ),
        (
            "a list over several lines",
            "type Set struct {\n\tn int\n}",
            "type Set[\n\tK comparable,\n\tV any,\n] struct {\n\tn int\n}",
        ),
        (
            "a group",
            "type (\n\tOne int\n\tSet map[string]bool\n)",
            "type (\n\tOne int\n\tSet[T comparable] map[T]bool\n)",
        ),
        (
            "an interface",
            "type Set interface {\n\tLen() int\n}",
            "type Set[T any] interface {\n\tLen() int\n}",
        ),
        (
            "its own uses get arguments",
            "type Set struct {\n\tnext *Set\n}\n\nfunc (s *Set) Next() *Set { return s.next }",
            "type Set[T any] struct {\n\tnext *Set[T]\n}\n\n\
             func (s *Set[T]) Next() *Set[T] { return s.next }",
        ),
    ] {
        let set = file("a/a.go", &body(plain), &body(generic), &body(plain));
        found(name, &[set, new("a/b.go", "var use Set")], &["a/b.go"]);
    }
}

#[test]
fn uses_are_found_in_any_file_of_the_package() {
    let one_file = file(
        "a/a.go",
        &format!("{PLAIN}{PAD}"),
        &format!("{GENERIC}{PAD}"),
        &format!("{PLAIN}{PAD}\nfunc use(s Set) {{}}\n"),
    );
    found("one file", std::slice::from_ref(&one_file), &["a/a.go"]);
    let at_root = File {
        path: "a.go",
        ..one_file
    };
    found("no directory", &[at_root], &["a.go"]);
    let old = "package a\n\nfunc old() {}\n";
    let existing = file("a/b.go", old, old, &format!("{old}\nvar use Set\n"));
    found("existing file", &[set(), existing], &["a/b.go"]);
    // The use in base got its argument; the added one did not.
    let base = format!("package a\n\nvar old Set\n{PAD}");
    let more = file(
        "a/b.go",
        &base,
        &base.replace("old Set", "old Set[string]"),
        &format!("{base}\nvar use Set\n"),
    );
    found("one more use", &[set(), more], &["a/b.go"]);
    let two = [set(), new("a/b.go", "var b Set"), new("a/c.go", "var c Set")];
    found("two files", &two, &["a/b.go", "a/c.go"]);
    let test = [set(), new("a/a_test.go", "var use Set")];
    found("a test of the package", &test, &["a/a_test.go"]);
}

#[test]
fn a_use_in_the_types_own_code_is_quiet() {
    let base = format!("package a\n\ntype Set struct {{\n\tn int\n}}\n{PAD}");
    let generic = base.replace("Set struct", "Set[T any] struct");
    let user = base.replace("n int\n", "n int\n\tnext *Set\n");
    quiet("declaration", &[file("a/a.go", &base, &generic, &user)]);
    // Another check may report the receiver; this one says nothing.
    let files = [
        set(),
        new("a/b.go", "func (s *Set) Same(o Set) *Set { return s }"),
    ];
    let merged = merged_all("method", &files);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let all = findings(&files, &merged, side);
        assert!(
            all.iter()
                .all(|f| !f.message.contains("with no type arguments")),
            "{all:?}"
        );
    }
}

#[test]
fn a_use_with_type_arguments_is_quiet() {
    for body in [
        "func use(s Set[string]) {}",
        "func use(s *Set[string]) {}",
        "func use(Set[string]) {}",
        "func use(s ...Set[string]) {}",
        "func use() Set[string] { panic(1) }",
        "func use() (*Set[string], error) { panic(1) }",
        "func use() { _ = Set[string]{} }",
        "func use() { _ = &Set[string]{} }",
        "func use() { _ = []Set[string]{} }",
        "func use() { _ = []*Set[string]{} }",
        "func use() { _ = map[string]Set[string]{} }",
        "func use() { _ = new(Set[string]) }",
        "func use() { _ = make(chan Set[string]) }",
        "func use() { _ = make([]*Set[string], 1) }",
        "func use() { _ = Map[Set[string]](nil) }",
        "func use(x any) { _ = x.(Set[string]) }",
        "func use(x any) { _ = x.(*Set[string]) }",
        "func use(x any) { _ = (*Set[string])(nil) }",
        "func use(x any) {\n\tswitch x.(type) {\n\tcase *Set[string], Set[int]:\n\t}\n}",
        "var use func(Set[string]) *Set[int]",
        "var use Set[Set[string]]",
        "type Use struct{ Set[string] }",
        "type Use struct{ *Set[string] }",
        "type Use struct {\n\tSet[string]\n\tn int\n}",
        "type Use[T comparable] struct{ s *Set[T] }",
        "type Use interface{ Set[int] | *Set[string] }",
    ] {
        quiet(body, &[set(), new("a/b.go", body)]);
    }
}

#[test]
fn a_call_of_a_generic_function_is_quiet() {
    let plain = "package a\n\nfunc Set(xs []string) {}\n";
    let generic = "package a\n\nfunc Set[T any](xs []T) {}\n";
    let files = [
        file("a/a.go", plain, generic, plain),
        new("a/b.go", "func use() { Set([]string{}) }"),
    ];
    quiet("function", &files);
}

#[test]
fn an_alias_that_fixes_the_arguments_is_quiet() {
    let alias = file(
        "a/a.go",
        PLAIN,
        &format!("{GENERIC}\ntype StrSet = Set[string]\n"),
        PLAIN,
    );
    quiet(
        "alias of the generic type",
        &[alias, new("a/b.go", "var use Set[int]\n\nvar s StrSet")],
    );
    // The old name stays usable: the new generic type has another name.
    let kept = file(
        "a/a.go",
        PLAIN,
        "package a\n\ntype SetOf[T comparable] struct{ M map[T]bool }\n\n\
         type Set = SetOf[string]\n",
        PLAIN,
    );
    quiet("the old name", &[kept, new("a/b.go", "var use Set")]);
    let alias = "package a\n\ntype Set = map[string]bool\n";
    let generic = "package a\n\ntype Set[T comparable] = map[T]bool\n";
    quiet(
        "generic alias",
        &[
            file("a/a.go", alias, generic, alias),
            new("a/b.go", "var use Set"),
        ],
    );
}

#[test]
fn another_type_of_the_same_name_is_quiet() {
    let package = |path, name: &str, body: &str| {
        file(path, "", "", &format!("package {name}\n\n{body}\n"))
    };
    let own = "type Set struct{ n int }\n\nfunc use(s Set) {}";
    for (name, f) in [
        ("another directory", package("b/b.go", "b", own)),
        ("same package name", package("b/b.go", "a", own)),
        ("the test package", package("a/b_test.go", "a_test", own)),
        (
            "another package's type",
            new("a/b.go", "import \"x/other\"\n\nvar use other.Set"),
        ),
        (
            "local type",
            new("a/b.go", "func use() {\n\ttype Set int\n\tvar s Set\n\t_ = s\n}"),
        ),
        ("type parameter", new("a/b.go", "func use[Set any](s Set) {}")),
        (
            "type parameter of a type",
            new("a/b.go", "type Box[K, Set any] struct{ s Set }"),
        ),
        (
            "receiver's type parameter",
            new(
                "a/b.go",
                "type Box[T any] struct{ s T }\n\nfunc (b *Box[Set]) Get() Set { return b.s }",
            ),
        ),
        ("longer name", new("a/b.go", "type SetX int\n\nvar use SetX")),
        ("field", new("a/b.go", "type Use struct{ Set int }")),
        ("method", new("a/b.go", "type Use interface{ Set() int }")),
        ("comment", new("a/b.go", "// Set is a Set.\nvar use = \"Set\"")),
    ] {
        quiet(name, &[set(), f]);
    }
}

#[test]
fn a_break_the_merge_did_not_make_is_quiet() {
    let used = "package a\n\nvar use Set\n";
    let one_side = [file("a/a.go", PLAIN, GENERIC, PLAIN), file("a/b.go", "", used, "")];
    quiet("one side did both", &one_side);
    let both = file("a/a.go", PLAIN, GENERIC, GENERIC);
    quiet("both made it generic", &[both, new("a/b.go", "var use Set")]);
    let before = file("a/a.go", GENERIC, GENERIC, GENERIC);
    quiet("generic in base", &[before, new("a/b.go", "var use Set")]);
    let renamed = file(
        "a/a.go",
        GENERIC,
        &GENERIC.replace("T comparable", "K comparable").replace("[T]", "[K]"),
        GENERIC,
    );
    quiet("new parameter name", &[renamed, new("a/b.go", "var use Set")]);
    // The side that made it generic left a use behind.
    let left = same("a/c.go", "var old Set");
    quiet("already broken", &[set(), left, new("a/b.go", "var use Set")]);
    let own = file(
        "a/a.go",
        "package a\n\ntype Set struct{ next *Set }\n",
        "package a\n\ntype Set[T any] struct{ next *Set }\n",
        "package a\n\ntype Set struct{ next *Set }\n",
    );
    quiet("already broken inside", &[own, new("a/b.go", "var use Set")]);
    // The use is in base, and the other side only edits around it.
    let base = format!("package a\n\nvar old Set\n{PAD}");
    let edited = file(
        "a/b.go",
        &base,
        &base.replace("old Set", "old Set[string]"),
        &format!("{base}\nfunc more() {{}}\n"),
    );
    quiet("no use added", &[set(), edited]);
}

#[test]
fn anything_uncertain_is_quiet() {
    let tagged = |f: File| File {
        base: format!("//go:build linux\n\n{}", f.base),
        generic: format!("//go:build linux\n\n{}", f.generic),
        user: format!("//go:build linux\n\n{}", f.user),
        ..f
    };
    let use_file = || new("a/b.go", "var use Set");
    quiet("tagged type", &[tagged(set()), use_file()]);
    quiet("tagged use", &[set(), tagged(use_file())]);
    let linux = File {
        path: "a/a_linux.go",
        ..set()
    };
    quiet("type for one system", &[linux, use_file()]);
    quiet("use for one system", &[set(), new("a/b_linux.go", "var use Set")]);
    let twice = same("a/c.go", "type Set struct{ n int }");
    quiet("declared twice", &[set(), twice, use_file()]);
    for dir in ["a/testdata/a.go", "vendor/a/a.go", "_a/a.go", ".a/a.go"] {
        let base = format!("{PLAIN}{PAD}");
        let f = file(
            dir,
            &base,
            &format!("{GENERIC}{PAD}"),
            &format!("{base}\nvar use Set\n"),
        );
        quiet(dir, &[f]);
    }
    for ty in ["[4]int", "[N]int", "[]int", "[N * 2]int"] {
        let array = file(
            "a/a.go",
            PLAIN,
            &format!("package a\n\nconst N = 4\n\ntype Set {ty}\n"),
            PLAIN,
        );
        quiet(ty, &[array, use_file()]);
    }
    let template = file(
        "a/t.go.tmpl",
        "package a\n",
        "package a\n",
        "package a\n\ntype {{.Name}} int\n",
    );
    quiet("template of the package", &[set(), use_file(), template]);
}

#[test]
fn a_file_that_does_not_parse_is_quiet() {
    let files = [set(), file("a/b.go", "", "", USE)];
    let mut merged = merged_all("unparsable", &files);
    merged[1].push_str("func (\n");
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_eq!(findings(&files, &merged, side), [], "{side:?}");
    }
}

#[test]
fn a_file_without_a_path_is_quiet() {
    let base = format!("{PLAIN}{PAD}");
    let f = file(
        "a/a.go",
        &base,
        &format!("{GENERIC}{PAD}"),
        &format!("{base}\nvar use Set\n"),
    );
    let merged = merged("no path", &f);
    assert_eq!(
        check(Language::Go, &f.base, &f.generic, &f.user, &merged),
        []
    );
}
