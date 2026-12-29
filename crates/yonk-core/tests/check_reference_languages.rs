//! A deleted or renamed definition breaks only uses in files that can refer to
//! it: the same language, with TypeScript, TSX and JavaScript as one (bead
//! yonk-1lp83.410). Every case but the last runs in both side orders.
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

/// A file of the merge: its path, and its text in base, on the side that
/// deletes, and on the side that adds.
type File<'a> = (&'a str, &'a str, &'a str, &'a str);

/// The findings of a merge in which every file was changed by one side only.
fn findings(files: &[File], remover: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|&(path, base, removing, adding)| {
            let (ours, theirs) = match remover {
                MergeSide::Ours => (removing, adding),
                MergeSide::Theirs => (adding, removing),
            };
            assert!(removing == base || adding == base, "{path}");
            let merged = if removing == base { adding } else { removing };
            let lang = Language::from_path(Path::new(path)).unwrap();
            for text in [base, removing, adding] {
                let parsed = parse_entities(lang, text);
                assert!(parsed.is_ok(), "{path}: {parsed:?}\n{text}");
            }
            FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    let mut found = check_merge(&versions);
    found.retain(|f| f.kind != FindingKind::BothEdited);
    found
}

/// The merge has a broken reference to `symbol` in each of `paths`, blamed on
/// the deleting side, and nothing else.
#[track_caller]
fn assert_broken(files: &[File], symbol: &str, paths: &[&str]) {
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let found = findings(files, side);
        let got: Vec<_> = found
            .iter()
            .map(|f| (f.kind, f.path.as_deref(), f.symbol.as_str(), f.side))
            .collect();
        let want: Vec<_> = paths
            .iter()
            .map(|p| (FindingKind::BrokenReference, Some(*p), symbol, Some(side)))
            .collect();
        assert_eq!(got, want, "deleted by {side:?}\n{files:#?}\n{found:#?}");
    }
}

/// One side turns `def.1` into `def.2` in the file `def.0`, the other adds
/// `code` to the file `path`, which is `base` before.
#[track_caller]
fn assert_case(
    def: (&str, &str, &str),
    symbol: &str,
    path: &str,
    base: &str,
    code: &str,
    reported: bool,
) {
    let adding = format!("{base}{code}\n");
    let files = [
        (def.0, def.1, def.2, def.1),
        (path, base, base, adding.as_str()),
    ];
    let paths: &[&str] = if reported { &[path] } else { &[] };
    assert_broken(&files, symbol, paths);
}

const GO_NUMBER: (&str, &str, &str) = ("p/number.go", "package p\n\ntype Number int\n", "");
const GO_FIELD: (&str, &str, &str) = (
    "p/t.go",
    "package p\n\ntype T struct {\n\tA    int\n\tSlug int\n}\n",
    "package p\n\ntype T struct {\n\tA int\n}\n",
);
const PY_LOAD: (&str, &str, &str) = ("load.py", "def load():\n    return 1\n", "");
const RUST_LOAD: (&str, &str, &str) = ("src/load.rs", "pub fn load() -> i32 {\n    1\n}\n", "");
const GO_LOAD: (&str, &str, &str) = (
    "p/load.go",
    "package p\n\nfunc load() int { return 1 }\n",
    "",
);

const TS_BASE: &str = "export const z = 1;\n";
const GO_BASE: &str = "package p\n\nfunc keep() {}\n\n";
const PY_BASE: &str = "Z = 1\n";
const RUST_BASE: &str = "pub fn keep() {}\n\n";

/// A TypeScript or JavaScript file that keeps `z` and loses `load`.
fn ecma_load(path: &str) -> (&str, &'static str, &'static str) {
    let with = "export const z = 1;\nexport function load() {\n  return 1;\n}\n";
    (path, with, TS_BASE)
}

