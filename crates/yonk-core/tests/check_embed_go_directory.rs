//! A Go `//go:embed` one side adds of a directory whose files the other side
//! all deletes or moves (bead yonk-1lp83.143).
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

/// `web/x.txt` removed, `a.go` embedding `web`, and `more`.
fn web_and(more: File) -> Vec<File> {
    let mut files = with("web", &["web/x.txt"]);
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

/// Exactly one finding, in `path`, of the directory `dir`, in both side
/// orders. `what` and `of` complete the message.
fn assert_message(files: &[File], rest: Rest, path: &str, dir: &str, what: &str, of: &str) {
    for side in SIDES {
        let (s, o) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.into()),
            // Not `BothEdited`: `yonk check` exits 2.
            kind: FindingKind::BrokenReference,
            symbol: dir.into(),
            side: Some(side),
            message: format!("{s} {what}, but {o} added a `//go:embed` of {of}"),
        };
        for lists_changed in [false, true] {
            let rest = Rest {
                lists_changed,
                ..rest
            };
            let got = findings(files, side, rest);
            let name = format!("{what} ({side:?}, {lists_changed})");
            assert_eq!(got, (vec![want.clone()], 1), "{name}");
        }
    }
}

fn assert_moved(files: &[File], path: &str, dir: &str, to: &str) {
    let what = format!("moved every file of `{dir}` to `{to}`");
    let of = format!("`{dir}`");
    assert_message(files, Rest::default(), path, dir, &what, &of);
}

