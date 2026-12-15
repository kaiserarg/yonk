//! Append-only merge of top-level list literals (bead yonk-slg.24).

use std::path::Path;
use yonk_core::{merge_files, MergeOptions, MergeOutcome};

fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    merge_files(
        Path::new(path),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .expect("merge never errors")
}

#[test]
fn list_append_merge() {
    let cases: &[(&str, &str, &str, &str, &str, &str)] = &[
        (
            "python __all__, multi-line",
            "pkg/__init__.py",
            "__all__ = [\n    \"a\",\n    \"b\",\n]\n",
            "__all__ = [\n    \"a\",\n    \"b\",\n    \"c\",\n]\n",
            "__all__ = [\n    \"a\",\n    \"b\",\n    \"d\",\n    \"e\",\n]\n",
            "__all__ = [\n    \"a\",\n    \"b\",\n    \"c\",\n    \"d\",\n    \"e\",\n]\n",
        ),
        (
            "python __all__, inline",
            "pkg/__init__.py",
            "__all__ = [\"a\", \"b\"]\n",
            "__all__ = [\"a\", \"b\", \"c\"]\n",
            "__all__ = [\"a\", \"b\", \"d\"]\n",
            "__all__ = [\"a\", \"b\", \"c\", \"d\"]\n",
        ),
        (
            "python tuple, item on both sides kept once",
            "pkg/__init__.py",
            "__all__ = (\"a\",)\n",
            "__all__ = (\"a\", \"b\", \"c\")\n",
            "__all__ = (\"a\", \"c\", \"d\")\n",
            "__all__ = (\"a\", \"b\", \"c\", \"d\")\n",
        ),
        (
            "python, longer side's layout wins",
            "pkg/__init__.py",
            "__all__ = [\"a\"]\n",
            "__all__ = [\"a\", \"b\"]\n",
            "__all__ = [\n    \"a\",\n    \"c\",\n    \"d\",\n]\n",
            "__all__ = [\n    \"a\",\n    \"b\",\n    \"c\",\n    \"d\",\n]\n",
        ),
        (
            "ts exported array, multi-line, no trailing comma",
            "routes.ts",
            "export const ROUTES = [\n  home,\n  about\n];\n",
            "export const ROUTES = [\n  home,\n  about,\n  login\n];\n",
            "export const ROUTES = [\n  home,\n  about,\n  logout\n];\n",
            "export const ROUTES = [\n  home,\n  about,\n  login,\n  logout\n];\n",
        ),
        (
            "ts exported array, inline, as const",
            "routes.ts",
            "export const KINDS = [\"a\", \"b\"] as const;\n",
            "export const KINDS = [\"a\", \"b\", \"c\"] as const;\n",
            "export const KINDS = [\"a\", \"b\", \"d\"] as const;\n",
            "export const KINDS = [\"a\", \"b\", \"c\", \"d\"] as const;\n",
        ),
        (
            "js plugin list, multi-line with calls",
            "config.js",
            "const plugins = [\n  react(),\n];\n\nexport default { plugins };\n",
            "const plugins = [\n  react(),\n  svgr({ icon: true }),\n];\n\nexport default { plugins };\n",
            "const plugins = [\n  react(),\n  legacy(),\n];\n\nexport default { plugins };\n",
            "const plugins = [\n  react(),\n  svgr({ icon: true }),\n  legacy(),\n];\n\nexport default { plugins };\n",
        ),
        (
            "js plugin list, inline",
            "config.js",
            "export const plugins = [a()];\n",
            "export const plugins = [a(), b()];\n",
            "export const plugins = [a(), c()];\n",
            "export const plugins = [a(), b(), c()];\n",
        ),
    ];
    for (name, path, base, ours, theirs, want) in cases {
        assert_eq!(
            merge(path, base, ours, theirs),
            MergeOutcome::Clean((*want).to_owned()),
            "{name}"
        );
    }
}

/// Anything but appends on both sides keeps the line merge's conflict.
#[test]
fn list_append_reorder_falls_back() {
    let cases: &[(&str, &str, &str, &str, &str)] = &[
        (
            "reorder",
            "a.py",
            "__all__ = [\n    \"a\",\n    \"b\",\n]\n",
            "__all__ = [\n    \"b\",\n    \"a\",\n    \"c\",\n]\n",
            "__all__ = [\n    \"a\",\n    \"b\",\n    \"d\",\n]\n",
        ),
        (
            "removal",
            "a.ts",
            "export const L = [\n  a,\n  b,\n];\n",
            "export const L = [\n  a,\n  c,\n];\n",
            "export const L = [\n  a,\n  b,\n  d,\n];\n",
        ),
        (
            "insert in the middle",
            "a.js",
            "export const L = [a, b];\n",
            "export const L = [a, x, b, c];\n",
            "export const L = [a, b, d];\n",
        ),
        (
            "spread",
            "a.ts",
            "export const L = [\n  ...base,\n  a,\n];\n",
            "export const L = [\n  ...base,\n  a,\n  b,\n];\n",
            "export const L = [\n  ...base,\n  a,\n  c,\n];\n",
        ),
        (
            "comment",
            "a.py",
            "L = [\n    # core\n    a,\n]\n",
            "L = [\n    # core\n    a,\n    b,\n]\n",
            "L = [\n    # core\n    a,\n    c,\n]\n",
        ),
    ];
    for (name, path, base, ours, theirs) in cases {
        let got = merge(path, base, ours, theirs);
        assert!(
            matches!(got, MergeOutcome::Conflict { .. }),
            "{name}: want the line merge's conflict, got {got:?}"
        );
    }
}
