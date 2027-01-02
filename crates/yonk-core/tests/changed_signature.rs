//! One side changes a method's signature and the calls in the file, and the
//! other side adds a call the old way, so near that git conflicts. The entity
//! merge must not be clean: the result doesn't compile.

use std::path::Path;
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

/// A file with a caller `first`, and behind it the callers a side adds and
/// the method. In `caller`, NAME is the caller's name and CALL what it does.
struct Code {
    path: &'static str,
    head: &'static str,
    caller: &'static str,
    tail: &'static str,
}

const JAVA: Code = Code {
    path: "T.java",
    head: "class T {\n",
    caller: "    void NAME() {\n        CALL;\n    }\n\n",
    tail: "        return null;\n    }\n}\n",
};
const CSHARP: Code = Code {
    path: "T.cs",
    head: "class T\n{\n",
    caller: "    void NAME()\n    {\n        CALL;\n    }\n\n",
    tail: "    {\n        return null;\n    }\n}\n",
};
const TS: Code = Code {
    path: "t.ts",
    head: "class T {\n",
    caller: "  NAME() {\n    CALL;\n  }\n\n",
    tail: "    return null;\n  }\n}\n",
};
const JS: Code = Code { path: "t.js", ..TS };
const PYTHON: Code = Code {
    path: "t.py",
    head: "class T:\n",
    caller: "    def NAME(self):\n        CALL\n\n",
    tail: "        return None\n",
};
const GO: Code = Code {
    path: "t.go",
    head: "package t\n\n",
    caller: "func NAME() {\n\tCALL\n}\n\n",
    tail: "\treturn nil\n}\n",
};
const RUST: Code = Code {
    path: "t.rs",
    head: "use crate::A;\n\n",
    caller: "fn NAME() {\n    CALL;\n}\n\n",
    tail: "    None\n}\n",
};

/// The method in base and as the changer has it, the call in `first` in both,
/// the one the changer adds, and the one the other side adds.
type Change = ([&'static str; 2], [&'static str; 2], &'static str, &'static str);

impl Code {
    fn caller(&self, name: &str, call: &str) -> String {
        self.caller.replace("NAME", name).replace("CALL", call)
    }

    /// Base, the changer and the other side.
    fn versions(&self, (method, first, second, third): &Change) -> [String; 3] {
        let file = |method: &str, callers: &[(&str, &str)]| {
            let callers: String = callers.iter().map(|(n, c)| self.caller(n, c)).collect();
            [self.head, &callers, method, "\n", self.tail].concat()
        };
        [
            file(method[0], &[("first", first[0])]),
            file(method[1], &[("first", first[1]), ("second", second)]),
            file(method[0], &[("first", first[0]), ("third", third)]),
        ]
    }
}

fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    let opts = MergeOptions::default();
    merge_files(Path::new(path), base, ours, theirs, &opts).expect("merge never errors")
}

/// The merge of `change`, the same with the sides swapped and with CRLF, or
/// `None` when it is clean. Git conflicts in each.
fn conflict(code: &Code, change: &Change) -> Option<String> {
    let mut found: Vec<Option<String>> = Vec::new();
    for crlf in [false, true] {
        let [base, a, b] = code
            .versions(change)
            .map(|s| if crlf { s.replace('\n', "\r\n") } else { s });
        for (ours, theirs) in [(&a, &b), (&b, &a)] {
            let git = merge_lines(&base, ours, theirs, &Labels::default());
            assert!(!git.is_clean(), "{}: {change:?}", code.path);
            found.push(match merge(code.path, &base, ours, theirs) {
                MergeOutcome::Clean(_) => None,
                MergeOutcome::Conflict { merged, conflicts } => {
                    assert_eq!(conflicts, 1, "{merged}");
                    Some(merged)
                }
            });
        }
    }
    let clean = found.iter().filter(|f| f.is_none()).count();
    assert!(clean == 0 || clean == 4, "{}: {change:?}", code.path);
    found.swap_remove(0)
}

