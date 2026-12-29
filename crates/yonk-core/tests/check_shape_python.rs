//! A Python call of a method that the other side moved out of its class to a
//! function of the module (beads yonk-9jlzs and yonk-1lp83.70). Git merges these
//! clean.
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::Language;

/// One file: its path, and its text in base, on the side that moves the
/// method, and on the side that adds the call.
type File<'a> = (&'a str, &'a str, &'a str, &'a str);

const K: &str = "class K:\n    def run(self, n):\n        return n\n";
const MOVED: &str = "def run(n):\n    return n\n\n\nclass K:\n    pass\n";
const CALL: &str = "from a import K\n\nX = K().run(1)\n";
const VARIABLE: &str = "from a import K\n\n\ndef g():\n    k = K()\n    return k.run(1)\n";
const HOME: File = ("a.py", K, MOVED, K);

/// A file that only the calling side has.
fn new<'a>(path: &'a str, text: &'a str) -> File<'a> {
    (path, "", "", text)
}

/// A file neither side changes.
fn same<'a>(path: &'a str, text: &'a str) -> File<'a> {
    (path, text, text, text)
}

/// The findings on the merge in both side orders, each with the moving side.
/// `BothEdited` is a review note about the same edits, so it is left out.
fn findings(name: &str, files: &[File]) -> Vec<(MergeSide, Vec<Finding>)> {
    [MergeSide::Ours, MergeSide::Theirs]
        .into_iter()
        .map(|mover| {
            let sides: Vec<_> = files
                .iter()
                .map(|&(path, base, moved, called)| {
                    let (ours, theirs) = match mover {
                        MergeSide::Ours => (moved, called),
                        MergeSide::Theirs => (called, moved),
                    };
                    let merged = merge_lines(base, ours, theirs, &Labels::default());
                    assert!(merged.is_clean(), "{name}: {path}\n{}", merged.text);
                    (path, [base, ours, theirs], merged.text)
                })
                .collect();
            let versions: Vec<FileVersions> = sides
                .iter()
                .map(|(path, [base, ours, theirs], merged)| FileVersions {
                    path,
                    base,
                    ours,
                    theirs,
                    merged,
                })
                .collect();
            let mut found = check_merge(&versions);
            found.retain(|f| f.kind != FindingKind::BothEdited);
            (mover, found)
        })
        .collect()
}

/// The message when the other side added what `added` says, quotes included.
fn message(mover: MergeSide, added: &str) -> String {
    let (x, y) = match mover {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    format!("{x} moved `run` out of class `K` to a module function, but {y} added {added}.")
}

/// One finding, in the file `path`, that quotes `call`.
fn assert_finds(name: &str, files: &[File], path: &str, call: &str) {
    assert_finds_added(name, files, path, &format!("`{call}`"));
}

/// One finding, in the file `path`, that says only `assignment` is new.
fn assert_finds_set(name: &str, files: &[File], path: &str, assignment: &str, call: &str) {
    assert_finds_added(name, files, path, &format!("`{assignment}` before `{call}`"));
}

fn assert_finds_added(name: &str, files: &[File], path: &str, added: &str) {
    for (mover, found) in findings(name, files) {
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: "run".to_string(),
            side: Some(mover),
            message: message(mover, added),
        };
        assert_eq!(found, [want], "{name}, moved by {mover:?}");
    }
}

fn assert_silent(name: &str, files: &[File]) {
    for (mover, found) in findings(name, files) {
        assert_eq!(found, [], "{name}, moved by {mover:?}");
    }
}

/// `HOME` with `head` before the class and `body` in it, in every version, with
/// each form of the call.
fn assert_home_silent(name: &str, head: &str, class: &str, body: &str, tail: &str) {
    let base = format!(
        "{head}{class}\n    def run(self, n):\n        return n\n\n    x = 1\n{body}{tail}"
    );
    let moved = format!("{head}def run(n):\n    return n\n\n\n{class}\n    x = 1\n{body}{tail}");
    let home = ("a.py", base.as_str(), moved.as_str(), base.as_str());
    for call in [CALL, VARIABLE] {
        assert_silent(name, &[home, new("b.py", call)]);
    }
}

