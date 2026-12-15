//! Key-by-key merge of top-level object and dict literals (bead yonk-slg.23).

use std::path::Path;
use yonk_core::merge::{merge_files_report, MergeStrategy};
use yonk_core::{MergeOptions, MergeOutcome};

enum Want {
    /// A clean merge with exactly this text.
    Clean(&'static str),
    /// A conflict whose text holds each of these snippets.
    Conflict(&'static [&'static str]),
}

fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> (MergeOutcome, MergeStrategy) {
    let r = merge_files_report(
        Path::new(path),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .expect("merge never errors");
    (r.outcome, r.strategy)
}

const TS_BASE: &str = "\
export const routes = {
  home: \"/\",
  about: \"/about\",
};
";

const PY_BASE: &str = "\
HANDLERS = {
    \"get\": on_get,
    \"put\": on_put,
}
";

#[test]
fn object_keys_merge() {
    use Want::*;
    let cases: Vec<(&str, &str, &str, &str, &str, Want)> = vec![
        (
            "ts add/add",
            "routes.ts",
            TS_BASE,
            "export const routes = {\n  home: \"/\",\n  about: \"/about\",\n  login: \"/login\",\n};\n",
            "export const routes = {\n  home: \"/\",\n  about: \"/about\",\n  logout: \"/logout\",\n};\n",
            Clean("export const routes = {\n  home: \"/\",\n  about: \"/about\",\n  login: \"/login\",\n  logout: \"/logout\",\n};\n"),
        ),
        (
            "ts change/add",
            "routes.ts",
            TS_BASE,
            "export const routes = {\n  home: \"/\",\n  about: \"/about-us\",\n};\n",
            "export const routes = {\n  home: \"/\",\n  about: \"/about\",\n  logout: \"/logout\",\n};\n",
            Clean("export const routes = {\n  home: \"/\",\n  about: \"/about-us\",\n  logout: \"/logout\",\n};\n"),
        ),
        (
            "ts add/add with a string key and as const",
            "routes.ts",
            "export const routes = {\n  home: \"/\",\n} as const;\n",
            "export const routes = {\n  home: \"/\",\n  \"sign-in\": \"/in\",\n} as const;\n",
            "export const routes = {\n  home: \"/\",\n  'sign-out': \"/out\",\n} as const;\n",
            Clean("export const routes = {\n  home: \"/\",\n  \"sign-in\": \"/in\",\n  'sign-out': \"/out\",\n} as const;\n"),
        ),
        (
            "ts delete/change conflicts on that entry",
            "routes.ts",
            TS_BASE,
            "export const routes = {\n  home: \"/\",\n};\n",
            "export const routes = {\n  home: \"/\",\n  about: \"/about-us\",\n};\n",
            Conflict(&["about: \"/about-us\""]),
        ),
        (
            "ts same key changed differently conflicts",
            "routes.ts",
            TS_BASE,
            "export const routes = {\n  home: \"/\",\n  about: \"/a\",\n};\n",
            "export const routes = {\n  home: \"/\",\n  about: \"/b\",\n};\n",
            Conflict(&["about: \"/a\"", "about: \"/b\""]),
        ),
        (
            "ts same key added with different values conflicts",
            "routes.ts",
            TS_BASE,
            "export const routes = {\n  home: \"/\",\n  about: \"/about\",\n  login: \"/a\",\n};\n",
            "export const routes = {\n  home: \"/\",\n  about: \"/about\",\n  \"login\": \"/b\",\n};\n",
            Conflict(&["login: \"/a\"", "\"login\": \"/b\""]),
        ),
        (
            "ts same key added with different values in different places conflicts",
            "routes.ts",
            TS_BASE,
            "export const routes = {\n  login: \"/a\",\n  home: \"/\",\n  about: \"/about\",\n};\n",
            "export const routes = {\n  home: \"/\",\n  about: \"/about\",\n  login: \"/b\",\n};\n",
            Conflict(&["login: \"/a\"", "login: \"/b\""]),
        ),
        (
            "ts same key added identically in different places is kept once",
            "routes.ts",
            TS_BASE,
            "export const routes = {\n  login: \"/in\",\n  home: \"/\",\n  about: \"/about\",\n};\n",
            "export const routes = {\n  home: \"/\",\n  about: \"/about\",\n  login: \"/in\",\n};\n",
            Clean("export const routes = {\n  login: \"/in\",\n  home: \"/\",\n  about: \"/about\",\n};\n"),
        ),
        (
            "ts nested value edited in different places on both sides",
            "config.ts",
            "export const config = {\n  db: {\n    host: \"x\",\n    port: 1,\n    user: \"u\",\n  },\n};\n",
            "export const config = {\n  db: {\n    host: \"y\",\n    port: 1,\n    user: \"u\",\n  },\n  a: 1,\n};\n",
            "export const config = {\n  db: {\n    host: \"x\",\n    port: 1,\n    user: \"v\",\n  },\n  b: 2,\n};\n",
            Clean("export const config = {\n  db: {\n    host: \"y\",\n    port: 1,\n    user: \"v\",\n  },\n  a: 1,\n  b: 2,\n};\n"),
        ),
        (
            "ts same key added identically, plus distinct keys",
            "routes.ts",
            TS_BASE,
            "export const routes = {\n  home: \"/\",\n  about: \"/about\",\n  login: \"/in\",\n  a: 1,\n};\n",
            "export const routes = {\n  home: \"/\",\n  about: \"/about\",\n  login: \"/in\",\n  b: 2,\n};\n",
            Clean("export const routes = {\n  home: \"/\",\n  about: \"/about\",\n  login: \"/in\",\n  a: 1,\n  b: 2,\n};\n"),
        ),
        (
            "ts no trailing comma",
            "config.ts",
            "const config = {\n  a: 1,\n  b: 2\n};\n",
            "const config = {\n  a: 1,\n  b: 2,\n  c: 3\n};\n",
            "const config = {\n  a: 1,\n  b: 2,\n  d: 4\n};\n",
            Clean("const config = {\n  a: 1,\n  b: 2,\n  c: 3,\n  d: 4\n};\n"),
        ),
        (
            "ts inline",
            "config.ts",
            "export const flags = { a: true, b: false };\n",
            "export const flags = { a: true, b: false, c: true };\n",
            "export const flags = { a: true, b: false, d: 1 };\n",
            Clean("export const flags = { a: true, b: false, c: true, d: 1 };\n"),
        ),
        (
            "ts nested values",
            "config.ts",
            "export const config = {\n  db: {\n    host: \"x\",\n  },\n};\n",
            "export const config = {\n  db: {\n    host: \"x\",\n  },\n  cache: {\n    ttl: 5,\n  },\n};\n",
            "export const config = {\n  db: {\n    host: \"x\",\n  },\n  queue: {\n    size: 9,\n  },\n};\n",
            Clean("export const config = {\n  db: {\n    host: \"x\",\n  },\n  cache: {\n    ttl: 5,\n  },\n  queue: {\n    size: 9,\n  },\n};\n"),
        ),
        (
            "ts nested value changed on both sides differently conflicts",
            "config.ts",
            "export const config = {\n  db: { host: \"x\" },\n};\n",
            "export const config = {\n  db: { host: \"y\" },\n};\n",
            "export const config = {\n  db: { host: \"z\" },\n};\n",
            Conflict(&["host: \"y\"", "host: \"z\""]),
        ),
        (
            "js add/add with shorthand keys",
            "handlers.js",
            "const handlers = {\n  open,\n  close,\n};\n\nmodule.exports = handlers;\n",
            "const handlers = {\n  open,\n  close,\n  read,\n};\n\nmodule.exports = handlers;\n",
            "const handlers = {\n  open,\n  close,\n  write: onWrite,\n};\n\nmodule.exports = handlers;\n",
            Clean("const handlers = {\n  open,\n  close,\n  read,\n  write: onWrite,\n};\n\nmodule.exports = handlers;\n"),
        ),
        (
            "js change/add",
            "handlers.js",
            "export const handlers = {\n  open: a,\n  close: b,\n};\n",
            "export const handlers = {\n  open: a2,\n  close: b,\n};\n",
            "export const handlers = {\n  open: a,\n  close: b,\n  read: c,\n};\n",
            Clean("export const handlers = {\n  open: a2,\n  close: b,\n  read: c,\n};\n"),
        ),
        (
            "js delete/change conflicts",
            "handlers.js",
            "export const handlers = {\n  open: a,\n  close: b,\n};\n",
            "export const handlers = {\n  open: a,\n};\n",
            "export const handlers = {\n  open: a,\n  close: b2,\n};\n",
            Conflict(&["close: b2"]),
        ),
        (
            "py add/add",
            "handlers.py",
            PY_BASE,
            "HANDLERS = {\n    \"get\": on_get,\n    \"put\": on_put,\n    \"post\": on_post,\n}\n",
            "HANDLERS = {\n    \"get\": on_get,\n    \"put\": on_put,\n    \"delete\": on_delete,\n}\n",
            Clean("HANDLERS = {\n    \"get\": on_get,\n    \"put\": on_put,\n    \"post\": on_post,\n    \"delete\": on_delete,\n}\n"),
        ),
        (
            "py change/add",
            "handlers.py",
            PY_BASE,
            "HANDLERS = {\n    \"get\": on_get,\n    \"put\": on_put_v2,\n}\n",
            "HANDLERS = {\n    \"get\": on_get,\n    \"put\": on_put,\n    \"delete\": on_delete,\n}\n",
            Clean("HANDLERS = {\n    \"get\": on_get,\n    \"put\": on_put_v2,\n    \"delete\": on_delete,\n}\n"),
        ),
        (
            "py delete/change conflicts",
            "handlers.py",
            PY_BASE,
            "HANDLERS = {\n    \"get\": on_get,\n}\n",
            "HANDLERS = {\n    \"get\": on_get,\n    \"put\": on_put_v2,\n}\n",
            Conflict(&["\"put\": on_put_v2"]),
        ),
        (
            "py no trailing comma, nested dict values",
            "settings.py",
            "CONFIG = {\n    \"db\": {\"host\": \"x\"},\n    \"debug\": False\n}\n",
            "CONFIG = {\n    \"db\": {\"host\": \"x\"},\n    \"debug\": False,\n    \"cache\": {\n        \"ttl\": 5,\n    }\n}\n",
            "CONFIG = {\n    \"db\": {\"host\": \"x\"},\n    \"debug\": False,\n    1: \"one\"\n}\n",
            Clean("CONFIG = {\n    \"db\": {\"host\": \"x\"},\n    \"debug\": False,\n    \"cache\": {\n        \"ttl\": 5,\n    },\n    1: \"one\"\n}\n"),
        ),
        (
            "py same key added with different values conflicts",
            "handlers.py",
            PY_BASE,
            "HANDLERS = {\n    \"get\": on_get,\n    \"put\": on_put,\n    \"post\": a,\n}\n",
            "HANDLERS = {\n    \"get\": on_get,\n    \"put\": on_put,\n    'post': b,\n}\n",
            Conflict(&["\"post\": a", "'post': b"]),
        ),
    ];
    for (name, path, base, ours, theirs, want) in cases {
        let (got, strategy) = merge(path, base, ours, theirs);
        match want {
            Clean(text) => {
                assert_eq!(
                    got,
                    MergeOutcome::Clean(text.to_owned()),
                    "{name}: {strategy:?}"
                );
            }
            Conflict(snippets) => {
                let MergeOutcome::Conflict { merged, .. } = &got else {
                    panic!("{name}: want a conflict, got {got:?}");
                };
                for s in snippets {
                    assert!(merged.contains(s), "{name}: {s:?} missing in\n{merged}");
                }
            }
        }
    }
}

