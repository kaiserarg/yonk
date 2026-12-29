//! A Go struct that one side makes impossible to compare, with a new slice, map
//! or function field, and a comparison of it or a map with it as the key that
//! the other side adds (bead yonk-1lp83.333).
use std::path::Path;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that adds the field
/// and on the side that adds the use.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    shape: String,
    user: String,
}

const MOD: &str = "module m\n\ngo 1.21\n";
const K: &str = "type K struct{ N int }";
const EMPTY: &str = "package main\n\nfunc main() {}\n";

fn file(path: &'static str, base: &str, shape: &str, user: &str) -> File {
    File {
        path,
        base: base.to_string(),
        shape: shape.to_string(),
        user: user.to_string(),
    }
}

/// A file that neither side changes.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

fn go_mod() -> File {
    same("go.mod", MOD)
}

/// `a/a.go`, where one side replaces `old` with `new`.
fn change(old: &str, new: &str) -> File {
    let old = format!("package a\n\n{old}\n");
    file("a/a.go", &old, &format!("package a\n\n{new}\n"), &old)
}

/// The struct `K` gets the field.
fn adds(field: &str) -> File {
    change(K, &format!("type K struct {{\n\tN int\n\t{field}\n}}"))
}

fn slice() -> File {
    adds("T []string")
}

/// `a/b.go`, a new file of the side that adds the use.
fn inside(body: &str) -> File {
    file("a/b.go", "", "", &format!("package a\n\n{body}\n"))
}

/// `u.go`, to which the side that adds the use adds `body` and the import.
fn outside(body: &str) -> File {
    let user = format!("package main\n\nimport \"m/a\"\n\n{body}\n\nfunc main() {{}}\n");
    file("u.go", EMPTY, EMPTY, &user)
}

const INSIDE: &str = "func same(x, y K) bool { return x == y }";
const OUTSIDE: &str = "func same(x, y a.K) bool { return x == y }";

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

/// Every finding, of any kind, when `side` adds the field.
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

/// The findings that name these fields and uses, in files of these paths, when
/// `side` adds the field.
fn expected(field: &str, uses: &[(&str, &str)], side: MergeSide) -> Vec<Finding> {
    let (shape, user) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    uses.iter()
        .map(|(path, text)| Finding {
            path: Some(path.to_string()),
            kind: FindingKind::ArityMismatch,
            symbol: "K".to_string(),
            side: Some(side),
            message: format!(
                "{shape} added the field `{field}` to `K`, which can't be compared any more, \
                 but {user} adds `{text}`"
            ),
        })
        .collect()
}