#[test]
fn reports_the_beads_case() {
    assert_finds("bead", &[HOME, new("b.py", CALL)], "b.py", "K().run(1)");
}

#[test]
fn reports_other_forms_of_the_call() {
    let on_class = "from a import K\n\nX = K.run(K(), 1)\n";
    assert_finds(
        "on the class",
        &[HOME, new("b.py", on_class)],
        "b.py",
        "K.run(K(), 1)",
    );

    let before = "from a import K\n\n\ndef f(k: K) -> K:\n    return k\n";
    let after = format!("{before}\n\ndef g(x):\n    return isinstance(x, K) and K().run(1)\n");
    assert_finds(
        "a file that has the class already",
        &[HOME, ("b.py", before, before, &after)],
        "b.py",
        "K().run(1)",
    );

    let relative = "from .a import K\n\nX = K().run(1)\n";
    assert_finds(
        "relative import",
        &[("p/a.py", K, MOVED, K), new("p/b.py", relative)],
        "p/b.py",
        "K().run(1)",
    );

    let [base, moved] = [K, MOVED].map(|t| t.replace("class K:", "class K(object):"));
    assert_finds(
        "object as the base",
        &[("a.py", &base, &moved, &base), new("b.py", CALL)],
        "b.py",
        "K().run(1)",
    );

    let long = format!(
        "from a import K\n\nX = K().run(\n    \"{}\",\n)\n",
        "é".repeat(80)
    );
    let quoted = format!("K().run( \"{}...", "é".repeat(50));
    assert_finds("long call", &[HOME, new("b.py", &long)], "b.py", &quoted);
}

/// Texts of one file: base, the move, and the call.
fn in_one_file() -> [String; 3] {
    let tail = "\n\ndef pad():\n    one()\n    two()\n";
    [
        format!("{K}{tail}"),
        format!("{MOVED}{tail}"),
        format!("{K}{tail}\n\nX = K().run(1)\n"),
    ]
}

#[test]
fn reports_a_call_in_the_file_of_the_class() {
    let [base, moved, called] = in_one_file();
    let file = ("a.py", base.as_str(), moved.as_str(), called.as_str());
    assert_finds("same file", &[file], "a.py", "K().run(1)");

    // Without a path, as the merge driver checks its result.
    let merged = merge_lines(&base, &moved, &called, &Labels::default()).text;
    let mut found = check(Language::Python, &base, &moved, &called, &merged);
    found.retain(|f| f.kind != FindingKind::BothEdited);
    let messages: Vec<_> = found.iter().map(|f| f.message.as_str()).collect();
    assert_eq!(messages, [message(MergeSide::Ours, "`K().run(1)`")]);
}

#[test]
fn silent_when_the_class_may_still_have_the_method() {
    let class = "class K:";
    let base = "class B:\n    def run(self, n):\n        return n\n\n\n";
    let mixin = "from other import Mixin\n\n\n";
    let getattr = "\n    def __getattr__(self, name):\n        return print\n";
    let init = "\n    def __init__(self):\n        self.run = run\n";
    for (name, head, class, body, tail) in [
        ("a base class", base, "class K(B):", "", ""),
        ("a mixin from elsewhere", mixin, "class K(Mixin):", "", ""),
        ("__getattr__", "", class, getattr, ""),
        ("setattr", "", class, "", "\n\nsetattr(K, \"run\", print)\n"),
        ("assigned", "", class, "", "\n\nK.run = print\n"),
        ("assigned in __init__", "", class, init, ""),
        ("assigned in the body", "", class, "    run = print\n", ""),
        ("a metaclass", "", "class K(metaclass=M):", "", ""),
        ("a decorated class", "", "@wrap\nclass K:", "", ""),
        ("rebound", "", class, "", "\n\nK = wrap(1)\n"),
        ("passed on", "", class, "", "\n\nwrap(K)\n"),
        ("an unknown statement", "", class, "    for y in z: pass\n", ""),
        ("defined twice", "", class, "", "\n\nif x:\n    class K:\n        pass\n"),
    ] {
        assert_home_silent(name, head, class, body, tail);
    }
}

