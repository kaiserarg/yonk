//! One side changes what a function of the file takes and the string in every
//! call of it, and the other side adds a call with the old string, so near that
//! git conflicts. The entity merge must not be clean: the new call finds nothing.

use std::path::Path;
use yonk_core::line::{merge_lines, ConflictStyle, DiffAlgorithm, Labels};
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

/// A file of functions that call `run`: what stands around them, one of them
/// (`NAME` calls with `ARG`), and `run` (`BODY` is what changes in it).
struct Case {
    path: &'static str,
    head: &'static str,
    caller: &'static str,
    run: &'static str,
    tail: &'static str,
}

const CASES: [Case; 9] = [
    Case {
        path: "T.cs",
        head: "class T\n{\n",
        caller: "    void NAME() => Run(1, \"ARG\");\n\n",
        run: "    void Run(int n, string path)\n    {\n        Use(files.Single(f => BODY(f, path)));\n    }\n",
        tail: "}\n",
    },
    Case {
        path: "T.cs",
        head: "class T\n{\n",
        caller: "    void NAME()\n    {\n        this.Run<int>(path: @\"ARG\");\n    }\n\n",
        run: "    void Run<U>(string path) => Use(files.Single(f => BODY(f, path)));\n",
        tail: "}\n",
    },
    Case {
        path: "T.java",
        head: "class T {\n",
        caller: "    void NAME() {\n        run(\"ARG\");\n    }\n\n",
        run: "    void run(String path) {\n        use(BODY(path));\n    }\n",
        tail: "}\n",
    },
    Case {
        path: "t.ts",
        head: "export class T {\n",
        caller: "  NAME() {\n    this.run('ARG');\n  }\n\n",
        run: "  run(path: string) {\n    use(BODY(path));\n  }\n",
        tail: "}\n",
    },
    Case {
        path: "t.js",
        head: "",
        caller: "function NAME() {\n  run(`ARG`);\n}\n\n",
        run: "const run = (path) => use(BODY(path));\n",
        tail: "",
    },
    Case {
        path: "t.py",
        head: "class T:\n",
        caller: "    def NAME(self):\n        self.run(1, path=\"ARG\")\n\n",
        run: "    def run(self, n, path):\n        use(BODY(path))\n",
        tail: "",
    },
    Case {
        path: "t.go",
        head: "package t\n\n",
        caller: "func NAME() {\n\trun(\"ARG\")\n}\n\n",
        run: "func run(path string) {\n\tuse(BODY(path))\n}\n",
        tail: "",
    },
    Case {
        path: "t.rs",
        head: "use crate::used;\n\n",
        caller: "fn NAME() {\n    run(\"ARG\");\n}\n\n",
        run: "fn run(path: &str) {\n    used(BODY(path));\n}\n",
        tail: "",
    },
    Case {
        path: "t.rs",
        head: "impl T {\n",
        caller: "    fn NAME(&self) {\n        self.run(r\"ARG\");\n    }\n\n",
        run: "    fn run(&self, path: &str) {\n        used(BODY(path));\n    }\n",
        tail: "}\n",
    },
];

const OLD: &str = "/0.x";
const NEW: &str = "0.x";

// The side that has the new string also renames `remove`, right behind the
// added function, so that git conflicts.

impl Case {
    fn caller(&self, name: &str, arg: &str) -> String {
        self.caller.replace("NAME", name).replace("ARG", arg)
    }

    /// The file with `callers` (each a name and an argument).
    fn file(&self, callers: &[(&str, &str)], body: &str) -> String {
        let callers: String = callers.iter().map(|(n, a)| self.caller(n, a)).collect();
        let run = self.run.replace("BODY", body);
        [self.head, &callers, &run, self.tail].concat()
    }
}

fn merge(path: &str, [base, ours, theirs]: [&str; 3], diff: DiffAlgorithm) -> MergeOutcome {
    let mut opts = MergeOptions::default();
    opts.line.style = ConflictStyle::Diff3;
    opts.line.diff_algorithm = diff;
    merge_files(Path::new(path), base, ours, theirs, &opts).expect("merge never errors")
}

fn git_conflicts([base, ours, theirs]: [&str; 3]) -> bool {
    !merge_lines(base, ours, theirs, &Labels::default()).is_clean()
}

/// The lines outside and inside the conflicts of `text`.
fn split(text: &str) -> (String, String) {
    let (mut out, mut inside, mut open) = (String::new(), String::new(), false);
    for line in text.split_inclusive('\n') {
        open |= line.starts_with("<<<<<<<");
        if open { &mut inside } else { &mut out }.push_str(line);
        open &= !line.starts_with(">>>>>>>");
    }
    (out, inside)
}