/// A conflict on one entry leaves the other entries merged around it.
#[test]
fn object_keys_conflict_is_on_the_entry_only() {
    let base = "export const routes = {\n  home: \"/\",\n  about: \"/about\",\n};\n";
    let ours = "export const routes = {\n  home: \"/\",\n  about: \"/a\",\n  login: \"/in\",\n};\n";
    let theirs =
        "export const routes = {\n  home: \"/\",\n  about: \"/b\",\n  logout: \"/out\",\n};\n";
    let (got, _) = merge("routes.ts", base, ours, theirs);
    let want = "export const routes = {\n  home: \"/\",\n<<<<<<< ours\n  about: \"/a\",\n=======\n  about: \"/b\",\n>>>>>>> theirs\n  login: \"/in\",\n  logout: \"/out\",\n};\n";
    assert_eq!(
        got,
        MergeOutcome::Conflict {
            merged: want.to_owned(),
            conflicts: 1
        }
    );
}

/// A spread, a computed key, a method or a comment between entries makes
/// the key merge step aside: the merge conflicts as git's would.
#[test]
fn object_keys_spread_falls_back() {
    let cases = [
        ("spread", "  ...defaults,\n"),
        ("computed key", "  [KEY]: 1,\n"),
        ("method", "  go() { return 1; },\n"),
        ("comment", "  // routes\n"),
    ];
    for (name, extra) in cases {
        let base = format!("export const routes = {{\n{extra}  home: \"/\",\n}};\n");
        let ours =
            format!("export const routes = {{\n{extra}  home: \"/\",\n  login: \"/in\",\n}};\n");
        let theirs =
            format!("export const routes = {{\n{extra}  home: \"/\",\n  logout: \"/out\",\n}};\n");
        let (got, _) = merge("routes.ts", &base, &ours, &theirs);
        assert!(
            matches!(got, MergeOutcome::Conflict { .. }),
            "{name}: want the line merge's conflict, got {got:?}"
        );
    }
    // Python: a `**` splat.
    let (got, _) = merge(
        "h.py",
        "H = {\n    **BASE,\n    \"a\": 1,\n}\n",
        "H = {\n    **BASE,\n    \"a\": 1,\n    \"b\": 2,\n}\n",
        "H = {\n    **BASE,\n    \"a\": 1,\n    \"c\": 3,\n}\n",
    );
    assert!(matches!(got, MergeOutcome::Conflict { .. }), "{got:?}");
}