/// The helper itself does not silence the check.
#[test]
fn reports_the_plain_form_of_the_silent_cases() {
    let base = "class K:\n    def run(self, n):\n        return n\n\n    x = 1\n";
    let moved = "def run(n):\n    return n\n\n\nclass K:\n    x = 1\n";
    let files = [("a.py", base, moved, base), new("b.py", CALL)];
    assert_finds("plain", &files, "b.py", "K().run(1)");
    let files = [("a.py", base, moved, base), new("b.py", VARIABLE)];
    assert_finds("plain, variable", &files, "b.py", "k.run(1)");
}

#[test]
fn silent_when_a_third_file_may_set_the_method() {
    for text in [
        "from a import K\n\nsetattr(K, \"run\", print)\n",
        "from a import K\n\nK.run = print\n",
        "from a import K\n\npatch.object(K, \"run\")\n",
    ] {
        assert_silent(text, &[HOME, new("b.py", CALL), same("c.py", text)]);
    }
}

#[test]
fn silent_when_the_call_is_of_something_else_or_unsure() {
    for (name, text) in [
        (
            "another class",
            "from a import K\nfrom c import Other\n\nX = Other().run(K())\n",
        ),
        ("another module", "from c import K\n\nX = K().run(1)\n"),
        (
            "a local class",
            "class K:\n    def run(self, n):\n        return n\n\n\nX = K().run(1)\n",
        ),
        ("a parameter", "from a import K\n\n\ndef f(K):\n    return K().run(1)\n"),
        ("rebound", "from a import K\n\nK = wrap(1)\nX = K().run(1)\n"),
        ("a star import", "from a import K\nfrom c import *\n\nX = K().run(1)\n"),
        (
            "in a try",
            "from a import K\n\ntry:\n    X = K().run(1)\nexcept AttributeError:\n    X = 1\n",
        ),
        (
            "expected to fail",
            "from a import K\n\nwith pytest.raises(AttributeError):\n    K().run(1)\n",
        ),
        ("in a lambda", "from a import K\n\nf = lambda: K().run(1)\n"),
        (
            "a conditional import",
            "if x:\n    from a import K\n\nX = K().run(1)\n",
        ),
        ("only a string", "from a import K\n\nX = \"K().run(1)\"\n"),
    ] {
        assert_silent(name, &[HOME, new("b.py", text)]);
    }
}

#[test]
fn silent_when_two_files_can_be_the_module() {
    let files = [HOME, same("src/a.py", K), new("b.py", CALL)];
    assert_silent("a.py and src/a.py", &files);
}

/// Every finding but `BothEdited` for texts of `a.py`, `b.py` and maybe more,
/// each as base, ours, theirs and merged.
fn check_texts(files: &[(&str, [&str; 4])]) -> Vec<Finding> {
    let versions: Vec<FileVersions> = files
        .iter()
        .map(|&(path, [base, ours, theirs, merged])| FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        })
        .collect();
    let mut found = check_merge(&versions);
    found.retain(|f| f.kind != FindingKind::BothEdited);
    found
}

#[test]
fn silent_when_a_conflicted_file_names_both() {
    let home = ("a.py", [K, MOVED, K, MOVED]);
    let caller = ("b.py", ["", "", CALL, CALL]);
    assert_eq!(check_texts(&[home, caller]).len(), 1);

    let conflict = "<<<<<<< ours\nK.x = run\n=======\nK.y = run\n>>>>>>> theirs\n";
    let conflicted = ("c.py", ["", "K.x = run\n", "K.y = run\n", conflict]);
    assert_eq!(check_texts(&[home, caller, conflicted]), []);
    let unknown = ("c.rb", ["", "K.x = run\n", "K.y = run\n", conflict]);
    assert_eq!(check_texts(&[home, caller, unknown]), []);
}

