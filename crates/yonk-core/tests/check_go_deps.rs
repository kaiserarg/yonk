//! New Go imports of a module the other side removed from `go.mod` (bead
//! yonk-cxbnf).
use std::cell::RefCell;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};

const ERRORS: &str = "github.com/pkg/errors";

/// The bead's `go.mod`, and the same without `github.com/pkg/errors`.
const MOD: &str = "module m

go 1.22

require (
\tgithub.com/pkg/errors v0.9.1
\tgithub.com/x/y v1.0.0
)
";
const MOD_REMOVED: &str = "module m

go 1.22

require (
\tgithub.com/x/y v1.0.0
)
";
const A: &str = "package a

import \"github.com/pkg/errors\"

var E = errors.New(\"x\")
";
const A_REMOVED: &str = "package a

import \"errors\"

var E = errors.New(\"x\")
";
const B: &str = "package a

import \"github.com/pkg/errors\"

var F = errors.New(\"y\")
";

/// One file: its path, and its text in base, on the side that removes the
/// module and on the side that adds the import (`""`: no such file).
#[derive(Clone)]
struct File {
    path: String,
    base: String,
    remover: String,
    adder: String,
    /// The merged text, if not Git's own merge.
    merged: Option<String>,
}

impl File {
    fn sides(&mut self) -> [&mut String; 3] {
        [&mut self.base, &mut self.remover, &mut self.adder]
    }
}

fn file(path: &str, base: &str, remover: &str, adder: &str) -> File {
    let [base, remover, adder] = [base, remover, adder].map(str::to_string);
    File {
        path: path.to_string(),
        base,
        remover,
        adder,
        merged: None,
    }
}

/// A file only the adding side has.
fn added(path: &str, text: &str) -> File {
    file(path, "", "", text)
}

/// The bead's example.
fn example() -> Vec<File> {
    vec![
        file("go.mod", MOD, MOD_REMOVED, MOD),
        file("a/a.go", A, A_REMOVED, A),
        added("a/b.go", B),
    ]
}

/// The bead's example with another new file `a/b.go`.
fn example_adding(b: &str) -> Vec<File> {
    let mut files = example();
    files[2].adder = b.to_string();
    files
}

/// The bead's example with `old` replaced by `new` in all of `go.mod`.
fn example_mod(old: &str, new: &str) -> Vec<File> {
    let mut files = example();
    for text in files[0].sides() {
        assert!(text.contains(old), "{old:?} is not in\n{text}");
        *text = text.replace(old, new);
    }
    files
}

fn with(mut files: Vec<File>, more: impl IntoIterator<Item = File>) -> Vec<File> {
    files.extend(more);
    files
}

/// A `go.mod` of module `m` with these lines after its `go` line.
fn go_mod(lines: &str) -> String {
    format!("module m\n\ngo 1.22\n\n{lines}")
}

/// A `go.mod` and a new `a/b.go` that imports `import`.
fn mods(base: &str, remover: &str, import: &str) -> Vec<File> {
    let base = go_mod(base);
    vec![
        file("go.mod", &base, &go_mod(remover), &base),
        added("a/b.go", &importing(import)),
    ]
}

fn importing(import: &str) -> String {
    format!("package a\n\nimport p \"{import}\"\n\nvar F = p.New()\n")
}

/// The repository's unchanged files, recording what is read.
struct Repo<'a> {
    files: &'a [(&'a str, &'a str)],
    reads: RefCell<Vec<Vec<String>>>,
}

impl<'a> Repo<'a> {
    fn new(files: &'a [(&'a str, &'a str)]) -> Self {
        let reads = RefCell::default();
        Repo { files, reads }
    }

    /// Whether a `go.work` or a `vendor/modules.txt` was asked for.
    fn asked_late(&self) -> bool {
        self.reads
            .borrow()
            .iter()
            .flatten()
            .any(|p| p.ends_with("go.work") || p.ends_with("vendor/modules.txt"))
    }
}

impl RepoFiles for Repo<'_> {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        self.reads.borrow_mut().push(paths.to_vec());
        let text = |p: &String| self.files.iter().find(|(path, _)| path == p);
        paths
            .iter()
            .map(|p| text(p).map(|(_, text)| text.to_string()))
            .collect()
    }
}