/// Whether the merge is clean, in both side orders and with both diffs.
fn clean(what: &str, path: &str, base: &str, a: &str, b: &str) -> bool {
    let mut seen = Vec::new();
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        for texts in [[base, a, b], [base, b, a]] {
            seen.push(matches!(merge(path, texts, diff), MergeOutcome::Clean(_)));
        }
    }
    assert!(seen.iter().all(|c| *c == seen[0]), "{what}, {path}: {seen:?}");
    seen[0]
}

#[test]
fn a_new_call_with_the_replaced_string_is_a_conflict() {
    for case in &CASES {
        for crlf in [false, true] {
            let text = |s: String| if crlf { s.replace('\n', "\r\n") } else { s };
            let base = text(case.file(&[("edit", OLD), ("remove", OLD)], "ends"));
            let a = text(case.file(&[("edit", NEW), ("removed", NEW)], "same"));
            let b = text(case.file(&[("edit", OLD), ("added", OLD), ("remove", OLD)], "ends"));
            let added = text(case.caller("added", OLD));
            for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
                for texts in [[&*base, &*a, &*b], [&*base, &*b, &*a]] {
                    let path = case.path;
                    assert!(git_conflicts(texts), "{path}");
                    let got = merge(path, texts, diff);
                    let MergeOutcome::Conflict { merged, conflicts } = got else {
                        panic!("{path}: a clean merge: {got:?}");
                    };
                    assert_eq!(conflicts, 1, "{path}:\n{merged}");
                    let (out, inside) = split(&merged);
                    assert!(inside.contains(added.trim()), "{path}:\n{merged}");
                    // The rest is merged, and is not in doubt.
                    assert_eq!(out, a, "{path}");
                }
            }
        }
    }
}

/// Merges that stay clean, though git conflicts in each.
#[test]
fn other_calls_stay_clean() {
    for case in &CASES {
        let edit = [("edit", OLD), ("remove", OLD)];
        let added = [("edit", OLD), ("added", OLD), ("remove", OLD)];
        let cases = [
            (
                "the added call has the new string",
                case.file(&edit, "ends"),
                case.file(&[("edit", NEW), ("removed", NEW)], "same"),
                case.file(&[("edit", OLD), ("added", NEW), ("remove", OLD)], "ends"),
            ),
            (
                "the added call has a string of its own",
                case.file(&edit, "ends"),
                case.file(&[("edit", NEW), ("removed", NEW)], "same"),
                case.file(&[("edit", OLD), ("added", "/1.x"), ("remove", OLD)], "ends"),
            ),
            (
                "the function is the same: the strings are only other data",
                case.file(&edit, "ends"),
                case.file(&[("edit", NEW), ("removed", NEW)], "ends"),
                case.file(&added, "ends"),
            ),
            (
                "the side left the old string in a call",
                case.file(&[("kept", OLD), ("edit", OLD), ("remove", OLD)], "ends"),
                case.file(&[("kept", OLD), ("edit", NEW), ("removed", NEW)], "same"),
                case.file(
                    &[("kept", OLD), ("edit", OLD), ("added", OLD), ("remove", OLD)],
                    "ends",
                ),
            ),
            (
                "the side wrote another string in each call",
                case.file(&edit, "ends"),
                case.file(&[("edit", "1.x"), ("removed", "2.x")], "same"),
                case.file(&added, "ends"),
            ),
        ];
        for (what, base, a, b) in &cases {
            assert!(git_conflicts([base, a, b]), "{what}, {}", case.path);
            assert!(clean(what, case.path, base, a, b), "{what}, {}", case.path);
        }
    }
}

/// The function of the added call isn't the one that changed.
#[test]
fn a_call_of_another_function_stays_clean() {
    let case = &CASES[0];
    let base = case.file(&[("edit", OLD), ("remove", OLD)], "ends");
    let a = case.file(&[("edit", NEW), ("removed", NEW)], "same");
    let b = case.file(&[("edit", OLD), ("added", OLD), ("remove", OLD)], "ends");
    let b = b.replace("added() => Run(", "added() => Other(");
    assert!(git_conflicts([&base, &a, &b]));
    assert!(clean("another function", case.path, &base, &a, &b));
}

/// Yonk asks no more than git: where git is clean, so is the merge.
#[test]
fn no_conflict_where_git_has_none() {
    for case in &CASES {
        let far = [("edit", OLD), ("x", "1"), ("y", "2"), ("z", "3")];
        let base = case.file(&far, "ends");
        let a = base.replace(OLD, NEW).replace("ends", "same");
        let head = [case.head, &case.caller("edit", OLD), &case.caller("x", "1")].concat();
        let b = base.replacen(&head, &[&head, &*case.caller("added", OLD)].concat(), 1);
        assert_ne!(b, base);
        assert!(!git_conflicts([&base, &a, &b]), "{}", case.path);
        assert!(clean("git is clean", case.path, &base, &a, &b), "{}", case.path);
    }
}