#[test]
fn a_use_in_another_language_is_not_reported() {
    let number = "export const n = Number(\"3\");";
    for path in ["f.ts", "f.tsx", "f.js"] {
        assert_case(GO_NUMBER, "Number", path, TS_BASE, number, false);
    }
    let ts = "export const n = load();";
    let go = "func f() int { return load() }";
    let py = "n = load()";
    let rust = "pub fn f() -> i32 {\n    load()\n}";
    for (def, path, base, code) in [
        (PY_LOAD, "f.ts", TS_BASE, ts),
        (ecma_load("load.ts"), "f.py", PY_BASE, py),
        (RUST_LOAD, "p/f.go", GO_BASE, go),
        (GO_LOAD, "src/f.rs", RUST_BASE, rust),
    ] {
        assert_case(def, "load", path, base, code, false);
    }
}

#[test]
fn a_go_field_is_not_used_by_typescript() {
    let code = "export const s = (a: any) => a.Slug;";
    assert_case(GO_FIELD, "Slug", "f.ts", TS_BASE, code, false);
}

#[test]
fn typescript_and_javascript_are_one_language() {
    for (def, path) in [
        ("load.ts", "f.js"),
        ("load.ts", "f.jsx"),
        ("load.ts", "f.mjs"),
        ("load.ts", "f.tsx"),
        ("load.ts", "f.ts"),
        ("load.js", "f.ts"),
        ("load.tsx", "f.js"),
    ] {
        let code = "export const n = load();";
        assert_case(ecma_load(def), "load", path, TS_BASE, code, true);
    }
}

#[test]
fn a_use_in_the_same_language_is_reported() {
    for (def, symbol, path, base, code) in [
        (GO_NUMBER, "Number", "p/f.go", GO_BASE, "var n Number"),
        (
            GO_FIELD,
            "Slug",
            "p/f.go",
            GO_BASE,
            "func f(t T) int { return t.Slug }",
        ),
        (PY_LOAD, "load", "f.py", PY_BASE, "n = load()"),
        (
            RUST_LOAD,
            "load",
            "src/f.rs",
            RUST_BASE,
            "pub fn f() -> i32 {\n    load()\n}",
        ),
    ] {
        assert_case(def, symbol, path, base, code, true);
    }
}

/// Go and TypeScript both lose `load`: uses in both count, not in Python.
#[test]
fn a_name_two_languages_lost_counts_in_both() {
    let (go, ts) = (GO_LOAD, ecma_load("load.ts"));
    let go_use = format!("{GO_BASE}func f() int {{ return load() }}\n");
    let ts_use = format!("{TS_BASE}export const n = load();\n");
    let py_use = format!("{PY_BASE}n = load()\n");
    let files = [
        (go.0, go.1, go.2, go.1),
        (ts.0, ts.1, ts.2, ts.1),
        ("p/f.go", GO_BASE, GO_BASE, go_use.as_str()),
        ("f.ts", TS_BASE, TS_BASE, ts_use.as_str()),
        ("f.py", PY_BASE, PY_BASE, py_use.as_str()),
    ];
    assert_broken(&files, "load", &["f.ts", "p/f.go"]);
}

/// Ours adds a Go function that the resolution dropped, and uses of the name
/// in Go and in TypeScript that it kept.
#[test]
fn a_dropped_definition_counts_in_its_own_language() {
    let go_use = format!("{GO_BASE}func f() int {{ return load() }}\n");
    let ts_use = format!("{TS_BASE}export const n = load();\n");
    let kept = |path, base, ours| FileVersions {
        path,
        base,
        ours,
        theirs: base,
        merged: ours,
    };
    let found = check_merge(&[
        FileVersions {
            path: "p/a.go",
            base: "package p\n",
            ours: GO_LOAD.1,
            theirs: "package p\n",
            merged: "package p\n",
        },
        kept("p/f.go", GO_BASE, &go_use),
        kept("f.ts", TS_BASE, &ts_use),
    ]);
    let got: Vec<_> = found
        .iter()
        .map(|f| (f.kind, f.path.as_deref(), f.symbol.as_str()))
        .collect();
    let want = [(FindingKind::BrokenReference, Some("p/f.go"), "load")];
    assert_eq!(got, want, "{found:#?}");
}
