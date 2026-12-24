//! A Go import that is unused after a merge in which each side removed one of
//! its last uses (bead yonk-61u34).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on each side and merged.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    one: String,
    other: String,
    merged: String,
}

/// A file with git's merged text, which must be clean, the same in both side
/// orders, and parse like the other versions.
fn file(path: &'static str, base: &str, one: &str, other: &str) -> File {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(base, ours, theirs, &Labels::default());
        assert!(m.is_clean(), "{path}: conflicts\n{}", m.text);
        m.text
    };
    let merged = merge(one, other);
    assert_eq!(merged, merge(other, one));
    resolved(path, [base, one, other, &merged])
}

/// A file whose merged text, the last of `versions`, is given.
fn resolved(path: &'static str, versions: [&str; 4]) -> File {
    for src in versions {
        let parsed = parse_entities(Language::from_path(Path::new(path)).unwrap(), src);
        assert!(parsed.is_ok(), "{path}: {parsed:?}\n{src}");
    }
    let [base, one, other, merged] = versions.map(str::to_string);
    File {
        path,
        base,
        one,
        other,
        merged,
    }
}

/// The findings of any kind, in both side orders.
fn findings(files: &[File]) -> [Vec<Finding>; 2] {
    [false, true].map(|swap| {
        let versions: Vec<FileVersions> = files
            .iter()
            .map(|f| FileVersions {
                path: f.path,
                base: &f.base,
                ours: if swap { &f.other } else { &f.one },
                theirs: if swap { &f.one } else { &f.other },
                merged: &f.merged,
            })
            .collect();
        check_merge(&versions)
    })
}

fn finding(name: &str) -> Finding {
    Finding {
        path: Some("a/a.go".to_string()),
        kind: FindingKind::BrokenReference,
        symbol: name.to_string(),
        side: None,
        message: format!(
            "each side removed a use of `{name}`; nothing uses the import any more, \
             and Go refuses to compile it"
        ),
    }
}

fn found(case: &str, name: &str, files: &[File]) {
    for got in findings(files) {
        assert_eq!(got, [finding(name)], "{case}");
    }
}

fn silent(case: &str, files: &[File]) {
    for got in findings(files) {
        assert_eq!(got, [], "{case}");
    }
}

/// `a/a.go` with these imports and three functions with these bodies, far
/// enough apart for git to merge changes to the first and the last.
fn source(imports: &str, one: &str, mid: &str, two: &str) -> String {
    format!(
        "package a\n\n{imports}\n\nfunc One() {{\n\t{one}\n}}\n\n\
         func Mid() {{\n\t{mid}\n}}\n\nfunc Two() {{\n\t{two}\n}}\n"
    )
}

/// The bead's shape: base uses the import in `One` and `Two`, and each side
/// replaces one of the uses.
fn each_drops(imports: &str, one: &str, two: &str) -> File {
    file(
        "a/a.go",
        &source(imports, one, "pad()", two),
        &source(imports, "println(1)", "pad()", two),
        &source(imports, one, "pad()", "println(2)"),
    )
}

const FMT: &str = "import \"fmt\"";
const P1: &str = "fmt.Println(1)";
const P2: &str = "fmt.Println(2)";

#[test]
fn an_import_each_side_drops_a_use_of_is_reported() {
    let base = "package a

import (
	\"fmt\"
	\"os\"
)

func One() {
	fmt.Println(1)
}

func Mid() int {
	return os.Getpid()
}

func Two() {
	fmt.Println(2)
}
";
    let one = base.replace("fmt.Println(1)", "println(1)");
    let other = base.replace("fmt.Println(2)", "println(2)");
    let files = [file("a/a.go", base, &one, &other)];
    found("the bead's case", "fmt", &files);
    // `yonk check` exits 2 on every kind but this one.
    for got in findings(&files) {
        assert!(got.iter().all(|f| f.kind != FindingKind::BothEdited));
    }
}

