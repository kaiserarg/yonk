//! A Go `//go:embed` one side adds of a file the other side deletes or
//! renames (bead yonk-4bqjw).
use std::cell::RefCell;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

/// One file: its path, and its text in base, on the side that deletes the
/// embedded file, on the side that adds the directive, and merged.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    deleting: String,
    embedding: String,
    merged: String,
}

/// A file whose merged text is git's, which must be clean.
fn file(path: &'static str, base: &str, deleting: &str, embedding: &str) -> File {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(base, ours, theirs, &Labels::default());
        assert_eq!(m.conflicts, 0, "{path}:\n{}", m.text);
        m.text
    };
    let merged = merge(deleting, embedding);
    assert_eq!(merged, merge(embedding, deleting), "{path}");
    File {
        path,
        base: base.into(),
        deleting: deleting.into(),
        embedding: embedding.into(),
        merged,
    }
}

/// A file the embedding side adds.
fn new(path: &'static str, text: &str) -> File {
    file(path, "", "", text)
}

const TEXT: &str = "hello\nworld\n";

/// A file the deleting side deletes.
fn gone(path: &'static str) -> File {
    file(path, TEXT, "", TEXT)
}

const T: &str = "a/t.txt";
const B: &str = "a/b.go";

/// A Go file that embeds `args`.
fn go(args: &str) -> String {
    format!("package a\n\nimport _ \"embed\"\n\n//go:embed {args}\nvar T string\n")
}

/// `a/t.txt` deleted, and `text` in the new file `a/b.go`.
fn with(text: &str) -> Vec<File> {
    vec![gone(T), new(B, text)]
}

/// Every finding, of any kind, when `side` deletes the file.
fn findings(files: &[File], side: MergeSide) -> Vec<Finding> {
    findings_in(files, side, None)
}

/// [`findings`], with a repository to look files up in.
fn findings_in(files: &[File], side: MergeSide, repo: Option<&Repo>) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|f| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (&f.deleting, &f.embedding),
                MergeSide::Theirs => (&f.embedding, &f.deleting),
            };
            FileVersions {
                path: f.path,
                base: &f.base,
                ours,
                theirs,
                merged: &f.merged,
            }
        })
        .collect();
    match repo {
        Some(repo) => check_merge_in(&versions, repo),
        None => check_merge(&versions),
    }
}

/// Our tree, which has `a/t.txt` with this text or not at all, recording what
/// is read.
struct Repo {
    text: Option<&'static str>,
    reads: RefCell<Vec<String>>,
}

impl RepoFiles for Repo {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        self.reads.borrow_mut().extend_from_slice(paths);
        paths
            .iter()
            .map(|p| self.text.filter(|_| p == T).map(str::to_string))
            .collect()
    }
}

/// Exactly one finding, in `path`, of the file `symbol`, in both side orders.
/// `what` and `of` complete the message.
fn assert_message(name: &str, files: &[File], path: &str, symbol: &str, what: &str, of: &str) {
    for side in SIDES {
        let (s, o) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.into()),
            // Not `BothEdited`: `yonk check` exits 2.
            kind: FindingKind::BrokenReference,
            symbol: symbol.into(),
            side: Some(side),
            message: format!("{s} {what}, but {o} added a `//go:embed` of {of}"),
        };
        assert_eq!(findings(files, side), [want], "{name} ({side:?})");
    }
}

fn assert_deleted(name: &str, files: &[File], path: &str, symbol: &str) {
    let what = format!("deleted `{symbol}`");
    assert_message(name, files, path, symbol, &what, "it");
}

fn no_finding(cases: Vec<(&str, Vec<File>)>) {
    for (name, files) in cases {
        for side in SIDES {
            assert_eq!(findings(&files, side), [], "{name} ({side:?})");
        }
    }
}

