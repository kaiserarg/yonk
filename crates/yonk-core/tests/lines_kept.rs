//! The count of every line in a clean merge where git conflicts
//! (`merge/lines_kept.rs`): a line that a side deleted stays gone and no line
//! is doubled, and right merges stay clean.

#[path = "../src/test_support.rs"]
mod test_support;

use std::path::Path;
use yonk_core::merge::{merge_files_report, FallbackReason, MergeReport, MergeStrategy};
use yonk_core::{merge_files, MergeOptions, MergeOutcome};

fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> MergeReport {
    let opts = MergeOptions::default();
    merge_files_report(Path::new(path), base, ours, theirs, &opts).unwrap()
}

/// Git's own line merge: what a file of no known language gets.
fn git(base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    let opts = MergeOptions::default();
    merge_files(Path::new("a.unknown"), base, ours, theirs, &opts).unwrap()
}

const OPS: &str = "import math\n\n\ndef add(a, b):\n    return a + b\n\n\ndef negate(a):\n    return -a\n";
const MATH: &str = "export function add(a: number) {\n  return a + 1;\n}\n\nexport function sub(a: number) {\n  return a - 1;\n}\n\nexport function mul(a: number) {\n  return a * 2;\n}\n";
const MUL: &str = "\nexport function mul(a: number) {\n  return a * 2;\n}\n";
const GUARD: &str = "def load(path):\n    if missing(path):\n        warn(path)\n    return path.name\n\n\n";
const STEPS: &str =
    "def run(x):\n    first(x)\n    second(x)\n    third(x)\n    return 100\n";
const WARN: &str = "    if missing(path):\n        warn(path)\n";
const CALLS: &str = "function first(arg) {\n    send(arg);\n    close(arg);\n}\n";
const FLUSHES: &str = "function first(arg) {\n    flush(all);\n    push(one);\n    flush(all);\n}\n\nfunction last(arg) {\n    pull(two);\n    flush(all);\n}\n";
const COUNTER: &str = "def make_counter(start):\n    count = start\n\n    def step():\n        nonlocal count\n        count -= 1\n        return count\n\n    return step\n";

/// The result would have a deleted line again, or a moved one twice: the answer
/// is a conflict in both orders, and git's own where the count gives it. Another
/// rule may refuse it first, but not in all of the cases.
#[test]
fn a_deleted_line_that_is_back_is_a_conflict() {
    let cases = [
        (
            "both delete overlapping lines",
            OPS,
            OPS.replace("\ndef negate(a):\n    return -a\n", ""),
            OPS.replace("def negate(a):\n", ""),
        ),
        (
            "both add a function above the deleted lines",
            COUNTER,
            COUNTER.replace("= start\n", "= start\ndef added_ours():\n    return 1\n\n"),
            COUNTER
                .replace("= start\n", "= start\ndef added_theirs():\n    return 2\n\n")
                .replace("        count -= 1\n        return count\n", ""),
        ),
        (
            "a deleted function's body falls into one added above it",
            OPS,
            OPS.replace("def negate(a):\n    return -a\n", ""),
            OPS.replace("\n\ndef negate(a):\n", "def other():\n    return 2\n\n\n\n"),
        ),
        (
            "one deletes the statement that the other moves another one below",
            GUARD,
            GUARD.replace("    return path.name\n", ""),
            GUARD.replace(WARN, "").replace("name\n\n", &format!("name\n\n{WARN}")),
        ),
        (
            "both delete a line, one of them also one that the other puts a header above",
            CALLS,
            CALLS.replace("    send(arg);\n    close(arg);\n", ""),
            CALLS.replace("    send(arg);\n    close(arg);\n", "}\n\nfunction second(arg) {\n    send(arg);\n"),
        ),
        (
            "one deletes the line that the other moves within the function",
            STEPS,
            format!("one = 1\n{}", STEPS.replace("    second(x)\n", "")),
            format!("two = 2\n{}", STEPS.replace("    second(x)\n    third(x)\n", "    third(x)\n    second(x)\n")),
        ),
        (
            "a header put in the middle of a function takes a common line over",
            FLUSHES,
            FLUSHES.replace("push(one);\n    flush(all);\n", "push(one);\n"),
            FLUSHES.replace("push(one);\n", "push(one);\n}\n\nfunction second(arg) {\n"),
        ),
        (
            "both move a function, each into another one",
            MATH,
            MATH.replace(MUL, "").replace("  return a - 1;\n", &format!("  return a - 1;\n{MUL}")),
            MATH.replace(MUL, "").replace("  return a + 1;\n", &format!("  return a + 1;\n{MUL}")),
        ),
    ];
    let mut counted = 0;
    for (name, base, ours, theirs) in &cases {
        for (ours, theirs) in [(ours, theirs), (theirs, ours)] {
            let path = if base.contains("function") { "a.ts" } else { "a.py" };
            let r = merge(path, base, ours, theirs);
            let by_count = MergeStrategy::Line(FallbackReason::LinesNotKept);
            if r.strategy == by_count {
                counted += 1;
                eprintln!("counted: {name}");
                assert_eq!(r.outcome, git(base, ours, theirs), "{name}");
            }
            assert!(r.outcome.conflicts() > 0, "{name}: {r:?}");
            assert_eq!(r.line_conflicts, Some(r.outcome.conflicts()), "{name}");
        }
    }
    assert!(counted > 0, "no case reaches the count");
}

