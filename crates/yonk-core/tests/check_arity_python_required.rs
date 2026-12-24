//! A required parameter one side added to a Python function whose parameters
//! the other side changed too, and a call that side added without it (bead
//! yonk-1lp83.28), after vllm bc5fdc1e6 and 0b272a6e0 (`_compare_sp`).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that adds the
/// required parameter, on the side that adds the call, and in the merge.
type File<'a> = (&'a str, [&'a str; 4]);

/// The arity findings, as (path, symbol, side, message), with the required
/// parameter added by `side`.
fn findings(name: &str, files: &[File], side: MergeSide) -> Vec<(String, String, MergeSide, String)> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|&(path, [base, adds, calls, merged])| {
            let (ours, theirs) = match side {
                MergeSide::Ours => (adds, calls),
                MergeSide::Theirs => (calls, adds),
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
        .into_iter()
        .filter(|f| f.kind == FindingKind::ArityMismatch)
        .map(|f| {
            let side = f.side.unwrap_or_else(|| panic!("{name}: no side"));
            (f.path.unwrap_or_default(), f.symbol, side, f.message)
        })
        .collect()
}

fn other(side: MergeSide) -> MergeSide {
    match side {
        MergeSide::Ours => MergeSide::Theirs,
        MergeSide::Theirs => MergeSide::Ours,
    }
}

fn assert_parses(name: &str, files: &[File]) {
    for (path, texts) in files {
        for src in texts {
            let lang = Language::from_path(Path::new(path)).expect("a known language");
            let parsed = parse_entities(lang, src);
            assert!(parsed.is_ok(), "{name}: {path}: {parsed:?}\n{src}");
        }
    }
}

/// Exactly these findings, as (path, symbol, whether the finding's side is
/// the first one, message), in both side orders. `{X}` is the first side in
/// a message and `{Y}` the second.
fn reported(name: &str, files: &[File], expect: &[(&str, &str, bool, &str)]) {
    assert_parses(name, files);
    for side in [MergeSide::Ours, MergeSide::Theirs] {
        let word = |s: MergeSide| match s {
            MergeSide::Ours => "ours",
            MergeSide::Theirs => "theirs",
        };
        let mut want: Vec<_> = expect
            .iter()
            .map(|&(path, symbol, first, message)| {
                (
                    path.to_string(),
                    symbol.to_string(),
                    if first { side } else { other(side) },
                    message
                        .replace("{X}", word(side))
                        .replace("{Y}", word(other(side))),
                )
            })
            .collect();
        let mut got = findings(name, files, side);
        want.sort_by(|a, b| a.3.cmp(&b.3));
        got.sort_by(|a, b| a.3.cmp(&b.3));
        assert_eq!(got, want, "{name} ({side:?} added the parameter)");
    }
}

fn quiet(name: &str, files: &[File]) {
    reported(name, files, &[]);
}

#[test]
fn the_vllm_break_is_reported() {
    reported(
        "vllm _compare_sp",
        &[(
            "tests/pp.py",
            [
                "def _compare_sp(a, *, method: str):\n    pass\n",
                "def _compare_sp(a, *, method: str, enable_prompt_embeds: bool):\n    pass\n",
                "def _compare_sp(a, opt=False, *, method: str):\n    pass\n\n\ndef test_x():\n    _compare_sp(1, method=\"x\", opt=True)\n",
                "def _compare_sp(a, opt=False, *, method: str, enable_prompt_embeds: bool):\n    pass\n\n\ndef test_x():\n    _compare_sp(1, method=\"x\", opt=True)\n",
            ],
        )],
        &[(
            "tests/pp.py",
            "_compare_sp",
            true,
            "{X} added the required parameter `enable_prompt_embeds` to `_compare_sp`, but {Y} added a call without it",
        )],
    );
}

const BASE: &str = "def f(a):\n    pass\n";
const ADDS: &str = "def f(a, r):\n    pass\n";
const CALLS: &str = "def f(a, opt=None):\n    pass\n";
const MERGED: &str = "def f(a, r, opt=None):\n    pass\n";
const ONE_CALL: &str = "{X} added the required parameter `r` to `f`, but {Y} added a call without it";

/// The four texts of `x.py`: the definitions above between `head` and, on
/// the calling side and in the merge, `tail`.
fn around(head: &str, tail: &str) -> [String; 4] {
    [
        format!("{head}{BASE}"),
        format!("{head}{ADDS}"),
        format!("{head}{CALLS}{tail}"),
        format!("{head}{MERGED}{tail}"),
    ]
}

fn texts(t: &[String; 4]) -> [&str; 4] {
    [&t[0], &t[1], &t[2], &t[3]]
}

#[test]
fn other_forms_are_reported() {
    let one = around("", "\n\ndef g():\n    f(1)\n");
    reported("positional", &[("x.py", texts(&one))], &[("x.py", "f", true, ONE_CALL)]);

    let kept = around("import functools\n\n\n@functools.lru_cache\n", "\n\ndef g():\n    f(1)\n");
    reported("known decorator", &[("x.py", texts(&kept))], &[("x.py", "f", true, ONE_CALL)]);

    let two = around("", "\n\ndef g():\n    f(1)\n    f(1, opt=2)\n");
    reported(
        "two calls",
        &[("x.py", texts(&two))],
        &[(
            "x.py",
            "f",
            true,
            "{X} added the required parameter `r` to `f`, but {Y} added 2 calls without it",
        )],
    );

    let caller = "from x import f\n\n\ndef g():\n    f(1)\n";
    reported(
        "another file",
        &[("x.py", [BASE, ADDS, CALLS, MERGED]), ("y.py", ["", "", caller, caller])],
        &[("y.py", "f", true, ONE_CALL)],
    );

    reported(
        "two parameters",
        &[(
            "x.py",
            [
                BASE,
                "def f(a, r, *, s):\n    pass\n",
                "def f(a, opt=None):\n    pass\n\n\nf(1)\n",
                "def f(a, r, opt=None, *, s):\n    pass\n\n\nf(1)\n",
            ],
        )],
        &[(
            "x.py",
            "f",
            true,
            "{X} added the required parameters `r` and `s` to `f`, but {Y} added a call without them",
        )],
    );

    reported(
        "both sides add one and a call",
        &[(
            "x.py",
            [
                "def f(a):\n    pass\n\n\ndef g():\n    pass\n\n\ndef h():\n    pass\n",
                "def f(a, *, r):\n    pass\n\n\ndef g():\n    f(1, r=2)\n\n\ndef h():\n    pass\n",
                "def f(a, *, s):\n    pass\n\n\ndef g():\n    pass\n\n\ndef h():\n    f(1, s=2)\n",
                "def f(a, *, r, s):\n    pass\n\n\ndef g():\n    f(1, r=2)\n\n\ndef h():\n    f(1, s=2)\n",
            ],
        )],
        &[
            ("x.py", "f", true, ONE_CALL),
            (
                "x.py",
                "f",
                false,
                "{Y} added the required parameter `s` to `f`, but {X} added a call without it",
            ),
        ],
    );
}

#[test]
fn calls_and_functions_that_may_fit_are_quiet() {
    let plain = "\n\ndef g():\n    f(1)\n";
    for (name, head, tail) in [
        ("*args", "", "\n\ndef g(xs):\n    f(*xs)\n"),
        ("a value and *args", "", "\n\ndef g(xs):\n    f(1, *xs)\n"),
        ("**kwargs", "", "\n\ndef g(kw):\n    f(1, **kw)\n"),
        ("generator", "", "\n\ndef g(xs):\n    f(x for x in xs)\n"),
        ("unknown decorator", "from lib import wrap\n\n\n@wrap\n", plain),
        ("defined twice", "def f(z):\n    pass\n\n\n", plain),
        ("replaced", "", "\n\nf = wrap(f)\n\n\ndef g():\n    f(1)\n"),
        ("does not fit the calling side", "", "\n\ndef g():\n    f(1)\n    f(1, 2, 3)\n"),
        ("another value fills it", "", "\n\ndef g():\n    f(1, 2)\n"),
        ("a parameter", "", "\n\ndef g(f):\n    f(1)\n"),
        ("a local", "", "\n\ndef g():\n    f = print\n    f(1)\n"),
        ("a nested def", "", "\n\ndef g():\n    def f(a):\n        pass\n\n    f(1)\n"),
        ("wildcard import", "from lib import *\n\n\n", plain),
        ("raises", "import pytest\n\n\n", "\n\ndef g():\n    with pytest.raises(TypeError):\n        f(1)\n"),
        ("try", "", "\n\ndef g():\n    try:\n        f(1)\n    except Exception:\n        pass\n"),
        ("no call", "", "\n\ndef g():\n    return f\n"),
    ] {
        let t = around(head, tail);
        quiet(name, &[("x.py", texts(&t))]);
    }
}

#[test]
fn definitions_without_a_missing_parameter_are_quiet() {
    for (name, texts) in [
        (
            "the added parameter has a default",
            [
                BASE,
                "def f(a, r=0):\n    pass\n",
                "def f(a, *, opt=None):\n    pass\n\n\nf(1)\n",
                "def f(a, r=0, *, opt=None):\n    pass\n\n\nf(1)\n",
            ],
        ),
        (
            "both sides add it",
            [
                BASE,
                "def f(a, *, r):\n    pass\n",
                "def f(a, *, r, opt=None):\n    pass\n\n\nf(1, r=2)\n",
                "def f(a, *, r, opt=None):\n    pass\n\n\nf(1, r=2)\n",
            ],
        ),
        (
            "the merged call passes it",
            [
                BASE,
                ADDS,
                "def f(a, opt=None):\n    pass\n\n\nf(1)\n",
                "def f(a, r, opt=None):\n    pass\n\n\nf(1, r=2)\n",
            ],
        ),
        (
            "takes **kwargs",
            [
                "def f(a, **kw):\n    pass\n",
                "def f(a, r, **kw):\n    pass\n",
                "def f(a, opt=None, **kw):\n    pass\n\n\nf(1, r=2)\n",
                "def f(a, r, opt=None, **kw):\n    pass\n\n\nf(1, r=2)\n",
            ],
        ),
        (
            "the call is not new",
            [
                "def f(a):\n    pass\n\n\nf(1)\n",
                "def f(a, r):\n    pass\n\n\nf(1, 2)\n",
                "def f(a, opt=None):\n    pass\n\n\nf(1)\n",
                "def f(a, r, opt=None):\n    pass\n\n\nf(1)\n",
            ],
        ),
    ] {
        quiet(name, &[("x.py", texts)]);
    }
}

#[test]
fn other_files_that_may_mean_another_function_are_quiet() {
    let def = ("x.py", [BASE, ADDS, CALLS, MERGED]);
    for (name, caller) in [
        ("aliased import", "from x import f as h\n\n\nh(1)\n"),
        ("wildcard import", "from x import *\n\n\nf(1)\n"),
        ("another module", "from z import f\n\n\nf(1)\n"),
        ("its own function", "def f(a):\n    pass\n\n\nf(1)\n"),
        ("import and assignment", "from x import f\n\nf = print\nf(1)\n"),
    ] {
        let other = ("z.py", [BASE; 4]);
        quiet(name, &[def, ("y.py", ["", "", caller, caller]), other]);
    }
}

#[test]
fn a_syntax_error_is_quiet() {
    let good = around("", "\n\ndef g():\n    f(1)\n");
    for version in 0..4 {
        let mut t = good.clone();
        t[version].push_str("\n\ndef broken(:\n");
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let got = findings("syntax error", &[("x.py", texts(&t))], side);
            assert_eq!(got, [], "version {version}, {side:?}");
        }
    }
}

#[test]
fn a_call_the_count_check_reports_is_reported_once() {
    reported(
        "only a keyword-only default on the calling side",
        &[(
            "x.py",
            [
                BASE,
                ADDS,
                "def f(a, *, opt=None):\n    pass\n\n\ndef g():\n    f(1)\n",
                "def f(a, r, *, opt=None):\n    pass\n\n\ndef g():\n    f(1)\n",
            ],
        )],
        &[(
            "x.py",
            "f",
            true,
            "{X} changed `f` to take 2 arguments, but {Y} added 1 call with 1 argument that the merge kept",
        )],
    );
}