#[test]
fn a_new_call_the_old_way_is_a_conflict() {
    let cases: [(&Code, Change); 17] = [
        (
            &JAVA,
            (
                ["    Object make(int n) {", "    Object make(int n, String s) {"],
                ["make(1)", "make(1, \"a\")"],
                "make(2, \"b\")",
                "make(3)",
            ),
        ),
        (
            &CSHARP,
            (
                ["    object Make(int n)", "    object Make(int n, string s)"],
                ["Make(1)", "Make(1, \"a\")"],
                "Make(2, \"b\")",
                "this.Make(n: 3)",
            ),
        ),
        (
            &TS,
            (
                ["  make(n: number) {", "  make(n: number, s: string) {"],
                ["this.make(1)", "this.make(1, 'a')"],
                "this.make(2, 'b')",
                "this.make(3)",
            ),
        ),
        (
            &JS,
            (
                ["  make(n) {", "  make(n, s) {"],
                ["this.make(1)", "this.make(1, 'a')"],
                "this.make(2, 'b')",
                "this.make(3)",
            ),
        ),
        (
            &PYTHON,
            (
                ["    def make(self, n):", "    def make(self, n, s):"],
                ["self.make(1)", "self.make(1, 'a')"],
                "self.make(2, s='b')",
                "self.make(n=3)",
            ),
        ),
        (
            &GO,
            (
                ["func build(n int) any {", "func build(n int, s string) any {"],
                ["build(1)", "build(1, \"a\")"],
                "build(2, \"b\")",
                "build(3)",
            ),
        ),
        (
            &RUST,
            (
                ["fn make(n: i32) -> A {", "fn make(n: i32, s: &str) -> A {"],
                ["make(1)", "make(1, \"a\")"],
                "make(2, \"b\")",
                "make(3)",
            ),
        ),
        // A parameter less.
        (
            &JAVA,
            (
                ["    Object make(int n, int m) {", "    Object make(int n) {"],
                ["make(1, 1)", "make(1)"],
                "make(2)",
                "make(3, 3)",
            ),
        ),
        // Base has no call, and the new one can only be of this method.
        (
            &JAVA,
            (
                ["    Object make(int n) {", "    Object make(int n, String s) {"],
                ["other()", "other()"],
                "make(2, \"b\")",
                "make(3)",
            ),
        ),
        // On another value, as in base.
        (
            &JAVA,
            (
                ["    Object make(int n) {", "    Object make(int n, String s) {"],
                ["new T().make(1)", "new T().make(1, \"a\")"],
                "new T().make(2, \"b\")",
                "t.make(3)",
            ),
        ),
        (
            &CSHARP,
            (
                ["    object Make(int n)", "    object Make(int n, string s)"],
                ["t?.Make(1)", "t?.Make(1, \"a\")"],
                "t.Make(2, \"b\")",
                "t.Make(3)",
            ),
        ),
        // A constructor.
        (
            &JAVA,
            (
                ["    T(int n) {", "    T(int n, String s) {"],
                ["new T(1)", "new T(1, \"a\")"],
                "new T(2, \"b\")",
                "new T(3)",
            ),
        ),
        (
            &TS,
            (
                ["  constructor(n: number) {", "  constructor(n: number, s: string) {"],
                ["new T(1)", "new T(1, 'a')"],
                "new T(2, 'b')",
                "new T(3)",
            ),
        ),
        // The method is generic now, and the changer names the type each time.
        (
            &CSHARP,
            (
                ["    object Make(int n = 0)", "    T Make<T>(int n = 0)"],
                ["Make()", "Make<A>()"],
                "Make<B>()",
                "Make(n: 3)",
            ),
        ),
        // No longer generic.
        (
            &CSHARP,
            (
                ["    T Make<T>(int n)", "    object Make(int n)"],
                ["Make<A>(1)", "Make(1)"],
                "Make(2)",
                "Make<B>(3)",
            ),
        ),
        // The same number of parameters, of other types.
        (
            &JAVA,
            (
                ["    Object make(int n) {", "    Object make(String s) {"],
                ["make(1)", "make(\"a\")"],
                "make(\"b\")",
                "make(3)",
            ),
        ),
        (
            &GO,
            (
                ["func build(n int) any {", "func build(s string) any {"],
                ["build(1)", "build(\"a\")"],
                "build(\"b\")",
                "build(3)",
            ),
        ),
    ];
    for (code, change) in &cases {
        let Some(merged) = conflict(code, change) else {
            panic!("{}: a clean merge: {change:?}", code.path);
        };
        // The call is in the conflict, and everything of the changer outside.
        let (mut outside, mut inside, mut open) = (String::new(), String::new(), false);
        for line in merged.split_inclusive('\n') {
            open |= line.starts_with("<<<<<<<");
            if open { &mut inside } else { &mut outside }.push_str(line);
            open &= !line.starts_with(">>>>>>>");
        }
        assert!(inside.contains(change.3), "{merged}");
        assert_eq!(outside, code.versions(change)[1], "{merged}");
    }
}

