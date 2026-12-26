//! A dropped `module.exports.h = ..` line after `module.exports = { .. }`, and a
//! `require` of the name (bead yonk-1lp83.298). The other forms are in
//! `check_commonjs.rs` and `check_commonjs_members.rs`.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};

/// A file as `[path, base, dropping, using, merged]`.
type File<'a> = [&'a str; 5];

const HOME: &str = "module.exports = {};\nmodule.exports.h = () => 1;\n";
const HOME_LEFT: &str = "module.exports = {};\nmodule.exports.g = () => 1;\n";
const BEFORE: &str = "function z() {\n  return 0;\n}\nz();\n";
const USE: &str = "const { h } = require(\"./a\");\nfunction z() {\n  return h();\n}\nz();\n";
const USE_TEXT: &str = "const { h } = require(\"./a\")";

/// A file only the dropping side changed.
const fn removed<'a>(path: &'a str, before: &'a str, after: &'a str) -> File<'a> {
    [path, before, after, before, after]
}

/// A file only the using side changed.
const fn added<'a>(path: &'a str, before: &'a str, after: &'a str) -> File<'a> {
    [path, before, before, after, after]
}

/// A file neither side changed.
const fn same<'a>(path: &'a str, text: &'a str) -> File<'a> {
    [path, text, text, text, text]
}

