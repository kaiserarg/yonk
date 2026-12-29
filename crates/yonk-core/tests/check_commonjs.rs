//! A `require` one side adds of a name the other side dropped from
//! `module.exports`: git merges it clean and the name is `undefined` at run
//! time (bead yonk-k7p9r).
use std::cell::Cell;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};

/// A file as `[path, base, dropping, using, merged]`.
type File<'a> = [&'a str; 5];

const HOME: &str = "function h() {\n  return 1;\n}\nfunction g() {\n  return h();\n}\nmodule.exports = { h, g };\n";
const HOME_LEFT: &str = "function h() {\n  return 1;\n}\nfunction g() {\n  return h();\n}\nmodule.exports = { g };\n";
const USE: &str = "const { h } = require(\"./a\");\n\nmodule.exports = h();\n";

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

fn versions<'a>(files: &[File<'a>], dropping: MergeSide) -> Vec<FileVersions<'a>> {
    files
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
        .collect()
}

/// Every finding of the merge, `dropping` being the side given.
fn check(files: &[File], dropping: MergeSide) -> Vec<Finding> {
    check_merge(&versions(files, dropping))
}

/// The merge's tree beyond its own files, counting the reads.
struct Repo<'a> {
    files: &'a [(&'a str, &'a str)],
    reads: Cell<usize>,
}

impl RepoFiles for Repo<'_> {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        self.reads.set(self.reads.get() + 1);
        let text = |p: &String| self.files.iter().find(|(path, _)| path == p);
        paths
            .iter()
            .map(|p| text(p).map(|(_, text)| text.to_string()))
            .collect()
    }
}

/// Every finding with the unchanged files `repo`, and how often they were read.
fn check_in(files: &[File], repo: &[(&str, &str)], dropping: MergeSide) -> (Vec<Finding>, usize) {
    let repo = Repo {
        files: repo,
        reads: Cell::new(0),
    };
    let found = check_merge_in(&versions(files, dropping), &repo);
    (found, repo.reads.get())
}

const SIDES: [(MergeSide, &str, &str); 2] = [
    (MergeSide::Ours, "ours", "theirs"),
    (MergeSide::Theirs, "theirs", "ours"),
];