/// A side that moved base keys is not merged key by key.
#[test]
fn object_keys_reorder_falls_back() {
    let base = "export const r = {\n  a: 1,\n  b: 2,\n};\n";
    let ours = "export const r = {\n  b: 2,\n  a: 1,\n  c: 3,\n};\n";
    let theirs = "export const r = {\n  a: 1,\n  b: 2,\n  d: 4,\n};\n";
    let (got, _) = merge("r.ts", base, ours, theirs);
    assert!(matches!(got, MergeOutcome::Conflict { .. }), "{got:?}");
}

/// Changes outside the literal (the declaration, code folded after it) still
/// merge 3-way; both sides changing them differently falls back.
#[test]
fn object_keys_merge_outside_the_literal() {
    let base = "const r = {\n  a: 1,\n};\n";
    let ours = "export const r = {\n  a: 1,\n  b: 2,\n};\n";
    let theirs = "const r = {\n  a: 1,\n  c: 3,\n};\n";
    let (got, _) = merge("r.ts", base, ours, theirs);
    assert_eq!(
        got,
        MergeOutcome::Clean("export const r = {\n  a: 1,\n  b: 2,\n  c: 3,\n};\n".into())
    );
    let ours = "export const r = {\n  a: 1,\n  b: 2,\n};\n";
    let theirs = "let r = {\n  a: 1,\n  c: 3,\n};\n";
    let (got, _) = merge("r.ts", base, ours, theirs);
    assert!(matches!(got, MergeOutcome::Conflict { .. }), "{got:?}");
}
