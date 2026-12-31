//! Where git's own merge is clean, Yonk's answer is git's text or a conflict,
//! never a third text (task merge-git-clean-rule), but for two tidy-ups. Every
//! case that takes git's text had a third text before that rule.

use std::path::Path;
use yonk_core::line::{merge_lines_with_options, DiffAlgorithm, Labels};
use yonk_core::merge::{merge_files_report, MergeOptions, MergeReport, MergeStrategy};

/// The options of `yonk merge`, the merge driver: `git merge`'s line diff.
fn options() -> MergeOptions {
    let mut opts = MergeOptions::default();
    opts.line.diff_algorithm = DiffAlgorithm::Histogram;
    opts
}

/// Yonk's merge and git's clean text.
fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> (MergeReport, String) {
    let opts = options();
    let git = merge_lines_with_options(base, ours, theirs, &Labels::default(), &opts.line);
    assert!(git.is_clean(), "git conflicts, so this tests nothing");
    let r = merge_files_report(Path::new(path), base, ours, theirs, &opts).expect("merge");
    (r, git.text)
}

/// Yonk had another clean text, and git's is the result.
fn takes_git(path: &str, base: &str, ours: &str, theirs: &str) {
    let (r, git) = merge(path, base, ours, theirs);
    assert_eq!(r.outcome.conflicts(), 0, "{r:?}");
    assert_eq!(r.outcome.text(), git);
    assert!(r.git_text_taken, "{r:?}");
    assert_eq!(r.strategy, MergeStrategy::GitIdentical);
    assert_eq!(r.line_conflicts, Some(0));
}

/// Yonk keeps its own clean text, `want`, and git's is another one.
fn keeps_own(path: &str, [base, ours, theirs]: [&str; 3], want: &str) {
    let (r, git) = merge(path, base, ours, theirs);
    assert_ne!(git, want, "git gives this text too, so this tests nothing");
    assert_eq!(r.outcome.conflicts(), 0, "{r:?}");
    assert_eq!(r.outcome.text(), want);
    assert!(!r.git_text_taken, "{r:?}");
}

/// `bug-merge-python-a-side-with-a-def-that`: theirs took the header of
/// `first` and put it under `end`'s, which has no body then. The grammar
/// reports no error, and Yonk left the body of `first` without its header.
/// Such a merge goes to git's line merge before this rule is asked
/// (`python_def_without_body.rs`), so only the text counts here.
#[test]
fn a_def_without_a_body_keeps_its_place() {
    let a = "def a():\n    return 1\n\n\n";
    let load = "def load(s):\n    return json.loads(s)\n\n\n";
    let base = format!(
        "import json\n\n\ndef first():\n    return 9\n\n\ndef b():\n    return 2\n\n\n{a}{load}\
         def end():\n    return 0\n\n\ndef dump(x):\n    return json.dumps(x)\n"
    );
    let ours = base.replace(&format!("{a}{load}"), &format!("{load}{a}"));
    let theirs = base
        .replace("def first():\n", "")
        .replace("def end():\n", "def end():\ndef first():\n");
    for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
        let (r, git) = merge("x.py", &base, o, t);
        assert_eq!(r.outcome.conflicts(), 0, "{r:?}");
        assert_eq!(r.outcome.text(), git);
    }
}

const IMPORTS: &str = "import { a } from 'a';\n\nimport { b } from './b';\n\
    import { c } from './c';\nimport { d } from './d';\nimport { e } from './e';\n\n\
    export function f() {\n  return [a, b, c, d, e];\n}\n";
const ADDED: &str = "\nexport function g() {\n  return 1;\n}\n";

/// Yonk moved a blank line past an import one side added (airflow, grafana and
/// litellm have such merges).
#[test]
fn a_blank_line_among_imports_stays_where_git_has_it() {
    let ours = IMPORTS.replace("import { a }", "import { a, x }");
    let theirs = IMPORTS.replace("import { b }", "import { z } from './a-z';\nimport { b }");
    takes_git("x.ts", IMPORTS, &ours, &format!("{theirs}{ADDED}"));
}

