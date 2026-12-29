//! A keyword parameter of a Python method that one side renames or removes
//! while the other side adds a call that passes it, directly on a new
//! instance: `K().f(w=2)` (bead yonk-1lp83.271). Git merges these clean.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::{parse::parse_entities, Language};

/// A file's path and its text in base, on the side that changes the
/// parameters, and on the side that adds the call.
type File = (&'static str, [String; 3]);

const CLASS: &str = "class K:\n    def f(self, w=1):\n        return w\n";
const NO_USE: &str = "def z():\n    return 0\n";
const USE: &str = "from a import K\n\n\ndef z():\n    return K().f(w=2)\n";

fn file(path: &'static str, base: &str, changed: &str, used: &str) -> File {
    (path, [base, changed, used].map(str::to_string))
}

/// Every finding on the line merge of `files`, which must be clean, in both
/// side orders, with the side that changed the parameters.
fn findings(name: &str, files: &[File]) -> [(MergeSide, Vec<Finding>); 2] {
    [MergeSide::Ours, MergeSide::Theirs].map(|side| {
        let texts: Vec<_> = files
            .iter()
            .map(|(path, [base, changed, used])| {
                let (ours, theirs) = match side {
                    MergeSide::Ours => (changed, used),
                    MergeSide::Theirs => (used, changed),
                };
                let merge = merge_lines(base, ours, theirs, &Labels::default());
                assert!(merge.is_clean(), "{name}: {path} conflicts");
                for text in [base, ours, theirs, &merge.text] {
                    let parsed = parse_entities(Language::Python, text);
                    assert!(parsed.is_ok(), "{name}: {parsed:?}\n{text}");
                }
                (*path, base, ours, theirs, merge.text)
            })
            .collect();
        let versions: Vec<_> = texts
            .iter()
            .map(|(path, base, ours, theirs, merged)| FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            })
            .collect();
        (side, check_merge(&versions))
    })
}

/// Exactly one finding, in `path`, for `calls` ("1 call", "2 calls").
fn assert_finds(name: &str, files: &[File], path: &str, calls: &str) {
    for (side, found) in findings(name, files) {
        let (x, y) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let them = if calls == "1 call" { "it" } else { "them" };
        let want = Finding {
            path: Some(path.to_string()),
            // Any kind but `BothEdited` makes `yonk check` exit 2.
            kind: FindingKind::ArityMismatch,
            symbol: "f".to_string(),
            side: Some(side),
            message: format!(
                "{x} changed the parameters of `K.f`, but {y} added {calls} with keyword \
                 arguments it no longer accepts (`w`), and the merge kept {them}"
            ),
        };
        assert_eq!(found, [want], "{name}, changed by {side:?}");
    }
}

fn assert_silent(name: &str, files: &[File]) {
    for (side, found) in findings(name, files) {
        // Both sides editing one definition is a review note, not a break.
        let breaks: Vec<_> = found
            .iter()
            .filter(|f| f.kind != FindingKind::BothEdited)
            .collect();
        assert!(breaks.is_empty(), "{name}, changed by {side:?}: {found:?}");
    }
}

/// `text` with the parameter `w` of its last `f` called `width`.
fn renamed(text: &str) -> String {
    let at = text.rfind("def f(").expect("a method `f`");
    let (before, method) = text.split_at(at);
    let new = method
        .replacen("w=1", "width=1", 1)
        .replacen("return w\n", "return width\n", 1);
    assert_ne!(method, new);
    format!("{before}{new}")
}

/// One side renames the parameter in `class`; the other writes `user`.
fn with_user(class: &str, user: &str) -> Vec<File> {
    vec![
        file("a.py", class, &renamed(class), class),
        file("b.py", NO_USE, NO_USE, user),
    ]
}

/// The user file with `call` as what it returns.
fn returning(call: &str) -> String {
    USE.replace("K().f(w=2)", call)
}

