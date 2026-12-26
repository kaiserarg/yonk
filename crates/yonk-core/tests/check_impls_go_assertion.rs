//! A Go interface one side gives a new method, and `i.(a.C)` or `case a.C:` in a
//! type switch that the other side adds, where `i` is of that interface and `C`,
//! a type of base, lacks the method (bead yonk-1lp83.405).
use std::path::Path;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that adds the method
/// and on the side that adds the assertion.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    grown: String,
    used: String,
}

fn file(path: &'static str, base: &str, grown: &str, used: &str) -> File {
    let [base, grown, used] = [base, grown, used].map(str::to_string);
    File {
        path,
        base,
        grown,
        used,
    }
}

const MOD: &str = "module m\n\ngo 1.21\n";
const A: &str = "package a

type I interface{ Run() }

type C struct{}

func (C) Run() {}
";
const A_GROWN: &str = "package a

type I interface{ Run(); Stop() }

type C struct{}

func (C) Run() {}
";
const B: &str = "package b

import \"m/a\"

var Z a.C
";
const B_ASSERT: &str = "package b

import \"m/a\"

var Z a.C

func F(i a.I) bool {
	_, ok := i.(a.C)
	return ok
}
";
const B_SWITCH: &str = "package b

import \"m/a\"

var Z a.C

func F(i a.I) int {
	switch i.(type) {
	case a.C:
		return 1
	}
	return 0
}
";

/// The bead's files, with `used` as the text of `b/b.go` after the change.
fn case(used: &str) -> Vec<File> {
    vec![
        file("go.mod", MOD, MOD, MOD),
        file("a/a.go", A, A_GROWN, A),
        file("b/b.go", B, B, used),
    ]
}

/// The bead's files, where the other side adds `func` at line 7 of `b/b.go`.
fn adds(func: &str) -> Vec<File> {
    case(&format!("{B}\n{func}"))
}

/// The bead's `assert` case after `edits`: in each file `path`, all three texts
/// that have `old` get `new` instead.
fn edited(edits: &[(&str, &str, &str)]) -> Vec<File> {
    let mut files = case(B_ASSERT);
    for (path, old, new) in edits {
        let f = files.iter_mut().find(|f| f.path == *path).unwrap();
        assert!(f.used.contains(old), "{old:?} is not in\n{}", f.used);
        for text in [&mut f.base, &mut f.grown, &mut f.used] {
            *text = text.replace(old, new);
        }
    }
    files
}

/// Git's merged texts, the same in both side orders, after checking that
/// every version parses.
fn merged_all(name: &str, files: &[File]) -> Vec<String> {
    let merge = |f: &File, ours: &str, theirs: &str| {
        let m = merge_lines(&f.base, ours, theirs, &Labels::default());
        assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
        m.text
    };
    let mut merged = Vec::new();
    for f in files {
        let text = merge(f, &f.grown, &f.used);
        assert_eq!(text, merge(f, &f.used, &f.grown), "{name}");
        for src in [&f.base, &f.grown, &f.used, &text] {
            let Some(lang) = Language::from_path(Path::new(f.path)) else {
                continue; // go.mod
            };
            let parsed = parse_entities(lang, src);
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
        merged.push(text);
    }
    merged
}

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// Every finding, of any kind, when `side` adds the method.
fn findings(
    name: &str,
    files: &[File],
    side: MergeSide,
    repo: Option<&dyn RepoFiles>,
) -> Vec<Finding> {
    let merged = merged_all(name, files);
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(&merged)
        .map(|(f, merged)| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.grown, &f.used),
                MergeSide::Theirs => (&f.used, &f.grown),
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
    match repo {
        Some(repo) => check_merge_in(&versions, repo),
        None => check_merge(&versions),
    }
}

/// The unchanged files of the repository.
struct Repo(Vec<(&'static str, &'static str)>);

impl RepoFiles for Repo {
    fn files_in(&self, dir: &str) -> Option<Vec<String>> {
        let within = |p: &str| p.rsplit_once('/').map_or("", |(d, _)| d) == dir;
        let paths = self.0.iter().map(|(p, _)| p.to_string());
        Some(paths.filter(|p| within(p)).collect())
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        let text = |p: &String| Some(self.0.iter().find(|(q, _)| q == p)?.1.to_string());
        paths.iter().map(text).collect()
    }
}

/// A repository whose directories can't be listed.
struct Unlisted;

impl RepoFiles for Unlisted {
    fn files_in(&self, _: &str) -> Option<Vec<String>> {
        None
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        vec![None; paths.len()]
    }
}

/// A repository with an unchanged `a/x.go` that can't be read.
struct Unreadable;

impl RepoFiles for Unreadable {
    fn files_in(&self, dir: &str) -> Option<Vec<String>> {
        Some(match dir {
            "a" => vec!["a/x.go".to_string()],
            _ => Vec::new(),
        })
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        vec![None; paths.len()]
    }
}

/// Exactly one finding, on `C` in `path`, in both side orders. `message` has
/// `{grower}` and `{author}` for the names of the sides.
fn assert_found(name: &str, files: &[File], path: &str, message: &str) {
    for side in SIDES {
        let (grower, author) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::MissingField,
            symbol: "C".to_string(),
            side: Some(side),
            message: message
                .replace("{grower}", grower)
                .replace("{author}", author),
        };
        let found = findings(name, files, side, Some(&Repo(vec![])));
        assert_eq!(found, [want], "{name}");
    }
}

