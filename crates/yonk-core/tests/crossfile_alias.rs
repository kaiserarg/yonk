//! Bead yonk-rsl0 (pallets/flask daca74d93a0e): one side replaces a module
//! binding with a deprecated alias served by a module `__getattr__`, and the
//! other side adds imports and uses of that name in another file. Each file
//! merges cleanly, so only the cross-file pass of `checks::check_merge` can
//! report it. The name kept as a string inside `__getattr__` is not a
//! definition. Every case runs with the alias on either side.

use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};

const GLOBALS: &str = "src/flask/globals.py";
const TESTS: &str = "tests/test_basic.py";

const GLOBALS_BASE: &str = r#"from contextvars import ContextVar

from werkzeug.local import LocalProxy

_cv_app: ContextVar[object] = ContextVar("flask.app_ctx")
app_ctx: object = LocalProxy(_cv_app)
request_ctx: object = LocalProxy(_cv_app)
"#;

const GLOBALS_ALIAS: &str = r#"from contextvars import ContextVar

from werkzeug.local import LocalProxy

_cv_app: ContextVar[object] = ContextVar("flask.app_ctx")
app_ctx: object = LocalProxy(_cv_app)


def __getattr__(name):
    import warnings

    if name == "request_ctx":
        warnings.warn("'request_ctx' is deprecated.", DeprecationWarning)
        return app_ctx

    raise AttributeError(name)
"#;

/// The alias added with the binding kept.
const GLOBALS_BOTH: &str = r#"from contextvars import ContextVar

from werkzeug.local import LocalProxy

_cv_app: ContextVar[object] = ContextVar("flask.app_ctx")
app_ctx: object = LocalProxy(_cv_app)
request_ctx: object = LocalProxy(_cv_app)


def __getattr__(name):
    if name == "request_ctx":
        return app_ctx

    raise AttributeError(name)
"#;

const TESTS_BASE: &str = r#"import flask


def test_options(app):
    assert app
"#;

/// The using side: one import and eight uses.
const TESTS_USES: &str = r#"import flask
from flask.globals import request_ctx


def test_options(app):
    assert app


def test_session_access(app):
    request_ctx._session.a = 1
    request_ctx._session.b = 2
    request_ctx._session.c = 3
    request_ctx._session.d = 4
    assert request_ctx._session.a
    assert request_ctx._session.b
    assert request_ctx._session.c
    assert request_ctx._session.d
"#;

/// [`TESTS_USES`] as the human merge wrote it.
const TESTS_FIXED: &str = r#"import flask
from flask.globals import app_ctx


def test_options(app):
    assert app


def test_session_access(app):
    app_ctx._session.a = 1
    app_ctx._session.b = 2
    app_ctx._session.c = 3
    app_ctx._session.d = 4
    assert app_ctx._session.a
    assert app_ctx._session.b
    assert app_ctx._session.c
    assert app_ctx._session.d
"#;

/// An edit of the test file that adds no use.
const TESTS_UNRELATED: &str = r#"import flask
from flask.globals import request_ctx


def test_options(app):
    assert app
    assert request_ctx


def test_other(app):
    assert flask
"#;

const TESTS_WITH_ONE_USE: &str = r#"import flask
from flask.globals import request_ctx


def test_options(app):
    assert app
    assert request_ctx
"#;

/// One file as `(path, base, alias side, using side, merged)`.
type File = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);

/// The findings with the alias on `side`, swapping ours/theirs in every file.
fn findings(side: MergeSide, files: &[File]) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|&(path, base, alias, using, merged)| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (alias, using),
                MergeSide::Theirs => (using, alias),
            };
            FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    check_merge(&versions)
}

#[test]
fn new_uses_of_a_name_turned_into_a_getattr_alias_are_reported() {
    let files = [
        (
            GLOBALS,
            GLOBALS_BASE,
            GLOBALS_ALIAS,
            GLOBALS_BASE,
            GLOBALS_ALIAS,
        ),
        (TESTS, TESTS_BASE, TESTS_BASE, TESTS_USES, TESTS_USES),
    ];
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_reported(side, &files, "request_ctx", TESTS);
    }
}

/// Exactly one broken reference, for `symbol` in `path`, blamed on `side`.
fn assert_reported(side: MergeSide, files: &[File], symbol: &str, path: &str) {
    let found = findings(side, files);
    let broken: Vec<&Finding> = found
        .iter()
        .filter(|f| f.kind == FindingKind::BrokenReference)
        .collect();
    assert_eq!(broken.len(), 1, "{side:?}: {files:?}: {found:#?}");
    assert_eq!(broken[0].symbol, symbol, "{side:?}: {found:#?}");
    assert_eq!(broken[0].path.as_deref(), Some(path), "{side:?}");
    assert_eq!(broken[0].side, Some(side), "{found:#?}");
}

/// A file that only names things, the same on the using side as in base; the
/// alias side edits an unrelated line.
fn naming(path: &'static str, text: &'static str, edited: &'static str) -> File {
    (path, text, edited, text, edited)
}

const DOCS: &str = ".. data:: request_ctx\n\nThe request context.\n";
const DOCS_EDITED: &str = ".. data:: request_ctx\n\nThe old request context.\n";

/// The reduced flask case plus `extra` files.
fn flask_with(extra: &[File]) -> Vec<File> {
    let mut files = vec![
        (
            GLOBALS,
            GLOBALS_BASE,
            GLOBALS_ALIAS,
            GLOBALS_BASE,
            GLOBALS_ALIAS,
        ),
        (TESTS, TESTS_BASE, TESTS_BASE, TESTS_USES, TESTS_USES),
    ];
    files.extend_from_slice(extra);
    files
}

