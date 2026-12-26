//! A Go `//go:embed` one side adds of a glob after the other side deleted or
//! moved every file it matches (bead yonk-1lp83.393).
use std::cell::Cell;
use yonk_core::checks::{
    check_merge, check_merge_in, is_under_dir, FileVersions, Finding, FindingKind, MergeSide,
    RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that removes the
/// directory's files, on the side that adds the directive, and merged.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    removing: String,
    embedding: String,
    merged: String,
}

/// A file whose merged text is git's, which must be clean.
fn file(path: &'static str, base: &str, removing: &str, embedding: &str) -> File {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(base, ours, theirs, &Labels::default());
        assert_eq!(m.conflicts, 0, "{path}:\n{}", m.text);
        m.text
    };
    let merged = merge(removing, embedding);
    assert_eq!(merged, merge(embedding, removing), "{path}");
    File {
        path,
        base: base.into(),
        removing: removing.into(),
        embedding: embedding.into(),
        merged,
    }
}

/// A file the embedding side adds.
fn new(path: &'static str, text: &str) -> File {
    file(path, "", "", text)
}

/// A file the removing side adds.
fn moved(path: &'static str, text: &str) -> File {
    file(path, "", text, "")
}

/// A file the removing side deletes. Each has its own text, so that a moved
/// one is recognized.
fn gone(path: &'static str) -> File {
    let text = text_of(path);
    file(path, &text, "", &text)
}

fn text_of(path: &str) -> String {
    format!("the text of {path}\n")
}

const GO: &str = "a.go";
const A: &str = "t/a.tmpl";
const TMPL: &str = "t/*.tmpl";

/// A Go file that embeds `args`.
fn go(args: &str) -> String {
    format!("package m\n\nimport \"embed\"\n\n//go:embed {args}\nvar F embed.FS\n")
}

/// The files `removed`, and `a.go`, which embeds `args`.
fn with(args: &str, removed: &[&'static str]) -> Vec<File> {
    let mut files: Vec<File> = removed.iter().map(|p| gone(p)).collect();
    files.push(new(GO, &go(args)));
    files
}

/// `t/a.tmpl` removed, `a.go` embedding `t/*.tmpl`, and `more`.
fn tmpl_and(more: File) -> Vec<File> {
    let mut files = with(TMPL, &[A]);
    files.push(more);
    files
}

/// What the repository has besides the files of the merge.
#[derive(Clone, Copy, Default)]
struct Rest {
    /// Files neither side changed.
    unchanged: &'static [&'static str],
    /// Files ours emptied, so that they are still in its tree.
    emptied: &'static [&'static str],
    no_files_under: bool,
    no_files_named: bool,
    /// Whether `files_under` also has the changed files of our tree, as in
    /// `yonk check` of a merge commit.
    lists_changed: bool,
}

/// Our tree: `files_under` leaves out the changed files (unless
/// `lists_changed`), `files_named` does not.
struct Repo {
    unchanged: Vec<String>,
    changed: Vec<String>,
    rest: Rest,
    listed: Cell<usize>,
}

impl RepoFiles for Repo {
    fn files_named(&self, names: &[String]) -> Option<Vec<String>> {
        let named = |p: &&String| names.iter().any(|n| p.rsplit('/').next() == Some(n));
        let all = self.unchanged.iter().chain(&self.changed);
        (!self.rest.no_files_named).then(|| all.filter(named).cloned().collect())
    }

    fn files_under(&self, dir: &str) -> Option<Vec<String>> {
        self.listed.set(self.listed.get() + 1);
        let under = |p: &&String| is_under_dir(p, dir);
        let changed = self.changed.iter().filter(|_| self.rest.lists_changed);
        let all = self.unchanged.iter().chain(changed);
        (!self.rest.no_files_under).then(|| all.filter(under).cloned().collect())
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        vec![None; paths.len()]
    }
}

