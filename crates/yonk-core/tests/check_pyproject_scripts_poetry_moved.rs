//! A new entry of `[tool.poetry.scripts]`, and a new entry of a module the
//! other side moved or deleted, in `pyproject.toml` (bead yonk-1lp83.389).
use std::cell::{Cell, RefCell};
use yonk_core::checks::{
    check_merge, check_merge_in, is_in_dir, FileVersions, Finding, FindingKind, MergeSide,
    RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};

/// One file: its path, and its text in base, on the side that takes the name
/// away, on the side that adds the entry, and merged. A missing file is empty.
#[derive(Clone)]
struct File {
    path: &'static str,
    base: String,
    removing: String,
    adding: String,
    merged: String,
}

/// A file whose merged text is git's, which must be clean.
fn file(path: &'static str, base: &str, removing: &str, adding: &str) -> File {
    let merge = |ours: &str, theirs: &str| {
        let m = merge_lines(base, ours, theirs, &Labels::default());
        assert_eq!(m.conflicts, 0, "{path}:\n{}", m.text);
        m.text
    };
    let merged = merge(removing, adding);
    assert_eq!(merged, merge(adding, removing), "{path}");
    File {
        path,
        base: base.into(),
        removing: removing.into(),
        adding: adding.into(),
        merged,
    }
}

const TOML: &str = "pyproject.toml";
const CLI: &str = "p/cli.py";
const PROJECT: &str =
    "[project]\nname = \"p\"\nversion = \"1\"\n\n[project.scripts]\nz = \"p.z:main\"\n";
const POETRY: &str =
    "[tool.poetry]\nname = \"p\"\nversion = \"1\"\n\n[tool.poetry.scripts]\nz = \"p.z:main\"\n";
const ENTRY: &str = "q = \"p.cli:main\"";
const SCRIPTS: &str = "project.scripts";
const POETRY_SCRIPTS: &str = "tool.poetry.scripts";
const MAIN: &str = "def main():\n    print(1)\n";
const RUN: &str = "def run():\n    print(1)\n";

/// The adding side appends `more` to a `pyproject.toml` with the text `base`.
fn adds(base: &str, more: &str) -> File {
    file(TOML, base, base, &format!("{base}{more}\n"))
}

/// The usual entry in `[project.scripts]`, with `rest` in all versions.
fn beside(rest: &str) -> File {
    let base = format!("{rest}\n{PROJECT}");
    adds(&base, ENTRY)
}

/// The removing side deletes the file at `path`.
fn deleted(path: &'static str) -> File {
    file(path, MAIN, "", MAIN)
}

/// The removing side adds a file.
fn new(path: &'static str, text: &str) -> File {
    file(path, "", text, "")
}

/// The removing side renames `main` in the module.
fn renames() -> File {
    file(CLI, MAIN, RUN, MAIN)
}

/// The repository: its unchanged files, all empty, and how it answers.
#[derive(Default)]
struct Repo {
    unchanged: Vec<&'static str>,
    /// Paths the merge's tree has; `None` if that is unknown.
    kept: Option<Vec<&'static str>>,
    unlisted: bool,
    calls: Cell<usize>,
    /// Every path `read` was asked for.
    asked: RefCell<Vec<String>>,
}

impl Repo {
    fn with(unchanged: &[&'static str]) -> Repo {
        Repo {
            unchanged: unchanged.to_vec(),
            ..Repo::default()
        }
    }

    fn called(&self) {
        self.calls.set(self.calls.get() + 1);
    }
}

impl RepoFiles for Repo {
    fn files_in(&self, dir: &str) -> Option<Vec<String>> {
        self.called();
        let here = self.unchanged.iter().filter(|p| is_in_dir(p, dir));
        (!self.unlisted).then(|| here.map(|p| p.to_string()).collect())
    }