/// The findings with the removing side as ours, then as theirs.
fn run(name: &str, files: &[File], repo: Option<&Repo>) -> [(MergeSide, Vec<Finding>); 2] {
    [MergeSide::Ours, MergeSide::Theirs].map(|remover| {
        let sides: Vec<(&str, &str)> = files
            .iter()
            .map(|f| match remover {
                MergeSide::Ours => (f.remover.as_str(), f.adder.as_str()),
                MergeSide::Theirs => (f.adder.as_str(), f.remover.as_str()),
            })
            .collect();
        let merged: Vec<String> = files
            .iter()
            .zip(&sides)
            .map(|(f, (ours, theirs))| {
                f.merged.clone().unwrap_or_else(|| {
                    let m = merge_lines(&f.base, ours, theirs, &Labels::default());
                    assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
                    m.text
                })
            })
            .collect();
        let versions: Vec<FileVersions> = files
            .iter()
            .zip(&sides)
            .zip(&merged)
            .map(|((f, (ours, theirs)), merged)| FileVersions {
                path: &f.path,
                base: &f.base,
                ours,
                theirs,
                merged,
            })
            .collect();
        let found = match repo {
            Some(repo) => check_merge_in(&versions, repo),
            None => check_merge(&versions),
        };
        (remover, found)
    })
}

