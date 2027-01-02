//! Top-level lines that both sides changed and a rule settled on purpose: a
//! version bumped on both sides, or a call one side only laid out anew. The
//! check for loose code that an added definition took along (see
//! `deleted_loose_code.rs`) must not refuse them.

use std::path::Path;
use yonk_core::merge::{merge_files, MergeOptions, MergeOutcome};
use yonk_core::structured::{bump::BumpPolicy, with_bump_policy};

const PY_CLASS: &str = "class C:\n    def m(self):\n        return 1\n\n\n";
const JS_CLASS: &str = "class C {\n  m() {\n    return 1;\n  }\n}\n\n";
const PY_ADDED: &str = "def added():\n    return 2\n\n\n";
const PY_F0: &str = "def f0():\n    g0()\n\n\n";
const PY_F100: &str = "def f100():\n    g100()\n\n\n";
const PY_F200: &str = "def f200():\n    g200()\n\n\n";

fn setup(version: &str) -> String {
    format!("setup(\n    name='F',\n    version='{version}',\n    url='x',\n)\n")
}

/// The merge in both side orders: the text, and whether it is clean.
fn merge(path: &str, [base, a, b]: [&str; 3]) -> [(String, bool); 2] {
    [[a, b], [b, a]].map(|[ours, theirs]| {
        let opts = MergeOptions::default();
        match merge_files(Path::new(path), base, ours, theirs, &opts).unwrap() {
            MergeOutcome::Clean(text) => (text, true),
            MergeOutcome::Conflict { merged, .. } => (merged, false),
        }
    })
}

fn assert_clean(what: &str, path: &str, versions: [&str; 3], want: &str) {
    for (i, (text, clean)) in merge(path, versions).into_iter().enumerate() {
        assert!(clean, "{what}, order {i}: conflict\n{text}");
        assert_eq!(text, want, "{what}, order {i}");
    }
}

#[test]
fn a_version_bumped_on_both_sides_of_setup_py_is_clean() {
    let [b, o, t] = ["0.10", "0.11", "0.10.1"].map(setup);
    assert_clean("alone", "setup.py", [&b, &o, &t], &o);
    for (what, before, after) in [
        ("class before", PY_CLASS, ""),
        ("class after", "", PY_CLASS),
        ("statement before", "run(a)\n\n", ""),
    ] {
        let [b, o, t] = [&b, &o, &t].map(|v| format!("{before}{v}\n\n{after}"));
        assert_clean(what, "setup.py", [&b, &o, &t], &o);
    }
    // One side also adds a definition elsewhere.
    let [cb, co, ct] = [&b, &o, &t].map(|v| format!("{PY_CLASS}{v}"));
    let ct = ct.replace(PY_CLASS, &format!("{PY_CLASS}{PY_ADDED}"));
    let want = co.replace(PY_CLASS, &format!("{PY_CLASS}{PY_ADDED}"));
    assert_clean("definition added", "setup.py", [&cb, &co, &ct], &want);
}

/// The `whitespace` rule: one side laid the call out anew, the other changed
/// it, or both made one change and spaced it differently.
#[test]
fn a_top_level_call_laid_out_anew_yields_to_the_edit() {
    let rows = [
        (
            "re-spaced",
            "run(a,b);\n",
            "run(a, b);\n",
            "run(a,c);\n",
            "run(a,c);\n",
        ),
        (
            "re-spaced line of a longer call",
            "app.use(\n  a,b,\n  c);\n",
            "app.use(\n  a, b,\n  c);\n",
            "app.use(\n  a,x,\n  c);\n",
            "app.use(\n  a,x,\n  c);\n",
        ),
        (
            "split over lines",
            "run(a, b);\n",
            "run(\n  a,\n  b\n);\n",
            "run(a, c);\n",
            "run(a, c);\n",
        ),
        (
            "re-spaced, and an edit of its own",
            "run(a,b);\nrun(c);\nrun(d);\nrun(e);\n",
            "run(a, b);\nrun(c);\nrun(d);\nrun(e2);\n",
            "run(a,x);\nrun(c);\nrun(d);\nrun(e);\n",
            "run(a,x);\nrun(c);\nrun(d);\nrun(e2);\n",
        ),
    ];
    for (what, b, o, t, want) in rows {
        for before in ["", JS_CLASS] {
            let [b, o, t, want] = [b, o, t, want].map(|v| format!("{before}{v}"));
            assert_clean(what, "a.js", [&b, &o, &t], &want);
        }
    }
    // Ours' spacing stands, so each order has its own text.
    let [b, o, t] = ["run(a);\n", "run(a, b);\n", "run(a,b);\n"].map(|v| format!("{JS_CLASS}{v}"));
    let [first, second] = merge("a.js", [&b, &o, &t]);
    assert_eq!(first, (o, true));
    assert_eq!(second, (t, true));
}