/// Every finding of the merge, `dropping` being the side given.
fn check(files: &[File], dropping: MergeSide) -> Vec<Finding> {
    let versions: Vec<_> = files
        .iter()
        .map(|&[path, base, dropping_text, using, merged]| {
            let (ours, theirs) = match dropping {
                MergeSide::Ours => (dropping_text, using),
                MergeSide::Theirs => (using, dropping_text),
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

const SIDES: [(MergeSide, &str, &str); 2] = [
    (MergeSide::Ours, "ours", "theirs"),
    (MergeSide::Theirs, "theirs", "ours"),
];

/// One finding in `b.js`: `a.js` lost `h` and `b.js` got `use_text`.
fn assert_found(name: &str, files: &[File], use_text: &str) {
    for (side, by, other) in SIDES {
        let expected = Finding {
            path: Some("b.js".to_string()),
            // `yonk check` exits 2 for this kind.
            kind: FindingKind::BrokenReference,
            symbol: "h".to_string(),
            side: Some(side),
            message: format!(
                "{by} dropped `h` from `module.exports` of `a.js`, but {other} added `{use_text}`"
            ),
        };
        assert_eq!(check(files, side), [expected], "{name}, {side:?}");
    }
}

fn assert_silent(name: &str, files: &[File]) {
    for (side, _, _) in SIDES {
        assert_eq!(check(files, side), [], "{name}, {side:?}");
    }
}

/// The merge of the renamed export with `b.js` changed to `user`.
fn with_user(user: &str) -> [File<'_>; 2] {
    [removed("a.js", HOME, HOME_LEFT), added("b.js", BEFORE, user)]
}

/// The merge of a change to `a.js` with the use in `b.js`.
fn with_home<'a>(before: &'a str, after: &'a str) -> [File<'a>; 2] {
    [removed("a.js", before, after), added("b.js", BEFORE, USE)]
}

#[test]
fn the_case_of_the_bead_is_reported() {
    assert_found("js-exports-bracket", &with_user(USE), USE_TEXT);
}

#[test]
fn a_name_dropped_from_the_object_or_a_line_is_reported() {
    for (name, before, after) in [
        (
            "a line after an object with keys",
            "module.exports = { z: 1 };\nmodule.exports.h = () => 1;\n",
            "module.exports = { z: 1 };\n",
        ),
        (
            "a key before a line that stays",
            "module.exports = { h: () => 1 };\nmodule.exports.z = 1;\n",
            "module.exports = {};\nmodule.exports.z = 1;\n",
        ),
        (
            "both the key and the line",
            "module.exports = { h: 1 };\nmodule.exports.h = () => 1;\n",
            "module.exports = {};\n",
        ),
    ] {
        assert_found(name, &with_home(before, after), USE_TEXT);
    }
}

#[test]
fn the_other_uses_are_reported() {
    for (user, text) in [
        ("require(\"./a\").h();\n", "require(\"./a\").h"),
        ("const a = require(\"./a\");\na.h();\n", "const a = require(\"./a\"); a.h"),
    ] {
        assert_found(text, &with_user(user), text);
    }
}

/// What the module exports can't be read with certainty.
#[test]
fn unknown_exports_are_silent() {
    let (h, g) = ("module.exports.h = () => 1;\n", "module.exports.g = () => 1;\n");
    // The code before the `h` line, and the code after it.
    for (name, top, end) in [
        ("spread", "module.exports = { ...require('./k') };\n", ""),
        ("computed key", "module.exports = { [k]: 1 };\n", ""),
        ("assigned computed key", "module.exports = {};\n", "module.exports[k] = 1;\n"),
        ("quoted", "module.exports = {};\n", "module.exports['h'] = 1;\n"),
        (
            "loop",
            "module.exports = {};\n",
            "for (const k in module.exports) fill(k);\n",
        ),
        (
            "Object.assign",
            "module.exports = {};\n",
            "Object.assign(module.exports, require('./k'));\n",
        ),
        ("passed on", "module.exports = {};\n", "fill(module.exports);\n"),
        ("spread elsewhere", "module.exports = {};\n", "fill({ ...module.exports });\n"),
        ("alias", "module.exports = {};\n", "const m = module.exports;\nfill(m);\n"),
        ("chained with exports", "exports = module.exports = {};\n", ""),
        ("bare line after", "module.exports = {};\n", "exports.k = 1;\n"),
        ("bare line before", "exports.k = 1;\nmodule.exports = {};\n", ""),
        ("a second object", "module.exports = {};\n", "module.exports = {};\n"),
        ("a line before", "module.exports.k = 1;\nmodule.exports = {};\n", ""),
        ("prototype", "module.exports = {};\n", "module.exports.__proto__ = fill();\n"),
        ("syntax error", "module.exports = {};\n", "function (\n"),
    ] {
        let before = format!("{top}{h}{end}");
        let after = format!("{top}{g}{end}");
        assert_silent(name, &with_home(&before, &after));
        // Only the dropping side has the unclear code.
        assert_silent(name, &with_home(HOME, &after));
    }
}

#[test]
fn a_name_that_is_still_exported_is_silent() {
    let twice = format!("{HOME}module.exports.h = () => 2;\n");
    let object = "module.exports = { h: () => 1 };\n";
    let in_if = "module.exports = {};\nif (z) {\n  module.exports.h = () => 1;\n}\n";
    let bare = "module.exports = {};\nexports.h = () => 1;\n";
    let both = format!("{HOME}exports.h = () => 1;\n");
    let both_left = format!("{HOME_LEFT}exports.h = () => 1;\n");
    for (name, before, after) in [
        ("a second line", twice.as_str(), HOME),
        ("from a line to the object", HOME, object),
        ("from the object to a line", object, HOME),
        ("in an if", HOME, in_if),
        ("a bare line", HOME, bare),
        ("a bare line that stays", &both, &both_left),
    ] {
        assert_silent(name, &with_home(before, after));
    }
}

#[test]
fn a_use_that_copes_is_silent() {
    for (name, user) in [
        ("default", "const { h = f } = require(\"./a\");\nh();\n"),
        ("renamed with a default", "const { h: x = f } = require(\"./a\");\nx();\n"),
        ("tested", "const { h } = require(\"./a\");\nif (h) h();\n"),
        ("optional call", "const { h } = require(\"./a\");\nh?.();\n"),
        ("typeof", "const { h } = require(\"./a\");\nif (typeof h === 'function') h();\n"),
        ("or", "const { h } = require(\"./a\");\n(h || f)();\n"),
        ("try", "try {\n  const { h } = require(\"./a\");\n  h();\n} catch {}\n"),
    ] {
        assert_silent(name, &with_user(user));
    }
}

#[test]
fn what_the_merge_did_not_break_is_silent() {
    let home = removed("a.js", HOME, HOME_LEFT);
    let edited = format!("{USE}// more\n");
    assert_silent("both changes on one side", &[home, removed("b.js", BEFORE, USE)]);
    assert_silent("the use is in base", &[home, added("b.js", USE, &edited)]);
    assert_silent("only the drop", &[home, same("b.js", USE)]);
    assert_silent("only the use", &[same("a.js", HOME), added("b.js", BEFORE, USE)]);
    assert_silent("never exported", &[same("a.js", HOME_LEFT), added("b.js", BEFORE, USE)]);
}