fn versions(files: &[File], side: MergeSide) -> Vec<FileVersions<'_>> {
    files
        .iter()
        .map(|f| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.removing, &f.embedding),
                MergeSide::Theirs => (&f.embedding, &f.removing),
            };
            FileVersions {
                path: f.path,
                base: &f.base,
                ours,
                theirs,
                merged: &f.merged,
            }
        })
        .collect()
}

/// Every finding, of any kind, when `side` removes the files, and how often
/// the files of a directory were listed.
fn findings(files: &[File], side: MergeSide, rest: Rest) -> (Vec<Finding>, usize) {
    let versions = versions(files, side);
    let ours = versions.iter().filter(|f| !f.ours.is_empty());
    let repo = Repo {
        unchanged: rest.unchanged.iter().map(|p| p.to_string()).collect(),
        changed: ours
            .map(|f| f.path)
            .chain(rest.emptied.iter().copied())
            .map(str::to_string)
            .collect(),
        rest,
        listed: Cell::new(0),
    };
    let found = check_merge_in(&versions, &repo);
    (found, repo.listed.get())
}

/// Exactly one finding, in `path`, of the glob `pattern`, in both side orders.
/// `what` is what the removing side did.
fn assert_reported(
    files: &[File],
    unchanged: &'static [&'static str],
    path: &str,
    pattern: &str,
    what: &str,
) {
    for side in SIDES {
        let (s, o) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.into()),
            // Not `BothEdited`: `yonk check` exits 2.
            kind: FindingKind::BrokenReference,
            symbol: pattern.into(),
            side: Some(side),
            message: format!("{s} {what}, but {o} added a `//go:embed` of `{pattern}`"),
        };
        for lists_changed in [false, true] {
            let rest = Rest {
                unchanged,
                lists_changed,
                ..Rest::default()
            };
            let got = findings(files, side, rest);
            let name = format!("{pattern}: {what} ({side:?}, {lists_changed})");
            assert_eq!(got, (vec![want.clone()], 1), "{name}");
        }
    }
}

fn assert_removed(files: &[File], unchanged: &'static [&'static str], pattern: &str) {
    let what = format!("removed every file that matches `{pattern}`");
    assert_reported(files, unchanged, GO, pattern, &what);
}

fn no_finding(name: &str, files: &[File], rest: Rest) {
    for side in SIDES {
        for lists_changed in [false, true] {
            let rest = Rest {
                lists_changed,
                ..rest
            };
            let (found, _) = findings(files, side, rest);
            assert_eq!(found, [], "{name} ({side:?}, {lists_changed})");
        }
    }
}

fn no_findings(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        no_finding(name, &files, Rest::default());
    }
}

fn unchanged(unchanged: &'static [&'static str]) -> Rest {
    Rest {
        unchanged,
        ..Rest::default()
    }
}

#[test]
fn a_glob_whose_only_file_was_renamed_names_the_new_one() {
    let base = "package b\n\nimport \"embed\"\n\n//go:embed x.txt\nvar X embed.FS\n";
    let added = format!("{base}\n//go:embed t/*.tmpl\nvar T embed.FS\n");
    let bead = [
        file("b/t/a.tmpl", "a\n", "", "a\n"),
        moved("b/v/a.html", "a\n"),
        file("b/b.go", base, base, &added),
    ];
    let rest = &["go.mod", "b/x.txt"];
    let what = "renamed `b/t/a.tmpl` to `b/v/a.html`";
    assert_reported(&bead, rest, "b/b.go", "b/t/*.tmpl", what);
    assert_eq!(
        findings(&bead, MergeSide::Ours, unchanged(rest)).0[0].message,
        "ours renamed `b/t/a.tmpl` to `b/v/a.html`, but theirs added a `//go:embed` of `b/t/*.tmpl`"
    );
    // Still in the directory, but the glob does not match the new name.
    let files = tmpl_and(moved("t/a.html", &text_of(A)));
    assert_reported(&files, &[], GO, TMPL, "renamed `t/a.tmpl` to `t/a.html`");
}

