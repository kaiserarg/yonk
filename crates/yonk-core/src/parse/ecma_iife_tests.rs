//! Top-level IIFE wrappers split into their definitions (bead yonk-khzf):
//! `(function(){ ... }).call(this)`, `(function(){ ... })()` and
//! `!function(){ ... }()` modules merge function by function, and the
//! wrapper's own lines stay byte for byte, conflicting when both sides edit
//! them.

use super::super::conformance::{assert_conflicts, assert_entity_merge, assert_tiles, named};
use crate::line::{merge_lines, Labels};
use crate::merge::{merge_files_report, MergeOptions, MergeOutcome};
use crate::EntityKind::{self, Function, Interstitial};
use crate::Language;
use std::path::Path;

const JS: Language = Language::JavaScript;

/// An edit of a module's source.
type Edit<'a> = Box<dyn Fn(&str) -> String + 'a>;

/// The three wrapper shapes: (opening line, its block label, closing line).
const SHAPES: &[(&str, &str, &str)] = &[
    ("(function() {", "(function()", "}).call(this);"),
    ("(function () {", "(function ()", "})();"),
    ("!function($) {", "!function($)", "}(jQuery);"),
];

/// A module wrapped in `open` .. `close`.
fn module(open: &str, close: &str) -> String {
    format!(
        "// Math helpers.\n{open}\n  'use strict';\n\n  function add(a, b) {{\n    return a + b;\n  }}\n\n  function sub(a, b) {{\n    return a - b;\n  }}\n{close}\n"
    )
}

/// `src` with `f` added after the last function, `sub`.
fn add_after_sub(src: &str, f: &str) -> String {
    src.replace(
        "    return a - b;\n  }\n",
        &format!("    return a - b;\n  }}\n{f}"),
    )
}

const MUL: &str = "\n  function mul(a, b) {\n    return a * b;\n  }\n";
const DIV: &str = "\n  function div(a, b) {\n    return a / b;\n  }\n";