#[test]
fn an_embed_of_a_deleted_file_is_reported() {
    let mut files = with(&go("t.txt"));
    files.push(file("a/a.go", "package a\n", "package a\n", "package a\n"));
    assert_deleted("bead", &files, B, T);
    assert_eq!(
        findings(&files, MergeSide::Theirs)[0].message,
        "theirs deleted `a/t.txt`, but ours added a `//go:embed` of it"
    );
}

#[test]
fn an_embed_of_a_renamed_file_names_the_new_path() {
    let mut files = with(&go("t.txt"));
    files.push(file("a/u.txt", "", TEXT, ""));
    let (what, of) = ("renamed `a/t.txt` to `a/u.txt`", "`a/t.txt`");
    assert_message("rename", &files, B, T, what, of);

    // Two copies: which one is the file is not known.
    files.push(file("a/v.txt", "", TEXT, ""));
    assert_deleted("two copies", &files, B, T);

    let mut files = with(&go("t.txt"));
    files.push(file("a/u.txt", "", "other\n", ""));
    assert_deleted("another new file", &files, B, T);
}

#[test]
fn every_way_to_write_the_directive_is_reported() {
    for (name, text) in [
        ("quoted", go("\"t.txt\"")),
        ("backquoted", go("`t.txt`")),
        ("all:", go("all:t.txt")),
        ("quoted all:", go("\"all:t.txt\"")),
        ("tabs", go("\tx.txt\tt.txt")),
        ("after a glob", go("*.md t.txt")),
        ("CRLF", go("t.txt").replace('\n', "\r\n")),
        ("no final newline", go("t.txt").trim_end().to_string()),
        (
            "in a group",
            "package a\n\nimport (\n\t\"embed\"\n\t\"fmt\"\n)\n\nvar (\n\tn int\n\n\t//go:embed t.txt\n\tF embed.FS\n)\n\nfunc f() { fmt.Println(n, F) }\n".into(),
        ),
        (
            "comments between",
            "package a\n\nimport _ `embed`\n\n//go:embed t.txt\n// T is the text.\n\nvar T string\n".into(),
        ),
        (
            "two lines",
            "package a\n\nimport \"embed\"\n\n//go:embed t.txt\n//go:embed x.txt\nvar T embed.FS\n".into(),
        ),
    ] {
        assert_deleted(name, &with(&text), B, T);
    }
}

#[test]
fn each_deleted_file_of_one_directive_is_reported() {
    let text = go("t.txt u.txt").replace("var T string", "var T embed.FS");
    let text = text.replace("import _", "import");
    let files = [gone(T), gone("a/u.txt"), new(B, &text)];
    for side in SIDES {
        let found = findings(&files, side);
        let got: Vec<_> = found
            .iter()
            .map(|f| (f.kind, f.side, f.symbol.as_str()))
            .collect();
        let want = |symbol| (FindingKind::BrokenReference, Some(side), symbol);
        assert_eq!(got, [want(T), want("a/u.txt")], "{side:?}");
    }
}

#[test]
fn paths_are_relative_to_the_go_file() {
    let files = [gone("a/sub/t.txt"), new(B, &go("sub/t.txt"))];
    assert_deleted("subdirectory", &files, B, "a/sub/t.txt");
    let files = [gone("t.txt"), new("b.go", &go("t.txt"))];
    assert_deleted("root", &files, "b.go", "t.txt");
    let files = [gone("a/two words.txt"), new(B, &go("\"two words.txt\""))];
    assert_deleted("space", &files, B, "a/two words.txt");
    let files = [gone("a/é.txt"), new(B, &go("é.txt"))];
    assert_deleted("not ASCII", &files, B, "a/é.txt");
    no_finding(vec![(
        "same name elsewhere",
        vec![gone("t.txt"), gone("c/t.txt"), new(B, &go("t.txt"))],
    )]);
}