#[test]
fn a_glob_whose_files_were_all_moved_names_the_new_directory() {
    let mut files = with(TMPL, &[A, "t/b.tmpl"]);
    files.push(moved("v/a.tmpl", &text_of(A)));
    assert_removed(&files, &[], TMPL);
    files.push(moved("v/b.tmpl", &text_of("t/b.tmpl")));
    let what = "moved every file that matches `t/*.tmpl` to `v`";
    assert_reported(&files, &["t/x.md"], GO, TMPL, what);
}

#[test]
fn a_glob_whose_files_were_all_removed_is_reported() {
    let others = &["go.mod", "t/x.md", "t/a.tmpl.bak", "a.tmpl", "t2/a.tmpl", "t/s/a.tmpl"];
    assert_removed(&with(TMPL, &[A]), others, TMPL);
    assert_removed(&with(TMPL, &[A, "t/b.tmpl", "t/x.md"]), &[], TMPL);
    for args in ["\"t/*.tmpl\"", "`t/*.tmpl`", "all:t/*.tmpl", "x.txt t/*.tmpl"] {
        assert_removed(&with(args, &[A]), &["x.txt"], TMPL);
    }
    assert_removed(&with("t/*", &[A]), &["a.tmpl"], "t/*");
    let files = with("t/a*b*.tmpl", &["t/a-b-c.tmpl"]);
    assert_removed(&files, &["t/a-c.tmpl"], "t/a*b*.tmpl");
    assert_removed(&with("s/t/*.tmpl", &["s/t/a.tmpl"]), &[A], "s/t/*.tmpl");
    // `*` also matches a leading `.` or `_`.
    assert_removed(&with(TMPL, &["t/.a.tmpl", "t/_a.tmpl"]), &[], TMPL);
    // Go embeds the files of a directory that the glob matches.
    assert_removed(&with("t/*", &["t/s/a.txt", "t/s/d/b.txt"]), &[], "t/*");
    // Moved from `check_embed_go_directory.rs`.
    assert_removed(&with("web/*", &["web/x.txt"]), &[], "web/*");
}

#[test]
fn a_glob_that_still_matches_is_not_reported() {
    let tmpl = with(TMPL, &[A]);
    for left in [&["t/b.tmpl"] as &[_], &["t/.a.tmpl"], &["t/d.tmpl/x.txt"]] {
        no_finding(left[0], &tmpl, unchanged(left));
    }
    let star = with("t/*", &["t/s/a.txt"]);
    no_finding("a subdirectory", &star, unchanged(&["t/s/b.txt"]));
    no_findings(vec![
        ("the embedding side adds one", tmpl_and(new("t/b.tmpl", "b\n"))),
        ("the removing side adds one", tmpl_and(moved("t/b.tmpl", "b\n"))),
        ("renamed to one", tmpl_and(moved("t/b.tmpl", &text_of(A)))),
        ("a new empty file", tmpl_and(new("t/b.tmpl", ""))),
        ("edited", tmpl_and(file("t/b.tmpl", "b\n", "c\n", "b\n"))),
    ]);
    let emptied = Rest {
        emptied: &[A],
        ..Rest::default()
    };
    for lists_changed in [false, true] {
        let rest = Rest {
            lists_changed,
            ..emptied
        };
        assert_eq!(findings(&tmpl, MergeSide::Ours, rest).0, []);
    }
}

#[test]
fn other_globs_are_not_reported() {
    for args in [
        "t/?.tmpl",
        "t/[a].tmpl",
        "t/[a]*.tmpl",
        "\"t/\\*.tmpl\"",
        "t/\\a*.tmpl",
        "*/a.tmpl",
        "*/*.tmpl",
        "*.tmpl",
        "*",
        "./t/*.tmpl",
        "../t/*.tmpl",
        "t//*.tmpl",
    ] {
        no_finding(args, &with(args, &[A, "a.tmpl"]), Rest::default());
    }
}