fn merge(base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    merge_files_report(
        Path::new("m.js"),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .unwrap()
    .outcome
}

#[test]
fn wrapper_bodies_are_entities() {
    for &(open, label, close) in SHAPES {
        let src = module(open, close);
        for lang in [JS, Language::TypeScript] {
            assert_eq!(
                named(lang, &src),
                vec![
                    (Function, format!("{label}/add")),
                    (Function, format!("{label}/sub")),
                ],
                "{lang:?}: {open}"
            );
        }
        // The wrapper's lines stay interstitial, byte for byte.
        let e = assert_tiles(JS, &src);
        let gaps: Vec<&str> = e
            .iter()
            .filter(|e| e.kind == Interstitial)
            .map(|e| &src[e.span.clone()])
            .collect();
        assert_eq!(
            gaps,
            [
                format!("// Math helpers.\n{open}\n  'use strict';\n\n"),
                "\n".to_string(),
                format!("{close}\n"),
            ],
            "{open}"
        );
    }
    // The other spellings: a call inside the parentheses, `.apply`, other
    // unary operators, arrow functions, and a nested wrapper.
    for (src, want) in [
        ("(function () {\n  function f() {}\n}());\n", "(function ()/f"),
        ("(function () {\n  function f() {}\n}).apply(this, arguments);\n", "(function ()/f"),
        ("void function () {\n  function f() {}\n}();\n", "void function ()/f"),
        ("+function () {\n  function f() {}\n}();\n", "+function ()/f"),
        ("(() => {\n  function f() {}\n})();\n", "(() =>/f"),
        ("(async () => {\n  const f = async () => 1;\n})();\n", "(async () =>/f"),
        ("(function named() {\n  class C {}\n})();\n", "(function named()/C"),
        (
            "(function () {\n  !function () {\n    function f() {}\n  }();\n})();\n",
            "(function ()/!function ()/f",
        ),
        ("if (X) {\n  (function () {\n    function f() {}\n  })();\n}\n", "if (X)/(function ()/f"),
    ] {
        let got = named(JS, src);
        assert_eq!(got.len(), 1, "{src}: {got:?}");
        assert_eq!(got[0].1, want, "{src}");
    }
}

#[test]
fn wrappers_that_share_lines_stay_whole() {
    for src in [
        // On one line, or the body on the opener's or closer's line.
        "(function () { function f() {} })();\n",
        "(function () { function f() {}\n})();\n",
        "(function () {\n  function f() {} })();\n",
        // Code before or after the wrapper on its lines.
        "x(); (function () {\n  function f() {}\n})();\n",
        "(function () {\n  function f() {}\n})(); y();\n",
        // A UMD wrapper: the arguments after the body span lines.
        "(function (root, factory) {\n  function f() {}\n})(this, function () {\n  return 1;\n});\n",
        // Not a call of a function expression.
        "(function () {\n  function f() {}\n}).bind(this);\n",
        "-x(function () {\n  function f() {}\n});\n",
        "typeof function () {\n  function f() {}\n}();\n",
        "(() => 1)();\n",
        // A block separator in the label.
        "(function (/* a */) {\n  function f() {}\n})();\n",
    ] {
        assert_eq!(named(JS, src), Vec::<(EntityKind, String)>::new(), "{src}");
    }
}

#[test]
fn both_sides_add_functions_to_one_wrapper() {
    for &(open, _, close) in SHAPES {
        let base = module(open, close);
        let ours = add_after_sub(&base, MUL);
        let theirs = add_after_sub(&base, DIV);
        assert!(!merge_lines(&base, &ours, &theirs, &Labels::default()).is_clean());
        let want = add_after_sub(&base, &format!("{MUL}{DIV}"));
        assert_entity_merge("m.js", &base, &ours, &theirs, &want);
        // The wrapper's lines come through byte for byte.
        assert!(want.starts_with(&format!("// Math helpers.\n{open}\n  'use strict';\n")));
        assert!(want.ends_with(&format!("  }}\n{close}\n")));
        // At the top of the body.
        let top = |f: &str| {
            base.replace(
                "  'use strict';\n\n",
                &format!("  'use strict';\n{f}\n"),
            )
        };
        assert_entity_merge("m.js", &base, &top(MUL), &top(DIV), &top(&format!("{MUL}{DIV}")));
    }
}

#[test]
fn edits_to_the_functions_of_a_wrapper() {
    for &(open, _, close) in SHAPES {
        let base = module(open, close);
        let ours = base.replace("a + b", "b + a");
        let theirs = base.replace("a - b", "-b + a");
        assert_entity_merge("m.js", &base, &ours, &theirs, &ours.replace("a - b", "-b + a"));
        // Both edit one function.
        assert_conflicts("m.js", &base, &ours, &base.replace("a + b", "a + b + 0"));
        // One deletes the function the other edits.
        let deleted = base.replace("  function add(a, b) {\n    return a + b;\n  }\n\n", "");
        assert_conflicts("m.js", &base, &deleted, &ours);
        assert_conflicts("m.js", &base, &ours, &deleted);
    }
}

/// Both sides edit the wrapper itself, each differently: its opener (the
/// parameters, so the block's label), the prologue in its body, or its
/// closer (the call). Never clean.
#[test]
fn both_sides_edit_the_wrapper_conflicts() {
    for &(open, _, close) in SHAPES {
        let base = module(open, close);
        let opener = |to: &str| base.replace(open, to);
        let closer = |to: &str| base.replace(close, to);
        let prologue = |to: &str| base.replace("'use strict';", to);
        let cases = [
            ("opener", opener("(function(a) {"), opener("(function(b) {")),
            ("opener and closer", opener("(function(a) {"), closer("})(window);")),
            ("prologue", prologue("'use asm';"), prologue("var x = 1;")),
            ("closer", closer("})(window);"), closer("})(global);")),
        ];
        for (what, ours, theirs) in cases {
            // Git conflicts on these too, except the opener against the
            // closer, which are far apart; that one must not come out
            // clean any other way than git's.
            let git = merge_lines(&base, &ours, &theirs, &Labels::default());
            for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
                let r = merge(&base, o, t);
                if git.is_clean() {
                    assert!(
                        r.conflicts() > 0 || r == MergeOutcome::Clean(git.text.clone()),
                        "{open} {what}: {r:?}"
                    );
                } else {
                    assert!(r.conflicts() > 0, "{open} {what}: {r:?}");
                }
            }
        }
    }
}

