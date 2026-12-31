//! One side renames a member of another type wherever the file uses it, and
//! the other side adds code that uses the old name, so near that git conflicts.
//! The entity merge must not be clean: the result uses a name that is gone.

use std::path::Path;
use yonk_core::line::{merge_lines, ConflictStyle, Labels};
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

/// The method that both sides are about, what ours makes of it, and a method
/// that theirs adds behind it, in a file `head` ... `tail`.
struct Case {
    path: &'static str,
    head: &'static str,
    method: &'static str,
    renamed: &'static str,
    added: &'static str,
    tail: &'static str,
}

const CSHARP: Case = Case {
    path: "T.cs",
    head: "class T\n{\n",
    method: "    public Task Related()\n        => AssertQuery(ss => ss.Select(e => e.RequiredRelated));\n\n",
    renamed: "    public Task Associate()\n        => AssertQuery(ss => ss.Select(e => e.RequiredAssociate));\n\n",
    added: "    public Task Related_int()\n        => AssertQuery(ss => ss.Select(e => e.RequiredRelated.Int));\n\n",
    tail: "    public Task Last()\n        => AssertQuery(ss => ss.Select(e => e.Items));\n}\n",
};

const CASES: [Case; 6] = [
    CSHARP,
    Case {
        path: "T.java",
        head: "class T {\n",
        method: "    Object related(Root e) {\n        return e.requiredRelated;\n    }\n\n",
        renamed: "    Object associate(Root e) {\n        return e.requiredAssociate;\n    }\n\n",
        added: "    int relatedInt(Root e) {\n        return e.requiredRelated.number;\n    }\n\n",
        tail: "    int last(Root e) {\n        return e.items;\n    }\n}\n",
    },
    Case {
        path: "t.ts",
        head: "export class T {\n",
        method: "  related(e: Root) {\n    return e.requiredRelated;\n  }\n\n",
        renamed: "  associate(e: Root) {\n    return e.requiredAssociate;\n  }\n\n",
        added: "  relatedInt(e: Root) {\n    return e?.requiredRelated.int;\n  }\n\n",
        tail: "  last(e: Root) {\n    return e.items;\n  }\n}\n",
    },
    Case {
        path: "t.py",
        head: "class T:\n",
        method: "    def related(self, e):\n        return e.required_related\n\n",
        renamed: "    def associate(self, e):\n        return e.required_associate\n\n",
        added: "    def related_int(self, e):\n        return e.required_related.int\n\n",
        tail: "    def last(self, e):\n        return e.items\n",
    },
    Case {
        path: "t.go",
        head: "package t\n\n",
        method: "func related(e Root) any {\n\treturn e.RequiredRelated\n}\n\n",
        renamed: "func associate(e Root) any {\n\treturn e.RequiredAssociate\n}\n\n",
        added: "func relatedInt(e Root) int {\n\treturn e.RequiredRelated.Int\n}\n\n",
        tail: "func last(e Root) any {\n\treturn e.Items\n}\n",
    },
    Case {
        path: "t.rs",
        head: "use crate::Root;\n\n",
        method: "fn related(e: Root) -> Part {\n    e.required_related\n}\n\n",
        renamed: "fn associate(e: Root) -> Part {\n    e.required_associate\n}\n\n",
        added: "fn related_int(e: Root) -> i32 {\n    e.required_related.int\n}\n\n",
        tail: "fn last(e: Root) -> i32 {\n    e.items\n}\n",
    },
];

impl Case {
    fn base(&self) -> String {
        [self.head, self.method, self.tail].concat()
    }

    fn renamer(&self) -> String {
        [self.head, self.renamed, &self.renamed_tail()].concat()
    }

    /// Ours also renames the method behind the new one, so git conflicts.
    fn renamed_tail(&self) -> String {
        self.tail.replacen("ast(", "atest(", 1)
    }

    fn user(&self) -> String {
        [self.head, self.method, self.added, self.tail].concat()
    }
}

fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    let mut opts = MergeOptions::default();
    opts.line.style = ConflictStyle::Diff3;
    merge_files(Path::new(path), base, ours, theirs, &opts).expect("merge never errors")
}