#[test]
fn silent_when_the_merge_did_not_break_it() {
    let both = [("a.py", K, MOVED, K), ("b.py", "", CALL, "")];
    assert_silent("the move and the call on one side", &both);

    let more = format!("{CALL}Y = K().run(2)\n");
    let had = [HOME, ("b.py", CALL, CALL, more.as_str())];
    assert_silent("a call in base", &had);

    let other = [HOME, ("b.py", "", CALL, CALL)];
    assert_silent("both sides added the call", &other);

    let empty = "class K:\n    pass\n";
    let gone = [("a.py", empty, MOVED, empty), new("b.py", CALL)];
    assert_silent("no method in base", &gone);

    let unchanged = [HOME, same("b.py", CALL)];
    assert_silent("a call nobody added", &unchanged);
}

#[test]
fn silent_when_the_method_is_still_there() {
    let copied = format!("def run(n):\n    return n\n\n\n{K}");
    let files = [("a.py", K, copied.as_str(), K), new("b.py", CALL)];
    assert_silent("a new function beside the method", &files);

    let home = ("a.py", [K, MOVED, K, copied.as_str()]);
    let caller = ("b.py", ["", "", CALL, CALL]);
    assert_eq!(check_texts(&[home, caller]), [], "kept by the merge");
}

/// `b.py` with a function of these `lines`.
fn in_function(lines: &str) -> String {
    let body = lines.replace('\n', "\n    ");
    format!("from a import K\n\n\ndef g(x):\n    {body}\n")
}

#[test]
fn reports_the_beads_case_on_a_variable() {
    let base = "class K:\n    def run(self):\n        return 1\n";
    let moved = "class K:\n    pass\n\n\ndef run(k):\n    return 1\n";
    let before = "u = 0\n";
    let after = "from a import K\n\n\ndef g():\n    k = K()\n    return k.run()\n";
    let files = [("a.py", base, moved, base), ("u.py", before, before, after)];
    assert_finds("py-shape-var", &files, "u.py", "k.run()");
}

#[test]
fn reports_a_call_on_a_local_variable() {
    for (name, lines) in [
        ("annotated", "k: K = K()\nreturn k.run(1)"),
        ("another attribute first", "k = K()\nk.x = 1\nreturn k.run(1)"),
        ("in an if", "k = K()\nif x:\n    k.run(1)"),
        ("in a for", "k = K()\nfor y in x:\n    k.run(1)"),
        ("the name elsewhere", "k = K()\nx.k = f(k=1)\nreturn k.run(1)"),
        ("a method", "class T:\n    def f(self):\n        k = K()\n        k.run(1)"),
    ] {
        let text = in_function(lines);
        assert_finds(name, &[HOME, new("b.py", &text)], "b.py", "k.run(1)");
    }
    let text = VARIABLE.replace("def g", "async def g");
    assert_finds("async", &[HOME, new("b.py", &text)], "b.py", "k.run(1)");
}

#[test]
fn reports_a_call_on_a_variable_in_the_file_of_the_class() {
    let [base, moved, _] = in_one_file();
    let called = format!("{base}\n\ndef g():\n    k = K()\n    return k.run(1)\n");
    let file = ("a.py", base.as_str(), moved.as_str(), called.as_str());
    assert_finds("same file", &[file], "a.py", "k.run(1)");
}