#[test]
fn a_directory_that_is_not_known_is_not_reported() {
    let files = with(TMPL, &[A]);
    let no_files_under = Rest {
        no_files_under: true,
        ..Rest::default()
    };
    no_finding("files_under", &files, no_files_under);
    let no_files_named = Rest {
        no_files_named: true,
        ..Rest::default()
    };
    no_finding("files_named", &files, no_files_named);
    for side in SIDES {
        assert_eq!(check_merge(&versions(&files, side)), [], "{side:?}");
    }
}

#[test]
fn what_was_broken_before_is_not_reported() {
    let text = go(TMPL);
    let more = format!("{text}\nfunc f() {{}}\n");
    let b_go = |args| {
        let text = go(args);
        tmpl_and(file("b.go", &text, &text, &text))
    };
    no_findings(vec![
        (
            "base embeds it",
            vec![gone(A), file(GO, &text, &text, &more)],
        ),
        ("the removing side has the glob too", b_go(TMPL)),
        ("the removing side has another glob", b_go("t/a*")),
        ("the removing side embeds the file", b_go(A)),
        ("the removing side embeds the directory", b_go("t")),
        (
            "the removing side's Go file can't be read",
            tmpl_and(moved("b.go", "package m\n\nfunc f( {\n\n//go:embed t/*\n")),
        ),
    ]);
    // What the removing side embeds elsewhere does not matter.
    assert_removed(&b_go("v/*.tmpl t/*.md t/x.md"), &["v/a.tmpl", "t/x.md"], TMPL);
}

#[test]
fn a_change_on_one_side_only_is_not_reported() {
    let text = go(TMPL);
    no_findings(vec![
        ("removal only", vec![gone(A)]),
        ("embed only", vec![new(GO, &text)]),
        ("one side does both", vec![gone(A), file(GO, "", &text, "")]),
        (
            "both sides remove the file",
            vec![file(A, "a\n", "", ""), new(GO, &text)],
        ),
        (
            "each side removes one",
            tmpl_and(file("t/b.tmpl", "b\n", "b\n", "")),
        ),
    ]);
}

#[test]
fn anything_unclear_is_not_reported() {
    no_findings(vec![
        ("ignored now", tmpl_and(moved(".gitignore", "*.tmpl\n"))),
        ("ignored by the other", tmpl_and(new(".gitignore", "t\n"))),
        ("in the directory", tmpl_and(moved("t/.gitignore", "*\n"))),
        ("now a file", tmpl_and(moved("t", "x\n"))),
        ("go.mod in the merge", tmpl_and(new("t/go.mod", "module t\n"))),
        // Go rejects a matched directory with only such names.
        ("hidden", with("t/*", &["t/s/.keep"])),
        ("one hidden", with("t/*", &["t/s/a.txt", "t/s/_d/b.txt"])),
    ]);
    let tmpl = with(TMPL, &[A]);
    for rest in [&["t/.gitignore"] as &[_], &["t/go.mod"]] {
        no_finding(rest[0], &tmpl, unchanged(rest));
    }
    let star = with("t/*", &["t/s/a.txt"]);
    no_finding("hidden left", &star, unchanged(&["t/s/.keep"]));
}

#[test]
fn nothing_is_listed_without_both_changes() {
    let text = go(TMPL);
    let more = format!("{text}\nfunc f() {{}}\n");
    for (name, files) in [
        ("another file deleted", with(TMPL, &["t/x.md"])),
        ("in base", vec![gone(A), file(GO, &text, &text, &more)]),
        ("no deletion", vec![new(GO, &text)]),
    ] {
        for side in SIDES {
            let got = findings(&files, side, unchanged(&["t/b.tmpl"]));
            assert_eq!(got, (vec![], 0), "{name} ({side:?})");
        }
    }
}
