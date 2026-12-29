//! A Go interface one side gives a new method, and `x = C{}` that the other side
//! adds, where the function declares `var x I` (bead yonk-1lp83.285). That side
//! adds the type `C` too, or base has it and there is a repository to look in.
//! All in one package; `check_impls_go_uses.rs` has the other uses.
use std::path::Path;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that adds the method
/// and on the side that adds the type.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    grown: String,
    typed: String,
}

const IFACE: &str = "package a

type I interface {
	Run()
}
";
const USER: &str = "package a

func F() {}
";
const TYPE: &str = "
type C struct{}

func (C) Run() {}
";
/// A file whose base has `old`: one side replaces it with `new`, the other
/// adds `added` at the end.
fn edited(path: &'static str, base: &str, (old, new): (&str, &str), added: &str) -> File {
    assert!(base.contains(old), "{old:?} is not in\n{base}");
    File {
        path,
        base: base.to_string(),
        grown: base.replacen(old, new, 1),
        typed: format!("{base}{added}"),
    }
}

/// A file only the type's side changes.
fn typed(path: &'static str, base: &str, added: &str) -> File {
    edited(path, base, ("", ""), added)
}

/// A file whose interface gains the method `Stop`.
fn grows(path: &'static str, iface: &str) -> File {
    edited(path, iface, ("\tRun()\n", "\tRun()\n\tStop()\n"), "")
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
        let text = merge(f, &f.grown, &f.typed);
        assert_eq!(text, merge(f, &f.typed, &f.grown), "{name}");
        for src in [&f.base, &f.grown, &f.typed, &text] {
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

/// Every finding, of any kind, when `side` adds the method.
fn findings(name: &str, files: &[File], side: MergeSide) -> Vec<Finding> {
    findings_in(name, files, side, None)
}

/// [`findings`], with the files that the merge left alone.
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
                MergeSide::Ours => (&f.grown, &f.typed),
                MergeSide::Theirs => (&f.typed, &f.grown),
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

fn assert_found(name: &str, files: &[File], path: &str, message: &str) {
    for side in SIDES {
        let want = finding(path, message, side);
        assert_eq!(findings(name, files, side), [want], "{name}");
    }
}

fn not_found(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        for side in SIDES {
            assert_eq!(findings(name, &files, side), [], "{name} ({side:?})");
        }
    }
}

/// `I` gains `Stop` while the other side adds `added` to `u.go`.
fn with(added: &str) -> Vec<File> {
    vec![grows("i.go", IFACE), typed("u.go", USER, added)]
}

/// [`with`], after `TYPE`: `uses` starts at line 9 of `u.go`.
fn using(uses: &str) -> Vec<File> {
    with(&format!("{TYPE}{uses}"))
}

const LACKS: &str = "`I` gained method `Stop` in {grower}, but `C` from {author} is used as it \
                     (line {line}) and lacks it";

/// The smallest function with the use: `x = C{}` is line 11 of `u.go`.
const ASSIGN: &str = "\nfunc U() {\n\tvar x I\n\tx = C{}\n\tx.Run()\n}\n";

/// A new function with `body`, which starts at line 10 of `u.go`.
fn body(body: &str) -> Vec<File> {
    using(&format!("\nfunc U() {{\n{body}}}\n"))
}

// ---------------------------------------------------------------- Reported

#[test]
fn an_assignment_to_a_local_variable_is_reported() {
    let on_pointer = TYPE.replace("(C)", "(c *C)");
    let cases = vec![
        ("literal", using(ASSIGN), 11),
        ("pointer", body("\tvar x I\n\tx = &C{}\n\t_ = x\n"), 11),
        (
            "nil pointer",
            body("\tvar x I\n\tx = (*C)(nil)\n\t_ = x\n"),
            11,
        ),
        (
            "pointer receiver",
            with(&format!("{on_pointer}{}", ASSIGN.replace("C{}", "&C{}"))),
            11,
        ),
        (
            "one of two names",
            body("\tvar x, y I\n\ty = C{}\n\t_, _ = x, y\n"),
            11,
        ),
        (
            "in a group",
            body("\tvar (\n\t\tn int\n\t\tx I\n\t)\n\tx = C{}\n\t_, _ = n, x\n"),
            14,
        ),
        (
            "declared with a value",
            body("\tvar x I = nil\n\tx = C{}\n\t_ = x\n"),
            11,
        ),
        (
            "in a nested block",
            body("\tvar x I\n\tif true {\n\t\tx = C{}\n\t}\n\t_ = x\n"),
            12,
        ),
        (
            "in a closure",
            body("\tvar x I\n\tfunc() {\n\t\tx = C{}\n\t}()\n\t_ = x\n"),
            12,
        ),
        (
            "all in a case",
            body("\tswitch {\n\tcase true:\n\t\tvar x I\n\t\tx = C{}\n\t\t_ = x\n\t}\n"),
            13,
        ),
        (
            "in a method",
            using("\ntype S int\n\nfunc (S) U() {\n\tvar x I\n\tx = C{}\n\t_ = x\n}\n"),
            13,
        ),
        (
            "in a package-level closure",
            using("\nvar G = func() {\n\tvar x I\n\tx = C{}\n\t_ = x\n}\n"),
            11,
        ),
        (
            "assigned twice",
            body("\tvar x I\n\tx = C{}\n\tx = &C{}\n\t_ = x\n"),
            11,
        ),
    ];
    for (name, files, line) in cases {
        let message = LACKS.replace("{line}", &line.to_string());
        assert_found(name, &files, "u.go", &message);
    }
}

#[test]
fn a_changed_signature_is_reported() {
    let files = vec![
        edited("i.go", IFACE, ("Run()", "Run(n int)"), ""),
        typed(
            "u.go",
            USER,
            &format!("{TYPE}{}", ASSIGN.replace("\tx.Run()\n", "\t_ = x\n")),
        ),
    ];
    let message = "`I` changed the signature of `Run` in {grower}, but `C` from {author} is used \
                   as it (line 11) and has the old one";
    assert_found("signature", &files, "u.go", message);
}

/// The bead's own case, where base has `C`.
fn go_impl_closure() -> Vec<File> {
    let base = "package b\n\ntype C struct{}\n\nfunc (C) A() {}\n\nfunc Z() int { return 0 }\n";
    let iface = "package b\n\ntype I interface {\n\tA()\n}\n";
    let mut user = typed("b/b.go", base, "");
    let new = "func Z() int {\n\tvar x I\n\tx = C{}\n\tx.A()\n\treturn 0\n}\n";
    user.typed = base.replace("func Z() int { return 0 }\n", new);
    assert_ne!(user.typed, base);
    vec![
        typed("go.mod", "module m\n\ngo 1.22\n", ""),
        edited("b/h.go", iface, ("\tA()\n", "\tA()\n\tB()\n"), ""),
        user,
    ]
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

/// The bead's own case, as `yonk check` runs it: with the repository's unchanged
/// files.
#[test]
fn a_type_of_base_is_reported_with_a_repository() {
    let message = "`I` gained method `B` in {grower}, but {author} assigns `C` to a variable of \
                   it (line 9) and `C` lacks it";
    let main = "package main\n\nimport \"m/b\"\n\nfunc main() { b.Z() }\n";
    let method = "package b\n\nfunc (C) B() {}\n";
    for side in SIDES {
        let found = |unchanged| {
            let repo = Repo(unchanged);
            findings_in("go-impl-closure", &go_impl_closure(), side, Some(&repo))
        };
        let want = finding("b/b.go", message, side);
        assert_eq!(found(vec![("main.go", main)]), [want]);
        assert_eq!(found(vec![("main.go", main), ("b/x.go", method)]), []);
    }
}

// ------------------------------------------------------------ Not reported

/// Without a repository, a file that the merge left alone may define `C.B`.
#[test]
fn a_type_of_base_is_not_reported_without_a_repository() {
    not_found(vec![("go-impl-closure", go_impl_closure())]);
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

/// `a_type_of_base_is_reported_with_a_repository` has the same merge, reported.
#[test]
fn a_type_of_base_is_silent_when_an_unchanged_file_is_unclear() {
    let alias = Repo(vec![("b/x.go", "package b\n\ntype D = C\n")]);
    let generate = Repo(vec![("b/x.go", "package b\n\n//go:generate stringer\n")]);
    let linux = "//go:build linux\n\npackage b\n\nfunc (C) B() {}\n";
    let constrained = Repo(vec![("b/x.go", linux)]);
    let cases: [(&str, &dyn RepoFiles); 5] = [
        ("alias of the type", &alias),
        ("`//go:generate`", &generate),
        ("method for Linux only", &constrained),
        ("directory that can't be listed", &Unlisted),
        ("file that can't be read", &Unreadable),
    ];
    for (name, repo) in cases {
        for side in SIDES {
            let found = findings_in(name, &go_impl_closure(), side, Some(repo));
            assert_eq!(found, [], "{name} ({side:?})");
        }
    }
}

/// [`go_impl_closure`] after `edit` changes `b/b.go`.
fn go_impl_closure_with(edit: impl Fn(&mut File)) -> Vec<File> {
    let mut files = go_impl_closure();
    edit(&mut files[2]);
    files
}

fn replace(text: &mut String, old: &str, new: &str) {
    assert!(text.contains(old), "{old:?} is not in\n{text}");
    *text = text.replacen(old, new, 1);
}

/// `a_type_of_base_is_reported_with_a_repository` has the same merge, reported.
#[test]
fn a_type_of_base_that_may_be_fine_is_silent_with_a_repository() {
    let decl = "type C struct{}\n";
    let method = "\nfunc (C) B() {}\n";
    let mut new_file = go_impl_closure();
    new_file.push(File {
        path: "b/c.go",
        base: String::new(),
        grown: format!("package b\n{method}"),
        typed: String::new(),
    });
    let cases = [
        (
            "the interface's side adds the method",
            go_impl_closure_with(|f| replace(&mut f.grown, decl, &format!("{decl}{method}"))),
        ),
        ("the interface's side adds it in a new file", new_file),
        (
            "an inner scope declares the variable again",
            go_impl_closure_with(|f| {
                let inner = "\t{\n\t\tvar x any\n\t\tx = C{}\n\t\t_ = x\n\t}\n\t_ = x\n";
                replace(&mut f.typed, "\tx = C{}\n\tx.A()\n", inner);
            }),
        ),
        (
            "the type embeds another",
            go_impl_closure_with(|f| {
                for text in [&mut f.base, &mut f.grown, &mut f.typed] {
                    replace(text, "struct{}", "struct{ D }");
                }
            }),
        ),
    ];
    for (name, files) in cases {
        for side in SIDES {
            let found = findings_in(name, &files, side, Some(&Repo(vec![])));
            assert_eq!(found, [], "{name} ({side:?})");
        }
    }
}

#[test]
fn another_variable_of_the_name_is_not_reported() {
    not_found(vec![
        (
            "`var` in an inner block",
            body("\tvar x I\n\t{\n\t\tvar x any\n\t\tx = C{}\n\t\t_ = x\n\t}\n\t_ = x\n"),
        ),
        (
            "`:=` in an inner block",
            body("\tvar x I\n\t{\n\t\tx := C{}\n\t\tx = C{}\n\t\t_ = x\n\t}\n\t_ = x\n"),
        ),
        (
            "parameter of a closure",
            body("\tvar x I\n\tfunc(x any) {\n\t\tx = C{}\n\t\t_ = x\n\t}(nil)\n\t_ = x\n"),
        ),
        (
            "result of a closure",
            body("\tvar x I\n\t_ = func() (x any) {\n\t\tx = C{}\n\t\treturn\n\t}\n\t_ = x\n"),
        ),
        (
            "`range`",
            body("\tvar x I\n\tfor _, x := range []any{1} {\n\t\tx = C{}\n\t\t_ = x\n\t}\n\t_ = x\n"),
        ),
        (
            "two types in two blocks",
            body("\t{\n\t\tvar x any\n\t\tx = C{}\n\t\t_ = x\n\t}\n\t{\n\t\tvar x I\n\t\t_ = x\n\t}\n"),
        ),
        (
            "assigned after the block",
            using("\nvar x any\n\nfunc U() {\n\t{\n\t\tvar x I\n\t\t_ = x\n\t}\n\tx = C{}\n}\n"),
        ),
        (
            "assigned before the declaration",
            using("\nvar x any\n\nfunc U() {\n\tx = C{}\n\tvar x I\n\t_ = x\n}\n"),
        ),
        ("blank", body("\tvar _ I\n\t_ = C{}\n")),
        ("variable of another type", body("\tvar x any\n\tx = C{}\n\t_ = x\n")),
        ("field", body("\tvar x struct{ f any }\n\tx.f = C{}\n\tvar f I\n\t_ = f\n")),
    ]);
}

#[test]
fn a_name_that_may_be_something_else_is_not_reported() {
    let generic = |func: &str| using(&ASSIGN.replace("func U()", func));
    not_found(vec![
        (
            "local type",
            body("\ttype C struct{ I }\n\tvar x I\n\tx = C{}\n\t_ = x\n"),
        ),
        (
            "local interface",
            body("\ttype I interface{ Run() }\n\tvar x I\n\tx = C{}\n\t_ = x\n"),
        ),
        ("generic function", generic("func U[T any]()")),
        (
            "method of a generic type",
            using(&format!(
                "\ntype S[T any] struct{{}}\n{}",
                ASSIGN.replace("func U()", "func (S[T]) U()")
            )),
        ),
    ]);
}

#[test]
fn a_type_with_an_unclear_method_set_is_not_reported() {
    let embeds = TYPE.replace("struct{}", "struct{ D }");
    let constrained = |path: &'static str| {
        let mut files = with(ASSIGN);
        files.push(typed(path, "package a\n", TYPE));
        files
    };
    let tagged = |i: usize| {
        let mut files = using(ASSIGN);
        let f = &mut files[i];
        for text in [&mut f.base, &mut f.grown, &mut f.typed] {
            *text = format!("//go:build linux\n\n{text}");
        }
        files
    };
    let mut generated = using(ASSIGN);
    generated.push(typed("g.go", "package a\n\n//go:generate stringer\n", ""));
    not_found(vec![
        (
            "embedded type",
            with(&format!(
                "{embeds}\ntype D struct{{}}\n\nfunc (D) Stop() {{}}\n{ASSIGN}"
            )),
        ),
        (
            "embedded type of another file",
            with(&format!("{embeds}{ASSIGN}")),
        ),
        ("type in a file for Linux", constrained("c_linux.go")),
        ("build constraint on the interface", tagged(0)),
        ("build constraint on the type", tagged(1)),
        ("`//go:generate`", generated),
    ]);
}

#[test]
fn a_file_that_does_not_parse_is_not_reported() {
    let files = using(ASSIGN);
    let merged = merged_all("broken file", &files);
    let broken = "package a\n\nfunc (C) Stop( {\n";
    for swap in [false, true] {
        let mut versions = Vec::new();
        for (f, merged) in files.iter().zip(&merged) {
            let (ours, theirs) = match swap {
                false => (&f.grown, &f.typed),
                true => (&f.typed, &f.grown),
            };
            versions.push(FileVersions {
                path: f.path,
                base: &f.base,
                ours,
                theirs,
                merged,
            });
        }
        assert_eq!(check_merge(&versions).len(), 1);
        versions.push(FileVersions {
            path: "x.go",
            base: "package a\n",
            ours: broken,
            theirs: "package a\n",
            merged: broken,
        });
        assert_eq!(check_merge(&versions), []);
    }
}

#[test]
fn a_problem_the_merge_did_not_cause_is_not_reported() {
    let mut one_side = using(ASSIGN);
    let user = one_side.remove(1);
    one_side.push(File {
        grown: user.typed,
        typed: user.base.clone(),
        ..user
    });
    let mut in_base = using(ASSIGN);
    in_base[1].base = in_base[1].typed.clone();
    in_base[1].grown = in_base[1].typed.clone();
    let lacks_run = TYPE.replace("Run", "Walk");
    let on_pointer = TYPE.replace("(C)", "(c *C)");
    not_found(vec![
        ("one side does both", one_side),
        ("base has the assignment", in_base),
        (
            "never implemented it",
            with(&format!("{lacks_run}{ASSIGN}")),
        ),
        (
            "value of a pointer receiver",
            with(&format!("{on_pointer}{ASSIGN}")),
        ),
        (
            "the type has the new method",
            with(&format!("{TYPE}\nfunc (C) Stop() {{}}\n{ASSIGN}")),
        ),
        (
            "the interface does not change",
            vec![
                typed("i.go", IFACE, ""),
                typed("u.go", USER, &format!("{TYPE}{ASSIGN}")),
            ],
        ),
    ]);
}