#[test]
fn a_docs_file_naming_the_binding_does_not_hide_it() {
    let files = flask_with(&[naming("docs/api.rst", DOCS, DOCS_EDITED)]);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        assert_reported(side, &files, "request_ctx", TESTS);
    }
}

#[test]
fn every_prose_extension_is_ignored() {
    for path in [
        "README.md",
        "docs/a.markdown",
        "docs/a.rst",
        "notes.txt",
        "docs/a.adoc",
        "docs/UPPER.RST",
    ] {
        let files = flask_with(&[naming(path, DOCS, DOCS_EDITED)]);
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            assert_reported(side, &files, "request_ctx", TESTS);
        }
    }
}

#[test]
fn a_file_that_may_define_the_binding_still_hides_it() {
    let c = "int request_ctx(void) { return 1; }\n";
    let c_edited = "int request_ctx(void) { return 2; }\n";
    let py = "def request_ctx(:\n";
    let cases: &[&[File]] = &[
        &[naming("gen/foo.c", c, c_edited)],
        &[naming("src/flask/broken.py", py, py)],
        &[naming("docs/a.mdx", DOCS, DOCS_EDITED)],
        &[naming("docs/a.ipynb", DOCS, DOCS_EDITED)],
        &[naming("docs/README", DOCS, DOCS_EDITED)],
        &[naming("docs/a.unknown", DOCS, DOCS_EDITED)],
        // A prose file does not cancel a real opaque one.
        &[
            naming("docs/api.rst", DOCS, DOCS_EDITED),
            naming("gen/foo.c", c, c_edited),
        ],
    ];
    for extra in cases {
        let files = flask_with(extra);
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let found = findings(side, &files);
            assert!(
                found
                    .iter()
                    .all(|f| f.kind != FindingKind::BrokenReference || f.symbol != "request_ctx"),
                "{extra:?} ({side:?}): {found:#?}"
            );
        }
    }
}

/// `dropped_definitions` reads the same list of opaque files.
#[test]
fn dropped_definitions_ignore_prose_too() {
    let helper = ("a.py", "", "", "def helper_added():\n    return 1\n", "");
    let user = (
        "b.py",
        "x = 1\n",
        "x = 1\n",
        "x = helper_added()\n",
        "x = helper_added()\n",
    );
    let named = "helper_added\n";
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let files = [helper, user, naming("README.md", named, named)];
        let found = findings(side, &files);
        let broken: Vec<&Finding> = found
            .iter()
            .filter(|f| f.kind == FindingKind::BrokenReference)
            .collect();
        assert_eq!(broken.len(), 1, "{side:?}: {found:#?}");
        assert_eq!(broken[0].symbol, "helper_added", "{side:?}: {found:#?}");
        assert_eq!(broken[0].path.as_deref(), Some("b.py"), "{side:?}");

        let files = [helper, user, naming("gen/foo.c", named, named)];
        let found = findings(side, &files);
        assert!(
            found.iter().all(|f| f.kind != FindingKind::BrokenReference),
            "{side:?}: {found:#?}"
        );
    }
}

#[test]
fn no_finding_without_new_uses_of_a_lost_binding() {
    let globals = (
        GLOBALS,
        GLOBALS_BASE,
        GLOBALS_ALIAS,
        GLOBALS_BASE,
        GLOBALS_ALIAS,
    );
    let cases: &[(&str, &[File])] = &[
        (
            "the merge uses the new name",
            &[
                globals,
                (TESTS, TESTS_BASE, TESTS_BASE, TESTS_USES, TESTS_FIXED),
            ],
        ),
        (
            "no more uses than the alias side has",
            &[
                globals,
                (TESTS, TESTS_BASE, TESTS_USES, TESTS_USES, TESTS_USES),
            ],
        ),
        (
            "the using side added none",
            &[
                globals,
                (
                    TESTS,
                    TESTS_WITH_ONE_USE,
                    TESTS_WITH_ONE_USE,
                    TESTS_UNRELATED,
                    TESTS_UNRELATED,
                ),
            ],
        ),
        (
            "the name is still bound",
            &[
                (
                    GLOBALS,
                    GLOBALS_BASE,
                    GLOBALS_BOTH,
                    GLOBALS_BASE,
                    GLOBALS_BOTH,
                ),
                (TESTS, TESTS_BASE, TESTS_BASE, TESTS_USES, TESTS_USES),
            ],
        ),
        (
            "imported from another module of the merge",
            &[
                globals,
                (
                    "src/flask/compat.py",
                    "",
                    "",
                    "request_ctx = object()\n",
                    "request_ctx = object()\n",
                ),
                (
                    TESTS,
                    TESTS_BASE,
                    TESTS_BASE,
                    "from flask.compat import request_ctx\n\nprint(request_ctx)\n",
                    "from flask.compat import request_ctx\n\nprint(request_ctx)\n",
                ),
            ],
        ),
        (
            "the __getattr__ was already in base",
            &[
                (
                    GLOBALS,
                    GLOBALS_ALIAS,
                    GLOBALS_ALIAS,
                    GLOBALS_ALIAS,
                    GLOBALS_ALIAS,
                ),
                (TESTS, TESTS_BASE, TESTS_BASE, TESTS_USES, TESTS_USES),
            ],
        ),
    ];
    for (name, files) in cases {
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let found = findings(side, files);
            assert!(
                found
                    .iter()
                    .all(|f| f.kind != FindingKind::BrokenReference || f.symbol != "request_ctx"),
                "{name} ({side:?}): {found:#?}"
            );
        }
    }
}