/// The same in Python.
#[test]
fn a_blank_line_among_python_imports_stays_where_git_has_it() {
    let base = "from a import a\n\nfrom b import b\nfrom c import c\nfrom d import d\n\n\n\
                def f():\n    return [a, b, c, d]\n";
    let ours = base.replace("import a\n", "import a, x\n");
    let theirs = base.replace("from b import b", "from a_z import z\nfrom b import b");
    let theirs = format!("{theirs}\n\ndef g():\n    return 1\n");
    takes_git("x.py", base, &ours, &theirs);
}

/// Both sides added the same import in different places. Git keeps both, which
/// TypeScript refuses; Yonk has it once (calcom/cal.com,
/// handlePaymentSuccess.ts).
#[test]
fn git_text_that_repeats_an_import_is_not_taken() {
    let new = "import { x } from './x';\n";
    let ours = IMPORTS.replace("import { b }", &format!("{new}import {{ b }}"));
    let theirs = IMPORTS.replace("import { e }", &format!("{new}import {{ e }}"));
    let ours = format!("{ours}{ADDED}");
    for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
        let (r, git) = merge("x.ts", IMPORTS, o, t);
        assert_eq!(git.matches(new).count(), 2);
        assert_eq!(r.outcome.conflicts(), 0, "{r:?}");
        assert_eq!(r.outcome.text().matches(new).count(), 1, "{r:?}");
        assert!(!r.git_text_taken);
    }
}

/// Both sides moved `alpha`, to different places: git has it twice.
#[test]
fn git_text_with_a_method_twice_is_not_taken() {
    let method = |n: &str| format!("    def {n}(self):\n        v = '{n}'\n        return v\n\n");
    let class = |names: &[&str]| {
        let methods: String = names.iter().map(|n| method(n)).collect();
        format!("class K:\n{methods}")
    };
    let base = class(&["alpha", "beta", "gamma", "delta", "eps", "zeta"]);
    let ours = class(&["beta", "gamma", "delta", "eps", "zeta", "alpha"]);
    let theirs = class(&["beta", "gamma", "alpha", "delta", "eps", "zeta"]);
    for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
        let (r, git) = merge("x.py", &base, o, t);
        assert_eq!(git.matches("def alpha").count(), 2);
        let once = r.outcome.text().matches("def alpha").count() == 1;
        assert!(r.outcome.conflicts() > 0 || once, "{r:?}");
        assert!(!r.git_text_taken);
    }
}

/// Both sides added the same test suite, in different places: git runs it
/// twice.
#[test]
fn git_text_with_a_statement_twice_is_not_taken() {
    let suite = |n: &str| format!("describe('{n}', () => {{\n  run('{n}');\n}});\n");
    let file = |names: &[&str]| {
        let suites: Vec<String> = names.iter().map(|n| suite(n)).collect();
        suites.join("\n")
    };
    let base = file(&["a", "b", "c", "d"]);
    let ours = file(&["a", "new", "b", "c", "d"]);
    let theirs = file(&["a", "b", "c", "new", "d"]);
    keeps_own("x.test.ts", [&base, &ours, &theirs], &ours);
    let (r, _) = merge("x.test.ts", &base, &theirs, &ours);
    assert_eq!(r.outcome.text().matches("describe('new'").count(), 1);
}

/// The first tidy-up that stays: each side deleted a function and left the
/// blank line above it, and git leaves both.
#[test]
fn blank_lines_around_a_deleted_definition_go() {
    let func = |n: &str| format!("func {n}() int {{\n\treturn len(\"{n}\")\n}}\n");
    let base = format!(
        "package p\n\n{}\n{}\n{}",
        func("alpha"),
        func("beta"),
        func("gamma")
    );
    let ours = base.replace(&func("beta"), "");
    let theirs = base.replace(&func("alpha"), "");
    let want = format!("package p\n\n{}", func("gamma"));
    keeps_own("x.go", [&base, &ours, &theirs], &want);
    keeps_own("x.go", [&base, &theirs, &ours], &want);
}

