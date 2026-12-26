//! `a.run(1)` through a Python module, written for the parameters `run` had
//! before the other side changed them (bead yonk-1lp83.87).
use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

/// One file: its path, and its text in base, on the side that changes the
/// parameters, on the side that adds the call, and in the merge.
type File<'a> = (&'a str, [&'a str; 4]);

/// The arity findings, as (path, symbol, side, message), with the parameters
/// changed by `side`.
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
        assert_eq!(got, want, "{name} ({side:?} changed the parameters)");
    }
}

fn quiet(name: &str, files: &[File]) {
    reported(name, files, &[]);
}

const OLD: &str = "def run(x):\n    return x\n";
const NEW: &str = "def run(x, y):\n    return x + y\n";
const A: File = ("a.py", [OLD, NEW, OLD, NEW]);
const CALL: &str = "import a\n\ndef f():\n    return a.run(1)\n";
const U: &str = "U = 0\n";

/// The message for `calls` ("1 call", "2 calls") at `lines` of `CALL`'s kind.
fn message(calls: &str, lines: &str) -> String {
    format!(
        "{{X}} changed `run` to take 2 arguments, but {{Y}} added {calls} with 1 argument that \
         the merge kept ({lines})"
    )
}

/// A file the calling side changes from `U` to `text`.
fn caller<'a>(path: &'a str, text: &'a str) -> File<'a> {
    (path, [U, U, text, text])
}

#[test]
fn the_bead_case_is_reported() {
    let want = message("1 call", "line 4");
    reported("bead", &[A, caller("u.py", CALL)], &[("u.py", "run", true, &want)]);
    reported("order", &[caller("u.py", CALL), A], &[("u.py", "run", true, &want)]);
}

#[test]
fn other_forms_are_reported() {
    for (name, text, calls, lines) in [
        ("alias", "import a as m\n\ndef f():\n    return m.run(1)\n", "1 call", "line 4"),
        ("two calls", "import a\n\na.run(1)\n\na.run(2)\n", "2 calls", "lines 3, 5"),
        ("same name", "import a\n\nrun = a.run(1)\n", "1 call", "line 3"),
        ("two imports", "import a\nfrom a import other\n\na.run(1)\n", "1 call", "line 4"),
        ("import list", "import os, a\n\na.run(1)\n", "1 call", "line 3"),
        ("harmless `a`", "import a\n\nk.a = g(a=1)\na.run(1)\n", "1 call", "line 4"),
        ("own attribute", "import a\n\nclass K:\n    def f(self):\n        self.run = a.run(1)\n", "1 call", "line 5"),
        ("unknown and guarded calls too", "import a\n\na.run(*xs)\ntry:\n    a.run(1)\nfinally:\n    pass\na.run(1)\n", "1 call", "line 8"),
    ] {
        let want = message(calls, lines);
        reported(name, &[A, caller("u.py", text)], &[("u.py", "run", true, &want)]);
    }
    let want = message("1 call", "line 4");
    for path in ["a/__init__.py", "src/a.py", "src/a/__init__.py"] {
        let files = [(path, A.1), caller("u.py", CALL)];
        reported(path, &files, &[("u.py", "run", true, &want)]);
    }
    let new_file = [A, ("u.py", ["", "", CALL, CALL])];
    reported("new file", &new_file, &[("u.py", "run", true, &want)]);
}

#[test]
fn a_removed_parameter_is_reported() {
    let call = "import a\n\na.run(1, 2)\n";
    reported(
        "removed",
        &[("a.py", [NEW, OLD, NEW, OLD]), caller("u.py", call)],
        &[(
            "u.py",
            "run",
            true,
            "{X} changed `run` to take 1 argument, but {Y} added 1 call with 2 arguments that the merge kept (line 3)",
        )],
    );
}

#[test]
fn a_new_call_beside_an_updated_one_is_reported() {
    let texts = [
        "import a\n\na.run(1)\n\n\nB = 0\n",
        "import a\n\na.run(1, 2)\n\n\nB = 0\n",
        "import a\n\na.run(1)\n\n\nB = a.run(3)\n",
        "import a\n\na.run(1, 2)\n\n\nB = a.run(3)\n",
    ];
    let want = message("1 call", "line 6");
    reported("updated", &[A, ("u.py", texts)], &[("u.py", "run", true, &want)]);
}