#[test]
fn a_call_on_a_new_instance_is_reported() {
    let removed = "class K:\n    def f(self):\n        return 1\n";
    let init = "class K:\n    def __init__(self, n):\n        self.n = n\n\n    def f(self, w=1):\n        return w\n";
    let based = "class B:\n    pass\n\n\nclass K(B):\n    def f(self, w=1):\n        return w\n";
    let cases = [
        ("py-kwarg-newrecv", with_user(CLASS, USE)),
        (
            "constructor argument",
            with_user(init, &returning("K(1).f(w=2)")),
        ),
        (
            "module level",
            with_user(CLASS, "from a import K\n\nX = K().f(w=2)\n"),
        ),
        ("lambda", with_user(CLASS, &returning("lambda: K().f(w=2)"))),
        (
            "removed",
            vec![
                file("a.py", CLASS, removed, CLASS),
                file("b.py", NO_USE, NO_USE, USE),
            ],
        ),
        ("base in the same file", with_user(based, USE)),
    ];
    for (name, files) in cases {
        assert_finds(name, &files, "b.py", "1 call");
    }
    assert_finds(
        "two calls",
        &with_user(CLASS, &returning("K().f(w=2) + K().f(w=3)")),
        "b.py",
        "2 calls",
    );
}

#[test]
fn a_call_in_the_file_of_the_class_is_reported() {
    let base = format!("{CLASS}\n\ndef y():\n    return 1\n\n\n{NO_USE}");
    let used = base.replace("return 0", "return K().f(w=2)");
    let files = [file("a.py", &base, &renamed(&base), &used)];
    assert_finds("same file", &files, "a.py", "1 call");
}

/// With a call on a parameter in the same file: still one finding.
#[test]
fn calls_on_a_parameter_and_a_new_instance_are_counted_together() {
    let user = format!("{USE}\n\ndef y(k: K):\n    return k.f(w=3)\n");
    assert_finds("both", &with_user(CLASS, &user), "b.py", "2 calls");
}

#[test]
fn a_class_that_may_run_something_else_is_silent() {
    let new = "    def __new__(cls):\n        return object.__new__(cls)\n\n";
    let imported = format!("from c import B\n\n\n{}", CLASS.replace("K:", "K(B):"));
    let method = "    def f(self";
    let cases = [
        ("imported base", imported.clone()),
        (
            "metaclass",
            format!(
                "class M(type):\n    pass\n\n\n{}",
                CLASS.replace("K:", "K(metaclass=M):")
            ),
        ),
        (
            "decorator",
            format!("def deco(c):\n    return c\n\n\n@deco\n{CLASS}"),
        ),
        (
            "dataclass",
            format!("from dataclasses import dataclass\n\n\n@dataclass\n{CLASS}"),
        ),
        ("__new__", CLASS.replace(method, &format!("{new}{method}"))),
        (
            "__new__ in a base",
            format!(
                "class B:\n{}\n\n{}",
                new.trim_end_matches('\n').to_string() + "\n",
                CLASS.replace("K:", "K(B):")
            ),
        ),
    ];
    for (name, class) in cases {
        assert_silent(name, &with_user(&class, USE));
    }
    let mut files = with_user(&imported, USE);
    let other = "class B:\n    pass\n";
    files.push(file("c.py", other, other, other));
    assert_silent("imported base in the merge", &files);
}

#[test]
fn a_method_that_may_take_the_keyword_is_silent() {
    let cases = [
        ("**kwargs", CLASS.replace("w=1", "w=1, **kwargs")),
        (
            "unknown decorator",
            format!(
                "from c import deco\n\n\n{}",
                CLASS.replace("    def f", "    @deco\n    def f")
            ),
        ),
        (
            "staticmethod",
            CLASS.replace("    def f(self, ", "    @staticmethod\n    def f("),
        ),
        (
            "defined twice",
            CLASS.replace(
                "    def f",
                "    def f(self):\n        return 0\n\n    def f",
            ),
        ),
        (
            "set in the constructor",
            CLASS.replace(
                "    def f",
                "    def __init__(self):\n        self.f = print\n\n    def f",
            ),
        ),
    ];
    for (name, class) in cases {
        assert_silent(name, &with_user(&class, USE));
    }
    let mut files = with_user(CLASS, USE);
    let patch = "from a import K\n\n\ndef g(self, w):\n    return w\n\n\nK.f = g\n";
    files.push(file("c.py", patch, patch, patch));
    assert_silent("replaced in a third file", &files);
    // What a subclass in the merge overrides is not followed.
    let mut files = with_user(CLASS, USE);
    let sub = "from a import K\n\n\nclass L(K):\n    def f(self, w=1):\n        return 0\n";
    files.push(file("c.py", sub, sub, sub));
    assert_silent("overridden", &files);
}