fn silent_in(name: &str, files: &[File], repo: Option<&dyn RepoFiles>) {
    for side in SIDES {
        assert_eq!(findings(name, files, side, repo), [], "{name} ({side:?})");
    }
}

fn silent(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        silent_in(name, &files, Some(&Repo(vec![])));
    }
}

const ASSERTS: &str = "`a.I` gained method `Stop` in {grower}, but {author} asserts it to `a.C` \
                       (line 8) and `a.C` lacks it";
const SWITCHES: &str = "`a.I` gained method `Stop` in {grower}, but {author} has `case a.C` in a \
                        type switch on it (line 9) and `a.C` lacks it";

// ---------------------------------------------------------------- Reported

#[test]
fn the_type_assertion_of_the_bead_is_reported() {
    assert_found("assert", &case(B_ASSERT), "b/b.go", ASSERTS);
}

#[test]
fn the_type_switch_of_the_bead_is_reported() {
    assert_found("typeswitch", &case(B_SWITCH), "b/b.go", SWITCHES);
}

#[test]
fn other_forms_of_the_use_are_reported() {
    let line = |message: &str, from: &str, to: &str| {
        assert!(message.contains(from));
        message.replace(from, to)
    };
    let pointer = line(ASSERTS, "to `a.C`", "to `*a.C`");
    let cases = vec![
        ("pointer", adds("func F(i a.I) {\n\t_ = i.(*a.C)\n}\n"), pointer),
        (
            "second type of a case",
            adds("func F(i a.I) {\n\tswitch i.(type) {\n\tcase nil, a.C:\n\t}\n}\n"),
            SWITCHES.to_string(),
        ),
        (
            "switch with a variable",
            adds("func F(i a.I) {\n\tswitch v := i.(type) {\n\tcase a.C:\n\t\tv.Run()\n\t}\n}\n"),
            SWITCHES.to_string(),
        ),
        (
            "local variable",
            adds("func F() {\n\tvar i a.I\n\t_ = i.(a.C)\n}\n"),
            line(ASSERTS, "line 8", "line 9"),
        ),
        (
            "in a closure of a method",
            adds("type S int\n\nfunc (S) F(i a.I) {\n\tfunc() { _ = i.(a.C) }()\n}\n"),
            line(ASSERTS, "line 8", "line 10"),
        ),
        (
            "an assertion and a case",
            adds(
                "func F(i a.I) {\n\t_ = i.(a.C)\n\tswitch i.(type) {\n\tcase a.C:\n\t}\n}\n",
            ),
            ASSERTS.to_string(),
        ),
        (
            "import with an alias",
            edited(&[("b/b.go", "\"m/a\"", "q \"m/a\""), ("b/b.go", "a.", "q.")]),
            ASSERTS.replace("a.", "q."),
        ),
    ];
    for (name, files, message) in cases {
        assert_found(name, &files, "b/b.go", &message);
    }
}

