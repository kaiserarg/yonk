//! Bead yonk-0rbx: a rename in one file against a new caller of the old name
//! in another file. Git calls the merge driver once per file, so the driver
//! cannot see this break (each file merges cleanly on its own); the
//! cross-file pass of `checks::check_merge`, which `yonk check` and its git
//! hooks run over the whole merge, must flag it. Table-driven over the MVP
//! languages and both merge directions.

use yonk_core::checks::{check_merge, FileVersions, FindingKind, MergeSide};

/// One cross-file rename: `lib` holds the definition, `app` the callers.
/// The renaming side renames the definition in `lib` and updates the
/// existing caller in `app`; the other side adds a new caller of the old
/// name to `app`. `merged_app` is what a clean per-file merge keeps.
struct Case {
    name: &'static str,
    lib: &'static str,
    lib_base: &'static str,
    lib_renamed: &'static str,
    app: &'static str,
    app_base: &'static str,
    app_renamed: &'static str,
    app_caller: &'static str,
    merged_app: &'static str,
    /// The old name, which the merged `app` still uses.
    old: &'static str,
}

const CASES: &[Case] = &[
    Case {
        // The express-like shape `yonk bench` found (yonk-slg.19).
        name: "js global function",
        lib: "lib.js",
        lib_base: "function setPrototyeOf(obj, proto) { obj.__proto__ = proto; return obj; }\n",
        lib_renamed: "function setPrototypeOf(obj, proto) { obj.__proto__ = proto; return obj; }\n",
        app: "app.js",
        app_base: "function init(app) { setPrototyeOf(app, {}); }\n",
        app_renamed: "function init(app) { setPrototypeOf(app, {}); }\n",
        app_caller: "function handle(req) { setPrototyeOf(req, {}); }\n\
                     function init(app) { setPrototyeOf(app, {}); }\n",
        merged_app: "function handle(req) { setPrototyeOf(req, {}); }\n\
                     function init(app) { setPrototypeOf(app, {}); }\n",
        old: "setPrototyeOf",
    },
    Case {
        name: "js module member",
        lib: "lib.js",
        lib_base: "function setPrototyeOf(o, p) { return o; }\nmodule.exports = { setPrototyeOf };\n",
        lib_renamed: "function setPrototypeOf(o, p) { return o; }\nmodule.exports = { setPrototypeOf };\n",
        app: "app.js",
        app_base: "const lib = require('./lib');\nfunction init(a) { lib.setPrototyeOf(a, {}); }\n",
        app_renamed: "const lib = require('./lib');\nfunction init(a) { lib.setPrototypeOf(a, {}); }\n",
        app_caller: "const lib = require('./lib');\nfunction handle(r) { lib.setPrototyeOf(r, {}); }\n\
                     function init(a) { lib.setPrototyeOf(a, {}); }\n",
        merged_app: "const lib = require('./lib');\nfunction handle(r) { lib.setPrototyeOf(r, {}); }\n\
                     function init(a) { lib.setPrototypeOf(a, {}); }\n",
        old: "setPrototyeOf",
    },
    Case {
        name: "ts named import",
        lib: "src/lib.ts",
        lib_base: "export function fetchUsr(id: string): string { return id; }\n",
        lib_renamed: "export function fetchUser(id: string): string { return id; }\n",
        app: "src/app.ts",
        app_base: "import { fetchUsr } from './lib';\n\nexport function show(id: string) { return fetchUsr(id); }\n",
        app_renamed: "import { fetchUser } from './lib';\n\nexport function show(id: string) { return fetchUser(id); }\n",
        app_caller: "import { fetchUsr } from './lib';\n\nexport function show(id: string) { return fetchUsr(id); }\n\n\
                     export function list(ids: string[]) { return ids.map(fetchUsr); }\n",
        merged_app: "import { fetchUser } from './lib';\n\nexport function show(id: string) { return fetchUser(id); }\n\n\
                     export function list(ids: string[]) { return ids.map(fetchUsr); }\n",
        old: "fetchUsr",
    },
    Case {
        name: "python module function",
        lib: "pkg/prices.py",
        lib_base: "def net(gross):\n    return gross\n",
        lib_renamed: "def net_price(gross):\n    return gross\n",
        app: "pkg/report.py",
        app_base: "from pkg import prices\n\n\ndef total(g):\n    return prices.net(g)\n",
        app_renamed: "from pkg import prices\n\n\ndef total(g):\n    return prices.net_price(g)\n",
        app_caller: "from pkg import prices\n\n\ndef total(g):\n    return prices.net(g)\n\n\n\
                     def each(gs):\n    return [prices.net(g) for g in gs]\n",
        merged_app: "from pkg import prices\n\n\ndef total(g):\n    return prices.net_price(g)\n\n\n\
                     def each(gs):\n    return [prices.net(g) for g in gs]\n",
        old: "net",
    },
    Case {
        name: "go same package",
        lib: "util/lib.go",
        lib_base: "package util\n\nfunc Normalise(s string) string { return s }\n",
        lib_renamed: "package util\n\nfunc Normalize(s string) string { return s }\n",
        app: "util/app.go",
        app_base: "package util\n\nfunc Clean(s string) string { return Normalise(s) }\n",
        app_renamed: "package util\n\nfunc Clean(s string) string { return Normalize(s) }\n",
        app_caller: "package util\n\nfunc Clean(s string) string { return Normalise(s) }\n\n\
                     func Tidy(s string) string { return Normalise(s) }\n",
        merged_app: "package util\n\nfunc Clean(s string) string { return Normalize(s) }\n\n\
                     func Tidy(s string) string { return Normalise(s) }\n",
        old: "Normalise",
    },
];

