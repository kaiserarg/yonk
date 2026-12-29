//! A Python dataclass field that one side makes keyword-only while the other
//! side adds a call that passes it by position (bead yonk-1lp83.113). Git
//! merges these clean.
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

/// Git's line merge of the three texts, which must be clean.
fn git_merge(name: &str, [base, ours, theirs]: [&str; 3]) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("yonk-kw-only-{}-{id}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    for (file, text) in [("base", base), ("ours", ours), ("theirs", theirs)] {
        std::fs::write(dir.join(file), text).unwrap();
    }
    let output = Command::new("git")
        .current_dir(&dir)
        .args(["merge-file", "-p", "ours", "base", "theirs"])
        .output()
        .unwrap();
    std::fs::remove_dir_all(dir).unwrap();
    assert!(output.status.success(), "{name}: git conflicts: {output:?}");
    String::from_utf8(output.stdout).unwrap()
}

/// A file as [base, the side that changes the class, the other side].
type File<'a> = (&'a str, [&'a str; 3]);

/// The findings of `check_merge` on git's merge, with each side as the one
/// that changes the class.
fn findings(name: &str, files: &[File]) -> [(MergeSide, Vec<Finding>); 2] {
    [MergeSide::Ours, MergeSide::Theirs].map(|side| {
        let texts: Vec<(&str, [&str; 3], String)> = files
            .iter()
            .map(|&(path, [base, changer, other])| {
                let texts = match side {
                    MergeSide::Ours => [base, changer, other],
                    MergeSide::Theirs => [base, other, changer],
                };
                (path, texts, git_merge(name, texts))
            })
            .collect();
        let versions: Vec<FileVersions> = texts
            .iter()
            .map(|(path, [base, ours, theirs], merged)| FileVersions {
                path,
                base,
                ours,
                theirs,
                merged,
            })
            .collect();
        for f in &versions {
            for src in [f.base, f.ours, f.theirs, f.merged] {
                let parsed = parse_entities(Language::Python, src);
                assert!(parsed.is_ok(), "{name}: {parsed:?}\n{src}");
            }
        }
        (side, check_merge(&versions))
    })
}

/// One finding in `path`, with this message after the name of the side that
/// changed the class; `{other}` is the side that added the call.
fn reports(name: &str, files: &[File], path: &str, message: &str) {
    for (side, found) in findings(name, files) {
        let (this, other) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.into()),
            kind: FindingKind::ArityMismatch,
            symbol: "P".into(),
            side: Some(side),
            message: format!("{this} {}", message.replace("{other}", other)),
        };
        assert_eq!(found, [want], "{name}, {side:?}");
    }
}

fn silent(name: &str, files: &[File]) {
    for (side, found) in findings(name, files) {
        assert_eq!(found, [], "{name}, {side:?}");
    }
}

/// `a.py` with a dataclass `P`: the `imports`, the `decorator` and the lines
/// of the body.
fn class(imports: &str, decorator: &str, body: &str) -> String {
    let lines: String = body.lines().map(|l| format!("    {l}\n")).collect();
    format!("{imports}\n\n\n@{decorator}\nclass P:\n{lines}")
}

const IMPORT: &str = "from dataclasses import dataclass";
/// Imports all a case may need, in base too.
const FIELD: &str = "from dataclasses import dataclass, field";
const KW: &str = "from dataclasses import KW_ONLY, dataclass";
const MODULE: &str = "import dataclasses\nfrom dataclasses import dataclass";
const DECORATED: &str = "dataclass(kw_only=True)";

const NONE: &str = "B = 0\n";
const CALLER: &str = "from a import P\n\nB = P(1)\n";
const MOVED: &str = "made the field `x` of `P` keyword-only, but {other} added `P(1)`";

#[test]
fn reports_the_beads_case() {
    let base = "from dataclasses import dataclass\n\n\n@dataclass\nclass P:\n    x: int\n";
    let new =
        "from dataclasses import dataclass\n\n\n@dataclass(kw_only=True)\nclass P:\n    x: int\n";
    let files = [
        ("a.py", [base, new, base]),
        ("b.py", [NONE, NONE, "from a import P\n\nB = P(1)\n"]),
    ];
    reports("py-dataclass-kwonly", &files, "b.py", MOVED);
}