#[test]
fn an_embed_added_to_an_existing_file_is_reported() {
    let base = "package a\n\nimport _ \"embed\"\n\nvar T string\n\nfunc f() {}\n";
    let added = base.replace("var T", "//go:embed t.txt\nvar T");
    let files = [gone(T), file(B, base, base, &added)];
    assert_deleted("new directive", &files, B, T);

    let edited = base.replace("func f() {}", "func f() { f() }");
    let files = [gone(T), file(B, base, &edited, &added)];
    assert_deleted("both sides edit", &files, B, T);

    let (one, two) = (go("x.txt"), go("x.txt t.txt"));
    let files = [gone(T), file(B, &one, &one, &two)];
    assert_deleted("second argument", &files, B, T);

    let two = format!("{one}\n//go:embed t.txt\nvar U string\n");
    let files = [gone(T), file(B, &one, &one, &two)];
    assert_deleted("second variable", &files, B, T);
}

#[test]
fn globs_and_directories_are_not_reported() {
    let kept = || file("a/u.txt", TEXT, "hi\nworld\n", TEXT);
    let sub = |args: &str| vec![gone("a/sub/t.txt"), new(B, &go(args))];
    let mut left = sub("sub");
    left.push(file("a/sub/u.txt", TEXT, "hi\nworld\n", TEXT));
    let mut glob = with(&go("*.txt"));
    glob.push(kept());
    no_finding(vec![
        ("glob with a match left", glob),
        ("directory with files left", left),
        // The files left may be ones the merge doesn't have.
        ("glob", with(&go("*.txt"))),
        ("question mark", with(&go("?.txt"))),
        ("class", with(&go("[t].txt"))),
        ("directory", sub("sub")),
        ("all: directory", sub("all:sub")),
    ]);
}

#[test]
fn a_file_that_may_still_be_there_is_not_reported() {
    let and = |f: File| {
        let mut files = with(&go("t.txt"));
        files.push(f);
        files
    };
    no_finding(vec![
        ("ignored", and(file("a/.gitignore", "", "t.txt\n", ""))),
        (
            "ignored at the root",
            and(file(".gitignore", "x\n", "x\n*.txt\n", "x\n")),
        ),
        ("now a directory", and(file("a/t.txt/x", "", TEXT, ""))),
    ]);
    for (name, f) in [
        ("other directory", file("b/.gitignore", "", "t.txt\n", "")),
        ("other side", file("a/.gitignore", "", "", "x\n")),
        ("other name", file("a/x.gitignore", "", "t.txt\n", "")),
        ("same prefix", file("a/t.txt.md", "", "new\n", "")),
    ] {
        assert_deleted(name, &and(f), B, T);
    }
}

#[test]
fn go_files_that_builds_leave_out_are_not_reported() {
    let at = |go_file, text| vec![gone(text), new(go_file, &go("t.txt"))];
    let tagged = |line: &str| with(&format!("{line}\n\n{}", go("t.txt")));
    no_finding(vec![
        ("go:build", tagged("//go:build ignore")),
        ("+build", tagged("// +build ignore")),
        ("testdata", at("a/testdata/b.go", "a/testdata/t.txt")),
        ("_ directory", at("_a/b.go", "_a/t.txt")),
        (". directory", at(".a/b.go", ".a/t.txt")),
        ("_ file", at("a/_b.go", T)),
    ]);
}

#[test]
fn invalid_patterns_are_not_reported() {
    let cases = [
        "../t.txt",
        "../a/t.txt",
        "./t.txt",
        "/t.txt",
        "t.txt/",
        "\"t.txt",
        "`t.txt",
        "t.txt \"x",
        "\"t.txt\"x",
        "\"t\\.txt\"",
        "",
        "\"",
        "é\"",
    ];
    for args in cases {
        let mut files = with(&go(args));
        files.push(gone("t.txt"));
        no_finding(vec![(args, files)]);
    }
}