#[test]
fn silent_when_the_variable_may_be_something_else() {
    for (name, lines) in [
        ("assigned twice", "k = K()\nk = K()\nk.run(1)"),
        ("assigned another class", "k = K()\nif x:\n    k = Other()\nk.run(1)"),
        ("one of two", "k = K() if x else Other()\nk.run(1)"),
        ("another class", "y = K()\nk = Other()\nk.run(1)"),
        ("a global", "global k\nk = K()\nk.run(1)"),
        ("a loop variable", "k = K()\nfor k in x:\n    k.run(1)"),
        ("a with target", "with K() as k:\n    k.run(1)"),
        ("a walrus", "if (k := K()):\n    k.run(1)"),
        ("chained", "j = k = K()\nk.run(1)"),
        ("unpacked", "k, j = K(), 1\nk.run(1)"),
        ("augmented", "k = K()\nk += 1\nk.run(1)"),
        ("deleted", "k = K()\ndel k\nk.run(1)"),
        ("assigned after the call", "k.run(1)\nk = K()"),
        ("assigned in a class body", "class T:\n    k = K()\nk.run(1)"),
        ("passed on", "k = K()\nhelper(k)\nk.run(1)"),
        ("aliased", "k = K()\nj = k\nk.run(1)"),
        ("returned", "k = K()\nk.run(1)\nreturn k"),
        ("setattr", "k = K()\nsetattr(k, \"run\", f)\nk.run(1)"),
        ("the method is set", "k = K()\nk.run = f\nk.run(1)"),
        ("hasattr", "k = K()\nif hasattr(k, \"run\"):\n    k.run(1)"),
        ("a nested function", "k = K()\ndef h():\n    return k.run(1)"),
        ("a nested parameter", "k = K()\ndef h(k):\n    return k.run(1)"),
        ("a nested nonlocal", "k = K()\ndef h():\n    nonlocal k\n    k = x\nk.run(1)"),
        ("in a try", "k = K()\ntry:\n    k.run(1)\nexcept AttributeError:\n    pass"),
        ("in a lambda", "k = K()\nreturn lambda: k.run(1)"),
        ("expected to fail", "k = K()\nwith pytest.raises(E):\n    k.run(1)"),
    ] {
        let text = in_function(lines);
        assert_silent(name, &[HOME, new("b.py", &text)]);
    }
    for (name, text) in [
        ("of the module", "from a import K\n\nk = K()\nk.run(1)\n"),
        (
            "of the module, in a function",
            "from a import K\n\nk = K()\n\n\ndef g():\n    return k.run(1)\n",
        ),
        (
            "a parameter",
            "from a import K\n\n\ndef g(k: K):\n    return k.run(1)\n",
        ),
        (
            "a parameter, assigned",
            "from a import K\n\n\ndef g(k=1):\n    k = K()\n    return k.run(1)\n",
        ),
        (
            "in a default",
            "from a import K\n\n\ndef g(x=k.run(1)):\n    k = K()\n",
        ),
    ] {
        assert_silent(name, &[HOME, new("b.py", text)]);
    }
}

#[test]
fn silent_when_the_merge_did_not_break_the_call_on_a_variable() {
    let one_side = [("a.py", K, MOVED, K), ("b.py", "", VARIABLE, "")];
    assert_silent("the move and the call on one side", &one_side);
    assert_silent("a call nobody added", &[HOME, same("b.py", VARIABLE)]);
    let both = [HOME, ("b.py", "", VARIABLE, VARIABLE)];
    assert_silent("both sides added the call", &both);
}

/// `b.py` with a function of the lines `before`, which the calling side
/// changes to `after`.
fn assert_change_silent(name: &str, before: &str, after: &str) {
    let [before, after] = [before, after].map(in_function);
    assert_silent(name, &[HOME, ("b.py", &before, &before, &after)]);
}

#[test]
fn reports_a_call_whose_variable_became_an_instance() {
    let other = VARIABLE.replace("k = K()", "k = Other()");
    let unnamed = other.replace("from a import K", "from c import Other");
    for (name, before) in [
        ("the variable became a K", &other),
        ("base does not name K", &unnamed),
    ] {
        let became = [HOME, ("b.py", before.as_str(), before.as_str(), VARIABLE)];
        assert_finds_set(name, &became, "b.py", "k = K()", "k.run(1)");
    }

    let long = format!("k = K(\n    \"{}\",\n)", "é".repeat(80));
    let quoted = format!("k = K( \"{}...", "é".repeat(52));
    for (name, lines, assignment, quoted) in [
        ("annotated", "k = Other()\nreturn k.run(1)", "k: K = K()", "k: K = K()"),
        (
            "a method",
            "class T:\n    def f(self):\n        k = Other()\n        k.run(1)",
            "k = K()",
            "k = K()",
        ),
        ("in an if", "k = Other()\nif x:\n    k.run(1)", "k = K()", "k = K()"),
        ("long", "k = Other()\nk.run(1)", &long, &quoted),
    ] {
        let before = in_function(lines);
        let after = in_function(&lines.replace("k = Other()", assignment));
        let files = [HOME, ("b.py", before.as_str(), before.as_str(), after.as_str())];
        assert_finds_set(name, &files, "b.py", quoted, "k.run(1)");
    }
}