#[test]
fn every_form_of_import_and_use_is_reported() {
    let cases = [
        ("single import", FMT, "fmt", P1, P2),
        ("raw path", "import `fmt`", "fmt", P1, P2),
        ("path", "import \"net/http\"", "http", "http.Get(a)", "http.Get(b)"),
        ("alias", "import f \"fmt\"", "f", "f.Println(1)", "f.Println(2)"),
        (
            "alias of an unclear path",
            "import yaml \"gopkg.in/yaml.v3\"",
            "yaml",
            "yaml.Marshal(1)",
            "yaml.Marshal(2)",
        ),
        (
            "types only",
            "import \"x/pkg\"",
            "pkg",
            "var _ pkg.T",
            "var _ []*pkg.U",
        ),
        (
            "beside other imports",
            "import (\n\t_ \"embed\"\n\t\"fmt\"\n\n\t\"gopkg.in/yaml.v3\"\n)",
            "fmt",
            P1,
            P2,
        ),
    ];
    for (case, imports, name, one, two) in cases {
        found(case, name, &[each_drops(imports, one, two)]);
    }
}

#[test]
fn one_side_may_drop_several_uses() {
    let two = "fmt.Println(2)\n\tfmt.Println(3)";
    found("two of three", "fmt", &[each_drops(FMT, P1, two)]);
}

#[test]
fn imports_without_a_certain_name_are_not_reported() {
    let cases = [
        ("blank", "import _ \"fmt\"", P1, P2),
        ("dot", "import . \"fmt\"", P1, P2),
        ("cgo", "import \"C\"", "C.f()", "C.g()"),
        ("dash", "import \"x/go-yaml\"", "yaml.A()", "yaml.B()"),
        ("dot in path", "import \"gopkg.in/yaml.v3\"", "yaml.A()", "yaml.B()"),
        ("version", "import \"x/yaml/v2\"", "yaml.A()", "yaml.B()"),
        (
            "maybe the same name twice",
            "import (\n\t\"x/yaml\"\n\t\"y/yaml/v2\"\n)",
            "yaml.A()",
            "yaml.B()",
        ),
    ];
    for (case, imports, one, two) in cases {
        silent(case, &[each_drops(imports, one, two)]);
    }
}

#[test]
fn an_import_unused_before_is_not_reported() {
    silent("unused in base", &[each_drops(FMT, "a()", "b()")]);
}

#[test]
fn what_the_merge_did_not_break_is_not_reported() {
    let src = |one, mid, two| source(FMT, one, mid, two);
    let base = src(P1, "pad()", P2);
    let (gone1, gone2) = ("println(1)", "println(2)");
    let cases = [
        ("one side only", src(gone1, "pad()", P2), base.clone()),
        (
            "one side drops one, the other changes something else",
            src(gone1, "pad()", P2),
            src(P1, "pad2()", P2),
        ),
        (
            "both drop the same use",
            src(gone1, "pad()", P2),
            src(gone1, "pad2()", P2),
        ),
        (
            "one side already dropped every use",
            src(gone1, "pad()", gone2),
            src(P1, "pad()", gone2),
        ),
        (
            "one side adds a use",
            src(gone1, "fmt.Println(3)", P2),
            src(P1, "pad()", gone2),
        ),
    ];
    for (case, one, other) in cases {
        silent(case, &[file("a/a.go", &base, &one, &other)]);
    }
    let third = |one, two| src(one, "fmt.Println(3)", two);
    silent(
        "a third use remains",
        &[file(
            "a/a.go",
            &third(P1, P2),
            &third(gone1, P2),
            &third(P1, gone2),
        )],
    );
}