/// One finding in `b.js`: `home` lost `h` and `b.js` got `use_text`.
fn assert_found(name: &str, files: &[File], home: &str, use_text: &str) {
    for (side, by, other) in SIDES {
        let expected = Finding {
            path: Some("b.js".to_string()),
            // `yonk check` exits 2 for this kind.
            kind: FindingKind::BrokenReference,
            symbol: "h".to_string(),
            side: Some(side),
            message: format!(
                "{by} dropped `h` from `module.exports` of `{home}`, but {other} added `{use_text}`"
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

/// The merge of the dropped key with `b.js` added as `user`.
fn with_user(user: &str) -> [File<'_>; 2] {
    [removed("a.js", HOME, HOME_LEFT), added("b.js", "", user)]
}

#[test]
fn a_use_of_a_dropped_name_is_reported() {
    let plain = "const { h } = require(\"./a\")";
    let member = "require(\"./a\").h";
    for (name, user, expected) in [
        ("the bead's case", USE, plain),
        ("renamed", "const { h: x } = require(\"./a\");\n\nx();\n", plain),
        ("single quotes", "const { h } = require('./a');\n\nh();\n", plain),
        ("beside a default", "const { g = 1, h } = require(\"./a\");\n\nh(g);\n", plain),
        ("nested pattern", "const { h: { x } } = require(\"./a\");\n\nx();\n", plain),
        ("member called", "module.exports = require(\"./a\").h();\n", member),
        ("member in parentheses", "module.exports = (require(\"./a\").h)();\n", member),
        ("member bound", "const x = require(\"./a\").h;\n\nx();\n", member),
        ("member created", "module.exports = new (require(\"./a\").h)();\n", member),
        ("member read", "module.exports = require(\"./a\").h.x;\n", member),
        ("member as a value", "module.exports = { k: require(\"./a\").h };\n", member),
        ("member assigned", "exports.k = require(\"./a\").h;\n", member),
        ("member returned", "function k() {\n  return require(\"./a\").h;\n}\nk();\n", member),
    ] {
        assert_found(name, &with_user(user), "a.js", expected);
    }
    assert_found(
        "a use beside one in base of another name",
        &[
            removed("a.js", HOME, HOME_LEFT),
            added(
                "b.js",
                "const { g } = require(\"./a\");\n\ng();\n",
                "const { g, h } = require(\"./a\");\n\ng(h());\n",
            ),
        ],
        "a.js",
        plain,
    );
}

#[test]
fn the_module_is_found_by_path() {
    for (home, source) in [
        ("a.js", "./a.js"),
        ("a/index.js", "./a"),
        ("a/index.js", "./a/index"),
        ("a.cjs", "./a.cjs"),
    ] {
        let expected = format!("const {{ h }} = require(\"{source}\")");
        let user = format!("{expected};\n\nmodule.exports = h();\n");
        let files = [removed(home, HOME, HOME_LEFT), added("b.js", "", &user)];
        assert_found(source, &files, home, &expected);
    }
    for (home, source) in [
        ("a.js", "a"),
        ("a.js", "./a.cjs"),
        ("a.js", "./a.ts"),
        ("a.cjs", "./a"),
        ("a.js", "../a"),
    ] {
        let user = USE.replace("./a", source);
        let files = [removed(home, HOME, HOME_LEFT), added("b.js", "", &user)];
        assert_silent(source, &files);
    }
    assert_silent(
        "two files fit",
        &[
            removed("a.js", HOME, HOME_LEFT),
            same("a/index.js", HOME),
            added("b.js", "", USE),
        ],
    );
}

#[test]
fn a_dropped_key_is_seen_in_each_form() {
    let body = "function h() {\n  return 1;\n}\n";
    let edit = |before: &str, after: &str| (format!("{body}{before}"), format!("{body}{after}"));
    for (name, (before, after)) in [
        (
            "still the value of another key",
            edit("module.exports = { h, g: h };\n", "module.exports = { g: h };\n"),
        ),
        (
            "a quoted key",
            edit("module.exports = { \"h\": h, g: h };\n", "module.exports = { g: h };\n"),
        ),
        (
            "a method and a comment",
            edit(
                "module.exports = {\n  // both\n  h() {},\n  g: h,\n};\n",
                "module.exports = {\n  // one\n  g: h,\n};\n",
            ),
        ),
        (
            "run as a script",
            edit(
                "module.exports = { h, g: 1 };\nif (require.main === module) {\n  h();\n}\n",
                "module.exports = { g: 1 };\nif (require.main === module) {\n  h();\n}\n",
            ),
        ),
    ] {
        let files = [removed("a.js", &before, &after), added("b.js", "", USE)];
        assert_found(name, &files, "a.js", "const { h } = require(\"./a\")");
    }
}

/// The exports can't be read with certainty, or still have the name.
#[test]
fn unknown_exports_are_silent() {
    for (name, extra_before, keys_before, keys_after, after) in [
        ("spread", "const o = { h };\n", "h, ...o", "...o", ""),
        ("computed key", "const k = 'h';\n", "h, [k]: h", "[k]: h", ""),
        ("__proto__", "const o = { h };\n", "h, __proto__: o", "__proto__: o", ""),
        ("loop", "", "h, g: 1", "g: 1", "for (const f of [h]) module.exports[f.name] = f;\n"),
        ("Object.assign onto it", "", "h, g: 1", "g: 1", "Object.assign(module.exports, { h });\n"),
        ("exports.h stays", "", "h, g: 1", "g: 1", "exports.h = h;\n"),
        ("module.exports.h stays", "", "h, g: 1", "g: 1", "module.exports.h = h;\n"),
        ("alias", "", "h, g: 1", "g: 1", "const m = module;\nm.g = h;\n"),
        ("alias before", "const e = exports;\n", "h, g: 1", "g: 1", ""),
    ] {
        let text = |keys: &str| {
            format!("function h() {{}}\n{extra_before}module.exports = {{ {keys} }};\n{after}")
        };
        let (before, left) = (text(keys_before), text(keys_after));
        assert_silent(name, &[removed("a.js", &before, &left), added("b.js", "", USE)]);
    }
    let assign = HOME_LEFT.replace("{ g }", "Object.assign({ g }, { h })");
    assert_silent(
        "Object.assign as the value",
        &[removed("a.js", HOME, &assign), added("b.js", "", USE)],
    );
    let toplevel = HOME_LEFT.replace("module.exports = { g };", "if (g) {\n  module.exports = { g };\n}");
    assert_silent(
        "not at the top level",
        &[removed("a.js", HOME, &toplevel), added("b.js", "", USE)],
    );
    assert_silent(
        "inherited by every object",
        &[
            removed(
                "a.js",
                "const g = 1;\nmodule.exports = { toString() {}, g };\n",
                "const g = 1;\nmodule.exports = { g };\n",
            ),
            added("b.js", "", &USE.replace("h }", "toString }").replace("h()", "toString()")),
        ],
    );
}

/// The user copes without the name, or it is unclear what it requires.
#[test]
fn a_use_that_may_be_fine_is_silent() {
    for (name, user) in [
        ("default", "const { h = 1 } = require(\"./a\");\n\nmodule.exports = h;\n"),
        ("renamed default", "const { h: x = 1 } = require(\"./a\");\n\nmodule.exports = x;\n"),
        ("tested", "const { h } = require(\"./a\");\n\nif (h) {\n  h();\n}\n"),
        ("negated", "const { h } = require(\"./a\");\n\nmodule.exports = !h;\n"),
        ("typeof", "const { h } = require(\"./a\");\n\nmodule.exports = typeof (h);\n"),
        ("and", "const { h: x } = require(\"./a\");\n\nmodule.exports = x && x();\n"),
        ("ternary", "const x = require(\"./a\").h;\n\nmodule.exports = x ? x() : 1;\n"),
        ("optional call of it", "const { h } = require(\"./a\");\n\nmodule.exports = h?.();\n"),
        ("reassigned", "let { h } = require(\"./a\");\n\nh = () => 1;\nh();\n"),
        ("reassigned by a pattern", "let { h } = require(\"./a\");\n\n[h] = [1];\n"),
        ("optional member", "module.exports = require(\"./a\")?.h;\n"),
        ("optional member call", "module.exports = require(\"./a\").h?.();\n"),
        ("member of it, optional", "module.exports = require(\"./a\").h?.x;\n"),
        ("member or", "module.exports = require(\"./a\").h || 1;\n"),
        ("member tested", "if (require(\"./a\").h) {\n  go();\n}\n"),
        ("try", "try {\n  const { h } = require(\"./a\");\n  h();\n} catch {}\n"),
        ("mocked", "jest.mock(\"./a\", () => ({ h: 1 }));\nconst { h } = require(\"./a\");\n\nh();\n"),
        ("rebound", "function k(require) {\n  const { h } = require(\"./a\");\n  h();\n}\nk();\n"),
        ("template path", "const { h } = require(`./a`);\n\nh();\n"),
        ("assigned member", "require(\"./a\").h = () => 1;\nconst { h } = require(\"./a\");\n\nh();\n"),
        ("another name", "const { g } = require(\"./a\");\nconst h = 1;\n\ng(h);\n"),
        ("only in a comment", "// const { h } = require(\"./a\");\nmodule.exports = 1;\n"),
    ] {
        assert_silent(name, &with_user(user));
    }
    assert_silent(
        "another file puts it back",
        &[
            removed("a.js", HOME, HOME_LEFT),
            added("b.js", "", USE),
            same("c.js", "const a = require(\"./a\");\n\na.h = () => 1;\n"),
        ],
    );
    assert_silent(
        "a file that can't be parsed names it",
        &[
            removed("a.js", HOME, HOME_LEFT),
            added("b.js", "", USE),
            same("c.vue", "<script>\nrequire('./a').h = 1;\n</script>\n"),
        ],
    );
}

#[test]
fn a_syntax_error_is_silent() {
    let broken_home = format!("{HOME_LEFT}function (\n");
    assert_silent(
        "in the module",
        &[removed("a.js", HOME, &broken_home), added("b.js", "", USE)],
    );
    assert_silent("in the user", &with_user(&format!("{USE}function (\n")));
}

#[test]
fn what_the_merge_did_not_break_is_silent() {
    let home = removed("a.js", HOME, HOME_LEFT);
    let edited = format!("{USE}// more\n");
    assert_silent(
        "both changes on one side",
        &[home, removed("b.js", "", USE)],
    );
    assert_silent("the use is in base", &[home, added("b.js", USE, &edited)]);
    assert_silent("only the drop", &[home, same("b.js", USE)]);
    assert_silent(
        "only the use, never exported",
        &[same("a.js", HOME_LEFT), added("b.js", "", USE)],
    );
    let grown = HOME_LEFT.replace("{ g }", "{ g, k: h }");
    assert_silent(
        "never exported in base",
        &[removed("a.js", HOME_LEFT, &grown), added("b.js", "", USE)],
    );
    assert_silent(
        "the use moved to another file",
        &[home, added("c.js", USE, ""), added("b.js", "", USE)],
    );
    assert_silent(
        "the merge keeps the key",
        &[
            ["a.js", HOME, HOME_LEFT, HOME, HOME],
            added("b.js", "", USE),
        ],
    );
    assert_silent(
        "the merge drops the use",
        &[home, ["b.js", "", "", USE, "module.exports = 1;\n"]],
    );
}

/// `broken_references` already reports a definition that is gone as well.
#[test]
fn a_deleted_function_is_reported_once() {
    let before = "function h() {\n  return 1;\n}\nfunction g() {\n  return 2;\n}\nmodule.exports = { h, g };\n";
    let after = "function g() {\n  return 2;\n}\nmodule.exports = { g };\n";
    let files = [removed("a.js", before, after), added("b.js", "", USE)];
    for (side, _, _) in SIDES {
        let found = check(&files, side);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(found[0].message.contains("renamed or deleted"), "{found:?}");
    }
}

/// The bead's module: `h` is dropped and its definition deleted.
const INDEX: &str = "function h() { return 1; }\nfunction k() { return 2; }\nmodule.exports = { h, k };\n";
const INDEX_LEFT: &str = "function k() { return 2; }\nmodule.exports = { k };\n";
const FILE_A: &str = "exports.h = () => 1;\n";
const USE_A: &str = "const { h } = require(\"./a\");\nexports.u = h();\n";

/// The merge that deletes `h` from `a/index.js` and gives `u.js` the text `user`.
fn deleted(user: &str) -> [File<'_>; 2] {
    [
        removed("a/index.js", INDEX, INDEX_LEFT),
        added("u.js", "exports.u = 0;\n", user),
    ]
}

/// The merge that only drops `h` from the exports, which this module reports.
fn dropped<'a>(home: &'a str, user: &'a str) -> [File<'a>; 2] {
    [
        removed(home, HOME, HOME_LEFT),
        added("u.js", "exports.u = 0;\n", user),
    ]
}

/// `./a` is `a.js` before `a/index.js` (bead yonk-1lp83.65).
#[test]
fn an_unchanged_file_wins_over_a_deleted_name() {
    for user in [
        USE_A,
        "const { h: x } = require(\"./a\");\nexports.u = x();\n",
        "const { k: h } = require(\"./a\");\nconst { h: x } = require(\"./a\");\nexports.u = h(x());\n",
        "const h = require(\"./a\").h;\nexports.u = h();\n",
        "exports.u = require(\"./a\").h();\n",
    ] {
        let files = deleted(user);
        for (side, _, _) in SIDES {
            let got = check_in(&files, &[("a.js", FILE_A)], side);
            assert_eq!(got, (vec![], 1), "{user}, {side:?}");
            let (found, reads) = check_in(&files, &[], side);
            assert_eq!((found.len(), reads), (1, 1), "{user}, {side:?}: {found:?}");
            assert_eq!(check(&files, side), found, "{user}, {side:?}");
        }
    }
}

/// A finding that the definition is gone stays on any doubt.
#[test]
fn a_deleted_name_that_may_be_used_stays_reported() {
    let with = |more: &str| format!("{USE_A}{more}");
    let forward = "module.exports = require(\"./a/index\"); // h\n";
    let joined = "module.exports = require(__dirname + \"/a/index\"); // h\n";
    let other_main = "{ \"main\": \"lib.js\" }";
    for (name, user, unchanged, reads) in [
        ("forwards", with(""), ("a.js", forward), 1),
        ("forwards by directory", with(""), ("a.js", joined), 1),
        ("lacks the name", with(""), ("a.js", "exports.k = 1;\n"), 1),
        ("only another main", with(""), ("a/package.json", other_main), 1),
        ("only another ending", with(""), ("a.ts", FILE_A), 1),
        ("member of the index", with("exports.v = require(\"./a/index\").h;\n"), ("a.js", FILE_A), 0),
        ("pattern of the index",
            with("function v() {\n  const { h } = require(\"./a/index\");\n  h();\n}\n"),
            ("a.js", FILE_A), 0),
        ("import of the index", format!("import {{ h as g }} from \"./a/index\";\n{USE_A}g();\n"),
            ("a.js", FILE_A), 0),
        ("member of something", with("exports.v = exports.x.h;\n"), ("a.js", FILE_A), 0),
        ("bound in a function only",
            "function v() {\n  const { h } = require(\"./a\");\n  h();\n}\nh();\n".to_string(),
            ("a.js", FILE_A), 0),
    ] {
        for (side, _, _) in SIDES {
            let (found, read) = check_in(&deleted(&user), &[unchanged], side);
            assert_eq!((found.len(), read), (1, reads), "{name}, {side:?}: {found:?}");
            assert!(found[0].message.contains("renamed or deleted"), "{name}: {found:?}");
        }
    }
}

#[test]
fn an_unchanged_file_wins_over_a_dropped_name() {
    let index = "a/index.js";
    for (name, home, source, unchanged, want) in [
        ("nothing else", index, "./a", ("b.js", FILE_A), 1),
        ("ts", index, "./a", ("a.ts", FILE_A), 0),
        ("tsx", index, "./a", ("a.tsx", FILE_A), 0),
        ("d.ts", index, "./a", ("a.d.ts", FILE_A), 0),
        ("js", index, "./a", ("a.js", FILE_A), 0),
        ("jsx", index, "./a", ("a.jsx", FILE_A), 0),
        ("mjs", index, "./a", ("a.mjs", FILE_A), 0),
        ("cjs", index, "./a", ("a.cjs", FILE_A), 0),
        ("json", index, "./a", ("a.json", "{}"), 0),
        ("another main", index, "./a", ("a/package.json", "{ \"main\": \"lib.js\" }"), 0),
        ("another main, slash", index, "./a/", ("a/package.json", "{ \"main\": \"lib.js\" }"), 0),
        ("the file itself", index, "./a/index", ("a/package.json", "{ \"main\": \"lib.js\" }"), 1),
        ("invalid package.json", index, "./a", ("a/package.json", "{"), 0),
        ("own main", index, "./a", ("a/package.json", "{ \"main\": \"./index.js\" }"), 1),
        ("no main", index, "./a", ("a/package.json", "{ \"name\": \"a\" }"), 1),
        ("main of the root", "index.js", ".", ("package.json", "{ \"main\": \"lib.js\" }"), 0),
        ("the root", "index.js", ".", ("package.json", "{ \"main\": \"index.js\" }"), 1),
        ("a space", "a b/index.js", "./a b", ("b.js", FILE_A), 0),
    ] {
        let user = USE_A.replace("./a", source);
        for (side, _, _) in SIDES {
            let (found, _) = check_in(&dropped(home, &user), &[unchanged], side);
            assert_eq!(found.len(), want, "{name}, {side:?}: {found:?}");
            assert_eq!(check(&dropped(home, &user), side).len(), 1, "{name}, {side:?}");
        }
    }
}

#[test]
fn a_shadowed_require_does_not_hide_a_broken_one() {
    let user = "const { h } = require(\"./a\");\nconst { h: g } = require(\"./a/index\");\nexports.u = h(g());\n";
    for (side, _, _) in SIDES {
        let (found, reads) = check_in(&dropped("a/index.js", user), &[("a.js", FILE_A)], side);
        assert_eq!((found.len(), reads), (1, 1), "{side:?}: {found:?}");
        assert!(found[0].message.ends_with("require(\"./a/index\")`"), "{found:?}");
    }
}

#[test]
fn the_repository_is_read_only_for_a_finding_on_an_index() {
    let nested = USE_A.replace("./a", "./a/index");
    for (name, files, want) in [
        ("no index file", dropped("a.js", USE_A), 1),
        ("the index by name", dropped("a/index.js", &nested), 1),
        ("no use", dropped("a/index.js", "exports.u = 1;\n"), 0),
    ] {
        for (side, _, _) in SIDES {
            let (found, reads) = check_in(&files, &[("a.js", FILE_A)], side);
            assert_eq!((found.len(), reads), (want, 0), "{name}, {side:?}");
        }
    }
}
