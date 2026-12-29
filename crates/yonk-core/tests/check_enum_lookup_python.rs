//! A Python lookup, `E["A"]` or `E("a")`, of an enum member that the other side
//! removed (bead yonk-1lp83.257). Git merges these clean.
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::Language;

/// One file: its path, and its text in base, on the side that removes the
/// member, and on the side that adds the lookup.
type File<'a> = (&'a str, &'a str, &'a str, &'a str);

const NUMBERS: &str = "from enum import Enum\n\n\nclass E(Enum):\n    A = 1\n    B = 2\n";
const TEXTS: &str = "from enum import Enum\n\n\nclass E(Enum):\n    A = \"a\"\n    B = \"b\"\n";
const NO_USE: &str = "def z():\n    return 0\n";

/// `b.py` with a function that returns `expression`.
fn reader(expression: &str) -> String {
    format!("from a import E\n\n\ndef z():\n    return {expression}\n")
}

/// `text` without its line that starts with `line`.
fn without(text: &str, line: &str) -> String {
    let kept: String = text
        .split_inclusive('\n')
        .filter(|l| !l.trim_start().starts_with(line))
        .collect();
    assert_ne!(kept, text);
    kept
}

fn same<'a>(path: &'a str, text: &'a str) -> File<'a> {
    (path, text, text, text)
}

