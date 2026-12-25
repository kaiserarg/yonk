//! A Python dataclass that one side makes `frozen=True` while the other side
//! adds a plain dataclass that inherits from it, or a module-level write to one
//! of its fields (bead yonk-1lp83.195). Git merges these clean.
use std::process::Command;
use std::sync::atomic::{AtomicUsize, Ordering};
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::{parse::parse_entities, Language};

/// Git's line merge of the three texts, which must be clean.
fn git_merge(name: &str, base: &str, ours: &str, theirs: &str) -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let id = NEXT.fetch_add(1, Ordering::Relaxed);
    let dir = std::env::temp_dir().join(format!("yonk-frozen-py-inherit-{}-{id}", std::process::id()));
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

/// `check_merge` on git's merge of `files`, each as [base, ours, theirs].
fn check_files(name: &str, files: &[(&str, [String; 3])]) -> Vec<Finding> {
    let merged: Vec<String> = files
        .iter()
        .map(|(_, [base, ours, theirs])| git_merge(name, base, ours, theirs))
        .collect();
    let files: Vec<FileVersions> = files
        .iter()
        .zip(&merged)
        .map(|((path, [base, ours, theirs]), merged)| FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        })
        .collect();
    for f in &files {
        for src in [f.base, f.ours, f.theirs, f.merged] {
            let parsed = parse_entities(Language::Python, src);
            assert!(parsed.is_ok(), "{name}: {parsed:?}\n{src}");
        }
    }
    check_merge(&files)
}

const PLAIN: &str = "from dataclasses import dataclass\n\n\n@dataclass\nclass P:\n    x: int\n";
const FROZEN: &str =
    "from dataclasses import dataclass\n\n\n@dataclass(frozen=True)\nclass P:\n    x: int\n";
const IMPORTS: &str = "from dataclasses import dataclass\nfrom a import P\n";
const HEIR: &str = "from dataclasses import dataclass\nfrom a import P\n\n\n@dataclass\nclass Q(P):\n    y: int\n";
const WRITER: &str = "from a import P\n\np = P(1)\np.x += 1\n";
const GAP: &str = "\n\nA = 1\nB = 2\nC = 3\n";

/// A file as [base, the freezing side, the other side].
type File<'a> = (&'a str, [&'a str; 3]);

/// The findings, once with each side as the freezing one.
fn both(name: &str, files: &[File]) -> [(MergeSide, Vec<Finding>); 2] {
    [MergeSide::Ours, MergeSide::Theirs].map(|side| {
        let files: Vec<_> = files
            .iter()
            .map(|&(path, [base, x, y])| {
                let texts = match side {
                    MergeSide::Ours => [base, x, y],
                    MergeSide::Theirs => [base, y, x],
                };
                (path, texts.map(str::to_string))
            })
            .collect();
        (side, check_files(name, &files))
    })
}

/// One finding in `path`: the freezing side, then `rest` of the other one.
fn reports(name: &str, files: &[File], path: &str, rest: &str) {
    for (side, findings) in both(name, files) {
        let (this, other) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.into()),
            kind: FindingKind::MissingField,
            symbol: "P".into(),
            side: Some(side),
            message: format!("{this} made the dataclass `P` frozen, but {other} {rest}"),
        };
        assert_eq!(findings, [want], "{name}, {side:?}");
    }
}

fn silent(name: &str, files: &[File]) {
    for (side, findings) in both(name, files) {
        assert_eq!(findings, [], "{name}, {side:?}");
    }
}

const INHERITS: &str = "made the dataclass `Q`, which is not frozen, inherit from it";
const A: File = ("a.py", [PLAIN, FROZEN, PLAIN]);

/// `b.py`, which the other side changes from `before` to `after`.
fn b<'a>(before: &'a str, after: &'a str) -> File<'a> {
    ("b.py", [before, before, after])
}

/// [`HEIR`] with `from` replaced by `to`.
fn heir(from: &str, to: &str) -> String {
    assert!(HEIR.contains(from), "{from}");
    HEIR.replace(from, to)
}