fn assert_removed(files: &[File], unchanged: &'static [&'static str], path: &str, dir: &str) {
    let what = format!("removed every file Go embeds from `{dir}`");
    let rest = Rest {
        unchanged,
        ..Rest::default()
    };
    assert_message(files, rest, path, dir, &what, "it");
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

#[test]
fn an_embed_of_a_moved_directory_names_the_new_one() {
    let base = "package m\n";
    let bead = [
        gone("web/x.txt"),
        moved("site/x.txt", &text_of("web/x.txt")),
        file(GO, base, base, &go("web")),
    ];
    assert_moved(&bead, GO, "web", "site");
    assert_eq!(
        findings(&bead, MergeSide::Theirs, Rest::default()).0[0].message,
        "theirs moved every file of `web` to `site`, but ours added a `//go:embed` of `web`"
    );

    let mut files = with("web", &["web/x.txt", "web/sub/y.txt"]);
    files.push(moved("b/site/x.txt", &text_of("web/x.txt")));
    files.push(moved("b/site/sub/y.txt", &text_of("web/sub/y.txt")));
    assert_moved(&files, GO, "web", "b/site");
}

#[test]
fn an_embed_of_an_emptied_directory_is_reported() {
    let web = |more| {
        let mut files = with("web", &["web/x.txt", "web/y.txt"]);
        files.extend(more);
        files
    };
    let x = || moved("site/x.txt", &text_of("web/x.txt"));
    let y = |path| moved(path, &text_of("web/y.txt"));
    for files in [
        web(vec![]),
        web(vec![x()]),
        web(vec![x(), y("other/y.txt")]),
        web(vec![x(), y("site/z.txt")]),
        web(vec![x(), moved("site/y.txt", "edited\n")]),
        web(vec![moved("x.txt", &text_of("web/x.txt")), y("y.txt")]),
    ] {
        assert_removed(&files, &["go.mod", "web2/x.txt", "b/web/x.txt"], GO, "web");
    }
}

#[test]
fn paths_are_relative_to_the_go_file() {
    assert_removed(&with("web", &["web/sub/x.txt"]), &[], GO, "web");
    let files = with("web/sub", &["web/sub/x.txt"]);
    assert_removed(&files, &["web/y.txt"], GO, "web/sub");
    let files = with("static/web", &["static/web/x.txt"]);
    assert_removed(&files, &[], GO, "static/web");

    let below = |dir| vec![gone(dir), new("a/b.go", &go("web"))];
    let modules = &["go.mod", "a/go.mod", "c/go.mod"];
    assert_removed(&below("a/web/x.txt"), modules, "a/b.go", "a/web");
    no_finding("elsewhere", &below("web/x.txt"), Rest::default());
}

#[test]
fn files_go_leaves_out_do_not_count() {
    let left = &["web/.keep", "web/_x", "web/_d/y.txt", "web/s/.d/y.txt"];
    assert_removed(&with("web", &["web/x.txt"]), left, GO, "web");
    assert_removed(&with("all:web", &["web/x.txt"]), &[], GO, "web");
    assert_removed(&with("all:web", &["web/.keep"]), &[], GO, "web");
    // Named both ways, the pattern without `all:` matches nothing.
    assert_removed(&with("all:web web", &["web/x.txt"]), left, GO, "web");
    // The name of the directory itself does not matter.
    assert_removed(&with("_web", &["_web/x.txt"]), &[], GO, "_web");
}

#[test]
fn a_directory_with_a_file_left_is_not_reported() {
    let web = with("web", &["web/x.txt"]);
    let all = with("all:web", &["web/x.txt"]);
    for (name, files, unchanged) in [
        ("unchanged", &web, &["web/y.txt"] as &[_]),
        ("in a subdirectory", &web, &["web/sub/y.txt"]),
        ("all: and .keep", &all, &["web/.keep"]),
        ("all: and _d", &all, &["web/_d/y.txt"]),
    ] {
        let rest = Rest {
            unchanged,
            ..Rest::default()
        };
        no_finding(name, files, rest);
    }
    no_findings(vec![
        ("the embedding side adds one", web_and(new("web/y.txt", "y\n"))),
        ("the removing side adds one", web_and(moved("web/y.txt", "y\n"))),
        ("a new empty file", web_and(new("web/y.txt", ""))),
        ("edited", web_and(file("web/y.txt", "y\n", "z\n", "y\n"))),
        ("now a file", web_and(moved("web", "x\n"))),
        ("now an empty file", web_and(moved("web", ""))),
    ]);
}

#[test]
fn a_directory_that_is_not_known_is_not_reported() {
    let web = with("web", &["web/x.txt"]);
    // `files_under` also gives `None` for a submodule below the directory.
    let no_files_under = Rest {
        no_files_under: true,
        ..Rest::default()
    };
    no_finding("files_under", &web, no_files_under);
    let no_files_named = Rest {
        no_files_named: true,
        ..Rest::default()
    };
    no_finding("files_named", &web, no_files_named);
    for side in SIDES {
        assert_eq!(check_merge(&versions(&web, side)), [], "{side:?}");
    }
    // An emptied file can be embedded.
    let emptied = Rest {
        emptied: &["web/x.txt"],
        ..Rest::default()
    };
    for lists_changed in [false, true] {
        let rest = Rest {
            lists_changed,
            ..emptied
        };
        assert_eq!(findings(&web, MergeSide::Ours, rest).0, []);
    }
}

#[test]
fn globs_are_not_reported() {
    for args in ["web/*", "we?", "*", "[w]eb", ".", "./web", "web/"] {
        no_finding(args, &with(args, &["web/x.txt"]), Rest::default());
    }
}

#[test]
fn a_directory_that_may_be_generated_is_not_reported() {
    let nested = |path| {
        let mut files = vec![gone("a/web/x.txt"), new("b.go", &go("a/web"))];
        files.push(moved(path, "web\n"));
        files
    };
    no_findings(vec![
        ("removing side", web_and(moved(".gitignore", "web\n"))),
        ("embedding side", web_and(new(".gitignore", "web\n"))),
        ("root", nested(".gitignore")),
        ("beside the directory", nested("a/.gitignore")),
        ("in the directory", web_and(moved("web/.gitignore", "*\n"))),
    ]);
    let unchanged = Rest {
        unchanged: &["web/.gitignore"],
        ..Rest::default()
    };
    no_finding("unchanged", &with("web", &["web/x.txt"]), unchanged);
    let elsewhere = web_and(moved("b/.gitignore", "web\n"));
    assert_removed(&elsewhere, &[".gitignore"], GO, "web");
}

#[test]
fn a_directory_of_another_module_is_not_reported() {
    let files = with("a/web", &["a/web/x.txt"]);
    for unchanged in [&["a/go.mod"] as &[_], &["a/web/_d/go.mod"]] {
        let rest = Rest {
            unchanged,
            ..Rest::default()
        };
        no_finding(unchanged[0], &files, rest);
    }
    let mut files = files;
    files.push(gone("a/go.mod"));
    no_finding("in the merge", &files, Rest::default());
}

#[test]
fn a_change_on_one_side_only_is_not_reported() {
    let text = go("web");
    no_findings(vec![
        ("removal only", vec![gone("web/x.txt")]),
        ("embed only", vec![new(GO, &text)]),
        (
            "one side does both",
            vec![gone("web/x.txt"), file(GO, "", &text, "")],
        ),
        (
            "both sides remove the files",
            vec![file("web/x.txt", "x\n", "", ""), new(GO, &text)],
        ),
        (
            "both sides remove one of the files",
            web_and(file("web/y.txt", "y\n", "", "")),
        ),
        (
            "each side removes one",
            web_and(file("web/y.txt", "y\n", "y\n", "")),
        ),
        ("another directory", with("web", &["web2/x.txt"])),
    ]);
}

#[test]
fn what_was_broken_before_is_not_reported() {
    let text = go("web");
    let more = format!("{text}\nfunc f() {{}}\n");
    let all = go("web all:web");
    let broken = "package m\n\nfunc f( {\n\n//go:embed web\n";
    let sub = go("web/x.txt");
    no_findings(vec![
        (
            "base embeds it",
            vec![gone("web/x.txt"), file(GO, &text, &text, &more)],
        ),
        (
            "base embeds it without all:",
            vec![gone("web/x.txt"), file(GO, &text, &text, &all)],
        ),
        (
            "the removing side embeds it too",
            web_and(file("b.go", &text, &text, &text)),
        ),
        (
            "the removing side embeds a file of it",
            web_and(file("b.go", &sub, &sub, &sub)),
        ),
        (
            "the removing side's Go file can't be read",
            web_and(moved("b.go", broken)),
        ),
        ("nothing Go embeds was there", with("web", &["web/.keep"])),
    ]);
}