fn quiet_callers(cases: &[(&str, &str)]) {
    for &(name, text) in cases {
        quiet(name, &[A, caller("u.py", text)]);
    }
}

#[test]
fn a_rebound_module_name_is_quiet() {
    quiet_callers(&[
        ("parameter", "import a\n\ndef f(a):\n    return a.run(1)\n"),
        ("typed parameter", "import a\n\ndef f(a: int = 0):\n    return a.run(1)\n"),
        ("local", "import a\n\ndef f():\n    a = g()\n    return a.run(1)\n"),
        ("for", "import a\n\nfor a in xs:\n    a.run(1)\n"),
        ("with", "import a\n\nwith g() as a:\n    pass\na.run(1)\n"),
        ("except", "import a\n\ntry:\n    pass\nexcept E as a:\n    pass\na.run(1)\n"),
        ("walrus", "import a\n\nif (a := g()):\n    a.run(1)\n"),
        ("lambda", "import a\n\nh = lambda a: a.run(1)\n"),
        ("comprehension", "import a\n\nh = [a.run(1) for a in xs]\n"),
        ("global", "import a\n\ndef f():\n    global a\n    a = g()\n\na.run(1)\n"),
        ("assignment", "import a\n\na = x\na.run(1)\n"),
        ("alias assigned", "import a as m\n\nm = x\nm.run(1)\n"),
        ("def", "import a\n\ndef a():\n    pass\n\na.run(1)\n"),
        ("del", "import a\n\ndel a\na.run(1)\n"),
        ("match", "import a\n\nmatch x:\n    case a:\n        a.run(1)\n"),
        ("class attribute", "import a\n\nclass K:\n    a = g()\n    a.run(1)\n"),
        ("passed on", "import a\n\nfake(a)\na.run(1)\n"),
        ("second import", "import a\nimport a\n\na.run(1)\n"),
        ("from import", "import a\nfrom c import a\n\na.run(1)\n"),
        ("star import", "import a\nfrom c import *\n\na.run(1)\n"),
    ]);
}

#[test]
fn an_unsure_import_is_quiet() {
    quiet_callers(&[
        ("another module", "import c as a\n\na.run(1)\n"),
        ("submodule", "import c.a as a\n\na.run(1)\n"),
        ("in try", "try:\n    import a\nexcept ImportError:\n    pass\n\na.run(1)\n"),
        ("in if", "if X:\n    import a\n\na.run(1)\n"),
        ("in a function", "def f():\n    import a\n    return a.run(1)\n"),
        ("no import", "def f():\n    return a.run(1)\n"),
        ("another object", "import a\n\nx.a.run(1)\na.b.run(1)\n"),
    ]);
    let same = |path| (path, [OLD; 4]);
    quiet("two files", &[A, same("a/__init__.py"), caller("u.py", CALL)]);
    quiet("another a.py", &[A, same("pkg/a.py"), caller("pkg/u.py", CALL)]);
    quiet("not on the path", &[("pkg/a.py", A.1), caller("pkg/u.py", CALL)]);
    for module in ["json", "shlex", "zoneinfo"] {
        let (path, text) = (format!("{module}.py"), format!("import {module}\n\n{module}.run(1)\n"));
        quiet(module, &[(&path, A.1), caller("u.py", &text)]);
    }
    quiet(
        "submodule of the name",
        &[("a/__init__.py", A.1), ("a/run.py", [U; 4]), caller("u.py", CALL)],
    );
}

#[test]
fn a_decorated_function_is_quiet() {
    for head in [
        "from lib import wrap\n\n\n@wrap\n",
        "import functools\n\n\n@functools.lru_cache\n",
    ] {
        let (old, new) = (format!("{head}{OLD}"), format!("{head}{NEW}"));
        quiet(head, &[("a.py", [&old, &new, &old, &new]), caller("u.py", CALL)]);
    }
}

#[test]
fn a_patched_function_is_quiet() {
    quiet_callers(&[
        ("assigned", "import a\n\na.run = f\na.run(1)\n"),
        ("deleted", "import a\n\ndel a.run\na.run(1)\n"),
        ("tuple", "import a\n\na.run, b = f, g\na.run(1)\n"),
        ("with", "import a\n\nwith g() as a.run:\n    pass\na.run(1)\n"),
        ("setattr", "import a\n\nsetattr(a.K, 'run', f)\na.run(1)\n"),
        ("patch", "import a\n\n@patch(\"a.run\")\ndef f(m):\n    a.run(1)\n"),
        ("sys.modules", "import a, sys\n\nsys.modules['a'] = f\na.run(1)\n"),
        ("globals", "import a\n\nglobals()['a'] = f\na.run(1)\n"),
        ("expects the error", "import a\n\nE = TypeError\na.run(1)\n"),
    ]);
    for text in ["import a\n\na.run = f\n", "import a\n\nsetattr(a, 'run', f)\n"] {
        quiet(text, &[A, caller("u.py", CALL), ("t.py", [text; 4])]);
    }
}