#[test]
fn an_import_a_side_removed_or_renamed_is_not_reported() {
    let (gone1, gone2) = ("println(1)", "println(2)");
    let base = source(FMT, P1, "pad()", P2);
    let one = source(FMT, gone1, "pad()", P2);
    silent(
        "removed",
        &[file(
            "a/a.go",
            &base,
            &one,
            &source("", gone1, "pad()", gone2),
        )],
    );
    let alias = "import f \"fmt\"";
    let renamed = resolved(
        "a/a.go",
        [
            &base,
            &one,
            &source(alias, "f.Println(1)", "pad()", gone2),
            &source(alias, gone1, "pad()", gone2),
        ],
    );
    // Both sides edited `One` here, which is a review warning of its own.
    for got in findings(&[renamed]) {
        let kinds: Vec<FindingKind> = got.iter().map(|f| f.kind).collect();
        assert_eq!(kinds, [FindingKind::BothEdited], "renamed");
    }
}

#[test]
fn a_name_that_may_be_something_else_is_not_reported() {
    let client = "import \"x/client\"";
    silent(
        "local",
        &[each_drops(
            client,
            "client := xclient.New(); client.Do()",
            "client := xclient.New(); client.Do()",
        )],
    );
    let params = each_drops(client, "client.Do(1)", "client.Do(2)");
    let params = [&params.base, &params.one, &params.other]
        .map(|s| s.replace("One()", "One(client T)").replace("Two()", "Two(client T)"));
    silent(
        "parameter",
        &[file("a/a.go", &params[0], &params[1], &params[2])],
    );
    silent(
        "unexported field",
        &[each_drops(client, "client.do(1)", "client.do(2)")],
    );
}

#[test]
fn a_name_the_package_declares_is_not_reported() {
    let uses = each_drops("import \"x/client\"", "client.Do(1)", "client.Do(2)");
    found("no other file", "client", std::slice::from_ref(&uses));
    let beside = |path, decl: &str| {
        let base = format!("package a\n\n{decl}\n");
        let one = format!("{base}\nfunc New() {{}}\n");
        [uses.clone(), file(path, &base, &one, &base)]
    };
    for decl in [
        "var client = open()",
        "var err, client = open()",
        "var (\n\terr error\n\ta, client = open()\n)",
        "const a, client = 1, 2",
        "type client struct{}",
        "type (a int; client struct{})",
        "type (a int; client = struct{})",
    ] {
        silent(decl, &beside("a/b.go", decl));
        found("another package", "client", &beside("b/b.go", decl));
    }
}

#[test]
fn a_file_the_go_command_ignores_is_not_reported() {
    let f = each_drops(FMT, P1, P2);
    found("compiled", "fmt", std::slice::from_ref(&f));
    for path in ["a/testdata/a.go", "_old/a.go", "a/_a.go"] {
        silent(path, &[File { path, ..f.clone() }]);
    }
}

#[test]
fn a_file_with_a_syntax_error_is_not_reported() {
    let mut f = each_drops(FMT, P1, P2);
    f.merged.push_str("\nfunc Broken( {\n");
    silent("merged", &[f]);
}

#[test]
fn mentions_in_comments_and_strings_are_no_uses() {
    let comment = ("// fmt.Println(1)", "// fmt.Println(2)");
    let string = ("log(\"fmt.Println(1)\")", "log(\"fmt.Println(2)\")");
    for (one, two) in [comment, string] {
        silent(one, &[each_drops(FMT, one, two)]);
    }
}

#[test]
fn commenting_a_use_out_drops_it() {
    let src = |one: &str, two: &str| {
        let [one, two] = [one, two].map(|line| format!("{line}\n\tpad()"));
        source(FMT, &one, "pad()", &two)
    };
    let (gone1, gone2) = ("// fmt.Println(1)", "// fmt.Println(2)");
    let f = file("a/a.go", &src(P1, P2), &src(gone1, P2), &src(P1, gone2));
    found("commented out", "fmt", &[f]);
}

