//! A new entry point in `pyproject.toml` of a function the other side renamed
//! or removed (bead yonk-1lp83.226).
use std::cell::Cell;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};

/// One file: its path, and its text in base, on the side that takes the name
/// away, on the side that adds the entry, and merged.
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
const PROJECT: &str = "[project]\nname = \"p\"\nversion = \"1\"\n";
const SCRIPT: &str = "\n[project.scripts]\np = \"p.cli:main\"\n";
const MAIN: &str = "def main():\n    return 0\n";
const RUN: &str = "def run():\n    return 0\n";

/// The adding side appends `more` to the `pyproject.toml` at `path`.
fn adds(path: &'static str, more: &str) -> File {
    file(path, PROJECT, PROJECT, &format!("{PROJECT}{more}"))
}

/// The `pyproject.toml` has `rest` in all versions, and gets the usual entry.
fn beside(rest: &str) -> File {
    let base = format!("{PROJECT}\n{rest}");
    let adding = format!("{PROJECT}{SCRIPT}\n{rest}");
    file(TOML, &base, &base, &adding)
}

/// The removing side turns the module at `path` from `base` into `after`.
fn module(path: &'static str, base: &str, after: &str) -> File {
    file(path, base, after, base)
}

/// The removing side renames `main` in the module at `path`.
fn renames(path: &'static str) -> File {
    module(path, MAIN, RUN)
}

/// A file with the same text in all versions.
fn same(path: &'static str, text: &str) -> File {
    file(path, text, text, text)
}

/// The unchanged files of the repository, by path; all are empty.
struct Repo {
    unchanged: Vec<&'static str>,
    reads: Cell<usize>,
}

impl RepoFiles for Repo {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        self.reads.set(self.reads.get() + 1);
        let has = |p: &String| self.unchanged.contains(&p.as_str());
        paths.iter().map(|p| has(p).then(String::new)).collect()
    }
}

