//! Python's `from m import X as X` re-exports `X` explicitly for type checkers
//! and linters, so merging the names as a set must keep the alias (bead
//! `yonk-kancj`). TS/JS gives `{ X as X }` no meaning of its own. Every case
//! runs both ways round.

use std::path::Path;
use yonk_core::imports::merge_imports;
use yonk_core::{merge_files, Language, MergeOptions, MergeOutcome};

const TS: Language = Language::TypeScript;
const PY: Language = Language::Python;

/// Unrelated code after the imports, which binds and uses none of the names.
const TS_TAIL: &str = "\nexport const tail = 1;\n";
const PY_TAIL: &str = "\n\ndef tail():\n    return 1\n";

/// The whole-file merge: the text when it is clean.
fn merge(lang: Language, base: &str, ours: &str, theirs: &str) -> Option<String> {
    match merge_files(
        Path::new(if lang == PY { "a.py" } else { "a.ts" }),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .unwrap()
    {
        MergeOutcome::Clean(text) => Some(text),
        MergeOutcome::Conflict { .. } => None,
    }
}

/// The import block alone (the text before the first blank line), with the
/// whole files to look for uses in.
fn merge_block(lang: Language, files: [&str; 3]) -> Option<String> {
    let [b, o, t] = files.map(|f| &f[..f.find("\n\n").map_or(f.len(), |i| i + 1)]);
    merge_imports(lang, b, o, t, files)
}

/// `[base, ours, theirs]` merges to `want`, a block followed by `tail`, both
/// ways round.
fn assert_clean(lang: Language, case: &str, [b, o, t]: [&str; 3], want: &str, tail: &str) {
    for (way, o, t) in [("", o, t), (", swapped", t, o)] {
        assert_eq!(
            merge(lang, b, o, t),
            Some(format!("{want}{tail}")),
            "{case}{way}"
        );
        assert_eq!(
            merge_block(lang, [b, o, t]).as_deref(),
            Some(want),
            "{case}{way}, block alone"
        );
    }
}

/// `from m import` these comma-separated names: on one line, on one line in
/// parentheses, and one name per line.
fn layouts(names: &str) -> [String; 3] {
    [
        format!("from m import {names}\n"),
        format!("from m import ({names})\n"),
        format!(
            "from m import (\n    {},\n)\n",
            names.split(", ").collect::<Vec<_>>().join(",\n    ")
        ),
    ]
}

/// (case, base, ours, theirs, merged): the names only.
type Clean = [&'static str; 5];
/// (case, base, ours, theirs): the names only.
type Conflict = [&'static str; 4];

const PY_CLEAN: &[Clean] = &[
    [
        "each side adds a name",
        "X as X, Y",
        "A, X as X, Y",
        "X as X, Y, Z",
        "A, X as X, Y, Z",
    ],
    [
        "one side adds the alias",
        "X, Y",
        "X as X, Y",
        "X, Y, Z",
        "X as X, Y, Z",
    ],
    [
        "one side drops the alias",
        "X as X, Y",
        "X, Y",
        "X as X, Y, Z",
        "X, Y, Z",
    ],
    [
        "both sides add the alias",
        "X, Y",
        "A, X as X, Y",
        "X as X, Y, Z",
        "A, X as X, Y, Z",
    ],
    [
        "unsorted names keep their place",
        "Y, X",
        "Y, X as X",
        "Y, B, X",
        "Y, B, X as X",
    ],
    [
        "one side adds an aliased name",
        "Y",
        "X as X, Y",
        "Y, Z",
        "X as X, Y, Z",
    ],
];

#[test]
fn python_alias_survives() {
    for [case, base, ours, theirs, want] in PY_CLEAN {
        let [b, o, t, w] = [base, ours, theirs, want].map(|names| layouts(names));
        for (((b, o), t), w) in b.iter().zip(&o).zip(&t).zip(&w) {
            let [b, o, t] = [b, o, t].map(|block| format!("{block}{PY_TAIL}"));
            assert_clean(PY, case, [&b, &o, &t], w, PY_TAIL);
        }
    }
}

/// The alias binds `X` to what it was, so the other side may start using it.
#[test]
fn python_alias_does_not_rebind_the_name() {
    let tail = "\n\ndef tail():\n    return X\n";
    let [b, o, t, w] = ["X, Y", "X as X, Y", "X, Y, Z", "X as X, Y, Z"].map(layouts);
    for (((b, o), t), w) in b.iter().zip(&o).zip(&t).zip(&w) {
        let files = [
            format!("{b}{PY_TAIL}"),
            format!("{o}{PY_TAIL}"),
            format!("{t}{tail}"),
        ];
        assert_clean(PY, "new use", files.each_ref().map(|f| f.as_str()), w, tail);
    }
}

const PY_CONFLICT: &[Conflict] = &[
    ["alias added, name removed", "X, Y", "X as X, Y", "Y"],
    ["alias added, name renamed", "X, Y", "X as X, Y", "X as W, Y"],
    ["alias dropped, name removed", "X as X, Y", "X, Y", "Y"],
    ["added with and without the alias", "Y", "X, Y", "X as X, Y"],
];

#[test]
fn python_alias_changed_two_ways_conflicts() {
    let mut clean = Vec::new();
    for [case, base, ours, theirs] in PY_CONFLICT {
        let [b, o, t] = [base, ours, theirs].map(|names| layouts(names));
        for ((b, o), t) in b.iter().zip(&o).zip(&t) {
            let [b, o, t] = [b, o, t].map(|block| format!("{block}{PY_TAIL}"));
            for (way, o, t) in [("", &o, &t), (", swapped", &t, &o)] {
                if let Some(text) = merge(PY, &b, o, t) {
                    clean.push(format!("{case}{way}: {text}"));
                }
                if let Some(text) = merge_block(PY, [&b, o, t]) {
                    clean.push(format!("{case}{way}, block alone: {text}"));
                }
            }
        }
    }
    assert!(clean.is_empty(), "{}", clean.join("\n"));
}

/// In TS/JS `X as X` is `X`: the merged list writes it short.
#[test]
fn ts_same_name_alias_is_the_plain_name() {
    for [case, base, ours, theirs, want] in [
        [
            "each side adds a name",
            "X as X, Y",
            "A, X as X, Y",
            "X as X, Y, Z",
            "A, X, Y, Z",
        ],
        [
            "one side adds the alias",
            "X, Y",
            "X as X, Y",
            "X, Y, Z",
            "X, Y, Z",
        ],
        [
            "alias added, name removed",
            "X, Y",
            "X as X, Y",
            "Y",
            "Y",
        ],
    ] {
        let block = |names| format!("import {{ {names} }} from \"./m\";\n");
        let [b, o, t] = [base, ours, theirs].map(|names| format!("{}{TS_TAIL}", block(names)));
        assert_clean(TS, case, [&b, &o, &t], &block(want), TS_TAIL);
    }
}
