//! A Go interface one side gives a new method, and a use as that interface that
//! the other side adds of a type `C` that base has: a value in a literal, an
//! argument, `append(x, C{})`, `ch <- C{}`, `I(C{})` or a `return` (bead
//! yonk-1lp83.358). `check_impls_go_assign_local.rs` has `x = C{}`.
use std::path::Path;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that adds the method
/// and on the side that adds the use.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    grown: String,
    used: String,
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
            let parsed = match Language::from_path(Path::new(f.path)) {
                Some(lang) => parse_entities(lang, src),
                None => continue, // go.mod
            };
            assert!(parsed.is_ok(), "{name}: {}: {parsed:?}\n{src}", f.path);
        }
        merged.push(text);
    }
    merged
}

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// Every finding, of any kind, when `side` adds the method; `repo` has the files
/// that the merge left alone.
fn findings_in(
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

/// The finding on `C` in `path`, with `{grower}` and `{author}` in `message`
/// replaced.
fn finding(path: &str, message: &str, side: MergeSide) -> Finding {
    let (grower, author) = match side {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: Some(path.to_string()),
        kind: FindingKind::MissingField,
        symbol: "C".to_string(),
        side: Some(side),
        message: message
            .replace("{grower}", grower)
            .replace("{author}", author),
    }
}

/// The unchanged files of the repository.
struct Repo<'r>(Vec<(&'r str, &'r str)>);

impl RepoFiles for Repo<'_> {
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

/// A repository with an unchanged `b/x.go` that can't be read.
struct Unreadable;

impl RepoFiles for Unreadable {
    fn files_in(&self, dir: &str) -> Option<Vec<String>> {
        Some(match dir {
            "b" => vec!["b/x.go".to_string()],
            _ => Vec::new(),
        })
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        vec![None; paths.len()]
    }
}


const GO_MOD: &str = "module m

go 1.22
";
const MAIN: &str = "package main

import \"m/b\"

func main() { b.Z() }
";
const H: &str = "package b

type I interface{ Run() }

type C struct{}

func (C) Run() {}
";
const B: &str = "package b

func Z() int { return 0 }
";
const LACKS: &str = "`I` gained method `Stop` in {grower}, but {author} uses `C` as it (line \
                     {line}) and `C` lacks it";

fn replace(text: &str, old: &str, new: &str) -> String {
    assert!(text.contains(old), "{old:?} is not in\n{text}");
    text.replacen(old, new, 1)
}

fn same(path: &'static str, text: &str) -> File {
    File {
        path,
        base: text.to_string(),
        grown: text.to_string(),
        used: text.to_string(),
    }
}

/// `I` in `h` gains `Stop`, while the other side adds `added` after `b`.
fn merge_of(h: &str, b: &str, added: &str) -> Vec<File> {
    let stop = "type I interface {\n\tRun()\n\tStop()\n}";
    let mut iface = same("b/h.go", h);
    iface.grown = replace(h, "type I interface{ Run() }", stop);
    let mut user = same("b/b.go", b);
    user.used.push_str(added);
    vec![same("go.mod", GO_MOD), iface, user]
}

/// `added` starts at line 4 of `b/b.go`.
fn using(added: &str) -> Vec<File> {
    merge_of(H, B, added)
}

/// The bead's cases: a name, `b/h.go` in base, and what the other side adds to
/// `b/b.go`, with the use in line 5.
fn cases() -> [(&'static str, String, &'static str); 6] {
    [
        ("go-iface-slice", H.into(), "\nvar _ = []I{C{}}\n"),
        (
            "go-iface-append",
            H.into(),
            "\nfunc S(x []I) []I { return append(x, C{}) }\n",
        ),
        (
            "go-iface-chan",
            H.into(),
            "\nfunc S(ch chan I) { ch <- C{} }\n",
        ),
        (
            "go-iface-convert",
            H.into(),
            "\nfunc S() I { x := I(C{}); return x }\n",
        ),
        (
            "go-iface-ptr",
            replace(H, "(C)", "(*C)"),
            "\nfunc S() I { return &C{} }\n",
        ),
        (
            "go-iface-field",
            format!("{H}\ntype T struct{{ X I }}\n"),
            "\nfunc S() T { return T{X: C{}} }\n",
        ),
    ]
}

fn reported(name: &str, files: &[File], unchanged: &[(&'static str, &'static str)], line: usize) {
    let message = LACKS.replace("{line}", &line.to_string());
    for side in SIDES {
        let found = findings_in(name, files, side, Some(&Repo(unchanged.to_vec())));
        assert_eq!(found, [finding("b/b.go", &message, side)], "{name}");
    }
}

fn silent(name: &str, files: &[File], repo: Option<&dyn RepoFiles>) {
    for side in SIDES {
        let found = findings_in(name, files, side, repo);
        assert_eq!(found, [], "{name} ({side:?})");
    }
}

// ---------------------------------------------------------------- Reported

#[test]
fn each_case_of_the_bead_is_reported() {
    for (name, h, added) in cases() {
        reported(name, &merge_of(&h, B, added), &[("main.go", MAIN)], 5);
    }
}

/// After a merge commit, `yonk check` lists our whole tree, also the files that
/// the merge changed. The interface there has the new method's name beside `C`.
#[test]
fn a_repository_that_lists_the_files_of_the_merge_is_no_reason_for_doubt() {
    let message = LACKS.replace("{line}", "5");
    for (name, h, added) in cases() {
        let files = merge_of(&h, B, added);
        for side in SIDES {
            let ours = files.iter().map(|f| match side {
                MergeSide::Ours => (f.path, f.grown.as_str()),
                MergeSide::Theirs => (f.path, f.used.as_str()),
            });
            let mut tree = Repo(ours.collect());
            let found = findings_in(name, &files, side, Some(&tree));
            assert_eq!(found, [finding("b/b.go", &message, side)], "{name}");
            // The other files still count.
            tree.0.push(("b/x.go", "package b\n\nfunc (C) Stop() {}\n"));
            assert_eq!(findings_in(name, &files, side, Some(&tree)), [], "{name}");
        }
    }
}

#[test]
fn other_forms_are_reported() {
    let cases = [
        ("return", "\nfunc S() I { return C{} }\n", 5),
        (
            "argument",
            "\nfunc Use(I) {}\n\nfunc S() { Use(C{}) }\n",
            7,
        ),
        (
            "map",
            "\nvar _ = map[string]I{\"c\": C{}}\n",
            5,
        ),
        (
            "`append` to a local variable",
            "\nfunc S() {\n\tvar x []I\n\tx = append(x, C{})\n\t_ = x\n}\n",
            7,
        ),
        (
            "`append` of several values",
            "\nfunc S(x []I) []I { return append(x, nil, C{}) }\n",
            5,
        ),
        (
            "`append` of a nil pointer",
            "\nfunc S(x []I) []I { return append(x, (*C)(nil)) }\n",
            5,
        ),
        (
            "`append` in a method",
            "\ntype R int\n\nfunc (R) S(x []I) []I { return append(x, C{}) }\n",
            7,
        ),
        (
            "send-only channel",
            "\nfunc S(ch chan<- I) { ch <- &C{} }\n",
            5,
        ),
        (
            "send to a local variable",
            "\nfunc S() {\n\tvar ch chan I\n\tch <- C{}\n}\n",
            7,
        ),
        (
            "send in a `select`",
            "\nfunc S(ch chan I) {\n\tselect {\n\tcase ch <- C{}:\n\tdefault:\n\t}\n}\n",
            7,
        ),
        (
            "send in a closure",
            "\nfunc S(ch chan I) {\n\tgo func() {\n\t\tch <- C{}\n\t}()\n}\n",
            7,
        ),
        (
            "literal on several lines",
            "\nvar _ = []I{\n\tnil,\n\tC{},\n}\n",
            7,
        ),
        ("conversion of a pointer", "\nvar _ = I(&C{})\n", 5),
    ];
    for (name, added, line) in cases {
        reported(name, &using(added), &[], line);
    }
}

/// The new line is already in base, in another function.
#[test]
fn a_line_that_base_has_elsewhere_is_reported() {
    let b = format!("{B}\nfunc Y() any {{\n\treturn &C{{}}\n}}\n");
    let files = merge_of(H, &b, "\nfunc S() I {\n\treturn &C{}\n}\n");
    reported("same line", &files, &[], 10);
}

#[test]
fn a_changed_signature_is_reported() {
    let message = "`I` changed the signature of `Run` in {grower}, but {author} uses `C` as it \
                   (line 5) and `C` has the old one";
    for (name, h, added) in cases() {
        let mut files = merge_of(&h, B, added);
        files[1].grown = replace(&h, "{ Run() }", "{ Run(n int) }");
        for side in SIDES {
            let found = findings_in(name, &files, side, Some(&Repo(vec![])));
            assert_eq!(found, [finding("b/b.go", message, side)], "{name}");
        }
    }
}

/// `C` is new, so no repository is needed.
#[test]
fn a_send_and_a_conversion_of_a_new_type_are_reported() {
    let h = replace(H, "\ntype C struct{}\n\nfunc (C) Run() {}\n", "");
    let new = "\ntype C struct{}\n\nfunc (C) Run() {}\n";
    let message = "`I` gained method `Stop` in {grower}, but `C` from {author} is used as it (line \
                   9) and lacks it";
    for (name, added) in [
        ("send", "\nfunc S(ch chan I) { ch <- C{} }\n"),
        ("conversion", "\nvar _ = I(C{})\n"),
    ] {
        let files = merge_of(&h, B, &format!("{new}{added}"));
        for side in SIDES {
            let found = findings_in(name, &files, side, None);
            assert_eq!(found, [finding("b/b.go", message, side)], "{name}");
        }
    }
    // An unchanged file may declare `append`, and none is read.
    let added = format!("{new}\nfunc S(x []I) []I {{ return append(x, C{{}}) }}\n");
    silent("append", &merge_of(&h, B, &added), None);
}

// ------------------------------------------------------------ Not reported

/// Without a repository, a file that the merge left alone may define `C.Stop`.
#[test]
fn no_case_is_reported_without_a_repository() {
    for (name, h, added) in cases() {
        silent(name, &merge_of(&h, B, added), None);
    }
}

#[test]
fn a_type_that_an_unchanged_file_may_complete_is_not_reported() {
    let unclear = [
        "package b\n\nfunc (C) Stop() {}\n",
        "package b\n\nfunc (c *C) Stop() {}\n",
        "//go:build linux\n\npackage b\n\nfunc (C) Stop() {}\n",
        "package b\n\ntype D = C\n",
        "package b\n\n//go:generate stringer\n",
    ];
    for (name, h, added) in cases() {
        let files = merge_of(&h, B, added);
        for text in unclear {
            silent(name, &files, Some(&Repo(vec![("b/x.go", text)])));
        }
        silent(name, &files, Some(&Unlisted));
        silent(name, &files, Some(&Unreadable));
    }
}

#[test]
fn a_type_that_embeds_something_is_not_reported() {
    for (name, h, added) in cases() {
        let h = replace(&h, "type C struct{}", "type C struct{ D }");
        silent(name, &merge_of(&h, B, added), Some(&Repo(vec![])));
    }
}

#[test]
fn a_problem_the_merge_did_not_cause_is_not_reported() {
    let none = Repo(vec![]);
    for (name, h, added) in cases() {
        let files = merge_of(&h, B, added);

        let mut one_side = files.clone();
        let user = &mut one_side[2];
        std::mem::swap(&mut user.grown, &mut user.used);
        silent(&format!("{name}: one side does both"), &one_side, Some(&none));

        let mut in_base = files.clone();
        in_base[2] = same("b/b.go", &files[2].used);
        silent(&format!("{name}: base has the use"), &in_base, Some(&none));

        let receiver = if h.contains("(*C)") { "(*C)" } else { "(C)" };
        let run = format!("func {receiver} Run()");
        let walks = replace(&h, &run, &format!("func {receiver} Walk()"));
        let never = merge_of(&walks, B, added);
        silent(&format!("{name}: never fit"), &never, Some(&none));

        let mut both = files.clone();
        both[1].grown.push_str(&format!("\nfunc {receiver} Stop() {{}}\n"));
        silent(&format!("{name}: `C` gains it too"), &both, Some(&none));

        let mut unchanged = files;
        unchanged[1] = same("b/h.go", &h);
        silent(&format!("{name}: same interface"), &unchanged, Some(&none));
    }
}

/// `C{}` lacks the methods of `*C`, so the use never compiled.
#[test]
fn a_value_with_a_pointer_receiver_is_not_reported() {
    for (name, h, added) in cases() {
        let h = h.replace("(C)", "(*C)");
        let added = added.replace("&C{}", "C{}");
        silent(name, &merge_of(&h, B, &added), Some(&Repo(vec![])));
    }
}

#[test]
fn an_append_that_the_package_may_declare_is_not_reported() {
    let own = "\nfunc append(x []I, v any) []I { return x }\n";
    let (name, h, added) = &cases()[1];
    let merged = merge_of(h, &format!("{B}{own}"), added);
    silent(name, &merged, Some(&Repo(vec![])));

    let files = merge_of(h, B, added);
    for text in [
        "package b\n\nfunc append(x []I, v any) []I { return x }\n",
        "package b\n\nvar append = func(x []I, v any) []I { return x }\n",
        "package b\n\nvar (\n\tappend = func(x []I, v any) []I { return x }\n)\n",
    ] {
        silent(name, &files, Some(&Repo(vec![("b/x.go", text)])));
    }
    let calls = "package b\n\nfunc G(x []int) []int {\n\treturn append(x, 1)\n}\n";
    reported(name, &files, &[("b/x.go", calls)], 5);
}

#[test]
fn an_unclear_use_is_not_reported() {
    let cases = [
        (
            "`x` declared again",
            "\nfunc S(x []I) {\n\t{\n\t\tvar x []any\n\t\tx = append(x, C{})\n\t}\n}\n",
        ),
        (
            "`ch` declared again",
            "\nfunc S(ch chan I) {\n\tfunc(ch chan any) { ch <- C{} }(nil)\n}\n",
        ),
        (
            "local `C`",
            "\nfunc S(x []I) []I {\n\ttype C struct{ I }\n\treturn append(x, C{})\n}\n",
        ),
        (
            "local `I`",
            "\nfunc S() {\n\ttype I any\n\tvar ch chan I\n\tch <- C{}\n\t_ = I(C{})\n}\n",
        ),
        (
            "local `append`",
            "\nfunc S(x []I) {\n\tappend := func([]I, any) {}\n\tappend(x, C{})\n}\n",
        ),
        (
            "slice of another type",
            "\nfunc S(x []any) []any { return append(x, C{}) }\n",
        ),
        (
            "channel of another type",
            "\nfunc S(ch chan any) { ch <- C{} }\n",
        ),
        (
            "slice of slices",
            "\nfunc S(x [][]I) [][]I { return append(x, []I{nil}) }\n",
        ),
        (
            "field",
            "\ntype U struct{ x []I }\n\nfunc S(u U) []I { return append(u.x, C{}) }\n",
        ),
        (
            "`:=`",
            "\nfunc S(y []I) []I {\n\tx := y\n\treturn append(x, C{})\n}\n",
        ),
        (
            "`var` after the block",
            "\nvar x []any\n\nfunc S() {\n\t{\n\t\tvar x []I\n\t\t_ = x\n\t}\n\tx = append(x, C{})\n}\n",
        ),
        (
            "generic function",
            "\nfunc S[T any](ch chan I) { ch <- C{} }\n",
        ),
        (
            "assignment to a parameter",
            "\nfunc S(x I) {\n\tx = C{}\n\t_ = x\n}\n",
        ),
        (
            "conversion to another type",
            "\ntype J any\n\nvar _ = J(C{})\n",
        ),
    ];
    for (name, added) in cases {
        silent(name, &using(added), Some(&Repo(vec![])));
    }
}