/// The same for files that are not code: git's conflict, in both orders. Each
/// edit is the line it starts at (from 0), how many lines go and what comes.
#[test]
fn a_deleted_line_that_is_back_in_a_manifest_is_a_conflict() {
    let fixtures = test_support::manifest_dir().join("../../tests/fixtures/bumps");
    let read = |file: &str| std::fs::read_to_string(fixtures.join(file)).unwrap();
    let edit = |base: &str, edits: &[(usize, usize, &str)]| {
        let mut lines: Vec<&str> = base.split_inclusive('\n').collect();
        for &(at, gone, text) in edits.iter().rev() {
            lines.splice(at..at + gone, [text]);
        }
        lines.concat()
    };
    // Ours deletes the top of `cachetools` 7.0.5, and theirs edits a line of it.
    let lock = read("locks/uv_lock_split_by_markers_conflicts/theirs");
    let source = "source = { registryTheirs = \"https://pypi.org/simple\" }\n";
    // Ours moves the lines above the hooks that theirs deletes.
    let hooks = read("precommit/both_autoupdate_frozen/ours");
    let top: String = hooks.split_inclusive('\n').take(6).collect();
    // Each side deletes the end of a code block, so the heading below is in it.
    let text = "# Scales\n\n### Linear\n\n```js\n{\n    first: 1\n}\n```\n\n### Time\n\n```js\n{\n    second: 2\n}\n```\n\nThe end.\n";
    let cases = [
        (
            "uv.lock",
            lock.clone(),
            edit(&lock, &[(22, 6, "")]),
            edit(&lock, &[(25, 1, source)]),
        ),
        (
            ".pre-commit-config.yaml",
            hooks.clone(),
            edit(&hooks, &[(0, 6, ""), (12, 0, &top)]),
            edit(&hooks, &[(6, 6, "")]),
        ),
        (
            "scales.md",
            text.to_owned(),
            edit(text, &[(7, 2, "")]),
            edit(text, &[(8, 1, "")]),
        ),
    ];
    for (path, base, ours, theirs) in &cases {
        for (o, t) in [(ours, theirs), (theirs, ours)] {
            let r = merge(path, base, o, t);
            let by_count = MergeStrategy::Line(FallbackReason::LinesNotKept);
            assert_eq!(r.strategy, by_count, "{path}: {:?}", r.outcome);
            assert_eq!(r.outcome, git(base, o, t), "{path}");
        }
    }
}