/// Exactly these findings, a path and a use each, in both side orders. `yonk
/// check` exits 2 for every kind but `BothEdited`.
fn found(name: &str, files: &[File], field: &str, uses: &[(&str, &str)]) {
    let merged = merged_all(name, files);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let want = expected(field, uses, side);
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

const SLICE: &str = "T []string";
const HERE: (&str, &str) = ("a/b.go", "x == y");
const THERE: (&str, &str) = ("u.go", "x == y");

// -------------------------------------------------------------- Reported

/// The bead's cases, as written there.
#[test]
fn the_beads_cases_are_reported_once() {
    let base = "package a\n\ntype K struct{ N int }\n";
    let with = |field: &str| format!("package a\n\ntype K struct {{\n\tN int\n\t{field}\n}}\n");
    for (name, field, user, text) in [
        (
            "go-compare",
            SLICE,
            "package main\n\nimport \"m/a\"\n\nfunc same(x, y a.K) bool { return x == y }\n\n\
             func main() { same(a.K{N: 1}, a.K{N: 1}) }\n",
            "x == y",
        ),
        (
            "go-map-key",
            SLICE,
            "package main\n\nimport \"m/a\"\n\nvar seen = map[a.K]bool{}\n\n\
             func main() { _ = seen }\n",
            "map[a.K]bool",
        ),
        (
            "go-compare-local",
            "F func()",
            "package main\n\nimport \"m/a\"\n\nfunc main() {\n\tk := a.K{N: 1}\n\t\
             println(k == a.K{N: 1})\n}\n",
            "k == a.K{N: 1}",
        ),
    ] {
        let files = [
            go_mod(),
            file("a/a.go", base, &with(field), base),
            file("u.go", EMPTY, EMPTY, user),
        ];
        found(name, &files, field, &[("u.go", text)]);
    }
}

#[test]
fn every_field_that_cannot_be_compared_is_reported() {
    let types = "type Tags []string\n\ntype Deep struct {\n\tA int\n\tTags Tags\n}\n\ntype Alias = Tags";
    for field in [
        "T []string",
        "M map[string]int",
        "F func(int) error",
        "tags []string",
        "_ [0]func()",
        "T [2][]string",
        "T struct{ A []int }",
        "T Tags",
        "T [2]Tags",
        "T Deep",
        "T Alias",
        "Tags",
        "Deep",
    ] {
        let types = same("a/types.go", &format!("package a\n\n{types}\n"));
        let files = [go_mod(), adds(field), types, inside(INSIDE), outside(OUTSIDE)];
        found(field, &files, field, &[HERE, THERE]);
    }
    let tagged = [go_mod(), adds("T   []string `json:\"t\"` // tags"), outside(OUTSIDE)];
    found("tag and comment", &tagged, SLICE, &[THERE]);
    let two = [adds("A, B []string"), inside(INSIDE)];
    found("two names", &two, "A []string", &[HERE]);
    let after = [adds("S string\n\tT []string"), inside(INSIDE)];
    found("after another field", &after, SLICE, &[HERE]);
}

#[test]
fn every_use_in_the_package_is_reported() {
    for (body, text) in [
        ("func f(x, y K) bool { return x != y }", "x != y"),
        ("func f(x K, y any) bool { return y == x }", "y == x"),
        ("func f(x K, y *K) bool { return x == *y }", "x == *y"),
        ("func f(x, y K) bool { return (x) == (y) }", "(x) == (y)"),
        ("func (k K) Is(o K) bool { return k == o }", "k == o"),
        ("func f(x K) bool { return x == (K{N: 1}) }", "x == (K{N: 1})"),
        ("func f() bool {\n\tvar x K\n\treturn x == g()\n}\n\nfunc g() K { return K{} }", "x == g()"),
        ("func f() bool {\n\tx := K{}\n\ty := K{}\n\treturn x == y\n}", "x == y"),
        ("func f(x, y K) bool {\n\treturn x ==\n\t\ty\n}", "x == y"),
        ("var seen map[K]bool", "map[K]bool"),
        ("var seen = map[K][]int{}", "map[K][]int"),
        ("func f(seen map[string]map[K]bool) {}", "map[K]bool"),
        ("type Set struct{ all map[K]struct{} }", "map[K]struct{}"),
        ("func f() { _ = make(map[K]int) }", "map[K]int"),
    ] {
        found(body, &[slice(), inside(body)], SLICE, &[("a/b.go", text)]);
    }
}

#[test]
fn both_sides_may_edit_one_file() {
    let pad = "func pad() {\n\tprintln(1)\n\tprintln(2)\n}";
    let shape = change(&format!("{K}\n\n{pad}"), &format!("type K struct {{\n\tN int\n\tT []string\n}}\n\n{pad}"));
    let one = File {
        user: format!("{}\n{INSIDE}\n", shape.base),
        ..shape
    };
    found("one file", &[one], SLICE, &[("a/a.go", "x == y")]);
}

#[test]
fn a_file_is_reported_once_and_each_file_is() {
    let twice = inside(&format!("{INSIDE}\n\nvar seen map[K]bool"));
    found("two uses", &[slice(), twice.clone()], SLICE, &[HERE]);
    let test = file("a/b_test.go", "", "", "package a\n\nvar known map[K]bool\n");
    let files = [slice(), twice, test];
    found("two files", &files, SLICE, &[HERE, ("a/b_test.go", "map[K]bool")]);
}

#[test]
fn imports_are_matched_by_path() {
    let alias = File {
        user: outside(OUTSIDE).user.replace("\"m/a\"", "z \"m/a\"").replace("a.K", "z.K"),
        ..outside("")
    };
    found("alias", &[go_mod(), slice(), alias], SLICE, &[THERE]);
    let external = file(
        "a/b_test.go",
        "",
        "",
        "package a_test\n\nimport \"m/a\"\n\nvar seen map[a.K]bool\n",
    );
    let files = [go_mod(), slice(), external];
    found("external test", &files, SLICE, &[("a/b_test.go", "map[a.K]bool")]);
}

/// The unchanged files of the repository.
struct Repo(&'static [(&'static str, &'static str)]);

impl RepoFiles for Repo {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        let text = |p: &String| Some(self.0.iter().find(|(q, _)| q == p)?.1.to_string());
        paths.iter().map(text).collect()
    }
}

#[test]
fn the_module_is_read_from_the_repository() {
    let user = File {
        path: "sub/u.go",
        ..outside(OUTSIDE)
    };
    let files = [slice(), user];
    let merged = merged_all("repo", &files);
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(&merged)
        .map(|(f, merged)| FileVersions {
            path: f.path,
            base: &f.base,
            ours: &f.shape,
            theirs: &f.user,
            merged,
        })
        .collect();
    let one = Repo(&[("go.mod", MOD)]);
    let want = expected(SLICE, &[("sub/u.go", "x == y")], MergeSide::Ours);
    assert_eq!(check_merge_in(&versions, &one), want);
    let two = Repo(&[("go.mod", MOD), ("sub/go.mod", "module m/sub\n")]);
    assert_eq!(check_merge_in(&versions, &two), [], "another module");
    assert_eq!(check_merge(&versions), [], "no module is known");
}

// ----------------------------------------------------------------- Quiet

#[test]
fn pointers_and_nil_are_quiet() {
    for body in [
        "func f(x, y *K) bool { return x == y }",
        "func f(x *K) bool { return x == nil }",
        "func f(x *K) bool { return nil != x }",
        "func f(x *K) bool { return x == &K{N: 1} }",
        "func f(y *K) bool {\n\tx := &K{N: 1}\n\treturn x == y\n}",
        "func f(y *K) bool {\n\tx := new(K)\n\treturn x == y\n}",
        "func f(y *K) bool {\n\tvar x *K\n\treturn x == y\n}",
        "func f(x K, y *K) bool { return &x == y }",
        "var seen map[*K]bool",
        "var seen map[string]K",
        "func f(x, y []K) bool { return len(x) == len(y) }",
        "func f(x, y K) bool { return x.N == y.N }",
        "// x == y\nvar text = \"map[K]bool\"",
    ] {
        quiet(body, &[slice(), inside(body)]);
    }
}

#[test]
fn a_type_that_the_merge_does_not_show_is_quiet() {
    let other = same("b/b.go", "package b\n\ntype Tags []string\n");
    let import = |field: &str| {
        let mut f = adds(field);
        f.shape = f.shape.replace("package a\n", "package a\n\nimport \"m/b\"\n");
        f
    };
    for shape in [adds("T Tags"), adds("Tags"), import("T b.Tags"), import("b.Tags"), import("T [2]b.Tags")] {
        let files = [go_mod(), shape.clone(), other.clone(), inside(INSIDE), outside(OUTSIDE)];
        quiet(&shape.shape, &files);
    }
    // Shown, but it can be compared, or not for every build, or twice.
    for (path, types) in [
        ("a/types.go", "type Tags string"),
        ("a/types.go", "type Tags *[]string"),
        ("a/types.go", "type Tags[X any] []X"),
        ("a/types_linux.go", "type Tags []string"),
    ] {
        let types = same(path, &format!("package a\n\n{types}\n"));
        quiet(&types.base, &[adds("T Tags"), types.clone(), inside(INSIDE)]);
    }
    let pointer = same("a/types.go", "package a\n\ntype Tags struct{ A []string }\n");
    quiet("embedded pointer", &[adds("*Tags"), pointer, inside(INSIDE)]);
}

#[test]
fn a_struct_that_could_not_be_compared_before_is_quiet() {
    // `Old` can't be compared; whether `time.Time` can is not known here.
    for field in ["Old []int", "Old map[string]int", "Old time.Time", "Old Missing"] {
        let old = format!("type K struct {{\n\tN int\n\t{field}\n}}");
        let new = old.replace("\n}", "\n\tT []string\n}");
        let mut shape = change(&old, &new);
        if field.contains("time.") {
            for text in [&mut shape.base, &mut shape.shape, &mut shape.user] {
                *text = text.replace("package a\n", "package a\n\nimport \"time\"\n");
            }
        }
        quiet(field, &[shape, inside("var seen map[K]bool")]);
    }
    let both = File {
        user: slice().shape,
        ..slice()
    };
    quiet("both sides added it", &[both, inside(INSIDE)]);
}

#[test]
fn a_break_the_merge_did_not_make_is_quiet() {
    let used = inside(INSIDE).user;
    quiet("no field", &[same("a/a.go", &slice().base), inside(INSIDE)]);
    quiet("one side did both", &[slice(), file("a/b.go", "", &used, "")]);
    let left = same("a/c.go", "package a\n\nvar left map[K]bool\n");
    quiet("a use was left", &[slice(), left, inside(INSIDE)]);
    let left = same("l.go", "package main\n\nimport \"m/a\"\n\nvar left map[a.K]bool\n");
    let files = [go_mod(), slice(), left, inside(INSIDE), outside(OUTSIDE)];
    quiet("an importer's use was left", &files);
    let base = format!("{used}\nfunc pad() {{\n\tprintln(1)\n\tprintln(2)\n}}\n");
    let fixed = base.replace("x == y", "x.N == y.N");
    let edited = format!("{base}\nfunc more() {{}}\n");
    quiet("the use was there", &[slice(), file("a/b.go", &base, &fixed, &edited)]);
}

#[test]
fn a_field_that_can_be_compared_is_quiet() {
    for field in [
        "T int",
        "T *[]string",
        "T chan []string",
        "T interface{ F([]string) }",
        "T any",
        "T [2]int",
        "T struct{ A *[]int }",
    ] {
        quiet(field, &[go_mod(), adds(field), inside(INSIDE), outside(OUTSIDE)]);
    }
}

#[test]
fn another_type_of_the_name_is_quiet() {
    for body in [
        "func f() bool {\n\ttype K struct{ N int }\n\tvar x, y K\n\treturn x == y\n}",
        "func f[K comparable](x, y K) bool { return x == y }",
        "func f[K comparable](seen map[K]bool) {}",
        "type Map[A comparable] struct{ all map[A]bool }\n\nfunc (m *Map[K]) Has(x, y K) bool { return x == y }",
        "import K \"x/k\"\n\nfunc f(x, y K.T) bool { return x == y }",
        "import b \"x/b\"\n\nfunc f(x, y b.K) bool { return x == y }",
        "func f(x K, xs []int) {\n\tfor _, x := range xs {\n\t\t_ = x == 1\n\t}\n}",
        "func f(x K) bool { return func(x int) bool { return x == 1 }(x.N) }",
        "func f(x ...K) bool { return x == nil }",
        "func f(x any) bool {\n\tx, y := K{}, 1\n\treturn x == y\n}",
    ] {
        quiet(body, &[slice(), inside(body)]);
    }
    let here = "package b\n\ntype K struct{ N int }\n\nvar seen map[K]bool\n";
    quiet("another package's", &[go_mod(), slice(), file("b/b.go", "", "", here)]);
    let elsewhere = outside(OUTSIDE).user.replace("m/a", "m/a/v2");
    let elsewhere = file("u.go", EMPTY, EMPTY, &elsewhere);
    quiet("another path", &[go_mod(), slice(), elsewhere]);
    let nested = same("sub/go.mod", "module m/sub\n");
    let user = File { path: "sub/u.go", ..outside(OUTSIDE) };
    quiet("two modules changed", &[go_mod(), nested, slice(), user]);
}

#[test]
fn anything_uncertain_is_quiet() {
    let tag = |f: File| {
        let tag = |s: String| match s.is_empty() {
            true => s,
            false => format!("//go:build linux\n\n{s}"),
        };
        File { path: f.path, base: tag(f.base), shape: tag(f.shape), user: tag(f.user) }
    };
    quiet("tagged struct", &[tag(slice()), inside(INSIDE)]);
    quiet("tagged use", &[slice(), tag(inside(INSIDE))]);
    let windows = File { path: "a/b_windows.go", ..inside(INSIDE) };
    quiet("use for one system", &[slice(), windows]);
    let cgo = File {
        user: outside(OUTSIDE).user.replace("import \"m/a\"", "import \"C\"\nimport \"m/a\""),
        ..outside("")
    };
    quiet("cgo", &[go_mod(), slice(), cgo]);
    let generic = change("type K[X any] struct{ N X }", "type K[X any] struct {\n\tN X\n\tT []string\n}");
    quiet("generic", &[generic, inside("func f(x, y K[int]) bool { return x == y }")]);
    let again = same("a/c_windows.go", "package a\n\ntype K struct{ N int }\n");
    let merged = [slice(), again, inside(INSIDE)];
    let texts = merged_all("declared twice", &merged);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let all = findings(&merged, &texts, side);
        let ours = |f: &Finding| f.message.contains("can't be compared");
        assert!(!all.iter().any(ours), "{side:?}: {all:?}");
    }
    let files = [slice(), inside(INSIDE)];
    let mut merged = merged_all("unparsable", &files);
    merged[1].push_str("func (\n");
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_eq!(findings(&files, &merged, side), [], "{side:?}");
    }
}
