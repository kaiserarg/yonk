//! A Python lookup by value, `E("a")`, of an enum member whose value the other
//! side changed (bead yonk-1lp83.401). Git merges these clean.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};

/// One file: its path, and its text in base, on the side that changes the
/// value, and on the side that adds the lookup.
type File<'a> = (&'a str, &'a str, &'a str, &'a str);

const TEXTS: &str = "from enum import Enum\n\n\nclass E(Enum):\n    A = \"a\"\n    B = \"b\"\n";
const NUMBERS: &str = "from enum import Enum\n\n\nclass E(Enum):\n    A = 1\n    B = 2\n";
const NO_USE: &str = "from a import E\n\nz = 1\n";

/// `b.py` with `code` added.
fn reader(code: &str) -> String {
    format!("{NO_USE}{code}\n")
}

/// `text` with `from`, which it has once, replaced.
fn with(text: &str, from: &str, to: &str) -> String {
    assert_eq!(text.matches(from).count(), 1, "{from}\n{text}");
    text.replace(from, to)
}

/// `text` with `value` as the value of `A`.
fn with_a(text: &str, value: &str) -> String {
    let old = text.lines().find(|l| l.starts_with("    A = ")).unwrap();
    with(text, &format!("{old}\n"), &format!("    A = {value}\n"))
}