#[test]
fn a_class_name_bound_twice_is_silent() {
    let twice = format!("class K:\n    pass\n\n\n{CLASS}");
    let wrapped = format!("{CLASS}\n\ndef wrap(c):\n    return c\n\n\nK = wrap(K)\n");
    for (name, class) in [("two classes", twice), ("wrapped", wrapped)] {
        assert_silent(name, &with_user(&class, USE));
    }
    let import = "from a import K\n";
    let cases = [
        ("assigned", USE.replace(import, "from a import K\nK = print\n")),
        (
            "imported twice",
            USE.replace(import, "from a import K\nfrom c import K\n"),
        ),
        ("parameter", USE.replace("z()", "z(K)")),
        ("star import", USE.replace(import, "from a import *\n")),
        (
            "also a star import",
            USE.replace(import, "from a import K\nfrom c import *\n"),
        ),
        (
            "another class",
            USE.replace(import, "from a import J as K\n"),
        ),
    ];
    for (name, user) in cases {
        assert_ne!(user, USE, "{name}");
        assert_silent(name, &with_user(CLASS, &user));
    }
}

#[test]
fn an_unclear_call_is_silent() {
    let calls = [
        "K().f(*xs, w=2)",
        "K().f(w=2, **kw)",
        "K().g().f(w=2)",
        "h(K()).f(w=2)",
        "K().f(2)",
        "K().f",
        "K().g(w=2)",
        // Documented misses.
        "(K()).f(w=2)",
    ];
    for call in calls {
        assert_silent(call, &with_user(CLASS, &returning(call)));
    }
    let import = "import a\n\n\ndef z():\n    return a.K().f(w=2)\n";
    assert_silent("through the module", &with_user(CLASS, import));
    let blocks = [
        "    try:\n        return K().f(w=2)\n    except Exception:\n        return 0\n",
        "    with open(\"x\"):\n        return K().f(w=2)\n",
    ];
    for block in blocks {
        let user = USE.replace("    return K().f(w=2)\n", block);
        assert_silent(block, &with_user(CLASS, &user));
    }
}

#[test]
fn a_call_the_merge_did_not_break_is_silent() {
    let new = renamed(CLASS);
    let local = USE.replace("return K().f(w=2)", "k = K()\n    return k.f(w=2)");
    let both = CLASS.replace("w=1", "width=1, w=1");
    let without = both.replace(", w=1", "");
    let cases = [
        (
            "one side only",
            vec![
                file("a.py", CLASS, &new, CLASS),
                file("b.py", NO_USE, USE, NO_USE),
            ],
        ),
        (
            "both sides rename",
            vec![
                file("a.py", CLASS, &new, &new),
                file("b.py", NO_USE, NO_USE, USE),
            ],
        ),
        (
            "call in base",
            vec![
                file("a.py", CLASS, &new, CLASS),
                file("b.py", USE, USE, USE),
            ],
        ),
        (
            "the new name was accepted before",
            vec![
                file("a.py", &both, &without, &both),
                file("b.py", NO_USE, NO_USE, &returning("K().f(width=2)")),
            ],
        ),
        (
            "rewritten from a local",
            vec![
                file("a.py", CLASS, &new, CLASS),
                file("b.py", &local, &local, USE),
            ],
        ),
        (
            "moved to another file",
            vec![
                file("a.py", CLASS, &new, CLASS),
                file("b.py", USE, USE, NO_USE),
                file("c.py", "", "", USE),
            ],
        ),
    ];
    for (name, files) in cases {
        assert_silent(name, &files);
    }
}