#[test]
fn reports_a_module_level_write() {
    let before = "from a import P\n";
    reports("py-frozen-setattr", &[A, b(before, WRITER)], "b.py", "added the write `p.x += 1`");
    for write in ["del p.x", "p.x = 2"] {
        let after = WRITER.replace("p.x += 1", write);
        let rest = format!("added the write `{write}`");
        reports(write, &[A, b(before, &after)], "b.py", &rest);
    }
    let annotated = WRITER.replace("p = ", "p: P = ");
    reports("annotated", &[A, b(before, &annotated)], "b.py", "added the write `p.x += 1`");
    let alias = WRITER.replace("import P", "import P as R").replace("P(1)", "R(1)");
    reports("alias", &[A, b("", &alias)], "b.py", "added the write `p.x += 1`");
}

#[test]
fn reports_a_plain_heir() {
    reports("py-frozen-inherit", &[A, b(IMPORTS, HEIR)], "b.py", INHERITS);
    let module = heir("from dataclasses import dataclass", "import dataclasses")
        .replace("@dataclass", "@dataclasses.dataclass");
    for (name, after) in [
        ("alias", heir("import P", "import P as R").replace("(P)", "(R)")),
        ("frozen=False", heir("@dataclass", "@dataclass(frozen=False)")),
        ("other argument", heir("@dataclass", "@dataclass(eq=False)")),
        ("module", module),
    ] {
        reports(name, &[A, b("", &after)], "b.py", INHERITS);
    }
    let undecorated = heir("@dataclass\n", "");
    reports("gains the decorator", &[A, b(&undecorated, HEIR)], "b.py", INHERITS);
    let baseless = heir("Q(P)", "Q");
    reports("gains the base", &[A, b(&baseless, HEIR)], "b.py", INHERITS);
}

#[test]
fn reports_an_heir_in_the_same_file() {
    let old = format!("{PLAIN}{GAP}");
    let frozen = format!("{FROZEN}{GAP}");
    let new = format!("{old}\n\n@dataclass\nclass Q(P):\n    y: int\n");
    reports("one file", &[("a.py", [&old, &frozen, &new])], "a.py", INHERITS);
}

#[test]
fn reports_each_heir() {
    let two = format!("{HEIR}\n\n@dataclass\nclass R(P):\n    z: int\n");
    for (side, findings) in both("two", &[A, b(IMPORTS, &two)]) {
        assert_eq!(findings.len(), 2, "{side:?}: {findings:?}");
        assert!(findings[0].message.contains("`Q`"), "{findings:?}");
        assert!(findings[1].message.contains("`R`"), "{findings:?}");
    }
}

#[test]
fn ignores_a_frozen_heir_and_one_that_is_no_dataclass() {
    let frozen = heir("@dataclass", "@dataclass(frozen=True)");
    silent("frozen", &[A, b(IMPORTS, &frozen)]);
    silent("undecorated", &[A, b(IMPORTS, &heir("@dataclass\n", ""))]);
}

#[test]
fn ignores_object_setattr() {
    for call in ["object.__setattr__(p, \"x\", 2)", "object.__delattr__(p, \"x\")"] {
        silent(call, &[A, b("", &WRITER.replace("p.x += 1", call))]);
    }
}

#[test]
fn ignores_a_name_that_is_assigned_again() {
    for (name, code) in [
        ("module", "p = P(1)\np = q()\np.x += 1\n"),
        ("later", "p = P(1)\np.x += 1\np = q()\n"),
        ("global", "p = P(1)\n\n\ndef f():\n    global p\n    p = q()\n\n\nf()\np.x += 1\n"),
        ("for", "p = P(1)\nfor p in q():\n    pass\np.x += 1\n"),
        ("del", "p = P(1)\ndel p\np.x += 1\n"),
    ] {
        silent(name, &[A, b("", &format!("from a import P\n\n{code}"))]);
    }
}

