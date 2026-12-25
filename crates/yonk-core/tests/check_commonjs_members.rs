//! A dropped `exports.h = ..` line, and a use of the name through
//! `const a = require("./a")` (bead yonk-1lp83.179). The other forms are in
//! `check_commonjs.rs`.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};

/// A file as `[path, base, dropping, using, merged]`.
type File<'a> = [&'a str; 5];

const HOME: &str = "exports.h = function h() {\n  return 1;\n};\n\nexports.z = 1;\n";
const HOME_LEFT: &str = "exports.g = function g() {\n  return 1;\n};\n\nexports.z = 1;\n";
const BEFORE: &str = "exports.u = 0;\n";
const USE: &str = "const a = require('./a');\nexports.u = a.h();\n";
const PATTERN: &str = "const { h } = require('./a');\nexports.u = h();\n";

const NAMESPACE_TEXT: &str = "const a = require(\"./a\"); a.h";
const PATTERN_TEXT: &str = "const { h } = require(\"./a\")";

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

/// One finding in `u.js`: `a.js` lost `h` and `u.js` got `use_text`.
fn assert_found(name: &str, files: &[File], use_text: &str) {
    for (side, by, other) in SIDES {
        let expected = Finding {
            path: Some("u.js".to_string()),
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

/// The merge of the renamed export with `u.js` changed to `user`.
fn with_user(user: &str) -> [File<'_>; 2] {
    [removed("a.js", HOME, HOME_LEFT), added("u.js", BEFORE, user)]
}

#[test]
fn the_cases_of_the_bead_are_reported() {
    assert_found("js-require-member", &with_user(USE), NAMESPACE_TEXT);
    assert_found("js-exports-destructure", &with_user(PATTERN), PATTERN_TEXT);
}

#[test]
fn a_dropped_export_line_is_seen_in_each_form() {
    for (name, before, after) in [
        ("module.exports.h", "module.exports.h = () => 1;\nexports.z = 1;\n", "exports.z = 1;\n"),
        ("the only export", "exports.h = () => 1;\n", "const h = () => 1;\nh();\n"),
        ("object to lines", "module.exports = { h: 1, z: 1 };\n", "exports.z = 1;\n"),
        ("lines to object", "exports.h = 1;\nexports.z = 1;\n", "module.exports = { z: 1 };\n"),
        (
            "`this` and `arguments` of a function",
            "exports.h = 1;\nexports.z = function () {\n  return [this, arguments];\n};\n",
            "exports.z = function () {\n  return [this, arguments];\n};\n",
        ),
        (
            "run as a script",
            "exports.h = 1;\nexports.z = 1;\nif (require.main === module) {\n  go();\n}\n",
            "exports.z = 1;\nif (require.main === module) {\n  go();\n}\n",
        ),
    ] {
        for (user, text) in [(USE, NAMESPACE_TEXT), (PATTERN, PATTERN_TEXT)] {
            let files = [removed("a.js", before, after), added("u.js", BEFORE, user)];
            assert_found(name, &files, text);
        }
    }
}

#[test]
fn a_use_through_a_local_is_reported() {
    for (name, user) in [
        ("created", "const a = require('./a');\nexports.u = new a.h();\n"),
        ("member read", "const a = require('./a');\nexports.u = a.h.x;\n"),
        ("in parentheses", "const a = (require('./a'));\nexports.u = ((a).h)();\n"),
        ("in a function", "const a = require('./a');\nexports.u = () => a.h(a.z);\n"),
        ("bound in a function", "exports.u = () => {\n  const a = require('./a');\n  return a.h();\n};\n"),
        ("twice", "const a = require('./a');\nexports.u = a.h() + a.h();\n"),
    ] {
        assert_found(name, &with_user(user), NAMESPACE_TEXT);
    }
    let home = removed("a.js", HOME, HOME_LEFT);
    let base = "const a = require('./a');\nexports.u = a.z;\n";
    let user = "const a = require('./a');\nexports.u = a.z + a.h();\n";
    assert_found("the local was there", &[home, added("u.js", base, user)], NAMESPACE_TEXT);
    let guarded = "const a = require('./a');\nexports.v = a.h || 1;\n";
    let user = format!("{guarded}const b = require('./a');\nexports.u = b.h();\n");
    assert_found(
        "beside a guarded one",
        &[home, added("u.js", guarded, &user)],
        "const b = require(\"./a\"); b.h",
    );
    let user = format!("{USE}const b = require('./a');\nexports.v = b.h();\n");
    assert_found(
        "beside a broken one",
        &[home, added("u.js", USE, &user)],
        "const b = require(\"./a\"); b.h",
    );
}

/// The user copes without the name, or it is unclear what `a` is.
#[test]
fn a_local_that_may_be_fine_is_silent() {
    for (name, rest) in [
        ("tested", "if (a.h) a.h();\n"),
        ("optional call", "exports.u = a.h?.();\n"),
        ("optional member", "exports.u = a?.h();\n"),
        ("member of it, optional", "exports.u = a.h?.x;\n"),
        ("or", "exports.u = (a.h || Date)();\n"),
        ("and", "exports.u = a.h && a.h();\n"),
        ("typeof", "exports.u = typeof a.h === 'function' ? a.h() : 0;\n"),
        ("in", "exports.u = 'h' in a ? a.h() : 0;\n"),
        ("hasOwnProperty", "exports.u = a.hasOwnProperty('h') ? a.h() : 0;\n"),
        ("only a value", "const x = a.h;\nexports.u = x;\n"),
        ("the call in a try", "try {\n  a.h();\n} catch {}\n"),
        ("passed on", "fill(a);\nexports.u = a.h();\n"),
        ("in an object", "fill({ a });\nexports.u = a.h();\n"),
        ("by a key", "a['h'] ??= Date;\nexports.u = a.h();\n"),
        ("written to", "a.h = () => 1;\nexports.u = a.h();\n"),
        ("another member written to", "a.k = 1;\nexports.u = a.h();\n"),
        ("a parameter", "exports.u = (a) => a.h();\n"),
        ("another name", "exports.u = a.z;\nconst h = 1;\n"),
        ("mocked", "jest.mock('./a', () => ({ h: 1 }));\nexports.u = a.h();\n"),
    ] {
        let user = format!("const a = require('./a');\n{rest}");
        assert_silent(name, &with_user(&user));
    }
    for (name, user) in [
        ("reassigned", "let a = require('./a');\na = { h: Date };\nexports.u = a.h();\n"),
        ("the require in a try", "try {\n  const a = require('./a');\n  a.h();\n} catch {}\n"),
        (
            "bound twice",
            "function k() {\n  const a = require('./a');\n  return a.z;\n}\nfunction l(a) {\n  return a.h();\n}\n",
        ),
        ("a pattern with a default", "const { h = 1 } = require('./a');\nexports.u = h;\n"),
    ] {
        assert_silent(name, &with_user(user));
    }
}

/// The exports can't be read with certainty, or still have the name.
#[test]
fn unknown_exports_are_silent() {
    for (name, more) in [
        ("Object.assign", "Object.assign(exports, { h: 1 });\n"),
        ("Object.assign of another", "Object.assign(exports, require('./k'));\n"),
        ("loop", "for (const k of ['h']) exports[k] = 1;\n"),
        ("quoted", "exports['h'] = 1;\n"),
        ("in an if", "if (exports.z) {\n  exports.h = 1;\n}\n"),
        ("in a function", "function k() {\n  exports.h = 1;\n}\nk();\n"),
        ("this", "this.h = 1;\n"),
        ("this in an arrow function", "[1].forEach(() => fill(this));\n"),
        ("arguments", "fill(arguments[0]);\n"),
        ("chained", "exports.k = exports.h = 1;\n"),
        ("alias", "const e = exports;\nfill(e);\n"),
        ("module passed on", "fill(module);\n"),
        ("ES export", "export const h = 1;\n"),
        ("mixed with an object", "module.exports = { z: 1 };\n"),
        ("prototype", "exports.__proto__ = fill();\n"),
        ("still there", "module.exports.h = 1;\n"),
        ("syntax error", "function (\n"),
    ] {
        let left = format!("{HOME_LEFT}{more}");
        // Also with `more` in every version, so that only the line is dropped.
        let base = format!("{HOME}{more}");
        for user in [USE, PATTERN] {
            for before in [HOME, base.as_str()] {
                let files = [removed("a.js", before, &left), added("u.js", BEFORE, user)];
                assert_silent(name, &files);
            }
        }
    }
    for (name, left) in [
        ("an object with the name", "const h = 1;\nmodule.exports = { h };\n"),
        ("only `this`", "this.h = 1;\n"),
        ("another value", "module.exports = require('./k');\n"),
        ("ES exports", "export const h = 1;\nexport const z = 1;\n"),
        ("deleted", ""),
    ] {
        for user in [USE, PATTERN] {
            let files = [removed("a.js", HOME, left), added("u.js", BEFORE, user)];
            for (side, _, _) in SIDES {
                let found = check(&files, side);
                let ours = |f: &Finding| f.message.contains("from `module.exports`");
                assert!(!found.iter().any(ours), "{name}, {side:?}: {found:?}");
            }
        }
    }
    let toplevel = "exports.toString = () => 1;\nexports.z = 1;\n";
    assert_silent(
        "inherited by every object",
        &[
            removed("a.js", toplevel, "exports.z = 1;\n"),
            added("u.js", BEFORE, &USE.replace("a.h", "a.toString")),
        ],
    );
}

#[test]
fn what_the_merge_did_not_break_is_silent() {
    let home = removed("a.js", HOME, HOME_LEFT);
    for user in [USE, PATTERN] {
        let edited = format!("{user}// more\n");
        assert_silent("both changes on one side", &[home, removed("u.js", BEFORE, user)]);
        assert_silent("the use is in base", &[home, added("u.js", user, &edited)]);
        assert_silent("only the drop", &[home, same("u.js", user)]);
        assert_silent("never exported", &[same("a.js", HOME_LEFT), added("u.js", BEFORE, user)]);
    }
    let guarded = "const a = require('./a');\nif (a.h) a.h();\n";
    let second = format!("{USE}exports.v = a.h(2);\n");
    let another = format!("{USE}const b = require('./a');\nif (b.h) b.h();\n");
    for (name, before, after) in [
        ("a second call", USE, second.as_str()),
        ("a guard removed", guarded, USE),
        ("a guarded use beside a broken one", USE, another.as_str()),
        ("rewritten from a member", "exports.u = require('./a').h();\n", USE),
        ("rewritten from a pattern", PATTERN, USE),
        ("the local renamed", USE, "const b = require('./a');\nexports.u = b.h();\n"),
    ] {
        assert_silent(name, &[home, added("u.js", before, after)]);
    }
    assert_silent(
        "the use moved to another file",
        &[home, added("c.js", USE, ""), added("u.js", BEFORE, USE)],
    );
}

#[test]
fn a_guarded_local_elsewhere_hides_nothing() {
    let files = [
        removed("a.js", HOME, HOME_LEFT),
        same("c.js", "const a = require('./a');\nif (a.h) a.h();\n"),
        added("u.js", BEFORE, PATTERN),
    ];
    assert_found("c.js is unchanged", &files, PATTERN_TEXT);
}