#[rustfmt::skip]
#[test]
fn reports_every_way_to_make_a_field_keyword_only() {
    let call = |text: &str| format!("from a import P\n\nB = {text}\n");
    let one = |text: &str| format!("made the field `x` of `P` keyword-only, but {{other}} added {text}");
    let y = "made the field `y` of `P` keyword-only, but {other} added `P(1, 2)`";
    for (name, old, new, caller, message) in [
        ("other arguments", (IMPORT, "dataclass(frozen=True)", "x: int"),
         (IMPORT, "dataclass(frozen=True, kw_only=True)", "x: int"), call("P(1)"), one("`P(1)`")),
        ("dataclasses.dataclass", ("import dataclasses", "dataclasses.dataclass", "x: int"),
         ("import dataclasses", "dataclasses.dataclass(kw_only=True)", "x: int"), call("P(1)"), one("`P(1)`")),
        ("field(kw_only=True)", (IMPORT, "dataclass", "x: int"),
         (FIELD, "dataclass", "x: int = field(kw_only=True)"), call("P(1)"), one("`P(1)`")),
        ("KW_ONLY", (IMPORT, "dataclass", "x: int"),
         (KW, "dataclass", "_: KW_ONLY\nx: int"), call("P(1)"), one("`P(1)`")),
        ("dataclasses.KW_ONLY", (MODULE, "dataclass", "x: int"),
         (MODULE, "dataclass", "_: dataclasses.KW_ONLY\nx: int"), call("P(1)"), one("`P(1)`")),
        ("a default", (IMPORT, "dataclass", "x: int = 0"),
         (IMPORT, DECORATED, "x: int = 0"), call("P(1)"), one("`P(1)`")),
        ("a required field after an optional one", (IMPORT, "dataclass", "x: int"),
         (IMPORT, DECORATED, "z: int = 0\nx: int"), call("P(1)"), one("`P(1)`")),
        ("a new positional field takes the 1", (IMPORT, "dataclass", "x: int"),
         (KW, "dataclass", "w: int\n_: KW_ONLY\nx: int"), call("P(1)"), one("`P(1)`")),
        ("two fields", (IMPORT, "dataclass", "x: int\ny: int"), (IMPORT, DECORATED, "x: int\ny: int"),
         call("P(1, 2)"), "made the fields `x`, `y` of `P` keyword-only, but {other} added `P(1, 2)`".into()),
        ("only the one passed by position", (IMPORT, "dataclass", "x: int\ny: int"),
         (IMPORT, DECORATED, "x: int\ny: int"), call("P(1, y=2)"), one("`P(1, y=2)`")),
        ("only the field after KW_ONLY", (IMPORT, "dataclass", "x: int\ny: int"),
         (KW, "dataclass", "x: int\n_: KW_ONLY\ny: int"), call("P(1, 2)"), y.into()),
        ("a field that stays positional", (IMPORT, "dataclass", "x: int\ny: int"),
         (FIELD, DECORATED, "x: int = field(kw_only=False)\ny: int"), call("P(1, 2)"), y.into()),
        ("through the module", (IMPORT, "dataclass", "x: int"), (IMPORT, DECORATED, "x: int"),
         "import a\n\nB = a.P(1)\n".into(), one("`a.P(1)`")),
        ("two calls", (IMPORT, "dataclass", "x: int"), (IMPORT, DECORATED, "x: int"),
         call("[P(1), P(2)]"), one("`P(1)` and 1 more such call")),
    ] {
        let (old, new) = (class(old.0, old.1, old.2), class(new.0, new.1, new.2));
        let files = [("a.py", [&*old, &*new, &*old]), ("b.py", [NONE, NONE, &*caller])];
        reports(name, &files, "b.py", &message);
    }
}

#[test]
fn reports_a_call_in_the_same_file() {
    let pad = "\n\ndef pad():\n    one()\n    two()\n";
    let old = class(IMPORT, "dataclass", "x: int") + pad;
    let new = class(IMPORT, DECORATED, "x: int") + pad;
    let called = format!("{old}\n\nB = P(1)\n");
    let files = [("a.py", [&*old, &*new, &*called])];
    reports("same file", &files, "a.py", MOVED);
}