/// Every finding but `BothEdited`, a review note that fails nothing, on the
/// merge in both side orders, each with the removing side.
fn findings(name: &str, files: &[File]) -> Vec<(MergeSide, Vec<Finding>)> {
    [MergeSide::Ours, MergeSide::Theirs]
        .into_iter()
        .map(|remover| {
            let sides: Vec<_> = files
                .iter()
                .map(|&(path, base, removed, read)| {
                    let (ours, theirs) = match remover {
                        MergeSide::Ours => (removed, read),
                        MergeSide::Theirs => (read, removed),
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
            (remover, found)
        })
        .collect()
}

/// The finding for `A` and the added `lookup`.
fn finding(path: Option<&str>, remover: MergeSide, lookup: &str) -> Finding {
    let (x, y) = match remover {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: path.map(str::to_string),
        kind: FindingKind::BrokenReference,
        symbol: "A".to_string(),
        side: Some(remover),
        message: format!("{x} removed `A` from enum `E`, but {y} added `{lookup}`."),
    }
}

/// One finding, for `lookup` in the file `path`.
fn assert_finds(name: &str, files: &[File], path: &str, lookup: &str) {
    for (remover, found) in findings(name, files) {
        let want = finding(Some(path), remover, lookup);
        assert_eq!(found, [want], "{name}, removed by {remover:?}");
    }
}

fn assert_silent(name: &str, files: &[File]) {
    for (remover, found) in findings(name, files) {
        assert_eq!(found, [], "{name}, removed by {remover:?}");
    }
}

/// The enum loses its line `A = ..`, and `b.py` gets the lookup.
fn assert_enum(home: &str, lookup: &str, finds: bool) {
    let removed = without(home, "A = ");
    let new = reader(lookup);
    let files = [
        ("a.py", home, removed.as_str(), home),
        ("b.py", NO_USE, NO_USE, new.as_str()),
    ];
    let name = format!("{home}\n{lookup}");
    if finds {
        assert_finds(&name, &files, "b.py", lookup);
    } else {
        assert_silent(&name, &files);
    }
}

/// `A` is removed from [`TEXTS`], and `b.py` becomes `text`.
fn assert_silent_reader(text: &str) {
    let removed = without(TEXTS, "A = ");
    let files = [
        ("a.py", TEXTS, removed.as_str(), TEXTS),
        ("b.py", NO_USE, NO_USE, text),
    ];
    assert_silent(text, &files);
}

#[test]
fn reports_the_beads_cases() {
    assert_enum(NUMBERS, "E[\"A\"]", true);
    assert_enum(TEXTS, "E(\"a\")", true);
}

#[test]
fn reports_other_enums_and_keys() {
    let class = |import: &str, bases: &str, a: &str, b: &str| {
        format!(
            "{import}\n\n\nclass E({bases}):\n    \"\"\"Doc.\"\"\"\n\n    x: int\n    A = {a}\n    \
             B = {b}\n\n    def __str__(self):\n        return self.name\n\n    @property\n    \
             def low(self):\n        return self.name.lower()\n"
        )
    };
    for (import, bases, a, b, lookup) in [
        ("from enum import IntEnum", "IntEnum", "1", "2", "E(1)"),
        ("from enum import IntEnum", "IntEnum", "-1", "2", "E(-1)"),
        ("from enum import StrEnum", "StrEnum", "'a'", "'b'", "E('a')"),
        ("from enum import Enum", "str, Enum", "\"a\"", "\"b\"", "E(\"a\")"),
        ("from enum import Enum", "int, Enum", "1", "True", "E['A']"),
        ("from enum import Enum", "float, Enum", "1.5", "2", "E[\"A\"]"),
        ("import enum", "enum.Enum", "1.5", "None", "E(1.5)"),
        ("import enum", "str, enum.Enum", "'a'", "'b'", "E[\"A\"]"),
    ] {
        assert_enum(&class(import, bases, a, b), lookup, true);
    }
}

#[test]
fn reports_a_renamed_member_by_name_only() {
    let renamed = TEXTS.replace("A = ", "C = ");
    let home = ("a.py", TEXTS, renamed.as_str(), TEXTS);
    let by_name = reader("E[\"A\"]");
    let files = [home, ("b.py", NO_USE, NO_USE, by_name.as_str())];
    assert_finds("by name", &files, "b.py", "E[\"A\"]");
    let by_value = reader("E(\"a\")");
    assert_silent("by value", &[home, ("b.py", NO_USE, NO_USE, &by_value)]);
}

#[test]
fn reports_beside_code_that_only_reads_the_enum() {
    let removed = without(TEXTS, "A = ");
    for code in [
        "Y = len(E), [m.value for m in E], E.B, list(E)\n",
        "def f(x: E, y: \"E\", z: list[E]) -> E | None:\n    return x == E.B\n",
        "__all__ = [\"E\"]\n",
        "def f(x):\n    match x:\n        case E.B:\n            return 1\n",
    ] {
        let text = format!("from a import E\n\n{code}\nX = E[\"A\"]\n");
        let files = [
            ("a.py", TEXTS, removed.as_str(), TEXTS),
            ("b.py", "", "", text.as_str()),
        ];
        assert_finds(code, &files, "b.py", "E[\"A\"]");
    }
}

#[test]
fn reports_a_relative_import() {
    let removed = without(NUMBERS, "A = ");
    let text = "from .a import E\n\nX = E[\"A\"]\n";
    let files = [
        ("p/a.py", NUMBERS, removed.as_str(), NUMBERS),
        ("p/b.py", "", "", text),
    ];
    assert_finds("relative", &files, "p/b.py", "E[\"A\"]");
}

#[test]
fn reports_a_lookup_beside_the_enum() {
    let base = format!("{NUMBERS}\n\n{NO_USE}");
    let removed = without(&base, "A = ");
    let read = base.replace("return 0", "return E[\"A\"]");
    let files = [("a.py", base.as_str(), removed.as_str(), read.as_str())];
    assert_finds("one file", &files, "a.py", "E[\"A\"]");

    let merged = without(&read, "A = ");
    let mut found = check(Language::Python, &base, &removed, &read, &merged);
    found.retain(|f| f.kind != FindingKind::BothEdited);
    assert_eq!(found, [finding(None, MergeSide::Ours, "E[\"A\"]")]);
}

#[test]
fn reports_a_member_once_per_file() {
    let removed = without(TEXTS, "A = ");
    let text = reader("E(\"a\"), E[\"A\"], E(\"a\")");
    let files = [
        ("a.py", TEXTS, removed.as_str(), TEXTS),
        ("b.py", NO_USE, NO_USE, text.as_str()),
    ];
    assert_finds("both forms", &files, "b.py", "E(\"a\")");

    // Two removed names of one value: the lookup finds the first.
    let base = TEXTS.replace("    B", "    A2 = \"a\"\n    B");
    let removed = without(&without(&base, "A = "), "A2 = ");
    let text = reader("E(\"a\")");
    let files = [
        ("a.py", base.as_str(), removed.as_str(), base.as_str()),
        ("b.py", NO_USE, NO_USE, text.as_str()),
    ];
    assert_finds("two names", &files, "b.py", "E(\"a\")");
}

#[test]
fn silent_for_an_unclear_enum() {
    let enums = [
        format!("{NUMBERS}\n    @classmethod\n    def _missing_(cls, value):\n        return cls.B\n"),
        NUMBERS.replace("(Enum)", "(Enum, metaclass=M)"),
        NUMBERS.replace("class E", "@unique\nclass E"),
        NUMBERS.replace("(Enum)", "(Base)"),
        NUMBERS.replace("(Enum)", "(Base, Enum)"),
        NUMBERS.replace("(Enum)", "(Flag)").replace("import Enum", "import Flag"),
        NUMBERS.replace("from enum", "from aenum"),
        NUMBERS.replace("import Enum", "import EnumX as Enum"),
        NUMBERS.replace("\n\nclass", "\nEnum = make()\n\n\nclass"),
        NUMBERS.replace("(Enum)", "(str, Enum)").replace("\n\nclass", "\nstr = T\n\n\nclass"),
        NUMBERS.replace("B = 2", "B = auto()"),
        NUMBERS.replace("B = 2", "B = 2, 3"),
        NUMBERS.replace("B = 2", "B = 0x2"),
        NUMBERS.replace("B = 2", "_ignore_ = \"A\""),
        NUMBERS.replace("B = 2", "def __new__(cls, v):\n        return make(v)"),
        NUMBERS.replace("B = 2", "@member\n    def f(self):\n        return 1"),
    ];
    for home in enums {
        assert_ne!(home, NUMBERS);
        assert_enum(&home, "E[\"A\"]", false);
    }
    // The type converts the value.
    let home = TEXTS.replace("(Enum)", "(str, Enum)").replace("\"b\"", "2");
    assert_enum(&home, "E(\"a\")", false);
}

#[test]
fn silent_while_an_alias_is_left() {
    assert_enum(&format!("{TEXTS}    C = \"a\"\n"), "E(\"a\")", false);
    for same in ["1", "1.0", "True"] {
        assert_enum(&format!("{NUMBERS}    C = {same}\n"), "E(1)", false);
    }
    // The side with the lookup adds the other name.
    let base = format!("{TEXTS}\n\nY = 1\nZ = 2\n");
    let removed = without(&base, "A = ");
    let added = base.replace("B = \"b\"\n", "B = \"b\"\n    C = \"a\"\n");
    let merged = without(&added, "A = ");
    let text = reader("E(\"a\")");
    for (ours, theirs) in [(&removed, &added), (&added, &removed)] {
        let found = check_merge(&[
            FileVersions {
                path: "a.py",
                base: &base,
                ours,
                theirs,
                merged: &merged,
            },
            FileVersions {
                path: "b.py",
                base: NO_USE,
                ours: if ours == &added { &text } else { NO_USE },
                theirs: if theirs == &added { &text } else { NO_USE },
                merged: &text,
            },
        ]);
        let broken = |f: &&Finding| f.kind == FindingKind::BrokenReference;
        assert_eq!(found.iter().find(broken), None);
    }
}

#[test]
fn silent_for_a_lookup_that_may_fail() {
    for body in [
        "def test():\n    with pytest.raises(KeyError):\n        E[\"A\"]\n",
        "def test(self):\n    with self.assertRaises(ValueError):\n        E(\"a\")\n",
        "def f():\n    try:\n        return E[\"A\"]\n    except KeyError:\n        return None\n",
        "def f():\n    try:\n        return E(\"a\")\n    except ValueError:\n        return None\n",
        "f = lambda: E[\"A\"]\n",
        "@pytest.mark.xfail\ndef test():\n    E[\"A\"]\n",
        "@unittest.skip(\"old\")\nclass T:\n    def test(self):\n        E[\"A\"]\n",
        "pytestmark = pytest.mark.xfail\n\n\ndef test():\n    E[\"A\"]\n",
    ] {
        assert_silent_reader(&format!("from a import E\n\n\n{body}"));
    }
}

#[test]
fn silent_for_code_that_is_no_sure_lookup() {
    for body in [
        "x: E[\"A\"] = None\n",
        "def f(name):\n    return E[name]\n",
        "X = E(\"a\", \"b\")\n",
        "X = E(value=\"a\")\n",
        "X = E[\"A\",]\n",
        "X = E[\"B\"], E(\"b\"), E(\"A\"), E[\"a\"], E(f\"a\")\n",
        "X = E[\"A\"] if \"A\" in E.__members__ else None\n",
        "X = E(\"a\") if \"a\" in E else None\n",
        "X = E[\"A\"] if \"A\" in [m.name for m in E] else None\n",
        "X = E(\"a\") if \"a\" in {m.value for m in E} else None\n",
        "X = E(\"a\") if \"a\" not in set(m.value for m in E) else None\n",
        "X = E(\"a\") if \"a\" in list(E) else None\n",
        "E = make()\nX = E[\"A\"]\n",
        "def f(E):\n    return E[\"A\"]\n",
        "from c import *\n\nX = E[\"A\"]\n",
        "extend(E)\nX = E[\"A\"]\n",
        "patch(\"b.E\")\nX = E[\"A\"]\n",
    ] {
        assert_silent_reader(&format!("from a import E\n\n{body}"));
    }
    for text in [
        "from c import E\n\nX = E[\"A\"]\n",
        "from c import F as E\n\nX = E[\"A\"]\n",
        "E = {\"A\": 1}\nX = E[\"A\"]\n",
        "def f():\n    from a import E\n\n    return E[\"A\"]\n",
    ] {
        assert_silent_reader(text);
    }
}

#[test]
fn silent_beside_a_file_that_cannot_be_read() {
    let removed = without(TEXTS, "A = ");
    let text = reader("E[\"A\"]");
    let broken = "from a import E\n<<<<<<< ours\nX = E.B\n=======\nX = 1\n>>>>>>> theirs\n";
    let files = [
        ("a.py", TEXTS, removed.as_str(), TEXTS),
        ("b.py", NO_USE, NO_USE, text.as_str()),
        same("c.py", broken),
    ];
    assert_silent("conflict", &files);
}

#[test]
fn silent_when_the_merge_did_not_break_it() {
    let removed = without(TEXTS, "A = ");
    for lookup in ["E[\"A\"]", "E(\"a\")"] {
        let text = reader(lookup);
        let home = ("a.py", TEXTS, removed.as_str(), TEXTS);
        // One side did both.
        let files = [
            ("a.py", TEXTS, removed.as_str(), TEXTS),
            ("b.py", NO_USE, text.as_str(), NO_USE),
        ];
        assert_silent("one side", &files);
        // Broken on the removing side already.
        let more = format!("{text}\n\nX = {lookup}\n");
        let files = [home, ("b.py", text.as_str(), text.as_str(), more.as_str())];
        assert_silent("already broken", &files);
        // Broken in base, and both sides removed it.
        let gone = ("a.py", removed.as_str(), removed.as_str(), removed.as_str());
        assert_silent("base", &[gone, ("b.py", NO_USE, NO_USE, &text)]);
        let both = ("a.py", TEXTS, removed.as_str(), removed.as_str());
        assert_silent("both", &[both, ("b.py", NO_USE, NO_USE, &text)]);
    }
}

/// A stack overflow can't be caught, so a long chain must not recurse.
#[test]
fn silent_for_deeply_nested_signs() {
    let deep = format!("{}1", "-".repeat(200_000));
    let home = TEXTS.replace("\"b\"", &deep);
    assert_enum(&home, "E[\"A\"]", false);
    assert_enum(NUMBERS, &format!("E({deep})"), false);
    // Two signs are no plain literal either.
    assert_enum(&TEXTS.replace("\"b\"", "--1"), "E[\"A\"]", false);
    assert_enum(NUMBERS, "E(--1)", false);
}