#[test]
fn ignores_an_unsure_module_level_write() {
    for (name, code) in [
        ("factory", "p = make()\np.x += 1\n"),
        ("other annotation", "p: Any = P(1)\np.x += 1\n"),
        ("chained", "q = p = P(1)\np.x += 1\n"),
        ("before the binding", "p.x += 1\np = P(1)\n"),
        ("if", "p = P(1)\nif q():\n    p.x += 1\n"),
        ("try", "p = P(1)\ntry:\n    p.x += 1\nexcept AttributeError:\n    pass\n"),
        ("for target", "p = P(1)\nfor p.x in q():\n    pass\n"),
        ("comprehension", "p = P(1)\n[0 for p.x in q()]\n"),
        ("bound in if", "if q():\n    p = P(1)\np.x += 1\n"),
        ("in a function", "def f():\n    p = P(1)\n    p.x += 1\n"),
        ("class body", "p = P(1)\n\n\nclass C:\n    p.x += 1\n"),
    ] {
        silent(name, &[A, b("", &format!("from a import P\n\n{code}"))]);
    }
    silent("star import", &[A, b("", &format!("from c import *\n{WRITER}"))]);
    silent("another module", &[A, b("", &WRITER.replace("from a", "from c"))]);
    let new = "\n    def __new__(cls, x):\n        return make(x)\n";
    let (plain, frozen) = (format!("{PLAIN}{new}"), format!("{FROZEN}{new}"));
    silent("__new__", &[("a.py", [&plain, &frozen, &plain]), b("", WRITER)]);
}

#[test]
fn ignores_an_unsure_heir() {
    let body = "@dataclass\nclass Q(P):\n    y: int\n";
    let nested = "    @dataclass\n    class Q(P):\n        y: int\n";
    for (name, after) in [
        ("frozen=flag", heir("@dataclass", "@dataclass(frozen=flag)")),
        ("**opts", heir("@dataclass", "@dataclass(**opts)")),
        ("second decorator", heir("@dataclass", "@thaw\n@dataclass")),
        ("two bases", heir("Q(P)", "Q(P, R)")),
        ("metaclass", heir("Q(P)", "Q(P, metaclass=M)")),
        ("type parameters", heir("Q(P)", "Q[T](P)")),
        ("star import", format!("from c import *\n{HEIR}")),
        ("another module", heir("from a", "from c")),
        ("another dataclass", heir("from dataclasses", "from pydantic.dataclasses")),
        ("bound twice", format!("{HEIR}\n\nQ = 1\n")),
        ("base bound twice", format!("{HEIR}\n\nP = 1\n")),
        ("setattr", format!("{HEIR}\n\nsetattr(Q, 'y', 1)\n")),
        ("try", heir(body, &format!("try:\n{nested}except TypeError:\n    pass\n"))),
        ("function", heir(body, &format!("def f():\n{nested}"))),
    ] {
        silent(name, &[A, b("", &after)]);
    }
}

#[test]
fn ignores_both_changes_on_one_side() {
    let a = ("a.py", [PLAIN, FROZEN, PLAIN]);
    silent("heir", &[a, ("b.py", [IMPORTS, HEIR, IMPORTS])]);
    silent("write", &[a, ("b.py", ["B = 0\n", WRITER, "B = 0\n"])]);
}

#[test]
fn ignores_what_was_broken_before() {
    let edited = FROZEN.replace("@dataclass(", "# frozen\n@dataclass(");
    let a = ("a.py", [FROZEN, &edited, FROZEN]);
    silent("frozen in base, heir", &[a, b(IMPORTS, HEIR)]);
    silent("frozen in base, write", &[a, b("", WRITER)]);
    // The freezing side has such code itself, in a file of its own.
    silent("own heir", &[A, b("", HEIR), ("c.py", ["", HEIR, ""])]);
    let other = heir("class Q", "class R");
    silent("another own heir", &[A, b("", HEIR), ("c.py", ["", &other, ""])]);
    silent("own write", &[A, b("", WRITER), ("c.py", ["", WRITER, ""])]);
    // Old code that the other side edited elsewhere.
    let grown = format!("{HEIR}{GAP}");
    silent("old heir", &[A, b(HEIR, &grown)]);
    let grown = format!("{WRITER}{GAP}");
    silent("old write", &[A, b(WRITER, &grown)]);
}

#[test]
fn ignores_an_old_heir_that_moved_or_that_the_freezing_side_froze() {
    silent("moved", &[A, b(HEIR, ""), ("c.py", ["", "", HEIR])]);
    let frozen = heir("@dataclass", "@dataclass(frozen=True)");
    let gap = "    a: int = 1\n    b: int = 2\n    c: int = 3\n";
    let [old, fixed] = [HEIR, frozen.as_str()].map(|t| format!("{t}{gap}"));
    let new = format!("{old}    d: int = 4\n");
    silent("froze both", &[A, ("b.py", [&old, &fixed, &new])]);
    // The base became readable.
    let dotted = heir("from a import P", "import a").replace("(P)", "(a.P)");
    silent("a.P", &[A, b(&dotted, HEIR)]);
}