/// The merge's files with the renaming side as `renamer`.
fn files<'a>(c: &'a Case, renamer: MergeSide, merged_app: &'a str) -> [FileVersions<'a>; 2] {
    let (lib_o, lib_t, app_o, app_t) = match renamer {
        MergeSide::Ours => (c.lib_renamed, c.lib_base, c.app_renamed, c.app_caller),
        MergeSide::Theirs => (c.lib_base, c.lib_renamed, c.app_caller, c.app_renamed),
    };
    [
        FileVersions {
            path: c.lib,
            base: c.lib_base,
            ours: lib_o,
            theirs: lib_t,
            merged: c.lib_renamed,
        },
        FileVersions {
            path: c.app,
            base: c.app_base,
            ours: app_o,
            theirs: app_t,
            merged: merged_app,
        },
    ]
}

#[test]
fn cross_file_rename_vs_new_caller_is_a_broken_reference() {
    for c in CASES {
        for renamer in [MergeSide::Ours, MergeSide::Theirs] {
            let findings = check_merge(&files(c, renamer, c.merged_app));
            let hit = findings.iter().find(|f| {
                f.kind == FindingKind::BrokenReference
                    && f.symbol == c.old
                    && f.path.as_deref() == Some(c.app)
            });
            let f = hit.unwrap_or_else(|| {
                panic!(
                    "{} ({renamer:?} renames): no broken reference to `{}`: {findings:#?}",
                    c.name, c.old
                )
            });
            assert_eq!(f.side, Some(renamer), "{}: {f:#?}", c.name);
            // Nothing is reported against the renamed definition itself.
            assert!(
                findings.iter().all(|f| f.path.as_deref() != Some(c.lib)),
                "{}: {findings:#?}",
                c.name
            );
        }
    }
}

#[test]
fn new_caller_fixed_to_the_new_name_is_clean() {
    // The same merge once the new caller uses the new name: no finding, so
    // the hook lets the fixed merge commit through.
    for c in CASES {
        let fixed = fix(c);
        for renamer in [MergeSide::Ours, MergeSide::Theirs] {
            let findings = check_merge(&files(c, renamer, &fixed));
            assert!(
                findings
                    .iter()
                    .all(|f| f.kind != FindingKind::BrokenReference),
                "{} ({renamer:?} renames): {findings:#?}",
                c.name
            );
        }
    }
}

/// `merged_app` with every use of the old name replaced by the new one.
fn fix(c: &Case) -> String {
    let new = new_name(c);
    // Python's `net` is a prefix of `net_price`: rename whole words only.
    let mut out = String::with_capacity(c.merged_app.len());
    let mut rest = c.merged_app;
    while let Some(i) = rest.find(c.old) {
        let before = rest[..i].chars().next_back();
        let after = rest[i + c.old.len()..].chars().next();
        let word = |ch: Option<char>| ch.is_some_and(|ch| ch.is_alphanumeric() || ch == '_');
        out.push_str(&rest[..i]);
        out.push_str(if word(before) || word(after) {
            c.old
        } else {
            new
        });
        rest = &rest[i + c.old.len()..];
    }
    out.push_str(rest);
    out
}

/// The new name: the identifier in `lib_renamed` that `lib_base` lacks.
fn new_name(c: &Case) -> &'static str {
    let words = |s: &'static str| {
        s.split(|ch: char| !(ch.is_alphanumeric() || ch == '_'))
            .filter(|w| !w.is_empty())
            .collect::<Vec<_>>()
    };
    let base = words(c.lib_base);
    words(c.lib_renamed)
        .into_iter()
        .find(|w| !base.contains(w))
        .expect("the case renames something")
}