    fn in_merged_tree(&self, paths: &[String]) -> Option<Vec<String>> {
        self.called();
        let kept = self.kept.as_ref()?;
        let has = |p: &&String| kept.contains(&p.as_str());
        Some(paths.iter().filter(has).cloned().collect())
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        self.called();
        self.asked.borrow_mut().extend(paths.iter().cloned());
        let has = |p: &String| self.unchanged.contains(&p.as_str());
        paths.iter().map(|p| has(p).then(String::new)).collect()
    }
}

fn findings(files: &[File], removed_by: MergeSide, repo: Option<&Repo>) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|f| {
            let (ours, theirs) = match removed_by {
                MergeSide::Ours => (&f.removing, &f.adding),
                MergeSide::Theirs => (&f.adding, &f.removing),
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

const SIDES: [(MergeSide, &str, &str); 2] = [
    (MergeSide::Ours, "ours", "theirs"),
    (MergeSide::Theirs, "theirs", "ours"),
];

/// Both side orders give one finding: the removing side `change`, and the
/// adding side added `entry` to `[table]`.
#[track_caller]
fn reported_in(what: &str, files: &[File], repo: &Repo, change: &str, entry: &str, table: &str) {
    for (side, x, y) in SIDES {
        let expected = Finding {
            path: Some(TOML.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: "main".to_string(),
            side: Some(side),
            message: format!("{x} {change}, but {y} added `{entry}` to `[{table}]`"),
        };
        let found = findings(files, side, Some(repo));
        assert_eq!(found, [expected], "{what}, removed by {x}");
    }
}

#[track_caller]
fn reported(what: &str, files: &[File], change: &str, table: &str) {
    reported_in(what, files, &Repo::default(), change, ENTRY, table);
}

#[track_caller]
fn silent_in(what: &str, files: &[File], repo: &Repo) {
    for (side, x, _) in SIDES {
        let found = findings(files, side, Some(repo));
        assert_eq!(found, [], "{what}, removed by {x}");
    }
}

#[track_caller]
fn silent(what: &str, files: &[File]) {
    silent_in(what, files, &Repo::default());
}

const RENAMED: &str = "renamed or removed `main` in `p/cli.py`";
const MOVED: &str = "moved `p/cli.py` to `p/app.py`";
const DELETED: &str = "deleted `p/cli.py`";

// ------------------------------------------------------------------ Reported

#[test]
fn reports_the_smallest_cases() {
    let poetry = [adds(POETRY, ENTRY), renames()];
    reported("poetry-scripts", &poetry, RENAMED, POETRY_SCRIPTS);
    let moved = [adds(PROJECT, ENTRY), deleted(CLI), new("p/app.py", MAIN)];
    reported("scripts-moved", &moved, MOVED, SCRIPTS);
}

#[test]
fn reports_a_poetry_entry_without_a_repository() {
    for (side, _, _) in SIDES {
        let found = findings(&[adds(POETRY, ENTRY), renames()], side, None);
        assert_eq!(found.len(), 1, "{found:?}");
    }
}

#[test]
fn reports_a_poetry_entry_of_a_module_that_is_gone() {
    let mut files = vec![adds(POETRY, ENTRY), deleted(CLI)];
    reported("deleted", &files, DELETED, POETRY_SCRIPTS);
    files.push(new("p/app.py", MAIN));
    reported("moved", &files, MOVED, POETRY_SCRIPTS);
}

#[test]
fn reports_a_poetry_entry_beside_other_kinds() {
    let base = POETRY.replace(
        "z = \"p.z:main\"\n",
        "z = \"p.z:main\"\n\
         from = { reference = \"bin/x.sh\", type = \"file\" }\n\
         t = { callable = \"p.t:main\", extras = [\"a\"] }\n",
    );
    let files = [adds(&base, ENTRY), renames()];
    reported("beside tables", &files, RENAMED, POETRY_SCRIPTS);
}

#[test]
fn reports_wherever_the_module_was() {
    let cases = [
        ("src/p/cli.py", "p.cli"),
        ("p/cli/__init__.py", "p.cli"),
        ("p/__init__.py", "p"),
        ("cli.py", "cli"),
    ];
    for (home, module) in cases {
        let entry = format!("q = \"{module}:main\"");
        let files = [adds(PROJECT, &entry), deleted(home)];
        let change = format!("deleted `{home}`");
        reported_in(home, &files, &Repo::default(), &change, &entry, SCRIPTS);
    }
}

#[test]
fn names_a_new_file_only_if_it_is_the_module() {
    let mut files = vec![adds(PROJECT, ENTRY), deleted(CLI), new("p/x.py", RUN)];
    reported("another text", &files, DELETED, SCRIPTS);
    files.push(new("p/a.py", MAIN));
    reported("one copy", &files, "moved `p/cli.py` to `p/a.py`", SCRIPTS);
    files.push(new("p/b.py", MAIN));
    reported("two copies", &files, DELETED, SCRIPTS);
}

#[test]
fn reports_with_unrelated_files_in_the_repository() {
    let files = [
        adds(PROJECT, ENTRY),
        deleted(CLI),
        new("p/cli_app.py", MAIN),
    ];
    let repo = Repo {
        kept: Some(vec!["p/cli_app.py"]),
        // Our tree may still list the file that theirs deleted.
        ..Repo::with(&[CLI, "p/__init__.py", "p/client.py", "p/cli2.so", "cli.py"])
    };
    let change = "moved `p/cli.py` to `p/cli_app.py`";
    reported_in("unrelated", &files, &repo, change, ENTRY, SCRIPTS);
}

#[test]
fn reports_a_moved_module_despite_a_changed_gitignore() {
    let files = [
        adds(PROJECT, ENTRY),
        deleted(CLI),
        new("p/app.py", MAIN),
        new(".gitignore", "build/\n"),
    ];
    reported("moved", &files, MOVED, SCRIPTS);
}

// -------------------------------------------------------------------- Silent

#[test]
fn silent_when_the_module_is_elsewhere() {
    let files = [adds(PROJECT, ENTRY), deleted(CLI)];
    let cases = [
        ("p/cli/__init__.py", MAIN),
        ("src/p/cli.py", MAIN),
        ("src/p/cli/__init__.py", MAIN),
        ("lib/p/cli.py", MAIN),
        ("p/cli.pyx", MAIN),
        ("p/cli/main.py", "x = 1\n"),
        ("p/cli/run.py", MAIN),
        // An empty file looks like a missing one.
        ("p/cli/__init__.py", ""),
        // A link or a submodule.
        ("p", "q"),
    ];
    for (path, text) in cases {
        let mut files = files.to_vec();
        files.push(new(path, text));
        silent(path, &files);
    }
    for path in [
        "p/cli/__init__.py",
        "src/p/cli.py",
        "p/cli.so",
        "p/cli.pyi",
        "p/cli/main.py",
        "p/cli/main/__init__.py",
        "src/p/cli/main.py",
    ] {
        silent_in(path, &files, &Repo::with(&[path]));
    }
}

#[test]
fn silent_on_a_poetry_entry_that_is_no_plain_string() {
    let cases = [
        "q = { reference = \"p.cli:main\", type = \"file\" }",
        "q = { callable = \"p.cli:main\" }",
        "q = [\"p.cli:main\"]",
        "q = \"p.cli\"",
        "q = 1",
        "\n[tool.poetry.scripts.q]\nreference = \"p.cli:main\"\ntype = \"file\"",
        "q = \"p.cli:main\"\nq = \"p.cli:main\"",
    ];
    for entry in cases {
        silent(entry, &[adds(POETRY, entry), renames()]);
        silent(entry, &[adds(POETRY, entry), deleted(CLI)]);
    }
}

#[test]
fn silent_on_a_layout_of_its_own() {
    let cases = [
        "[tool.poetry]\npackages = [{ include = \"p\", from = \"lib\" }]\n",
        "[tool.setuptools]\npackage-dir = {\"\" = \"lib\"}\n",
        "[tool.hatch.build.targets.wheel]\npackages = [\"lib/p\"]\n",
    ];
    for rest in cases {
        silent(rest, &[beside(rest), deleted(CLI)]);
    }
    let poetry = format!("{}{POETRY}", cases[1]);
    silent("poetry", &[adds(&poetry, ENTRY), renames()]);
    for path in ["setup.py", "setup.cfg"] {
        let setup = file(path, "a\n", "b\n", "a\n");
        silent(path, &[adds(PROJECT, ENTRY), deleted(CLI), setup]);
    }
    // The usual layouts are no doubt.
    let usual = "[tool.poetry]\npackages = [{ include = \"p\" }]\n";
    reported("usual", &[beside(usual), deleted(CLI)], DELETED, SCRIPTS);
}

#[test]
fn silent_when_it_was_broken_before() {
    let toml = adds(PROJECT, ENTRY);
    let gone = |base: &str| file(CLI, base, "", base);
    silent("no such name", &[toml.clone(), gone(RUN)]);
    let block = "if X:\n    def main():\n        pass\n";
    silent("in a block", &[toml.clone(), gone(block)]);
    silent("both delete", &[toml.clone(), file(CLI, MAIN, "", "")]);

    for base in [PROJECT, POETRY] {
        let with = format!("{base}{ENTRY}\n");
        for module in [deleted(CLI), renames()] {
            let more = format!("{with}r = \"p.z:run\"\n");
            let in_base = file(TOML, &with, &with, &more);
            silent("the entry is in base", &[in_base, module.clone()]);
            let both = file(TOML, base, &with, &with);
            silent("both add the entry", &[both, module]);
        }
    }

    // The removing side needs the name already, for a table.
    for table in [
        "t = { callable = \"p.cli:main\" }",
        "t = { reference = \"p.cli:main\", type = \"console\" }",
    ] {
        let base = POETRY.replace("z = \"p.z:main\"", &format!("{table}\nz = \"p.z:main\""));
        silent(table, &[adds(&base, ENTRY), renames()]);
        silent(table, &[adds(&base, ENTRY), deleted(CLI)]);
    }
}

#[test]
fn silent_when_one_side_did_both() {
    for base in [PROJECT, POETRY] {
        let toml = file(TOML, base, &format!("{base}{ENTRY}\n"), base);
        silent("deleted", &[toml.clone(), deleted(CLI)]);
        silent("renamed", &[toml, renames()]);
    }
}

#[test]
fn silent_in_doubt() {
    let files = [adds(PROJECT, ENTRY), deleted(CLI)];
    for (path, text) in [
        ("p/hook.py", "import sys\nsys.modules[\"p.cli\"] = X()\n"),
        ("p/x.py", "__path__ = [\"other\"]\n"),
        (".gitignore", "cli.py\n"),
        ("p/.gitignore", "cli.py\n"),
    ] {
        let mut files = files.to_vec();
        files.push(new(path, text));
        silent(text, &files);
    }
    let emptied = Repo {
        kept: Some(vec![CLI]),
        ..Repo::default()
    };
    silent_in("only emptied", &files, &emptied);
    let unlisted = Repo {
        unlisted: true,
        ..Repo::default()
    };
    silent_in("no listing", &files, &unlisted);
    for (side, _, _) in SIDES {
        assert_eq!(findings(&files, side, None), [], "no repository");
    }
    let broken = "def main():\n    pass\n\ndef x(:\n";
    let cli = file(CLI, broken, "", broken);
    silent("syntax error", &[adds(PROJECT, ENTRY), cli]);
}

/// A pull request's check leaves out a `setup.py` that only the target changed,
/// and adds it when a check reads it.
#[test]
fn asks_for_the_setup_py_beside_the_manifest() {
    let cases = [
        (TOML, CLI, "setup.py"),
        ("sub/pyproject.toml", "sub/p/cli.py", "sub/setup.py"),
    ];
    for (manifest, home, setup) in cases {
        let toml = File {
            path: manifest,
            ..adds(PROJECT, ENTRY)
        };
        let files = [toml, deleted(home)];
        for (side, _, _) in SIDES {
            // An unchanged one is no reason for silence.
            let repo = Repo::with(&[setup]);
            assert_eq!(findings(&files, side, Some(&repo)).len(), 1, "{setup}");
            let asked = repo.asked.borrow();
            assert!(asked.iter().any(|p| p == setup), "{setup}: {asked:?}");
        }
        let mut changed = files.to_vec();
        changed.push(file(setup, "a = 1\n", "a = 2\n", "a = 1\n"));
        silent(setup, &changed);
    }
}

// ---------------------------------------------------------------------- Cost

#[test]
fn asks_the_repository_only_for_a_finding() {
    let toml = || adds(PROJECT, ENTRY);
    let cases = [
        ("a deleted module", toml(), deleted(CLI), 4),
        ("unchanged", toml(), file(CLI, MAIN, MAIN, MAIN), 0),
        ("no new entry", adds(PROJECT, "\n[tool.x]\ny = 1"), deleted(CLI), 0),
        ("no such name", toml(), file(CLI, RUN, "", RUN), 0),
        ("another module", toml(), deleted("p/other.py"), 0),
    ];
    for (what, toml, cli, expected) in cases {
        for (side, _, _) in SIDES {
            let repo = Repo::default();
            findings(&[toml.clone(), cli.clone()], side, Some(&repo));
            assert_eq!(repo.calls.get(), expected, "{what}");
        }
    }
}