/// The second one: a comma after the last member, which no JSON parser reads.
/// Theirs wrote it, when it deleted the last script.
#[test]
fn a_comma_after_the_last_member_goes() {
    let base = "{\n  \"name\": \"x\",\n  \"files\": [\n    \"a\",\n    \"b\"\n  ],\n  \
                \"scripts\": {\n    \"c\": 3,\n    \"d\": 4,\n    \"e\": 5\n  }\n}\n";
    let ours = base.replace("\"name\": \"x\"", "\"name\": \"y\"");
    let theirs = base.replace("    \"e\": 5\n", "");
    let want = ours.replace(",\n    \"e\": 5\n", "\n");
    keeps_own("x.json", [base, &ours, &theirs], &want);
}

/// A structured format: the key merge puts a new key next to another one than
/// git does (anthropics/claude-code-action, action.yml).
#[test]
fn a_new_key_in_an_action_file_stays_where_git_has_it() {
    let base = "name: x\ninputs:\n  a:\n    default: 1\n\n  # Second part\n  b:\n    \
                default: 2\n  c:\n    default: 3\n";
    let ours = base.replace("  b:\n", "  m:\n    default: 8\n  b:\n");
    let theirs = base.replace("    default: 1\n", "    default: 1\n  n:\n    default: 9\n");
    takes_git("action.yml", base, &ours, &theirs);
}

const GO_MOD: &str = "module m\n\ngo 1.24\n\nrequire (\n\ta.b/c v1.0.0\n\ta.b/g v1.0.0\n)\n\n\
    require (\n\ta.b/x v1.0.0 // indirect\n\ta.b/y v1.0.0 // indirect\n)\n";

/// Git keeps theirs' own `require` line; Yonk moved it into a block.
#[test]
fn a_require_line_in_go_mod_stays_where_git_has_it() {
    let ours = GO_MOD.replace("\ta.b/g v1.0.0\n", "\ta.b/d v1.0.0\n\ta.b/g v1.0.0\n");
    let theirs = format!("{GO_MOD}\nrequire a.b/z v1.0.0 // indirect\n");
    takes_git("go.mod", GO_MOD, &ours, &theirs);
}

/// Both sides require `a.b/n`, in different blocks.
#[test]
fn a_module_required_twice_in_go_mod_is_not_taken() {
    let ours = GO_MOD.replace("\ta.b/g v1", "\ta.b/n v1.0.0\n\ta.b/g v1");
    let theirs = GO_MOD.replace("\ta.b/y v1", "\ta.b/n v1.0.0\n\ta.b/y v1");
    for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
        let (r, git) = merge("go.mod", GO_MOD, o, t);
        assert_eq!(git.matches("a.b/n").count(), 2);
        assert_eq!(r.outcome.conflicts(), 0, "{r:?}");
        assert_eq!(r.outcome.text().matches("a.b/n").count(), 1, "{r:?}");
    }
}

/// A lockfile keeps its own rule, also where nothing is wrong with git's text.
#[test]
fn a_lockfile_keeps_its_own_text() {
    let file = |names: &[&str]| {
        let entry = |n: &&str| {
            format!(
                "    \"node_modules/{n}\": {{\n      \"version\": \"1.0.0\",\n      \
                 \"resolved\": \"https://r/{n}.tgz\"\n    }}"
            )
        };
        let entries: Vec<_> = names.iter().map(entry).collect();
        format!(
            "{{\n  \"name\": \"x\",\n  \"lockfileVersion\": 3,\n  \"packages\": {{\n{}\n  }}\n}}\n",
            entries.join(",\n")
        )
    };
    let base = file(&["c", "g", "k", "p"]);
    // Theirs moved an entry; ours added one.
    let ours = file(&["c", "g", "k", "p", "q"]);
    let theirs = file(&["c", "k", "g", "p"]);
    let (r, git) = merge("package-lock.json", &base, &ours, &theirs);
    assert_eq!(r.outcome.conflicts(), 0, "{r:?}");
    assert_ne!(r.outcome.text(), git);
    assert!(!r.git_text_taken);
    let config = merge("x.json", &base, &ours, &theirs);
    assert_eq!(config.0.outcome.text(), git, "a plain JSON file takes git's");
}