/// Git conflicts on each of these, and the clean merge is right.
#[test]
fn right_merges_stay_clean() {
    let twice = "def a():\n    return None\n\n\ndef b():\n    return None\n";
    let cases = [
        (
            "both add the same line, each in its own function",
            "a.py",
            OPS,
            format!("{OPS}\n\ndef one():\n    return math.inf\n"),
            format!("{OPS}\n\ndef two():\n    return math.inf\n"),
            ("return math.inf", 2),
        ),
        (
            "both add the same line once",
            "a.py",
            "import os\n\n\ndef a():\n    return 1\n",
            "import os\nimport json\nimport zlib\n\n\ndef a():\n    return 1\n".to_owned(),
            "import os\nimport json\nimport abc\n\n\ndef a():\n    return 1\n".to_owned(),
            ("import json", 1),
        ),
        (
            "one side moves a function, the other edits it",
            "a.js",
            "function first() {\n  return 'first';\n}\n\nfunction second() {\n  return 'second';\n}\n\nfunction third() {\n  return 'third';\n}\n",
            "function second() {\n  return 'second';\n}\n\nfunction third() {\n  return 'third';\n}\n\nfunction first() {\n  return 'first';\n}\n".to_owned(),
            "function first() {\n  return 'FIRST';\n}\n\nfunction second() {\n  return 'second';\n}\n\nfunction third() {\n  return 'third';\n}\n".to_owned(),
            ("return 'FIRST'", 1),
        ),
        (
            "one side only reindents",
            "a.js",
            "function first() {\n  const a = read();\n  return use(a);\n}\n",
            "function first() {\n    const a = read();\n    return use(a);\n}\n".to_owned(),
            "function first() {\n  const a = read();\n  return use(a, 1);\n}\n".to_owned(),
            ("return use(a, 1);", 1),
        ),
        (
            "two edits of one line are joined",
            "a.py",
            "from os import path, sep\n\nprint(path, sep)\n",
            "from os import path, sep, linesep\n\nprint(path, sep)\n".to_owned(),
            "from os import getcwd, path, sep\n\nprint(path, sep)\n".to_owned(),
            ("linesep", 1),
        ),
        (
            "a side deletes a function and adds one with the same line",
            "a.js",
            "function first(x) {\n  log(1);\n  return use(x);\n}\n",
            "".to_owned(),
            "function other(x) {\n  send(2);\n  return use(x);\n}\n".to_owned(),
            ("return use(x);", 1),
        ),
        (
            "every stub gets a value of its own, and one side adds one with the old value",
            "a.go",
            "package p\n\nfunc One() int {\n\treturn zero\n}\n\nfunc Two() int {\n\treturn zero\n}\n\nfunc Three() int {\n\treturn zero\n}\n",
            "package p\n\nfunc One() int {\n\treturn 1111\n}\n\nfunc Two() int {\n\treturn 2222\n}\n\nfunc New() int {\n\treturn zero\n}\n\nfunc Three() int {\n\treturn 3333\n}\n".to_owned(),
            "package p\n\nfunc One() int {\n\treturn 1111\n}\n\nfunc Two() int {\n\treturn 2222\n}\n\nfunc Three() int {\n\treturn 3333\n}\n".to_owned(),
            ("return zero", 1),
        ),
        (
            "a line that stands several times",
            "a.py",
            twice,
            format!("{twice}\n\ndef c():\n    return None\n"),
            format!("{twice}\n\ndef d():\n    return None\n"),
            ("return None", 4),
        ),
    ];
    for (name, path, base, ours, theirs, (line, times)) in &cases {
        for (ours, theirs) in [(ours, theirs), (theirs, ours)] {
            assert!(git(base, ours, theirs).conflicts() > 0, "{name}: git");
            let r = merge(path, base, ours, theirs);
            assert_eq!(r.strategy, MergeStrategy::Entity, "{name}: {r:?}");
            let MergeOutcome::Clean(text) = &r.outcome else {
                panic!("{name}: {r:?}");
            };
            assert_eq!(text.matches(line).count(), *times, "{name}: {text}");
        }
    }
}