/// The one finding, when `remover` removed `module` and the other side's
/// `path` imports `import` of it. `yonk check` exits 2 for every kind but
/// `BothEdited`.
fn finding(remover: MergeSide, path: &str, module: &str, import: &str) -> Finding {
    let (x, y) = match remover {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    let import = if import == module {
        "an import of it".to_string()
    } else {
        format!("an import of `{import}`")
    };
    Finding {
        path: Some(path.to_string()),
        kind: FindingKind::BrokenReference,
        symbol: module.to_string(),
        side: Some(remover),
        message: format!(
            "{x} removed `{module}` from go.mod, but {y} added {import} that the merge kept"
        ),
    }
}

/// Asserts that both side orders give exactly the one finding, with and
/// without a repository.
fn assert_found(name: &str, files: &[File], path: &str, module: &str, import: &str) {
    let repo = Repo::new(&[]);
    for repo in [None, Some(&repo)] {
        for (remover, found) in run(name, files, repo) {
            let want = vec![finding(remover, path, module, import)];
            assert_eq!(found, want, "{name}, {remover:?} removes");
        }
    }
    assert!(repo.asked_late(), "{name}: go.work was not looked for");
}

fn assert_quiet(name: &str, files: &[File], repo: &[(&str, &str)]) {
    let repo = Repo::new(repo);
    for (remover, found) in run(name, files, Some(&repo)) {
        assert_eq!(found, [], "{name}, {remover:?} removes");
    }
}

/// [`assert_quiet`], and the repository is never asked for a `go.work`.
fn assert_quiet_early(name: &str, files: &[File]) {
    let repo = Repo::new(&[]);
    for (remover, found) in run(name, files, Some(&repo)) {
        assert_eq!(found, [], "{name}, {remover:?} removes");
    }
    assert!(!repo.asked_late(), "{name}: {:?}", repo.reads.borrow());
}

#[test]
fn reports_the_beads_example() {
    assert_found("example", &example(), "a/b.go", ERRORS, ERRORS);
    let [_, (_, found)] = run("example", &example(), None);
    assert_eq!(
        found[0].message,
        "theirs removed `github.com/pkg/errors` from go.mod, but ours added an import of it \
         that the merge kept"
    );
}

#[test]
fn reports_every_form_of_import_and_require() {
    let import = |spec: &str| format!("package a\n\nimport {spec}\n\nvar F = 1\n");
    for spec in [
        "\"github.com/pkg/errors\"",
        "`github.com/pkg/errors`",
        "e \"github.com/pkg/errors\"",
        "_ \"github.com/pkg/errors\"",
        ". \"github.com/pkg/errors\"",
        "(\n\t\"fmt\"\n\n\t\"github.com/pkg/errors\"\n)",
    ] {
        let files = example_adding(&import(spec));
        assert_found(spec, &files, "a/b.go", ERRORS, ERRORS);
    }
    let sub = "github.com/pkg/errors/sub";
    let two = "(\n\t\"github.com/pkg/errors/z\"\n\t\"github.com/pkg/errors/sub\"\n)";
    for spec in ["\"github.com/pkg/errors/sub\"", two] {
        assert_found(
            spec,
            &example_adding(&import(spec)),
            "a/b.go",
            ERRORS,
            sub,
        );
    }
    let keep = "require github.com/x/y v1.0.0\n";
    for line in [
        "require github.com/pkg/errors v0.9.1\n",
        "require \"github.com/pkg/errors\" v0.9.1 // indirect\n",
        "require(\n\tgithub.com/pkg/errors v0.9.1 // why\n)\n",
        "require (\r\n\tgithub.com/pkg/errors v0.9.1\r\n)\r\n",
    ] {
        let files = mods(&format!("{keep}\n{line}"), keep, ERRORS);
        assert_found(line, &files, "a/b.go", ERRORS, ERRORS);
    }
}

#[test]
fn reports_an_import_added_to_an_existing_file() {
    let old = "package a\n\nvar F = 1\n";
    let mut files = example();
    files[2] = file("a/b.go", old, old, B);
    assert_found("existing file", &files, "a/b.go", ERRORS, ERRORS);
}

#[test]
fn reports_in_a_nested_module() {
    let mut files = example();
    for f in &mut files {
        f.path = format!("svc/{}", f.path);
    }
    assert_found("nested", &files, "svc/a/b.go", ERRORS, ERRORS);
}

#[test]
fn reports_a_module_moved_to_its_next_major_version() {
    let (old, new) = ("github.com/x/y", "github.com/x/y/v2");
    let files = mods(
        "require github.com/x/y v1.0.0\n",
        "require github.com/x/y/v2 v2.0.0\n",
        old,
    );
    assert_found("v2", &files, "a/b.go", old, old);
    // The new version provides its own packages.
    for import in [new.to_string(), format!("{new}/z")] {
        let files = mods(
            "require github.com/x/y v1.0.0\n",
            "require github.com/x/y/v2 v2.0.0\n",
            &import,
        );
        assert_quiet_early(&import, &files);
    }
    // A path that only starts with the same letters is another module's.
    let files = mods(
        "require (\n\tgithub.com/x/y v1.0.0\n\tgithub.com/x/yy v1.0.0\n)\n",
        "require github.com/x/y v1.0.0\n",
        "github.com/x/yy",
    );
    assert_found("yy", &files, "a/b.go", "github.com/x/yy", "github.com/x/yy");
}

#[test]
fn quiet_when_another_require_or_a_replace_covers_the_import() {
    let short = "require github.com/x/y v1.0.0\n";
    let both = "require (\n\tgithub.com/x/y v1.0.0\n\tgithub.com/x/y/sub v1.0.0\n)\n";
    assert_quiet_early(
        "shorter prefix",
        &mods(both, short, "github.com/x/y/sub/z"),
    );
    let both = "require (\n\tgithub.com/x/y v1.0.0\n\tgithub.com/x/y/v2 v2.0.0\n)\n";
    let v2 = "require github.com/x/y/v2 v2.0.0\n";
    assert_quiet_early("longer prefix", &mods(both, v2, "github.com/x/y/v2/z"));
    for replace in [
        "replace github.com/pkg/errors => ../errors\n",
        "replace github.com/pkg/errors v0.9.1 => example.com/fork v1.0.0\n",
        "replace (\n\tgithub.com/pkg/errors => ./errors\n)\n",
        "replace github.com/pkg => ./pkg\n",
    ] {
        let files = example_mod("go 1.22\n", &format!("go 1.22\n\n{replace}"));
        assert_quiet_early(replace, &files);
    }
}

#[test]
fn quiet_in_a_workspace_or_with_vendor() {
    let nested = || {
        let mut files = example();
        for f in &mut files {
            f.path = format!("svc/api/{}", f.path);
        }
        files
    };
    let work = "go 1.22\n\nuse ./m\n";
    for path in ["go.work", "vendor/modules.txt"] {
        assert_quiet(path, &example(), &[(path, work)]);
        let files = with(example(), [added(path, work)]);
        assert_quiet(path, &files, &[]);
    }
    for path in ["go.work", "svc/go.work", "svc/api/vendor/modules.txt"] {
        assert_quiet(path, &nested(), &[(path, work)]);
    }
    assert_quiet("work above", &with(nested(), [added("go.work", work)]), &[]);
    let vendored = "package errors\n";
    let files = with(
        example(),
        [file(
            "vendor/github.com/pkg/errors/errors.go",
            vendored,
            "",
            vendored,
        )],
    );
    assert_quiet("vendored file", &files, &[]);
}

#[test]
fn quiet_for_the_standard_library_and_the_main_module() {
    for import in ["errors", "net/http", "C"] {
        assert_quiet_early(import, &example_adding(&importing(import)));
    }
    let base = "require github.com/x/y v1.0.0\n";
    let own = |text: String| text.replace("module m", "module github.com/x/y/own");
    let mut files = mods(base, "", "github.com/x/y/own/z");
    for text in files[0].sides() {
        *text = own(std::mem::take(text));
    }
    assert_quiet_early("main module", &files);
}

#[test]
fn quiet_when_one_side_did_both() {
    // The adding side has no change at all.
    let files = [
        file("go.mod", MOD, MOD_REMOVED, MOD),
        file("a/a.go", A, A_REMOVED, A),
        file("a/b.go", "", B, ""),
    ];
    assert_quiet_early("one side", &files);
    // The import was there before.
    let files = [
        file("go.mod", MOD, MOD_REMOVED, MOD),
        file("a/b.go", B, B, &format!("{B}\nvar G = 1\n")),
    ];
    assert_quiet_early("import in base", &files);
}

#[test]
fn quiet_when_broken_before_the_merge() {
    // The removing side still imports the module elsewhere.
    let mut files = example();
    files[1].remover = format!("{A}\nvar G = 1\n");
    assert_quiet_early("still imported", &files);
    // Both sides add the import.
    let mut files = example();
    files[2].remover = B.to_string();
    files[2].merged = Some(B.to_string());
    assert_quiet_early("both add it", &files);
    // Neither input had the module.
    let mut files = example();
    files[0] = file("go.mod", MOD_REMOVED, MOD_REMOVED, MOD_REMOVED);
    assert_quiet_early("never required", &files);
}

#[test]
fn quiet_when_the_merge_kept_the_module_or_dropped_the_import() {
    let mut files = example();
    files[0].merged = Some(MOD.to_string());
    assert_quiet_early("go.mod keeps it", &files);
    let mut files = example();
    files[2].merged = Some("package a\n".to_string());
    assert_quiet_early("import dropped", &files);
}

#[test]
fn quiet_when_a_file_cannot_be_read_with_certainty() {
    let conflict = MOD_REMOVED.replace(
        "require (",
        "<<<<<<< ours\n=======\n>>>>>>> theirs\nrequire (",
    );
    for merged in [
        conflict,
        MOD_REMOVED.replace("github.com/x/y v1.0.0", "github.com/x/y"),
        MOD_REMOVED.replace("module m", ""),
        MOD_REMOVED.replace("go 1.22", "go 1.16"),
        MOD_REMOVED.replace("go 1.22\n", ""),
    ] {
        let mut files = example();
        files[0].merged = Some(merged.clone());
        assert_quiet_early(&merged, &files);
    }
    let broken = format!("{B}\nfunc {{\n");
    assert_quiet_early("syntax error", &example_adding(&broken));
    // The removing side's version of another file does not parse.
    let mut files = example();
    files[1].remover = format!("{A}\nfunc {{\n");
    assert_quiet_early("syntax error in the removing side", &files);
    let text = "package a\n\n// github.com/pkg/errors\nvar F = \"github.com/pkg/errors\"\n";
    assert_quiet_early("comment and string", &example_adding(text));
}

#[test]
fn quiet_for_files_outside_the_modules_build() {
    let at = |path: &str| {
        let mut files = example();
        files[2].path = path.to_string();
        files
    };
    for path in [
        "a/testdata/b.go",
        "_old/b.go",
        ".gen/b.go",
        "a/_b.go",
        "third/vendor/b.go",
    ] {
        assert_quiet_early(path, &at(path));
    }
    for tag in ["//go:build ignore", "// +build ignore", "//go:build tools"] {
        assert_quiet_early(tag, &example_adding(&format!("{tag}\n\n{B}")));
    }
    let linux = format!("//go:build linux\n\n{B}");
    let files = example_adding(&linux);
    assert_found("linux", &files, "a/b.go", ERRORS, ERRORS);
    // A nested module has its own go.mod, unchanged or in the merge.
    let nested = MOD.replace("module m", "module m/svc");
    assert_quiet(
        "nested module",
        &at("svc/b.go"),
        &[("svc/go.mod", &nested)],
    );
    let files = with(at("svc/b.go"), [added("svc/go.mod", &nested)]);
    assert_quiet_early("new nested module", &files);
}

#[test]
fn quiet_with_an_ignore_directive() {
    let with_line = |line: &str| example_mod("go 1.22\n", &format!("go 1.22\n\n{line}"));
    for ignore in ["ignore ./a\n", "ignore (\n\t./a\n\t./b\n)\n"] {
        assert_quiet_early(ignore, &with_line(ignore));
    }
    // Other directives do not silence the check.
    for other in ["toolchain go1.22.1\n", "exclude github.com/x/y v0.9.0\n"] {
        assert_found(other, &with_line(other), "a/b.go", ERRORS, ERRORS);
    }
}

#[test]
fn reads_nothing_without_a_removed_require() {
    let bumped = MOD.replace("v0.9.1", "v0.9.2");
    let mut files = example();
    files[0] = file("go.mod", MOD, &bumped, MOD);
    assert_quiet_early("version bump", &files);
    assert_quiet_early("no go.mod", &example()[1..]);
    // A removed module nobody newly imports.
    assert_quiet_early("no new import", &example()[..2]);
}

#[test]
fn odd_go_mod_texts_do_not_panic() {
    for text in [
        "",
        "\n",
        "\r\n",
        "require (",
        "require",
        "ignore",
        "ignore (",
        "replace =>",
        "replace a =>",
        "\"",
        "`",
        "module \"é",
        "module é\ngo 1.\nrequire é v1\n",
        "module m\ngo 1.é\n",
        "module m\ngo 99999999999.1\n",
        ")",
        "(",
        "()",
        "require ()",
        "require a//b",
        "\u{feff}module m\n",
    ] {
        for slot in 0..4 {
            let mut files = example();
            let f = &mut files[0];
            f.merged = Some(MOD_REMOVED.to_string());
            match slot {
                0 => f.base = text.to_string(),
                1 => f.remover = text.to_string(),
                2 => f.adder = text.to_string(),
                _ => f.merged = Some(text.to_string()),
            }
            assert_quiet_early(text, &files);
        }
    }
}