/// Merges that stay clean, though git conflicts in each.
#[test]
fn a_call_that_may_be_right_stays_clean() {
    let cases: [(&str, &Code, Change); 11] = [
        (
            "the new way",
            &JAVA,
            (
                ["    Object make(int n) {", "    Object make(int n, String s) {"],
                ["make(1)", "make(1, \"a\")"],
                "make(2, \"b\")",
                "make(3, \"c\")",
            ),
        ),
        (
            "an optional parameter more",
            &CSHARP,
            (
                ["    object Make(int n)", "    object Make(int n, string s = null)"],
                ["Make(1)", "Make(1, \"a\")"],
                "Make(2, \"b\")",
                "Make(3)",
            ),
        ),
        (
            "an optional parameter more",
            &PYTHON,
            (
                ["    def make(self, n):", "    def make(self, n, s=None):"],
                ["self.make(1)", "self.make(1, 'a')"],
                "self.make(2, 'b')",
                "self.make(3)",
            ),
        ),
        (
            "varargs",
            &JAVA,
            (
                ["    Object make(int n) {", "    Object make(int n, String... s) {"],
                ["make(1)", "make(1, \"a\")"],
                "make(2, \"b\")",
                "make(3)",
            ),
        ),
        (
            "an overload takes it",
            &JAVA,
            (
                [
                    "    Object make(int n) {\n        return make(n, 0);\n    }\n\n    Object make(int n, int m) {",
                    "    Object make(int n) {\n        return make(n, null);\n    }\n\n    Object make(int n, String s) {",
                ],
                ["other()", "other()"],
                "make(2, \"b\")",
                "make(3)",
            ),
        ),
        (
            "another value, and no call like it in base",
            &JAVA,
            (
                ["    Object make(int n) {", "    Object make(int n, String s) {"],
                ["other()", "other()"],
                "make(2, \"b\")",
                "list.make(3)",
            ),
        ),
        (
            "the changer has such calls of something else",
            &JAVA,
            (
                ["    Object make(int n) {", "    Object make(int n, String s) {"],
                ["make(1)", "make(1, list.make(0))"],
                "make(2, \"b\")",
                "list.make(3)",
            ),
        ),
        (
            "JavaScript with no call in base",
            &JS,
            (
                ["  make(n) {", "  make(n, s) {"],
                ["this.other()", "this.other()"],
                "this.make(2, 'b')",
                "this.make(3)",
            ),
        ),
        (
            "a spread argument",
            &TS,
            (
                ["  make(n: number) {", "  make(n: number, s: string) {"],
                ["this.make(1)", "this.make(1, 'a')"],
                "this.make(2, 'b')",
                "this.make(...args)",
            ),
        ),
        (
            "other types, and a call in base that fits both",
            &JAVA,
            (
                ["    Object make(List<A> a) {", "    Object make(Iterable<A> a) {"],
                ["make(all)", "make(all)"],
                "make(some)",
                "make(none)",
            ),
        ),
        (
            "a method of the class above",
            &JAVA,
            (
                ["    Object make(int n) {", "    Object make(int n, String s) {"],
                ["make(1)", "make(1, \"a\")"],
                "make(2, \"b\")",
                "super.make(3)",
            ),
        ),
    ];
    for (what, code, change) in &cases {
        if let Some(merged) = conflict(code, change) {
            panic!("{}: {what}:\n{merged}", code.path);
        }
    }
}

/// Where git is clean too, Yonk asks no more than git: `yonk check` does.
#[test]
fn no_conflict_where_git_has_none() {
    let change: Change = (
        ["    Object make(int n) {", "    Object make(int n, String s) {"],
        ["make(1)", "make(1, \"a\")"],
        "make(2, \"b\")",
        "make(3)",
    );
    let [base, ours, _] = JAVA.versions(&change);
    let theirs = base.replace("return null;\n    }\n", "return null;\n    }\n\n    void third() {\n        make(3);\n    }\n");
    assert!(merge_lines(&base, &ours, &theirs, &Labels::default()).is_clean());
    let got = merge(JAVA.path, &base, &ours, &theirs);
    assert!(matches!(got, MergeOutcome::Clean(_)), "{got:?}");
}
