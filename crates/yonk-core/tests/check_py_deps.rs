//! A Python import one side adds of a package the other side removed from its
//! requirements: git merges it clean and it fails in a fresh environment
//! (bead yonk-1okhe).
use std::cell::RefCell;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};

/// A file as `[path, base, removing, using, merged]`.
type File<'a> = [&'a str; 5];

const REQS: &str = "flask==3.0\nrequests==2.31\n";
const REQS_LEFT: &str = "flask==3.0\n";
const USE: &str = "import requests\n\nX = requests.get\n";

/// A file only the removing side changed.
const fn removed<'a>(path: &'a str, before: &'a str, after: &'a str) -> File<'a> {
    [path, before, after, before, after]
}

/// A file only the using side changed.
const fn added<'a>(path: &'a str, before: &'a str, after: &'a str) -> File<'a> {
    [path, before, before, after, after]
}

/// The manifest of the bead's case, and its new import.
const LOST: File = removed("requirements.txt", REQS, REQS_LEFT);
const NEW: File = added("b.py", "", USE);
/// The removing side stops importing the package: without this there is never
/// a finding, so a silent case needs it to test anything else.
const DROP: File = removed("old.py", "import requests\n", "import os\n");

const SIDES: [(MergeSide, &str, &str); 2] = [
    (MergeSide::Ours, "ours", "theirs"),
    (MergeSide::Theirs, "theirs", "ours"),
];

fn versions<'a>(files: &[File<'a>], removing: MergeSide) -> Vec<FileVersions<'a>> {
    files
        .iter()
        .map(|&[path, base, removing_text, using, merged]| {
            let (ours, theirs) = match removing {
                MergeSide::Ours => (removing_text, using),
                MergeSide::Theirs => (using, removing_text),
            };
            FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            }
        })
        .collect()
}

/// A repository of unchanged files that records what is read.
struct Repo<'a> {
    files: &'a [(&'a str, &'a str)],
    reads: RefCell<Vec<Vec<String>>>,
}