/// One side changes the wrapper (its opener, so the label every function
/// in it is named after, or its call), the other adds or edits a function
/// in it: the merge keeps both, or conflicts. Never a different clean
/// result.
#[test]
fn wrapper_changes_against_body_changes_never_merge_wrong() {
    for &(open, _, close) in SHAPES {
        let base = module(open, close);
        let wrappers: Vec<(&str, Edit)> = vec![
            ("params", Box::new(|s: &str| s.replace(open, "(function(root) {"))),
            ("shape", Box::new(|s: &str| s.replace(open, "!function() {").replace(close, "}();"))),
            ("call", Box::new(|s: &str| s.replace(close, "})(this);"))),
            (
                "unwrapped",
                Box::new(|s: &str| {
                    s.replace(&format!("{open}\n"), "")
                        .replace(&format!("{close}\n"), "")
                }),
            ),
        ];
        let bodies: Vec<(&str, Edit)> = vec![
            ("add", Box::new(|s: &str| add_after_sub(s, MUL))),
            ("edit", Box::new(|s: &str| s.replace("a + b", "b + a"))),
        ];
        for (w, wrap) in &wrappers {
            for (b, body) in &bodies {
                let ours = wrap(&base);
                let theirs = body(&base);
                let right = body(&ours);
                for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
                    let r = merge(&base, o, t);
                    assert!(
                        r.conflicts() > 0 || r == MergeOutcome::Clean(right.clone()),
                        "{open} {w} vs {b}: {r:?}"
                    );
                }
            }
        }
    }
}

/// A bundle of several wrapped modules defining the same names (the
/// Chart.js layout, bead yonk-8u8f): a function added to one module on each
/// side merges, or conflicts; never lands in the wrong module.
#[test]
fn repeated_wrappers_never_merge_wrong() {
    let one = |name: &str| {
        format!(
            "(function() {{\n  var root = this;\n\n  function init() {{\n    root.{name} = {{}};\n  }}\n\n  function helper() {{\n    return '{name}';\n  }}\n}}).call(this);\n"
        )
    };
    let base = format!("{}\n{}", one("Chart"), one("Bar"));
    let add = |src: &str, module: &str, f: &str| {
        let at = format!("    return '{module}';\n  }}\n");
        src.replace(&at, &format!("{at}{f}"))
    };
    let cases = [
        (add(&base, "Chart", MUL), add(&base, "Bar", DIV), add(&add(&base, "Chart", MUL), "Bar", DIV)),
        (add(&base, "Chart", MUL), add(&base, "Chart", DIV), add(&base, "Chart", &format!("{MUL}{DIV}"))),
        (
            base.replace("root.Bar = {};", "root.Bar = [];"),
            base.replace("return 'Chart';", "return 'chart';"),
            base.replace("root.Bar = {};", "root.Bar = [];")
                .replace("return 'Chart';", "return 'chart';"),
        ),
        // A whole module added in front of the others on one side.
        (
            format!("{}\n{base}", one("Pie")),
            add(&base, "Bar", DIV),
            format!("{}\n{}", one("Pie"), add(&base, "Bar", DIV)),
        ),
    ];
    for (ours, theirs, right) in cases {
        for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
            let r = merge(&base, o, t);
            assert!(
                r.conflicts() > 0 || r == MergeOutcome::Clean(right.clone()),
                "{r:?}"
            );
        }
    }
}