/// Both sides cut lines that stand in every function, and each adds a function
/// that has them too. Git's diff pairs the new copies with those that were cut,
/// but no code moved: each side has the lines as often as base, and the result
/// has them once more.
#[test]
fn common_lines_cut_from_one_function_and_written_in_a_new_one_are_new() {
    for (path, head, check, tail) in [
        ("a.py", "def NAME(x):\n    use_NAME(x)\n", "    if x is None:\n        return None\n", "    return x.value\n\n\n"),
        ("a.ts", "function NAME(x: string) {\n  useNAME(x);\n", "  if (!x) {\n    return null;\n  }\n", "  return x.length;\n}\n\n"),
        ("a.rs", "fn NAME(x: &str) -> Option<u8> {\n    use_NAME(x);\n", "    if x.is_empty() {\n        return None;\n    }\n", "    x.parse().ok()\n}\n\n"),
    ] {
        let func = |name: &str, check: &str| head.replace("NAME", name) + check + tail;
        let file = |first: &str, ours: bool, theirs: bool| {
            let new = |there: bool, name| if there { func(name, check) } else { String::new() };
            func("run", first)
                + &new(ours, "ours")
                + &func("mid", check)
                + &new(theirs, "theirs")
                + &func("end", check)
        };
        let base = file(check, false, false);
        let (ours, theirs) = (file("", true, false), file("", false, true));
        for (ours, theirs) in [(&ours, &theirs), (&theirs, &ours)] {
            assert!(git(&base, ours, theirs).conflicts() > 0, "{path}: git");
            let r = merge(path, &base, ours, theirs);
            assert_eq!(r.outcome, MergeOutcome::Clean(file("", true, true)), "{path}");
        }
    }
}

/// Base and one side have `import zlib`, the other side writes it in a list of
/// modules. The merged text has base's line again, and that is right, as long
/// as the other side still imports the module.
#[test]
fn an_import_written_in_another_way_is_no_deleted_line() {
    let code = "\n\ndef run(data):\n    return zlib.crc32(data)\n";
    let base = format!("import zlib\nfrom typing import Final\nfrom types import Space\n{code}");
    let ours = format!(
        "import abc, json, zlib\nfrom typing import Final, Union\nfrom types import Space\n{code}"
    );
    let theirs = format!(
        "import zlib\nfrom shapes import Map\nfrom types import Proxy, Space\nfrom typing import Final\n{code}"
    );
    for (ours, theirs) in [(&ours, &theirs), (&theirs, &ours)] {
        assert!(git(&base, ours, theirs).conflicts() > 0);
        let r = merge("a.py", &base, ours, theirs);
        let MergeOutcome::Clean(text) = &r.outcome else {
            panic!("{r:?}");
        };
        assert_eq!(text.matches("zlib").count(), 2, "{text}");
    }
    // Ours really deletes the import: it must not come back.
    let ours = ours.replace(", zlib\n", "\n").replace("zlib.crc32(data)", "data");
    for (ours, theirs) in [(&ours, &theirs), (&theirs, &ours)] {
        if let MergeOutcome::Clean(text) = merge("a.py", &base, ours, theirs).outcome {
            assert!(!text.contains("zlib"), "{text}");
        }
    }
}

/// Where git is clean its text is the answer, and nothing is counted.
#[test]
fn a_merge_that_git_does_too_is_left_alone() {
    let ours = OPS.replace("import math", "import math, os");
    let theirs = OPS.replace("return -a", "return 0 - a");
    for (ours, theirs) in [(&ours, &theirs), (&theirs, &ours)] {
        let r = merge("a.py", OPS, ours, theirs);
        assert_eq!(r.outcome, git(OPS, ours, theirs));
        assert_eq!(r.outcome.conflicts(), 0);
    }
}