#[test]
fn a_use_in_the_package_of_the_interface_or_the_type_is_reported() {
    let user = "package a\n\nvar Z C\n";
    let used = format!("{user}\nfunc F(i I) {{\n\t_ = i.(C)\n}}\n");
    let one_package = [
        file("a/a.go", A, A_GROWN, A),
        file("a/b.go", user, user, &used),
    ];
    let message = "`I` gained method `Stop` in {grower}, but {author} asserts it to `C` (line 6) \
                   and `C` lacks it";
    assert_found("one package", &one_package, "a/b.go", message);

    let iface = "package a\n\ntype I interface{ Run() }\n";
    let grown = iface.replace("Run()", "Run(); Stop()");
    let user = "package b\n\nimport \"m/a\"\n\ntype C struct{}\n\nfunc (C) Run() {}\n\nvar Z a.I\n";
    let used = format!("{user}\nfunc F(i a.I) {{\n\t_ = i.(C)\n}}\n");
    let own_type = [
        file("go.mod", MOD, MOD, MOD),
        file("a/a.go", iface, &grown, iface),
        file("b/b.go", user, user, &used),
    ];
    let message = "`a.I` gained method `Stop` in {grower}, but {author} asserts it to `C` \
                   (line 12) and `C` lacks it";
    assert_found("type of the user", &own_type, "b/b.go", message);
}

// ------------------------------------------------------------ Not reported

/// An assertion to another interface is always allowed.
#[test]
fn an_assertion_to_another_interface_is_not_reported() {
    let other = "type C interface{ Walk() }\n";
    silent(vec![(
        "interface",
        edited(&[
            ("a/a.go", "type C struct{}\n", other),
            ("a/a.go", "\nfunc (C) Run() {}\n", ""),
        ]),
    )]);
}

#[test]
fn a_type_with_an_embedded_type_is_not_reported() {
    let embeds = "type C struct{ D }\n\ntype D struct{}\n\nfunc (D) Stop() {}\n";
    silent(vec![
        ("in the merge", edited(&[("a/a.go", "type C struct{}\n", embeds)])),
        (
            "in another file",
            edited(&[("a/a.go", "C struct{}", "C struct{ D }")]),
        ),
    ]);
}

#[test]
fn a_type_whose_methods_are_not_all_known_is_not_reported() {
    let files = case(B_ASSERT);
    let method = Repo(vec![("a/x.go", "package a\n\nfunc (C) Stop() {}\n")]);
    let alias = Repo(vec![("a/x.go", "package a\n\ntype D = C\n")]);
    let generate = Repo(vec![("a/x.go", "package a\n\n//go:generate stringer\n")]);
    let repos: [(&str, Option<&dyn RepoFiles>); 6] = [
        ("method in an unchanged file", Some(&method)),
        ("alias in an unchanged file", Some(&alias)),
        ("`//go:generate` in an unchanged file", Some(&generate)),
        ("directory that can't be listed", Some(&Unlisted)),
        ("file that can't be read", Some(&Unreadable)),
        ("no repository", None),
    ];
    for (name, repo) in repos {
        silent_in(name, &files, repo);
    }
    let start = "package a\n";
    let mut new_file = case(B_ASSERT);
    let method = "package a\n\nfunc (C) Stop() {}\n";
    new_file.push(file("a/c.go", "", method, ""));
    silent(vec![
        (
            "alias",
            edited(&[("a/a.go", "type C struct{}\n", "type C struct{}\n\ntype D = C\n")]),
        ),
        (
            "`//go:generate`",
            edited(&[("a/a.go", start, "package a\n\n//go:generate stringer\n")]),
        ),
        (
            "build constraint on the type",
            edited(&[("a/a.go", start, "//go:build linux\n\npackage a\n")]),
        ),
        (
            "build constraint on the use",
            edited(&[("b/b.go", "package b\n", "//go:build linux\n\npackage b\n")]),
        ),
        ("the interface's side adds the method", new_file),
    ]);
}