#[test]
fn a_call_that_was_already_broken_is_quiet() {
    quiet("in base", &[A, ("u.py", [CALL; 4])]);
    quiet("on the changing side too", &[A, ("u.py", [U, CALL, CALL, CALL])]);
    quiet(
        "moved from another file",
        &[A, ("w.py", [CALL, CALL, U, U]), caller("u.py", CALL)],
    );
    let by_name = "from a import run\n\nrun(1)\n";
    quiet("by name before", &[A, ("u.py", [by_name, by_name, CALL, CALL])]);
    let renamed = "from a import run as r\n\nr(1)\n";
    quiet("under an alias before", &[A, ("u.py", [renamed, renamed, CALL, CALL])]);
    let tried = "import a\n\ntry:\n    a.run(1)\nexcept E:\n    pass\n";
    quiet("in a try before", &[A, ("u.py", [tried, tried, CALL, CALL])]);
    let wrong = "import a\n\na.run(1)\na.run(1, 2, 3)\n";
    quiet("wrong on the calling side", &[A, caller("u.py", wrong)]);
}

#[test]
fn calls_and_functions_that_may_fit_are_quiet() {
    quiet_callers(&[
        ("fits", "import a\n\na.run(1, 2)\n"),
        ("splat", "import a\n\na.run(*xs)\n"),
        ("keyword splat", "import a\n\na.run(1, **kw)\n"),
        ("in try", "import a\n\ntry:\n    a.run(1)\nexcept E:\n    pass\n"),
        ("in with", "import a\n\nwith g():\n    a.run(1)\n"),
        ("not called", "import a\n\nh = a.run\n"),
    ]);
    let default = "def run(x, y=0):\n    return x\n";
    let rebound = [OLD, NEW].map(|t| format!("{t}\nrun = wrap(run)\n"));
    let twice = [OLD, NEW].map(|t| format!("def run():\n    pass\n\n{t}"));
    let other = "def run(x, z=0):\n    return x\n";
    for (name, texts) in [
        ("default", [OLD, default, OLD, default]),
        ("*args", [OLD, "def run(x, y, *z):\n    pass\n", OLD, "def run(x, y, *z):\n    pass\n"]),
        ("rebound", [&rebound[0], &rebound[1], &rebound[0], &rebound[1]]),
        ("defined twice", [&twice[0], &twice[1], &twice[0], &twice[1]]),
        ("both sides change it", [OLD, NEW, other, "def run(x, y, z=0):\n    return x\n"]),
        ("the merge kept the old", [OLD, NEW, OLD, OLD]),
    ] {
        quiet(name, &[("a.py", texts), caller("u.py", CALL)]);
    }
}

#[test]
fn a_syntax_error_is_quiet() {
    for broken in ["a.py", "u.py"] {
        for version in 0..4 {
            let files = [A, caller("u.py", CALL)].map(|(path, texts)| {
                let mut texts = texts.map(str::to_string);
                if path == broken {
                    texts[version].push_str("\n\ndef broken(:\n");
                }
                (path, texts)
            });
            let files: Vec<File> = files
                .iter()
                .map(|(path, [b, x, y, m])| (*path, [b.as_str(), x, y, m]))
                .collect();
            for side in [MergeSide::Ours, MergeSide::Theirs] {
                let got = findings("syntax error", &files, side);
                assert_eq!(got, [], "{broken}, version {version}, {side:?}");
            }
        }
    }
}

#[test]
fn calls_by_name_and_through_the_module_give_one_finding() {
    let both = "import a\nfrom a import run\n\nrun(1)\na.run(1)\n";
    reported(
        "both",
        &[A, caller("u.py", both)],
        &[(
            "u.py",
            "run",
            true,
            "{X} changed `run` to take 2 arguments, but {Y} added 1 call with 1 argument that the merge kept",
        )],
    );
}