#[test]
fn reports_a_variable_that_became_an_instance_in_the_file_of_the_class() {
    let g = "\n\ndef g():\n    k = Other()\n    return k.run(1)\n";
    let [base, moved, _] = in_one_file().map(|text| text + g);
    let called = base.replace("k = Other()", "k = K()");
    let file = ("a.py", base.as_str(), moved.as_str(), called.as_str());
    assert_finds_set("same file", &[file], "a.py", "k = K()", "k.run(1)");
}

#[test]
fn a_changed_call_is_reported_as_the_call() {
    let before = in_function("k = Other()\nk.run(1)");
    let after = in_function("k = K()\nk.run(2)");
    let files = [HOME, ("b.py", before.as_str(), before.as_str(), after.as_str())];
    assert_finds("both changed", &files, "b.py", "k.run(2)");
}

#[test]
fn silent_when_the_assignment_is_not_what_was_added() {
    for (name, before, after) in [
        (
            "no longer passed on",
            "k = K()\nhelper(k)\nk.run(1)",
            "k = K()\nk.run(1)",
        ),
        (
            "no longer in a try",
            "k = K()\ntry:\n    k.run(1)\nexcept E:\n    pass",
            "k = K()\nk.run(1)",
        ),
        (
            "no longer one of two",
            "k = K() if x else Other()\nk.run(1)",
            "k = K()\nk.run(1)",
        ),
        ("another argument", "k = K(1)\nk.run(1)", "k = K(2)\nk.run(1)"),
        (
            "passed on",
            "k = Other()\nk.run(1)",
            "k = K()\nhelper(k)\nk.run(1)",
        ),
        ("a third class", "k = Other()\nk.run(1)", "k = Third()\nk.run(1)"),
    ] {
        assert_change_silent(name, before, after);
    }
}

#[test]
fn silent_when_the_function_is_unclear() {
    let before = in_function("k = Other()\nk.run(1)");
    let after = in_function("k = K()\nk.run(1)");

    let twice = "\n\ndef g(y):\n    return y\n";
    let [two_before, two_after] = [&before, &after].map(|text| format!("{text}{twice}"));
    let two = [HOME, ("b.py", two_before.as_str(), two_before.as_str(), two_after.as_str())];
    assert_silent("two functions of the name", &two);

    let renamed = after.replace("def g", "def h");
    let files = [HOME, ("b.py", before.as_str(), before.as_str(), renamed.as_str())];
    assert_silent("renamed", &files);

    let both = [HOME, ("b.py", before.as_str(), after.as_str(), after.as_str())];
    assert_silent("both sides changed the assignment", &both);
}

#[test]
fn an_assignment_in_another_function_is_not_blamed() {
    let before = in_function("k = K()\nhelper(k)\nk.run(1)");
    let after = in_function("k = K()\nk.run(1)");
    let after = format!("{after}\n\ndef h():\n    k = K()\n    k.stop()\n");
    let files = [HOME, ("b.py", before.as_str(), before.as_str(), after.as_str())];
    assert_silent("another function", &files);
}

#[test]
fn an_unclear_variable_does_not_hide_another_call() {
    let text = format!("{CALL}\n\ndef g(k):\n    return k.run(2)\n");
    assert_finds("unclear", &[HOME, new("b.py", &text)], "b.py", "K().run(1)");
}