impl<'a> Repo<'a> {
    fn new(files: &'a [(&'a str, &'a str)]) -> Self {
        let reads = RefCell::default();
        Repo { files, reads }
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

/// In both side orders, with and without a repository, the whole output is
/// one finding with this path, symbol and message.
fn assert_finds(name: &str, files: &[File], path: &str, symbol: &str, removal: &str, added: &str) {
    for (side, remover, user) in SIDES {
        let versions = versions(files, side);
        let want = [Finding {
            path: Some(path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: symbol.to_string(),
            side: Some(side),
            message: format!("{remover} removed {removal}, but {user} added `{added}`"),
        }];
        let repo = Repo::new(&[("requirements-dev.txt", "pytest\n"), ("setup.py", "")]);
        assert_eq!(check_merge(&versions), want, "{name}, {side:?}");
        assert_eq!(
            check_merge_in(&versions, &repo),
            want,
            "{name}, {side:?}, with a repository"
        );
    }
}

/// In both side orders there is no finding, `repo` being the unchanged files.
fn assert_silent_in(name: &str, files: &[File], repo: &[(&str, &str)]) {
    for (side, _, _) in SIDES {
        let found = check_merge_in(&versions(files, side), &Repo::new(repo));
        assert_eq!(found, [], "{name}, {side:?}");
    }
}

fn assert_silent(name: &str, files: &[File]) {
    for (side, _, _) in SIDES {
        assert_eq!(check_merge(&versions(files, side)), [], "{name}, {side:?}");
    }
    assert_silent_in(name, files, &[]);
}

#[test]
fn reports_the_beads_case() {
    let files = [
        LOST,
        removed("a.py", "import requests\n", "import flask\n"),
        NEW,
    ];
    let removal = "`requests` from requirements.txt";
    assert_finds("bead", &files, "b.py", "requests", removal, "import requests");
}

#[test]
fn reports_every_top_level_import_form() {
    let removal = "`requests` from requirements.txt";
    for (source, statement) in [
        ("from requests import get\n", "from requests import get"),
        ("import requests.adapters as a\n", "import requests.adapters as a"),
        ("import os, requests\n", "import os, requests"),
        ("from requests import (\n    get,\n)\n", "import requests"),
        ("import requests\r\n", "import requests"),
    ] {
        let files = [LOST, DROP, added("pkg/b.py", "", source)];
        assert_finds(source, &files, "pkg/b.py", "requests", removal, statement);
    }
}

#[test]
fn reports_project_dependencies() {
    let before = "[project]\nname = \"x\"\ndependencies = [\n  \"flask\",\n  \"requests>=2\",\n]\n";
    let after = "[project]\nname = \"x\"\ndependencies = [\n  \"flask\",\n]\n";
    let files = [
        removed("app/pyproject.toml", before, after),
        removed("app/old.py", "import requests\n", "import os\n"),
        added("app/b.py", "", USE),
    ];
    let removal = "`requests` from app/pyproject.toml";
    assert_finds("pyproject", &files, "app/b.py", "requests", removal, "import requests");
}

#[test]
fn one_finding_when_two_manifests_lost_it() {
    let files = [LOST, removed("requirements/base.txt", REQS, REQS_LEFT), DROP, NEW];
    let removal = "`requests` from requirements.txt";
    assert_finds("two", &files, "b.py", "requests", removal, "import requests");
}

/// The dropped import is evidence for the root manifest only, which comes
/// second.
#[test]
fn reports_the_manifest_the_dropped_import_is_under() {
    let app = removed("app/requirements.txt", REQS, REQS_LEFT);
    let files = [app, LOST, DROP, added("app/b.py", "", USE)];
    let removal = "`requests` from requirements.txt";
    assert_finds("nested", &files, "app/b.py", "requests", removal, "import requests");
}

#[test]
fn knows_import_names() {
    for (listed, dist, module) in [
        ("PyYAML==6.0", "pyyaml", "yaml"),
        ("Pillow", "pillow", "PIL"),
        ("scikit-learn>=1", "scikit-learn", "sklearn"),
        ("Typing_Extensions", "typing-extensions", "typing_extensions"),
    ] {
        let before = format!("flask\n{listed}\n");
        let source = format!("import {module}\n");
        let files = [
            removed("requirements.txt", &before, "flask\n"),
            removed("old.py", &source, "import os\n"),
            added("b.py", "", &source),
        ];
        let removal = format!("`{dist}` from requirements.txt");
        assert_finds(listed, &files, "b.py", module, &removal, source.trim());
    }
}

#[test]
fn silent_on_another_import_name_or_the_standard_library() {
    for (dist, module) in [
        ("python-dateutil", "dateutil"),
        ("beautifulsoup4", "bs4"),
        ("dataclasses", "dataclasses"),
        ("typing", "typing"),
        ("setuptools", "setuptools"),
        ("sklearn", "sklearn"),
    ] {
        let before = format!("flask\n{dist}\n");
        let source = format!("import {module}\n");
        let files = [
            removed("requirements.txt", &before, "flask\n"),
            removed("old.py", &source, "import os\n"),
            added("b.py", "", &source),
        ];
        assert_silent(dist, &files);
    }
}

#[test]
fn silent_on_a_module_of_the_repository() {
    for path in ["requests.py", "lib/requests/api.py", "requests/__init__.pyi"] {
        assert_silent(path, &[LOST, DROP, NEW, removed(path, "", "y = 1\n")]);
    }
    let submodule = [LOST, DROP, added("b.py", "", "from requests import hooks\n")];
    assert_silent_in("a named submodule", &submodule, &[("requests/hooks.py", "")]);
    let files = [LOST, DROP, added("app/b.py", "", USE)];
    for path in [
        "requests.py",
        "app/requests.py",
        "requests/__init__.py",
        "src/requests/__init__.py",
        "lib/requests/__init__.py",
        "python/requests.py",
        "app/lib/requests.py",
        // A namespace package.
        "requests/api.py",
    ] {
        assert_silent_in(path, &files, &[(path, "")]);
    }
}

#[test]
fn silent_when_another_manifest_lists_it() {
    const PYPROJECT: &str =
        "[project]\ndependencies = []\n\n[project.optional-dependencies]\nhttp = [\"requests\"]\n";
    for (path, text) in [
        ("requirements-dev.txt", "requests\n"),
        ("requirements/dev.txt", "Requests>=2; python_version > '3'\n"),
        ("requirements.in", "requests\n"),
        ("constraints.txt", "requests==2.31\n"),
        ("pyproject.toml", PYPROJECT),
        ("setup.py", "setup(install_requires=['requests>=2'])\n"),
        ("setup.cfg", "[options]\ninstall_requires =\n    requests\n"),
        ("Pipfile", "[packages]\nrequests = \"*\"\n"),
        ("environment.yml", "dependencies:\n  - requests=2.31\n"),
        ("uv.lock", "[[package]]\nname = \"requests\"\n"),
        ("requirements-prod.txt", "requests==2.31\n"),
        ("requirements-ci.txt", "requests==2.31\n"),
        ("requirements/ci.txt", "requests==2.31\n"),
        ("ci_requirements.txt", "requests==2.31\n"),
        ("docs/requirements.txt", "requests==2.31\n"),
        ("backend/pyproject.toml", "[project]\ndependencies = [\"requests\"]\n"),
        ("poetry.lock", "[[package]]\nname = \"requests\"\n"),
    ] {
        assert_silent(path, &[LOST, DROP, NEW, removed(path, "", text)]);
        assert_silent_in(path, &[LOST, DROP, NEW], &[(path, text)]);
    }
    // Another one in the merge, in optional dependencies of the same file.
    let before = "[project]\ndependencies = [\"requests\"]\n";
    assert_silent("made optional", &[removed("pyproject.toml", before, PYPROJECT), DROP, NEW]);
}

#[test]
fn silent_when_an_included_file_lists_it() {
    let after = "-r deps/http.txt\nflask==3.0\n";
    let files = [removed("requirements.txt", REQS, after), DROP, NEW];
    assert_silent_in("unchanged", &files, &[("deps/http.txt", "requests\n")]);
    let [lost, drop, new] = files;
    assert_silent("in the merge", &[lost, drop, new, removed("deps/http.txt", "", "requests\n")]);
    // One that does not list it is no reason for silence.
    let files = [lost, drop, new, removed("deps/http.txt", "", "-r ../requirements.txt\nhttpx\n")];
    let removal = "`requests` from requirements.txt";
    assert_finds("a cycle", &files, "b.py", "requests", removal, "import requests");
}

#[test]
fn silent_when_a_related_package_is_listed() {
    let before = "flask\npsycopg2\n";
    let after = "flask\npsycopg2-binary\n";
    let files = [
        removed("requirements.txt", before, after),
        removed("old.py", "import psycopg2\n", "import os\n"),
        added("b.py", "", "import psycopg2\n"),
    ];
    assert_silent("psycopg2-binary", &files);
    let after = "flask==3.0\nrequests-oauthlib\n";
    assert_silent("requests-oauthlib", &[removed("requirements.txt", REQS, after), DROP, NEW]);
}

/// `pandas` installs `numpy`, so the new import still works.
#[test]
fn silent_when_a_listed_package_installs_it() {
    let merge = |dist: &str, listed: &str| {
        [
            format!("{listed}\n{dist}\n"),
            format!("{listed}\n"),
            format!("import {dist}\n"),
        ]
    };
    for (dist, listed) in [("numpy", "pandas"), ("werkzeug", "flask")] {
        let [before, after, source] = merge(dist, listed);
        let files = [
            removed("requirements.txt", &before, &after),
            removed("old.py", &source, "import os\n"),
            added("b.py", "", &source),
        ];
        assert_silent(dist, &files);
    }
    // The same merge with a package that does not install it.
    let [before, after, source] = merge("numpy", "flask");
    let files = [
        removed("requirements.txt", &before, &after),
        removed("old.py", &source, "import os\n"),
        added("b.py", "", &source),
    ];
    let removal = "`numpy` from requirements.txt";
    assert_finds("flask", &files, "b.py", "numpy", removal, "import numpy");
}

#[test]
fn silent_when_a_requirements_file_is_uncertain() {
    for line in [
        "-e .",
        "https://host/lib.zip",
        "lib @ git+https://host/lib",
        "./lib",
        "-r missing.txt",
        "-r https://host/base.txt",
        "lib==${VERSION}",
    ] {
        let before = format!("{REQS}{line}\n");
        let after = format!("{REQS_LEFT}{line}\n");
        assert_silent(line, &[removed("requirements.txt", &before, &after), DROP, NEW]);
        let dev = format!("{line}\n");
        assert_silent_in(line, &[LOST, DROP, NEW], &[("requirements-dev.txt", &dev)]);
    }
    let conflict = "<<<<<<< ours\nflask==3.0\n=======\nflask==3.1\n>>>>>>> theirs\n";
    let using = "flask==3.1\nrequests==2.31\n";
    let manifest = ["requirements.txt", REQS, REQS_LEFT, using, conflict];
    assert_silent("conflict markers", &[manifest, DROP, NEW]);
    assert_silent("deleted", &[removed("requirements.txt", REQS, ""), DROP, NEW]);
    let before = "[project]\ndependencies = [\"requests\"]\n";
    let after = "[project]\ndynamic = [\"dependencies\"]\n";
    assert_silent("dynamic", &[removed("pyproject.toml", before, after), DROP, NEW]);
}

#[test]
fn silent_when_an_import_is_uncertain() {
    for source in [
        "try:\n    import requests\nexcept ImportError:\n    requests = None\n",
        "from typing import TYPE_CHECKING\n\nif TYPE_CHECKING:\n    import requests\n",
        "def f():\n    import requests\n",
        "from .requests import get\n",
        "from . import requests\n",
        "import http.requests\n",
        "import requests2\n",
        "# import requests\nX = 'import requests'\n",
        "import requests\n\ndef f(:\n",
    ] {
        assert_silent(source, &[LOST, DROP, added("pkg/b.py", "", source)]);
    }
    let sibling = [
        removed("a/requirements.txt", REQS, REQS_LEFT),
        removed("a/old.py", "import requests\n", "import os\n"),
        added("b/c.py", "", USE),
        added("ab.py", "", USE),
    ];
    assert_silent("a sibling directory", &sibling);
}

#[test]
fn silent_when_the_merge_did_not_cause_it() {
    let one_side = [
        LOST,
        DROP,
        removed("b.py", "", USE),
    ];
    assert_silent("one side did both", &one_side);
    assert_silent("only the removal", &[LOST, DROP]);
    assert_silent("only the import", &[NEW]);
    let more = "import requests\n\nX = requests.get\nY = requests.put\n";
    assert_silent("imported before", &[LOST, DROP, added("b.py", USE, more)]);
    assert_silent("the merge dropped it", &[LOST, DROP, ["b.py", "", "", USE, ""]]);
    let absent = ["requirements.txt", REQS_LEFT, REQS_LEFT, REQS, REQS_LEFT];
    assert_silent("not required in base", &[absent, DROP, NEW]);
    // Also in a file only the other side edited.
    assert_silent("still imported", &[LOST, DROP, NEW, added("c.py", USE, more)]);
    // The removing side still imports it, so it was broken before, or gets
    // the package another way.
    for source in [USE, "def f():\n    from requests import get\n", "import requests\ndef f(:\n"] {
        let more = format!("{source}\n# more\n");
        assert_silent(source, &[LOST, DROP, NEW, removed("a.py", source, &more)]);
    }
}

/// Dropping a requirement that another package installs is a routine cleanup:
/// only a dropped import shows that the removing side stopped using it.
#[test]
fn silent_without_a_dropped_import() {
    assert_silent("only the requirement", &[LOST, NEW]);
    let user = added("old.py", "import requests\n", "import os\n");
    assert_silent("the using side dropped it", &[LOST, NEW, user]);
    for base in ["# import requests\n", "import requests\ndef f(:\n"] {
        assert_silent(base, &[LOST, NEW, removed("old.py", base, "import os\n")]);
    }
    let elsewhere = [
        removed("app/requirements.txt", REQS, REQS_LEFT),
        removed("other/old.py", "import requests\n", "import os\n"),
        added("app/b.py", "", USE),
    ];
    assert_silent("dropped in another project", &elsewhere);
}

#[test]
fn reports_any_kind_of_dropped_import() {
    let removal = "`requests` from requirements.txt";
    for (name, before, after) in [
        ("deleted file", "import requests\n", ""),
        ("lazy", "def f():\n    import requests\n", "def f():\n    pass\n"),
    ] {
        let files = [LOST, removed("old.py", before, after), NEW];
        assert_finds(name, &files, "b.py", "requests", removal, "import requests");
    }
}

#[test]
fn reads_nothing_without_a_removal_and_a_new_import() {
    let bump = "flask==3.1\nrequests==2.32\n";
    let cases = [
        ("no manifest", vec![DROP, NEW]),
        ("a version bump", vec![removed("requirements.txt", REQS, bump), DROP, NEW]),
        ("no new import", vec![LOST, DROP, added("b.py", "", "import flask\n")]),
        ("no dropped import", vec![LOST, NEW]),
    ];
    for (name, files) in cases {
        for (side, _, _) in SIDES {
            let repo = Repo::new(&[]);
            assert_eq!(check_merge_in(&versions(&files, side), &repo), [], "{name}");
            assert!(repo.reads.borrow().is_empty(), "{name}: {:?}", repo.reads);
        }
    }
    let repo = Repo::new(&[]);
    let found = check_merge_in(&versions(&[LOST, DROP, NEW], MergeSide::Ours), &repo);
    assert_eq!((found.len(), repo.reads.borrow().len()), (1, 1));
}
