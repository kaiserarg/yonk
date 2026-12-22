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
        let found = findings(side, &files);
        let broken: Vec<&Finding> = found
            .iter()
            .filter(|f| f.kind == FindingKind::BrokenReference)
            .collect();
        assert_eq!(broken.len(), 1, "{side:?}: {found:#?}");
        assert_eq!(broken[0].symbol, "request_ctx", "{side:?}: {found:#?}");
        assert_eq!(broken[0].path.as_deref(), Some(TESTS), "{side:?}");
        assert_eq!(broken[0].side, Some(side), "{found:#?}");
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