/// Every finding but `BothEdited`, a review note that fails nothing, on the
/// merge in both side orders, each with the side that changes the value.
fn findings(name: &str, files: &[File]) -> Vec<(MergeSide, Vec<Finding>)> {
    [MergeSide::Ours, MergeSide::Theirs]
        .into_iter()
        .map(|changer| {
            let sides: Vec<_> = files
                .iter()
                .map(|&(path, base, changed, read)| {
                    let (ours, theirs) = match changer {
                        MergeSide::Ours => (changed, read),
                        MergeSide::Theirs => (read, changed),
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
            (changer, found)
        })
        .collect()
}

/// One finding in both side orders, for `lookup` in the file `path`. `what` is
/// what the one side did to the member `symbol`.
fn assert_finds(files: &[File], path: &str, (symbol, what): (&str, &str), lookup: &str) {
    for (changer, found) in findings(lookup, files) {
        let (x, y) = match changer {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: symbol.to_string(),
            side: Some(changer),
            message: format!("{x} {what} enum `E`, but {y} added {lookup}."),
        };
        assert_eq!(found, [want], "{files:?}, changed by {changer:?}");
    }
}

const CHANGED: (&str, &str) = ("A", "changed the value of `A` in");

fn assert_silent(name: &str, files: &[File]) {
    for (changer, found) in findings(name, files) {
        assert_eq!(found, [], "{name}, changed by {changer:?}\n{files:?}");
    }
}

/// `a.py` goes from `base` to `changed`, and `b.py` gets `code`.
fn assert_silent_enum(base: &str, changed: &str, code: &str) {
    assert_ne!(base, changed);
    let text = reader(code);
    let files = [
        ("a.py", base, changed, base),
        ("b.py", NO_USE, NO_USE, text.as_str()),
    ];
    assert_silent(code, &files);
}

/// `A` of [`TEXTS`] gets another value, and `b.py` gets `code`.
fn assert_silent_reader(code: &str) {
    assert_silent_enum(TEXTS, &with_a(TEXTS, "\"first\""), code);
}

#[test]
fn reports_the_beads_case() {
    let changed = with_a(TEXTS, "\"first\"");
    let text = "from a import E\n\nz = 1\nk = E(\"a\")\n";
    let files = [
        ("a.py", TEXTS, changed.as_str(), TEXTS),
        ("b.py", "from a import E\n\nz = 1\n", NO_USE, text),
    ];
    assert_finds(&files, "b.py", CHANGED, "`E(\"a\")`");
}

#[test]
fn reports_a_lookup_through_the_module() {
    let changed = with_a(TEXTS, "\"first\"");
    let files = [
        ("a.py", TEXTS, changed.as_str(), TEXTS),
        (
            "b.py",
            "import a\n\nz = 1\n",
            "import a\n\nz = 1\n",
            "import a\n\nz = 1\nk = a.E(\"a\")\n",
        ),
    ];
    assert_finds(&files, "b.py", CHANGED, "`a.E(\"a\")` (line 4)");
}

#[test]
fn reports_a_lookup_beside_the_enum() {
    let base = format!("{TEXTS}\n\ndef z():\n    return 0\n");
    let changed = with_a(&base, "\"first\"");
    let read = with(&base, "return 0", "return E(\"a\")");
    let files = [("a.py", base.as_str(), changed.as_str(), read.as_str())];
    assert_finds(&files, "a.py", CHANGED, "`E(\"a\")`");
}

#[test]
fn reports_other_enums() {
    for (import, bases, old, new, b) in [
        ("IntEnum", "IntEnum", "1", "3", "2"),
        ("StrEnum", "StrEnum", "'a'", "'c'", "'b'"),
        ("Enum", "str, Enum", "\"a\"", "\"c\"", "\"b\""),
        ("Enum", "Enum", "1", "\"1\"", "2"),
        ("Enum", "Enum", "\"a\"", "None", "True"),
    ] {
        let home = |a: &str| {
            format!(
                "from enum import {import}\n\n\nclass E({bases}):\n    \"\"\"Doc.\"\"\"\n\n    \
                 # The first.\n    A = {a}\n    B = {b}\n\n    def f(self):\n        return 1\n"
            )
        };
        let (base, changed) = (home(old), home(new));
        let text = reader(&format!("k = E({old})"));
        let files = [
            ("a.py", base.as_str(), changed.as_str(), base.as_str()),
            ("b.py", NO_USE, NO_USE, text.as_str()),
        ];
        assert_finds(&files, "b.py", CHANGED, &format!("`E({old})`"));
    }
}

#[test]
fn reports_a_lost_value_once() {
    let base = with(TEXTS, "    B", "    A2 = \"a\"\n    B");
    let text = reader("k = E(\"a\")");
    let both = with(&with_a(&base, "\"c\""), "A2 = \"a\"", "A2 = \"d\"");
    let files = |changed| {
        [
            ("a.py", base.as_str(), changed, base.as_str()),
            ("b.py", NO_USE, NO_USE, text.as_str()),
        ]
    };
    assert_finds(&files(&both), "b.py", CHANGED, "`E(\"a\")`");
    // The removed member is the one that is named.
    let one = with(&with_a(&base, "\"c\""), "    A2 = \"a\"\n", "");
    let removed = ("A2", "removed `A2` from");
    assert_finds(&files(&one), "b.py", removed, "`E(\"a\")`");
}

#[test]
fn silent_while_a_member_has_the_value() {
    let code = "k = E(\"a\")";
    let alias = format!("{TEXTS}    C = \"a\"\n");
    assert_silent_enum(&alias, &with_a(&alias, "\"first\""), code);
    // Another member gets it.
    let swapped = with(&with_a(TEXTS, "\"b\""), "B = \"b\"", "B = \"a\"");
    assert_silent_enum(TEXTS, &swapped, code);
    let added = format!("{}    C = \"a\"\n", with_a(TEXTS, "\"first\""));
    assert_silent_enum(TEXTS, &added, code);
    // An equal value.
    for value in ["1.0", "True"] {
        assert_silent_enum(NUMBERS, &with_a(NUMBERS, value), "k = E(1)");
    }
    // The side with the lookup adds the alias.
    let base = with(TEXTS, "    B", "    M = \"m\"\n    N = \"n\"\n    B");
    let changed = with_a(&base, "\"first\"");
    let read = format!("{base}    C = \"a\"\n");
    let text = reader(code);
    let files = [
        ("a.py", base.as_str(), changed.as_str(), read.as_str()),
        ("b.py", NO_USE, NO_USE, text.as_str()),
    ];
    assert_silent("alias on the other side", &files);
}

#[test]
fn silent_for_an_enum_with_missing() {
    let home =
        format!("{TEXTS}\n    @classmethod\n    def _missing_(cls, value):\n        return cls.B\n");
    assert_silent_enum(&home, &with_a(&home, "\"first\""), "k = E(\"a\")");
}

#[test]
fn silent_for_auto() {
    let import = with(NUMBERS, "import Enum", "import Enum, auto");
    assert_silent_enum(&import, &with_a(&import, "auto()"), "k = E(1)");
    let home = with(&import, "B = 2", "B = auto()");
    assert_silent_enum(&home, &with_a(&home, "7"), "k = E(1)");
}

#[test]
fn silent_for_another_base() {
    for home in [
        with(TEXTS, "(Enum)", "(Base, Enum)"),
        with(TEXTS, "(Enum)", "(Base)"),
        with(TEXTS, "(Enum)", "(Enum, metaclass=M)"),
        with(TEXTS, "class E", "@unique\nclass E"),
    ] {
        assert_silent_enum(&home, &with_a(&home, "\"first\""), "k = E(\"a\")");
    }
    // The type converts the value.
    let home = with(NUMBERS, "(Enum)", "(float, Enum)");
    assert_silent_enum(&home, &with_a(&home, "7"), "k = E(1)");
}

#[test]
fn silent_for_a_value_that_is_no_plain_literal() {
    for value in ["(1, 2)", "make()", "f\"a\"", "0x1", "\"\\x61\"", "X"] {
        assert_silent_enum(TEXTS, &with_a(TEXTS, value), "k = E(\"a\")");
        let home = with(TEXTS, "B = \"b\"", &format!("B = {value}"));
        assert_silent_enum(&home, &with_a(&home, "\"first\""), "k = E(\"a\")");
    }
}

#[test]
fn silent_for_flags() {
    for flag in ["Flag", "IntFlag"] {
        let home = NUMBERS.replace("Enum", flag);
        assert_silent_enum(&home, &with_a(&home, "4"), "k = E(1)");
    }
}

#[test]
fn silent_for_a_lookup_that_may_fail() {
    for code in [
        "try:\n    k = E(\"a\")\nexcept ValueError:\n    k = None",
        "def test():\n    with pytest.raises(ValueError):\n        E(\"a\")",
    ] {
        assert_silent_reader(code);
    }
}

#[test]
fn silent_when_a_side_was_broken_already() {
    let changed = with_a(TEXTS, "\"first\"");
    let home = ("a.py", TEXTS, changed.as_str(), TEXTS);
    let one = reader("k = E(\"a\")");
    // In base already, so broken on the changing side.
    let two = format!("{one}m = E(\"a\")\n");
    let files = [home, ("b.py", one.as_str(), one.as_str(), two.as_str())];
    assert_silent("in base", &files);
    // The changing side adds one too, in another file.
    let files = [
        home,
        ("b.py", NO_USE, NO_USE, one.as_str()),
        ("c.py", NO_USE, one.as_str(), NO_USE),
    ];
    assert_silent("on the changing side", &files);
}

#[test]
fn silent_when_one_side_did_it_all() {
    let changed = with_a(TEXTS, "\"first\"");
    let text = reader("k = E(\"a\")");
    let files = [
        ("a.py", TEXTS, changed.as_str(), TEXTS),
        ("b.py", NO_USE, text.as_str(), NO_USE),
    ];
    assert_silent("one side", &files);
    let files = [
        ("a.py", TEXTS, changed.as_str(), changed.as_str()),
        ("b.py", NO_USE, NO_USE, text.as_str()),
    ];
    assert_silent("both changed the value", &files);
}

#[test]
fn silent_for_other_lookups() {
    for code in [
        "k = E[\"A\"]",
        "k = E(\"b\")",
        "k = E(\"first\")",
        "k = E(\"A\")",
        "k = E(z)",
        "k = \"a\" in E",
        "k = E(\"a\") if \"a\" in E else None",
        "E.A._add_value_alias_(\"a\")\nk = E(\"a\")",
    ] {
        assert_silent_reader(code);
    }
}

#[test]
fn silent_for_an_edit_that_keeps_the_value() {
    for value in ["\"a\"  # the first", "'a'"] {
        assert_silent_enum(TEXTS, &with_a(TEXTS, value), "k = E(\"a\")");
    }
}