#[test]
fn a_value_that_may_not_be_of_the_interface_is_not_reported() {
    let cases = [
        ("`any`", "func F(i any, _ a.I) {\n\t_ = i.(a.C)\n}\n"),
        (
            "declared again in an inner scope",
            "func F(i a.I) {\n\t{\n\t\tvar i any\n\t\t_ = i.(a.C)\n\t}\n}\n",
        ),
        (
            "`:=` in an inner scope",
            "func F(i a.I) {\n\tif i := any(i); i != nil {\n\t\t_ = i.(a.C)\n\t}\n}\n",
        ),
        (
            "parameter of a closure",
            "func F(i a.I) {\n\t_ = func(i any) { _ = i.(a.C) }\n}\n",
        ),
        (
            "after the block of the variable",
            "var i any\n\nfunc F() {\n\t{\n\t\tvar i a.I\n\t\t_ = i\n\t}\n\t_ = i.(a.C)\n}\n",
        ),
        (
            "result of a call",
            "func G(a.I) any { return nil }\n\nfunc F(i a.I) {\n\t_ = G(i).(a.C)\n}\n",
        ),
        ("variadic", "func F(i ...a.I) {\n\t_ = any(i).(a.C)\n}\n"),
        (
            "local variable with the name of the package",
            "func F(i a.I) {\n\t_ = i.(a.C)\n\ta := 1\n\t_ = a\n}\n",
        ),
        (
            "type parameter",
            "func F[T any](i a.I) {\n\t_ = i.(a.C)\n}\n",
        ),
    ];
    for (name, func) in cases {
        silent_in(name, &adds(func), Some(&Repo(vec![])));
    }
}

/// `C` in the function is not the `C` of the package.
#[test]
fn a_local_type_of_the_name_is_not_reported() {
    let user = "package a\n\nvar Z C\n";
    let func = "func F(i I) {\n\ttype C struct{ I }\n\t_ = i.(C)\n}\n";
    let used = format!("{user}\n{func}");
    silent(vec![(
        "local type",
        vec![
            file("a/a.go", A, A_GROWN, A),
            file("a/b.go", user, user, &used),
        ],
    )]);
}

#[test]
fn an_interface_that_embeds_another_is_not_reported() {
    let mut files = case(B_ASSERT);
    let f = &mut files[1];
    for text in [&mut f.base, &mut f.grown, &mut f.used] {
        *text = text.replace("interface{ ", "interface{ fmt.Stringer; ");
        *text = text.replace("package a\n", "package a\n\nimport \"fmt\"\n");
        text.push_str("\nfunc (C) String() string { return \"\" }\n");
    }
    silent(vec![("embedded interface", files)]);
}

#[test]
fn a_use_that_was_already_broken_is_not_reported() {
    let mut in_base = case(B_ASSERT);
    in_base[2].base = format!("{B}\nfunc G(i a.I) {{\n\t_ = i.(a.C)\n}}\n");
    in_base[2].grown = in_base[2].base.clone();
    in_base[2].used = format!("{}\nfunc F(i a.I) {{\n\t_ = i.(a.C)\n}}\n", in_base[2].base);
    let implements = "type C struct{}\n\nvar _ I = C{}\n";
    silent(vec![
        ("base has an assertion", in_base),
        (
            "`C` never had the methods",
            edited(&[("a/a.go", "(C) Run", "(C) Walk")]),
        ),
        (
            "the value never had the methods",
            edited(&[("a/a.go", "(C) Run", "(c *C) Run")]),
        ),
        (
            "base uses `C` as `I`",
            edited(&[("a/a.go", "type C struct{}\n", implements)]),
        ),
    ]);
}

#[test]
fn the_same_code_on_one_side_only_is_not_reported() {
    silent(vec![(
        "one side makes both changes",
        vec![
            file("go.mod", MOD, MOD, MOD),
            file("a/a.go", A, A_GROWN, A),
            file("b/b.go", B, B_ASSERT, B),
        ],
    )]);
}

#[test]
fn a_type_that_gets_the_method_is_not_reported() {
    let mut files = case(B_ASSERT);
    files[1].grown.push_str("\nfunc (C) Stop() {}\n");
    silent(vec![("the interface's side adds it to the type", files)]);
}

/// The interface is not changed, or only gets a comment.
#[test]
fn an_interface_that_gains_nothing_is_not_reported() {
    let mut same = case(B_ASSERT);
    same[1].grown = format!("// Package a.\n{A}");
    silent(vec![("comment", same)]);
}