/// The changes of the class are read, and the call fits the new fields.
#[rustfmt::skip]
#[test]
fn quiet_when_the_call_still_fits() {
    let decorated = (IMPORT, DECORATED, "x: int");
    for (name, new, call) in [
        ("by keyword", decorated, "P(x=1)"),
        ("by keyword, KW_ONLY", (KW, "dataclass", "_: KW_ONLY\nx: int"), "P(x=1)"),
        ("by keyword, field", (FIELD, "dataclass", "x: int = field(kw_only=True)"), "P(x=1)"),
        ("KW_ONLY after the field", (KW, "dataclass", "x: int\n_: KW_ONLY\ny: int = 0"), "P(1)"),
        ("the field opts out", (FIELD, DECORATED, "x: int = field(kw_only=False)"), "P(1)"),
        ("kw_only=False", (IMPORT, "dataclass(kw_only=False)", "x: int"), "P(1)"),
        ("another field takes the 1", (KW, "dataclass", "w: int\n_: KW_ONLY\nx: int = 0"), "P(1)"),
        // Raises, but no field became keyword-only: a miss.
        ("a new required keyword-only field", (KW, "dataclass", "x: int\n_: KW_ONLY\ny: int"), "P(1)"),
    ] {
        let old = class(IMPORT, "dataclass", "x: int");
        let new = class(new.0, new.1, new.2);
        let caller = format!("from a import P\n\nB = {call}\n");
        let files = [("a.py", [&*old, &*new, &*old]), ("b.py", [NONE, NONE, &*caller])];
        silent(name, &files);
    }
}

#[rustfmt::skip]
#[test]
fn quiet_when_base_had_kw_only() {
    let other = format!("{KW}\n\n\n@dataclass\nclass Q:\n    _: KW_ONLY\n    z: int");
    let two = "x: int\ny: int = 0";
    for (name, old, new, call) in [
        ("True", (FIELD, DECORATED, "x: int = field(kw_only=False)"), (FIELD, DECORATED, "x: int"), "P(1)"),
        ("False", (IMPORT, "dataclass(kw_only=False)", "x: int"), (IMPORT, DECORATED, "x: int"), "P(1)"),
        ("on a field", (FIELD, "dataclass", "x: int\ny: int = field(default=0, kw_only=True)"),
         (FIELD, DECORATED, "x: int\ny: int = field(default=0, kw_only=True)"), "P(1)"),
        ("KW_ONLY", (KW, "dataclass", "x: int\n_: KW_ONLY\ny: int = 0"),
         (KW, "dataclass", "_: KW_ONLY\nx: int\ny: int = 0"), "P(1)"),
        ("KW_ONLY of another class", (&*other, "dataclass", two), (&*other, DECORATED, two), "P(1)"),
    ] {
        let (old, new) = (class(old.0, old.1, old.2), class(new.0, new.1, new.2));
        let caller = format!("from a import P\n\nB = {call}\n");
        let files = [("a.py", [&*old, &*new, &*old]), ("b.py", [NONE, NONE, &*caller])];
        silent(name, &files);
    }
}