/// [`each_drops`] with `mid` as the body of `Mid`.
fn each_drops_beside(imports: &str, one: &str, mid: &str, two: &str) -> File {
    file(
        "a/a.go",
        &source(imports, one, mid, two),
        &source(imports, "println(1)", mid, two),
        &source(imports, one, mid, "println(2)"),
    )
}

/// `x/client` may be package `fooclient`, and `client` a variable of a file
/// that did not change.
#[test]
fn an_import_that_may_be_used_by_its_real_name_is_not_reported() {
    let client = "import \"x/client\"";
    let (one, two) = ("client.Do(1)", "client.Do(2)");
    for mid in [
        "fooclient.New()",
        "var _ fooclient.T",
        "var _ = fooclient.T{}",
    ] {
        silent(mid, &[each_drops_beside(client, one, mid, two)]);
    }
    let with_os = "import (\n\t\"os\"\n\t\"x/client\"\n)";
    for (case, imports, mid) in [
        ("another import", with_os, "os.Getpid()"),
        ("another import's type", with_os, "var _ os.File"),
        ("a local", client, "s := f(); s.Run()"),
        ("an unexported name", client, "s.run()"),
    ] {
        let files = [each_drops_beside(imports, one, mid, two)];
        found(case, "client", &files);
    }
}

/// A path of one element that is not of the standard library is a local
/// module, whose package may have another name too.
#[test]
fn a_local_module_with_a_short_path_may_have_another_name() {
    let beside =
        |mid| each_drops_beside("import \"client\"", "client.Do(1)", mid, "client.Do(2)");
    silent("its real name", &[beside("fooclient.New()")]);
    found("no other qualifier", "client", &[beside("pad()")]);
}

#[test]
fn a_mention_in_a_comment_that_stays_is_no_use() {
    let mid = "// fmt.Println is slow\n\tpad()";
    found("comment", "fmt", &[each_drops_beside(FMT, P1, mid, P2)]);
}

#[test]
fn a_certain_name_is_reported_beside_an_unknown_qualifier() {
    let cases = [
        ("import \"net/http\"", "http"),
        ("import http \"x/web\"", "http"),
    ];
    for (imports, name) in cases {
        let f = each_drops_beside(imports, "http.Get(a)", "logger.Info()", "http.Get(b)");
        found(imports, name, &[f]);
    }
}

#[test]
fn an_unreadable_file_that_mentions_an_uncertain_name_silences_it() {
    let beside = |f: File, text: &str| {
        let [base, one, other, merged] = [text; 4].map(str::to_string);
        let gen = File {
            path: "a/gen.xyz",
            base,
            one,
            other,
            merged,
        };
        [f, gen]
    };
    let client = each_drops("import \"x/client\"", "client.Do(1)", "client.Do(2)");
    silent("client", &beside(client.clone(), "var client = open()"));
    found("clients", "client", &beside(client, "var clients = open()"));
    let fmt = each_drops(FMT, P1, P2);
    found("fmt", "fmt", &beside(fmt, "fmt.Println(3)"));
}

#[test]
fn uses_only_the_resolution_removed_are_not_reported() {
    let (gone1, gone2) = ("println(1)", "println(2)");
    let third = "fmt.Println(3)";
    let f = resolved(
        "a/a.go",
        [
            &source(FMT, P1, third, P2),
            &source(FMT, gone1, third, P2),
            &source(FMT, gone1, third, P2),
            &source(FMT, gone1, "pad()", gone2),
        ],
    );
    // Both sides edited `One`, which is a review warning of its own.
    for got in findings(&[f]) {
        let kinds: Vec<FindingKind> = got.iter().map(|f| f.kind).collect();
        assert!(!kinds.contains(&FindingKind::BrokenReference), "{got:?}");
    }
}

#[test]
fn a_use_left_as_a_type_is_a_use() {
    let alias = "import f \"fmt\"";
    let f = each_drops_beside(alias, "f.Println(1)", "var _ f.Stringer", "f.Println(2)");
    silent("type", &[f]);
}