fn git_conflicts(base: &str, ours: &str, theirs: &str) -> bool {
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

#[test]
fn a_new_use_of_a_renamed_member_is_a_conflict() {
    for case in &CASES {
        for crlf in [false, true] {
            let text = |s: String| if crlf { s.replace('\n', "\r\n") } else { s };
            let [base, a, b] = [case.base(), case.renamer(), case.user()].map(text);
            for (ours, theirs) in [(&a, &b), (&b, &a)] {
                let path = case.path;
                assert!(git_conflicts(&base, ours, theirs), "{path}");
                let MergeOutcome::Conflict { merged, conflicts } = merge(path, &base, ours, theirs)
                else {
                    panic!("{path}: a clean merge");
                };
                assert_eq!(conflicts, 1, "{path}:\n{merged}");
                let (out, inside) = split(&merged);
                let added = text(case.added.to_owned());
                assert!(inside.contains(added.trim_end()), "{path}:\n{merged}");
                // The rest is merged: the rename stands, and is not in doubt.
                assert_eq!(out, a, "{path}");
            }
        }
    }
}

/// Merges that stay clean, though git conflicts in each.
#[test]
fn other_uses_stay_clean() {
    let c = &CSHARP;
    let new_name = c.added.replace("RequiredRelated", "RequiredAssociate");
    let kept = "    public Task Kept()\n        => Check(x => x.RequiredRelated);\n\n";
    let with = |parts: &[&str]| parts.concat();
    let cases = [
        (
            "the new code has the new name",
            c.base(),
            c.renamer(),
            with(&[c.head, c.method, &new_name, c.tail]),
        ),
        (
            "the side still uses the old name elsewhere",
            with(&[c.head, kept, c.method, c.tail]),
            with(&[c.head, kept, c.renamed, &c.renamed_tail()]),
            with(&[c.head, kept, c.method, c.added, c.tail]),
        ),
        (
            "the side changed to a member that base knows",
            c.base(),
            with(&[
                c.head,
                &c.renamed.replace("RequiredAssociate", "Items"),
                &c.renamed_tail(),
            ]),
            c.user(),
        ),
    ];
    for (what, base, a, b) in &cases {
        for (ours, theirs) in [(a, b), (b, a)] {
            assert!(git_conflicts(base, ours, theirs), "{what}");
            let got = merge(c.path, base, ours, theirs);
            assert!(matches!(got, MergeOutcome::Clean(_)), "{what}: {got:?}");
        }
    }
}

/// `yonk check` follows an import to the module that no longer has the name,
/// so the merge of this file stays clean.
#[test]
fn a_name_of_a_module_is_left_to_the_check() {
    let cases = [
        ("t.ts", "import * as e from './e';\n", "  "),
        ("t.js", "const e = require('./e');\n", "  "),
        ("t.py", "import lib.e\n", "    "),
        ("t.py", "import lib as e\n", "    "),
        ("t.go", "package t\n\nimport \"lib/e\"\n", "\t"),
        ("t.go", "package t\n\nimport e \"lib\"\n", "\t"),
    ];
    for (path, head, indent) in cases {
        let def = |name: &str, used: &str| match path {
            "t.py" if head.contains("lib.e") => format!("def {name}():\n{indent}lib.e.{used}()\n"),
            "t.py" => format!("def {name}():\n{indent}e.{used}()\n"),
            "t.go" => format!("func {name}() {{\n{indent}e.{used}()\n}}\n"),
            _ => format!("function {name}() {{\n{indent}e.{used}();\n}}\n"),
        };
        for module in [true, false] {
            // Without the import `e` is a value from who knows where.
            if !module && head.contains("lib.e") {
                continue;
            }
            let head = match (module, path) {
                (true, _) => head,
                (false, "t.go") => "package t\n\nvar e = f()\n",
                (false, "t.py") => "e = f()\n",
                (false, _) => "const e = f();\n",
            };
            let file = |defs: &[String]| format!("{head}\n{}", defs.concat());
            let base = file(&[def("a", "Old"), def("b", "Other")]);
            let ours = file(&[def("a", "New"), def("z", "Other")]);
            let theirs = file(&[def("a", "Old"), def("c", "Old"), def("b", "Other")]);
            assert!(git_conflicts(&base, &ours, &theirs), "{path}");
            let got = merge(path, &base, &ours, &theirs);
            let clean = matches!(got, MergeOutcome::Clean(_));
            assert_eq!(clean, module, "{path}: {head}{got:?}");
        }
    }
}

/// Where git is clean too, the old name may still work (`getRequest` next to
/// `getRequest2`): Yonk asks no more than git.
#[test]
fn no_conflict_where_git_has_none() {
    let c = &CSHARP;
    let far = "    public Task Far()\n        => AssertQuery(ss => ss.Select(e => e.Others));\n\n";
    let base = [c.head, c.method, far, far, c.tail].concat();
    let base = base.replacen("Far", "Near", 1);
    let ours = base.replace(c.method, c.renamed);
    let theirs = base.replace(c.tail, &[c.added, c.tail].concat());
    assert!(!git_conflicts(&base, &ours, &theirs));
    let got = merge(c.path, &base, &ours, &theirs);
    assert!(matches!(got, MergeOutcome::Clean(_)), "{got:?}");
}

/// An edit of a line, not a new one: the block has all three versions of it.
#[test]
fn a_changed_line_that_uses_the_old_name() {
    let base = "const a = (e: R) => e.old;\nconst b = (e: R) => e.items;\n";
    let ours =
        "const z = 1;\nconst y = 2;\nconst a = (e: R) => e.fresh;\nconst b = (e: R) => e.items;\n";
    let theirs = "const a = (e: R) => e.old;\nconst b = (e: R) => e.old.items;\n";
    assert!(git_conflicts(base, ours, theirs));
    let MergeOutcome::Conflict { merged, .. } = merge("t.ts", base, ours, theirs) else {
        panic!("a clean merge");
    };
    let want = "const z = 1;\nconst y = 2;\nconst a = (e: R) => e.fresh;\n<<<<<<< ours\nconst b = (e: R) => e.items;\n||||||| base\nconst b = (e: R) => e.items;\n=======\nconst b = (e: R) => e.old.items;\n>>>>>>> theirs\n";
    assert_eq!(merged, want);
}