/// The findings with `removed_by` as the removing side: with a repository that
/// has the `unchanged` files, and how often it was read; or without any.
fn findings(
    files: &[File],
    removed_by: MergeSide,
    unchanged: Option<&[&'static str]>,
) -> (Vec<Finding>, usize) {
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
    let Some(unchanged) = unchanged else {
        return (check_merge(&versions), 0);
    };
    let repo = Repo {
        unchanged: unchanged.to_vec(),
        reads: Cell::new(0),
    };
    let found = check_merge_in(&versions, &repo);
    (found, repo.reads.get())
}

const SIDES: [(MergeSide, &str, &str); 2] = [
    (MergeSide::Ours, "ours", "theirs"),
    (MergeSide::Theirs, "theirs", "ours"),
];

/// Both side orders, with and without a repository, give one finding.
#[track_caller]
fn reported(what: &str, files: &[File], home: &str, symbol: &str, entry: &str, table: &str) {
    let manifest = files.iter().find(|f| f.path.ends_with(TOML)).unwrap();
    for (side, x, y) in SIDES {
        let expected = Finding {
            path: Some(manifest.path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: symbol.to_string(),
            side: Some(side),
            message: format!(
                "{x} renamed or removed `{symbol}` in `{home}`, but {y} added `{entry}` to `[{table}]`"
            ),
        };
        for repo in [None, Some(&[] as &[&str])] {
            let (found, _) = findings(files, side, repo);
            assert_eq!(found, [expected.clone()], "{what}, removed by {x}");
        }
    }
}

/// Both side orders are silent, with a repository that has the `unchanged`
/// files, and without one if there are none.
#[track_caller]
fn silent_in(what: &str, files: &[File], unchanged: &[&'static str]) {
    for (side, x, _) in SIDES {
        let (found, _) = findings(files, side, Some(unchanged));
        assert_eq!(found, [], "{what}, removed by {x}");
        if unchanged.is_empty() {
            assert_eq!(findings(files, side, None).0, [], "{what}, removed by {x}");
        }
    }
}

#[track_caller]
fn silent(what: &str, files: &[File]) {
    silent_in(what, files, &[]);
}

const ENTRY: &str = "p = \"p.cli:main\"";
const TABLE: &str = "project.scripts";

#[test]
fn reports_the_smallest_case() {
    let mut files = vec![adds(TOML, SCRIPT), renames(CLI)];
    reported("script", &files, CLI, "main", ENTRY, TABLE);
    files.push(same("p/__init__.py", ""));
    reported("with the package", &files, CLI, "main", ENTRY, TABLE);
}

#[test]
fn reports_wherever_the_module_is() {
    let cases: [(&'static str, &'static str, &str); 5] = [
        (TOML, "src/p/cli.py", "p.cli"),
        (TOML, "p/cli/__init__.py", "p.cli"),
        (TOML, "p/__init__.py", "p"),
        ("pkg/pyproject.toml", "pkg/p/cli.py", "p.cli"),
        ("pkg/pyproject.toml", "pkg/src/p.py", "p"),
    ];
    for (manifest, home, name) in cases {
        let entry = format!("p = \"{name}:main\"");
        let files = [
            adds(manifest, &format!("\n[project.scripts]\n{entry}\n")),
            renames(home),
        ];
        reported(home, &files, home, "main", &entry, TABLE);
    }
}

#[test]
fn reports_every_way_to_write_an_entry() {
    let cases = [
        ("\n[project.gui-scripts]\np = 'p.cli:main'\n", ENTRY, "project.gui-scripts"),
        (
            "\n[project.entry-points.\"x.y\"]\n\"a b\" = \"p.cli:main\"\n",
            "\"a b\" = \"p.cli:main\"",
            "project.entry-points.\"x.y\"",
        ),
        ("scripts.p = \"p.cli:main\" # new\n", ENTRY, TABLE),
        ("scripts = { p = \"p.cli:main\" }\n", ENTRY, TABLE),
        (
            "entry-points = { g = { p = \"p.cli:main\" } }\n",
            ENTRY,
            "project.entry-points.g",
        ),
        ("\n[project.scripts]\np = \"p.cli:main [extra]\"\n", ENTRY, TABLE),
        // Two entries of one name are one finding.
        (
            "\n[project.scripts]\np = \"p.cli:main\"\nq = \"p.cli:main\"\n",
            ENTRY,
            TABLE,
        ),
    ];
    for (more, entry, table) in cases {
        let files = [adds(TOML, more), renames(CLI)];
        reported(more, &files, CLI, "main", entry, table);
    }
}

#[test]
fn reports_every_way_to_lose_a_name() {
    let keep = "def keep():\n    return 1\n";
    let cases = [
        ("removed", format!("{MAIN}\n\n{keep}"), keep.to_string()),
        ("decorated", format!("@click.command()\n{MAIN}"), RUN.into()),
        ("imported", format!("from .x import main\n\n\n{keep}"), keep.into()),
        ("assigned", format!("main = make()\n\n\n{keep}"), keep.into()),
        // A product and a parameter are no `import *`.
        ("a star", format!("{MAIN}\n\nK = 2 * 3\n"), "K = 2 * 3\n".into()),
    ];
    for (what, base, after) in cases {
        let files = [adds(TOML, SCRIPT), module(CLI, &base, &after)];
        reported(what, &files, CLI, "main", ENTRY, TABLE);
    }

    let entry = "p = \"p.cli:app.run\"";
    let files = [
        adds(TOML, &format!("\n[project.scripts]\n{entry}\n")),
        module(CLI, "app = App()\n", "cli = App()\n"),
    ];
    reported("an attribute", &files, CLI, "app", entry, TABLE);
}

#[test]
fn reports_when_both_sides_edit_the_module() {
    let base = format!("{MAIN}\n\ndef a():\n    return 1\n\n\ndef b():\n    return 2\n");
    let cli = file(
        CLI,
        &base,
        &base.replace(MAIN, RUN),
        &base.replace("return 2", "return 3"),
    );
    let files = [adds(TOML, SCRIPT), cli];
    reported("both edit", &files, CLI, "main", ENTRY, TABLE);
}

#[test]
fn reports_an_entry_changed_to_the_name() {
    let old = format!("{PROJECT}{SCRIPT}").replace(":main", ":old");
    let new = old.replace(":old", ":main");
    let base = format!("{MAIN}\n\ndef old():\n    return 1\n");
    let files = [
        file(TOML, &old, &old, &new),
        module(CLI, &base, &base.replace(MAIN, RUN)),
    ];
    reported("changed", &files, CLI, "main", ENTRY, TABLE);
}

#[test]
fn reads_real_manifests() {
    let cases = [
        // Black's.
        "[tool.black]\nextend-exclude = '''\n/(\n  # \"a\n  | [b]\n)/\n'''\n",
        "[tool.x]\ny = \"\"\"a \\\"\"\" [ b\"\"\"\"\"\nz = \"\"\"\"\"\"\n",
        "[tool.uv.sources]\nq = { git = \"https://example.com/q\" }\n",
        "[tool.setuptools.packages.find]\nwhere = [\"src\", \".\"]\n",
        "[tool.setuptools]\npackages = [\"p\", \"p.sub\"]\npackage-dir = {\"\" = \"src\"}\n",
        "[tool.hatch.build.targets.wheel]\npackages = [\"src/p\"]\n",
        "[tool.poetry]\npackages = [{ include = \"p\", from = \"src\" }]\n",
        "[[tool.mypy.overrides]]\nmodule = [\n  \"a\",  # why\n  \"b\",\n]\n",
    ];
    for rest in cases {
        let files = [beside(rest), renames(CLI)];
        reported(rest, &files, CLI, "main", ENTRY, TABLE);
    }
}

#[test]
fn reads_crlf() {
    let crlf = |f: File| {
        let crlf = |s: &str| s.replace('\n', "\r\n");
        file(f.path, &crlf(&f.base), &crlf(&f.removing), &crlf(&f.adding))
    };
    let files = [
        crlf(beside("[tool.x]\ny = [\n  1,\n]\n")),
        crlf(renames(CLI)),
    ];
    reported("CRLF", &files, CLI, "main", ENTRY, TABLE);
}

#[test]
fn silent_on_a_module_that_is_not_in_the_merge() {
    let other = [adds(TOML, SCRIPT), renames("q/cli.py")];
    silent("not in the merge", &other);
    silent_in("in the repository", &other, &[CLI]);
    let above = [adds("pkg/pyproject.toml", SCRIPT), renames(CLI)];
    silent("not below the manifest", &above);
}

#[test]
fn silent_on_a_module_that_may_have_the_name() {
    let cases = [
        ("import *", format!("from .x import *\n\n\n{RUN}")),
        (
            "__getattr__",
            format!("def __getattr__(name):\n    return run\n\n\n{RUN}"),
        ),
        ("import", format!("from .x import main\n\n\n{RUN}")),
        ("import as", format!("from .x import run as main\n\n\n{RUN}")),
        ("globals", format!("{RUN}\n\nglobals()[\"ma\" + \"in\"] = run\n")),
        ("sys.modules", format!("import sys\n\n\n{RUN}\n\nsys.modules[__name__] = X()\n")),
        ("alias", format!("{RUN}\n\nmain = run\n")),
        ("in a block", format!("try:\n    from x import main\nexcept ImportError:\n    pass\n\n\n{RUN}")),
    ];
    for (what, after) in cases {
        silent(what, &[adds(TOML, SCRIPT), module(CLI, MAIN, &after)]);
    }
}

#[test]
fn silent_when_the_module_may_be_another_file() {
    let files = [adds(TOML, SCRIPT), renames(CLI)];
    for other in ["src/p/cli.py", "p/cli/__init__.py", "src/p/cli/__init__.py"] {
        silent_in(other, &files, &[other]);
        let mut both = files.to_vec();
        both.push(same(other, MAIN));
        silent(other, &both);
    }

    // `from p import main` also finds the submodule `p/main.py`.
    let package = [
        adds(TOML, "\n[project.scripts]\np = \"p:main\"\n"),
        renames("p/__init__.py"),
    ];
    for submodule in ["p/main.py", "p/main/__init__.py"] {
        silent_in(submodule, &package, &[submodule]);
        let mut both = package.to_vec();
        both.push(same(submodule, "x = 1\n"));
        silent(submodule, &both);
    }
}

#[test]
fn silent_when_the_name_was_not_surely_there() {
    let cases = [
        ("missing in base", "def other():\n    return 0\n"),
        ("in an if", "if X:\n    def main():\n        return 0\n"),
        ("in a try", "try:\n    from x import main\nexcept ImportError:\n    pass\n"),
        ("deleted again", "def main():\n    return 0\n\n\ndel main\n"),
        ("only declared", "main: int\n"),
    ];
    for (what, base) in cases {
        silent(what, &[adds(TOML, SCRIPT), module(CLI, base, RUN)]);
    }
}

#[test]
fn silent_when_the_module_cannot_be_judged() {
    // Known limits: a deleted and an emptied module look the same here.
    let gone = File {
        merged: String::new(),
        ..module(CLI, MAIN, "")
    };
    silent("deleted", &[adds(TOML, SCRIPT), gone]);
    silent(
        "syntax error",
        &[adds(TOML, SCRIPT), module(CLI, MAIN, "def run(:\n    return 0\n")],
    );
}

#[test]
fn silent_on_an_entry_that_is_none() {
    let cases = [
        "p = \"p.cli\"",
        "p = \"p.cli:\"",
        "p = \"p-q.cli:main\"",
        "p = \"p.cli:main [x\"",
        "p = \"p.cli:\\u006dain\"",
        "p = \"\"\"p.cli:main\"\"\"",
        "p = \"p.cli:main\"\np = \"p.cli:main\"",
        "p = \"p.cli:main\"\nq = ",
        "p = \"p.cli:main\"\nq = [",
        "p = \"p.cli:main\"\nq = \"",
        "p = \"p.cli:main\"\nq = '''",
        "p = \"p.cli:main\"\n<<<<<<< ours",
        "p = { x = \"p.cli:main\" }",
    ];
    for entry in cases {
        let files = [
            adds(TOML, &format!("\n[project.scripts]\n{entry}\n")),
            renames(CLI),
        ];
        silent(entry, &files);
    }
    silent(
        "another table",
        &[adds(TOML, "\n[tool.x.scripts]\np = \"p.cli:main\"\n"), renames(CLI)],
    );
    silent("another file", &[adds("my-pyproject.toml", SCRIPT), renames(CLI)]);
}

#[test]
fn silent_on_a_layout_of_its_own() {
    let cases = [
        "[tool.setuptools]\npackage-dir = {\"\" = \"lib\"}\n",
        "[tool.setuptools.package-dir]\np = \"src\"\n",
        "[tool.setuptools.packages.find]\nwhere = [\"lib\"]\n",
        "[tool.hatch.build.targets.wheel]\npackages = [\"lib/p\"]\n",
        "[tool.hatch.build.targets.wheel.sources]\n\"src/q\" = \"p\"\n",
        "[tool.hatch.build.targets.wheel.force-include]\n\"lib\" = \"p\"\n",
        "[tool.poetry]\npackages = [{ include = \"p\", from = \"lib\" }]\n",
        "[[tool.poetry.packages]]\ninclude = \"p\"\nfrom = \"lib\"\n",
        "[tool.maturin]\npython-source = \"python\"\n",
        "[tool.uv.build-backend]\nmodule-root = \"python\"\n",
        "[tool.pdm.build]\npackage-dir = '''lib'''\n",
    ];
    for rest in cases {
        silent(rest, &[beside(rest), renames(CLI)]);
    }
}

#[test]
fn silent_when_one_side_did_both() {
    let adding = format!("{PROJECT}{SCRIPT}");
    let toml = file(TOML, PROJECT, &adding, PROJECT);
    silent("one side", &[toml, renames(CLI)]);
}

#[test]
fn silent_when_it_was_broken_before() {
    let with = format!("{PROJECT}{SCRIPT}");
    let more = format!("{with}q = \"p.cli:run\"\n");
    silent(
        "the entry is in base",
        &[file(TOML, &with, &with, &more), renames(CLI)],
    );
    silent(
        "both sides add the entry",
        &[file(TOML, PROJECT, &with, &with), renames(CLI)],
    );
    // The removing side has the name under another key.
    let base = format!("{PROJECT}\n[project.gui-scripts]\ng = \"p.cli:main\"\n");
    let adding = base.replace("\n[project.gui", &format!("{SCRIPT}\n[project.gui"));
    silent(
        "another entry of the name",
        &[file(TOML, &base, &base, &adding), renames(CLI)],
    );
}

#[test]
fn silent_when_only_one_file_changed() {
    let with = format!("{PROJECT}{SCRIPT}");
    silent("only the manifest", &[adds(TOML, SCRIPT), same(CLI, MAIN)]);
    silent("only the module", &[same(TOML, &with), renames(CLI)]);
    silent("no module", &[adds(TOML, SCRIPT)]);
}

#[test]
fn reads_the_repository_only_for_a_finding() {
    let cases = [
        ("a finding", adds(TOML, SCRIPT), renames(CLI), 1),
        ("no entry", adds(TOML, "\n[tool.x]\ny = 1\n"), renames(CLI), 0),
        (
            "the name is kept",
            adds(TOML, SCRIPT),
            module(CLI, MAIN, &format!("{MAIN}\n\n{RUN}")),
            0,
        ),
        ("no module", adds(TOML, SCRIPT), renames("q/cli.py"), 0),
    ];
    for (what, toml, cli, expected) in cases {
        for (side, _, _) in SIDES {
            let files = [toml.clone(), cli.clone()];
            assert_eq!(findings(&files, side, Some(&[])).1, expected, "{what}");
        }
    }
}