#[test]
fn text_that_is_no_directive_is_not_reported() {
    let import = "package a\n\nimport _ \"embed\"\n\n";
    let cases = [
        ("raw string", "var s = `\n//go:embed t.txt\nvar T string\n`\n"),
        ("in a function", "func f() {\n\t//go:embed t.txt\n\tvar T string\n\t_ = T\n}\n"),
        ("space", "// go:embed t.txt\nvar T string\n"),
        ("longer word", "//go:embedded t.txt\nvar T string\n"),
        ("bare", "//go:embed\nvar T string\n"),
        ("above a func", "//go:embed t.txt\nfunc f() {}\n\nvar T string\n"),
        ("above a group", "//go:embed t.txt\nvar (\n\tT string\n)\n"),
        ("after code", "var n int //go:embed t.txt\nvar T string\n"),
        ("two names", "//go:embed t.txt\nvar T, U string\n"),
        ("a value", "//go:embed t.txt\nvar T string = \"x\"\n"),
        ("at the end", "var T string\n\n//go:embed t.txt\n"),
        ("syntax error", "//go:embed t.txt\nvar T string\n\nfunc f( {\n"),
    ];
    for (name, text) in cases {
        no_finding(vec![(name, with(&format!("{import}{text}")))]);
    }
    let var = "//go:embed t.txt\nvar T string\n";
    no_finding(vec![
        ("no import", with(&format!("package a\n\n{var}"))),
        (
            "import in a comment",
            with(&format!("package a\n\n// Needs \"embed\".\nimport \"fmt\"\n\n{var}")),
        ),
    ]);
}

#[test]
fn a_change_on_one_side_only_is_not_reported() {
    let text = go("t.txt");
    let old = format!("{}\nfunc f() {{}}\n", go("x.txt"));
    let edited = old.replace("f() {}", "f() { f() }");
    no_finding(vec![
        ("deletion only", vec![gone(T)]),
        (
            "deletion beside an old embed of another file",
            vec![gone(T), file(B, &old, &old, &edited)],
        ),
        ("embed only", vec![new(B, &text)]),
        (
            "embed of a file that stays",
            vec![file(T, TEXT, "hi\nworld\n", TEXT), new(B, &text)],
        ),
        (
            "one side does both",
            vec![gone(T), file(B, "", &text, "")],
        ),
        (
            "both sides delete the file",
            vec![file(T, TEXT, "", ""), new(B, &text)],
        ),
    ]);
}

#[test]
fn what_was_broken_before_or_is_resolved_is_not_reported() {
    let text = go("t.txt");
    let mut kept = with(&text);
    kept[0].merged = TEXT.into();
    let mut dropped = with(&text);
    dropped[1].merged = go("x.txt");
    let more = format!("{text}\nfunc f() {{}}\n");
    no_finding(vec![
        ("base embeds it", vec![gone(T), file(B, &text, &text, &more)]),
        (
            "the deleting side still embeds it",
            vec![gone(T), file("a/c.go", &text, &text, &text), new(B, &text)],
        ),
        (
            "the deleting side's Go file can't be read",
            vec![
                gone(T),
                file("a/c.go", "", "package a\n\nfunc f( {\n\n//go:embed t.txt\n", ""),
                new(B, &text),
            ],
        ),
        ("the merge keeps the file", kept),
        ("the merge drops the directive", dropped),
    ]);
}

#[test]
fn a_file_ours_only_emptied_is_not_reported() {
    let embed = with(&go("t.txt"));
    let plain = with("package a\n\nvar T string\n");
    let (ours, theirs) = (MergeSide::Ours, MergeSide::Theirs);
    // The findings, and how often `a/t.txt` is read. Other checks read other
    // files, such as `go.mod`.
    for (name, files, side, text, want, want_reads) in [
        ("ours emptied it", &embed, ours, Some(""), 0, 1),
        ("ours deleted it", &embed, ours, None, 1, 1),
        ("theirs deleted it", &embed, theirs, Some(TEXT), 1, 0),
        ("no directive", &plain, ours, None, 0, 0),
    ] {
        let repo = Repo {
            text,
            reads: RefCell::default(),
        };
        let found = findings_in(files, side, Some(&repo));
        assert_eq!(found.len(), want, "{name}: {found:?}");
        let reads = repo.reads.borrow().iter().filter(|p| *p == T).count();
        assert_eq!(reads, want_reads, "{name}");
    }
}