#[rustfmt::skip]
#[test]
fn quiet_when_the_class_is_unsure() {
    let x = "x: int";
    let alias = "from dataclasses import KW_ONLY as K, dataclass";
    let assigned = "import dataclasses\nfrom dataclasses import dataclass\n\nK = dataclasses.KW_ONLY";
    let dc = "import dataclasses as dc\nfrom dataclasses import dataclass";
    let elsewhere = "from dataclasses import dataclass\nfrom other import KW_ONLY";
    for (name, old, new) in [
        ("kw_only=FLAG", (IMPORT, "dataclass", x), (IMPORT, "dataclass(kw_only=FLAG)", x)),
        ("field(kw_only=FLAG)", (IMPORT, "dataclass", x), (FIELD, "dataclass", "x: int = field(kw_only=FLAG)")),
        ("**OPTIONS", (IMPORT, "dataclass", x), (IMPORT, "dataclass(kw_only=True, **OPTIONS)", x)),
        ("aliased KW_ONLY", (IMPORT, "dataclass", x), (alias, "dataclass", "_: K\nx: int")),
        ("assigned KW_ONLY", (IMPORT, "dataclass", x), (assigned, "dataclass", "_: K\nx: int")),
        ("dc.KW_ONLY", (dc, "dataclass", x), (dc, "dataclass", "_: dc.KW_ONLY\nx: int")),
        ("quoted KW_ONLY", (IMPORT, "dataclass", x), (KW, "dataclass", "_: \"KW_ONLY\"\nx: int")),
        ("another KW_ONLY", (IMPORT, "dataclass", x), (elsewhere, "dataclass", "_: KW_ONLY\nx: int")),
        ("KW_ONLY with a value", (IMPORT, "dataclass", x), (KW, "dataclass", "_: KW_ONLY = 0\nx: int")),
        ("KW_ONLY twice", (IMPORT, "dataclass", x), (KW, "dataclass", "_: KW_ONLY\n__: KW_ONLY\nx: int")),
        ("the marker is annotated again", (IMPORT, "dataclass", x), (KW, "dataclass", "_: KW_ONLY\nx: int\n_: int")),
        ("init=False", (IMPORT, "dataclass(init=False)", x), (IMPORT, "dataclass(init=False, kw_only=True)", x)),
        ("own __init__", (IMPORT, "dataclass", "x: int\ndef __init__(self, x):\n    self.x = x"),
         (IMPORT, DECORATED, "x: int\ndef __init__(self, x):\n    self.x = x")),
        ("another dataclass", ("from other import dataclass", "dataclass", x), ("from other import dataclass", DECORATED, x)),
        ("patched", ("from dataclasses import dataclass\n\n\ndef f():\n    P.__init__ = g", "dataclass", x),
         ("from dataclasses import dataclass\n\n\ndef f():\n    P.__init__ = g", DECORATED, x)),
    ] {
        let (old, new) = (class(old.0, old.1, old.2), class(new.0, new.1, new.2));
        let files = [("a.py", [&*old, &*new, &*old]), ("b.py", [NONE, NONE, CALLER])];
        silent(name, &files);
    }
    let [old, new] = ["dataclass", DECORATED]
        .map(|decorator| class(IMPORT, decorator, x).replace("class P:", "class P(Base):"));
    let files = [("a.py", [&*old, &*new, &*old]), ("b.py", [NONE, NONE, CALLER])];
    silent("a base class", &files);
}

#[rustfmt::skip]
#[test]
fn quiet_when_the_call_is_unsure() {
    let (old, new) = (class(IMPORT, "dataclass", "x: int"), class(IMPORT, DECORATED, "x: int"));
    for (name, caller) in [
        ("*args", "from a import P\n\nB = P(*A)\n"),
        ("**kwargs", "from a import P\n\nB = P(1, **A)\n"),
        ("pytest.raises", "import pytest\nfrom a import P\n\n\ndef test():\n    with pytest.raises(TypeError):\n        P(1)\n"),
        ("try", "from a import P\n\ntry:\n    B = P(1)\nexcept TypeError:\n    B = None\n"),
        ("rebound", "from a import P\n\nP = wrap(P)\nB = P(1)\n"),
        ("another module", "from c import P\n\nB = P(1)\n"),
    ] {
        let files = [("a.py", [&*old, &*new, &*old]), ("b.py", ["", "", caller])];
        silent(name, &files);
    }
}

#[rustfmt::skip]
#[test]
fn quiet_when_the_merge_is_not_the_cause() {
    let (old, new) = (class(IMPORT, "dataclass", "x: int"), class(IMPORT, DECORATED, "x: int"));
    let (old, new) = (&*old, &*new);
    let changed = [old, new, old];
    let broken = "from a import P\n\nB = P(1, 2)\n";
    let broken_edited = format!("{broken}Q = 1\n");
    let edited = format!("{CALLER}Q = 1\n");
    let keyword = "from a import P\n\nB = P(x=1)\n";
    for (name, a, b) in [
        ("both changes on one side", changed, [NONE, CALLER, NONE]),
        ("both changes on one side, the other edits", changed, ["", CALLER, ""]),
        ("only the class changed", changed, [CALLER; 3]),
        ("only the call was added", [old; 3], [NONE, NONE, CALLER]),
        ("broken in base", changed, [broken, broken, &broken_edited]),
        ("broken on the calling side", changed, [NONE, NONE, broken]),
        ("an old call the changing side didn't update", changed, [CALLER, CALLER, &edited]),
        ("the call was updated", changed, [CALLER, keyword, CALLER]),
        ("both sides added kw_only", [old, new, new], [NONE, NONE, CALLER]),
    ] {
        silent(name, &[("a.py", a), ("b.py", b)]);
    }
}