/// A settled line says nothing about another one: both sides rewrote `y0()`,
/// each behind a definition it added. And whitespace in a string is code.
#[test]
fn other_lines_both_sides_changed_still_conflict() {
    let call = |n: &str| format!("y0({n})\n\n\n");
    let b = format!("{}\n\n{PY_F0}{}", setup("0.10"), call(""));
    let o = format!("{}\n\n{PY_F0}{PY_F100}{}", setup("0.11"), call("100"));
    let t = format!("{}\n\n{PY_F0}{PY_F200}{}", setup("0.10.1"), call("200"));
    let gone = format!("{}\n\n{PY_F0}{PY_F200}", setup("0.10.1"));
    let spaced = |n: &str, added: &str| format!("{JS_CLASS}run(a{n}b);\n\n{added}y0({n});\n");
    let [jb, jo, jt] = [
        spaced(",", ""),
        spaced(", ", "function f1() {\n  g1();\n}\n\n").replace("y0(, )", "y0(1)"),
        spaced(",", "function f2() {\n  g2();\n}\n\n")
            .replace("y0(,)", "y0(2)")
            .replace("run(a,b)", "run(a,c)"),
    ];
    let rows = [
        ("both rewrote", "setup.py", [&b, &o, &t].map(String::as_str)),
        (
            "one deleted",
            "setup.py",
            [&b, &o, &gone].map(String::as_str),
        ),
        ("js", "a.js", [&jb, &jo, &jt].map(String::as_str)),
        (
            "string",
            "a.js",
            ["run('a b');\n", "run('a  b');\n", "run('a c');\n"],
        ),
    ];
    for (what, path, versions) in rows {
        for (i, (text, clean)) in merge(path, versions).into_iter().enumerate() {
            assert!(!clean, "{what}, order {i}: clean\n{text}");
        }
    }
}

/// A bump is reported once where the merge took it, and never where the
/// version is left in a conflict.
#[test]
fn only_a_bump_the_result_holds_is_reported() {
    let [b, o, t] = ["0.10", "0.11", "0.10.1"].map(setup);
    let refused = [(&b, "", ""), (&o, PY_F100, "100"), (&t, PY_F200, "200")]
        .map(|(v, added, n)| format!("{v}\n\n{PY_F0}{added}y0({n})\n"));
    // A conflict somewhere else leaves the version as it was taken.
    let beside = [(&b, "1"), (&o, "2"), (&t, "3")]
        .map(|(v, n)| format!("def f():\n    return {n}\n\n\n{v}"));
    let rows = [
        ("clean", [b, o, t], true, 1),
        ("refused", refused, false, 0),
        ("conflict beside it", beside, false, 1),
    ];
    for (what, [b, o, t], clean, reported) in rows {
        for (i, [o, t]) in [[&o, &t], [&t, &o]].into_iter().enumerate() {
            let (outcome, bumps) = with_bump_policy(BumpPolicy::Higher, || {
                let mut opts = MergeOptions::default();
                // The default size, as `yonk merge` passes it.
                opts.line.marker_size = 0;
                merge_files(Path::new("setup.py"), &b, o, t, &opts).unwrap()
            });
            let text = match &outcome {
                MergeOutcome::Clean(text) => text,
                MergeOutcome::Conflict { merged, .. } => merged,
            };
            let what = format!("{what}, order {i}\n{text}");
            assert_eq!(matches!(outcome, MergeOutcome::Clean(_)), clean, "{what}");
            assert_eq!(bumps.len(), reported, "{what}");
            assert_eq!(text.contains("'0.10.1'"), reported == 0, "{what}");
        }
    }
}

/// An `if` with an import that both sides rewrite the same way and a class in
/// its `else`, whose lines are loose code then, and a line at
/// the end of the file.
fn cached(import: &str, last: &str) -> String {
    format!("if sys.version_info >= (3, 8):\n{import}else:\n\n    class cached_property:\n        def get(self):\n            return 1\n\n\n{last}")
}

const IMPORT: &str =
    "    # TODO: remove the ignore\n    from functools import cached_property  # type: ignore\n";
const NEW_IMPORT: &str = "    from functools import cached_property\n";

/// pytest e9d9f7137: both sides also drop a comment in another `if`, so a line
/// that both removed is no sign that they changed the line below the class.
#[test]
fn a_class_added_above_a_line_the_other_side_edits_is_clean() {
    let file = |import: &str, added: &str, comment: &str| {
        let guard = format!(
            "if sys.version_info < (3, 5, 2):{comment}\n\n    def overload(f):\n        return f\n\n\n"
        );
        format!(
            "import sys\n\n\n{PY_F0}{added}{guard}{}",
            cached(import, "")
        )
    };
    let pragma = "  # pragma: no cover";
    assert_clean(
        "class above",
        "a.py",
        [
            &file(IMPORT, "", pragma),
            &file(NEW_IMPORT, PY_CLASS, pragma),
            &file(NEW_IMPORT, "", ""),
        ],
        &file(NEW_IMPORT, PY_CLASS, ""),
    );
}

/// The lines both sides rewrote in place say nothing about the others: a line
/// that each side rewrote or deleted behind its own new definition conflicts.
#[test]
fn a_line_lost_behind_added_definitions_still_conflicts() {
    let file = |import: &str, rest: &str| format!("import sys\n\n\n{}", cached(import, rest));
    let base = file(IMPORT, &format!("{PY_F0}y0()\n"));
    let ours = file(NEW_IMPORT, &format!("{PY_F0}{PY_F100}y0(100)\n"));
    let rows = [
        ("rewrote", format!("{PY_F0}{PY_F200}y0(200)\n")),
        ("deleted", format!("{PY_F0}{PY_F200}")),
    ];
    for (what, theirs) in rows {
        let theirs = file(NEW_IMPORT, &theirs);
        for (i, (text, clean)) in merge("a.py", [&base, &ours, &theirs])
            .into_iter()
            .enumerate()
        {
            assert!(!clean, "{what}, order {i}: clean\n{text}");
        }
    }
}
