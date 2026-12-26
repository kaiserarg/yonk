//! A Python lookup through the module, `a.E["A"]` or `a.E("a")` after
//! `import a`, of an enum member that the other side removed (bead
//! yonk-1lp83.320). Git merges these clean.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};

/// One file: its path, and its text in base, on the side that removes the
/// member, and on the side that adds the lookup.
type File<'a> = (&'a str, &'a str, &'a str, &'a str);

const HOME: &str = "from enum import Enum\n\n\nclass E(Enum):\n    A = 'a'\n    B = 'b'\n";
const NO_USE: &str = "Z = 1\n";

/// `u.py` with a function that returns `expression` on line 7.
fn reader(expression: &str) -> String {
    format!("import a\n\nZ = 1\n\n\ndef g():\n    return {expression}\n\n\ng()\n")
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

/// One finding, for `lookup` on `line` of the file `path`.
fn assert_finds(name: &str, files: &[File], path: &str, lookup: &str, line: usize) {
    for (remover, found) in findings(name, files) {
        let (x, y) = match remover {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: "A".to_string(),
            side: Some(remover),
            message: format!(
                "{x} removed `A` from enum `E`, but {y} added `{lookup}` (line {line})."
            ),
        };
        assert_eq!(found, [want], "{name}, removed by {remover:?}");
    }
}

fn assert_silent(name: &str, files: &[File]) {
    for (remover, found) in findings(name, files) {
        assert_eq!(found, [], "{name}, removed by {remover:?}");
    }
}

/// `A` is removed from [`HOME`], and `u.py` becomes `text`.
fn assert_reader_finds(text: &str, lookup: &str, line: usize) {
    let removed = without(HOME, "A = ");
    let files = [("a.py", HOME, removed.as_str(), HOME), ("u.py", NO_USE, NO_USE, text)];
    assert_finds(text, &files, "u.py", lookup, line);
}

fn assert_silent_reader(text: &str) {
    let removed = without(HOME, "A = ");
    let files = [("a.py", HOME, removed.as_str(), HOME), ("u.py", NO_USE, NO_USE, text)];
    assert_silent(text, &files);
}

#[test]
fn reports_a_lookup_by_name_and_by_value() {
    for lookup in ["a.E['A']", "a.E[\"A\"]", "a.E('a')", "a.E(\"a\")"] {
        assert_reader_finds(&reader(lookup), lookup, 7);
    }
}

#[test]
fn reports_a_renamed_member_by_name_only() {
    let renamed = HOME.replace("A = ", "C = ");
    let home = ("a.py", HOME, renamed.as_str(), HOME);
    let by_name = reader("a.E['A']");
    let files = [home, ("u.py", NO_USE, NO_USE, by_name.as_str())];
    assert_finds("by name", &files, "u.py", "a.E['A']", 7);
    let by_value = reader("a.E('a')");
    assert_silent("by value", &[home, ("u.py", NO_USE, NO_USE, &by_value)]);
}

#[test]
fn reports_an_import_of_two_modules() {
    assert_reader_finds("import a, b\n\nX = a.E['A']\n", "a.E['A']", 3);
}

#[test]
fn reports_in_the_directory_src() {
    let removed = without(HOME, "A = ");
    let text = reader("a.E['A']");
    let files = [
        ("src/a.py", HOME, removed.as_str(), HOME),
        ("src/u.py", NO_USE, NO_USE, text.as_str()),
    ];
    assert_finds("src", &files, "src/u.py", "a.E['A']", 7);
}

#[test]
fn reports_beside_code_that_only_reads_the_module() {
    for code in [
        "Y = a.E.B, len(a.E), [m.value for m in a.E]",
        "def f(x: a.E) -> a.E: return x == a.E.B",
        "x: a.E = a.E.B",
        "Y = f(a=1), b.a, a.other(2)",
        "from a import F",
        "E = {'A': 1}",
        "class E: pass",
    ] {
        let text = format!("import a\n{code}\nX = a.E['A']\n");
        assert_reader_finds(&text, "a.E['A']", 3);
    }
    let text = "import a\n\n\ndef f(x):\n    match x:\n        case a.E.B:\n            return 1\n\n\nX = a.E['A']\n";
    assert_reader_finds(text, "a.E['A']", 10);
}

/// The line is that of the merged file, not of the side that added the lookup.
#[test]
fn names_the_line_in_the_merge() {
    let removed = without(HOME, "A = ");
    let base = "import a\n\nY = 1\nW = 2\nV = 3\nZ = 4\n";
    let longer = base.replace("Y = 1\n", "Y = 1\nY2 = 1\n");
    let read = format!("{base}X = a.E['A']\n");
    let files = [
        ("a.py", HOME, removed.as_str(), HOME),
        ("u.py", base, longer.as_str(), read.as_str()),
    ];
    assert_finds("merged line", &files, "u.py", "a.E['A']", 8);
}

#[test]
fn silent_for_an_unclear_enum() {
    for home in [
        format!("{HOME}\n    @classmethod\n    def _missing_(cls, value):\n        return cls.B\n"),
        HOME.replace("(Enum)", "(Enum, metaclass=M)"),
        HOME.replace("(Enum)", "(Base)"),
        HOME.replace("(Enum)", "(Base, Enum)"),
        HOME.replace("from enum", "from aenum"),
    ] {
        assert_ne!(home, HOME);
        let removed = without(&home, "A = ");
        for lookup in ["a.E['A']", "a.E('a')"] {
            let text = reader(lookup);
            let files = [
                ("a.py", home.as_str(), removed.as_str(), home.as_str()),
                ("u.py", NO_USE, NO_USE, text.as_str()),
            ];
            assert_silent(&home, &files);
        }
    }
}

#[test]
fn silent_for_a_lookup_that_may_fail() {
    for body in [
        "def f():\n    try:\n        return a.E['A']\n    except KeyError:\n        return None\n",
        "def f():\n    try:\n        return a.E('a')\n    except ValueError:\n        return None\n",
        "def test():\n    with pytest.raises(KeyError):\n        a.E['A']\n",
        "def test():\n    with pytest.raises(ValueError):\n        a.E('a')\n",
        "f = lambda: a.E['A']\n",
        "@pytest.mark.xfail\ndef test():\n    a.E['A']\n",
        "pytestmark = pytest.mark.skip\n\n\ndef test():\n    a.E['A']\n",
    ] {
        assert_silent_reader(&format!("import a\n\n\n{body}"));
    }
}

#[test]
fn silent_while_another_member_has_the_value() {
    let home = format!("{HOME}    C = 'a'\n");
    let removed = without(&home, "A = ");
    let text = reader("a.E('a')");
    let files = [
        ("a.py", home.as_str(), removed.as_str(), home.as_str()),
        ("u.py", NO_USE, NO_USE, text.as_str()),
    ];
    assert_silent("alias", &files);
}

#[test]
fn silent_when_the_merge_did_not_break_it() {
    let removed = without(HOME, "A = ");
    for lookup in ["a.E['A']", "a.E('a')"] {
        let text = reader(lookup);
        let home = ("a.py", HOME, removed.as_str(), HOME);
        // Broken on the removing side already.
        let more = format!("{text}\n\nX = {lookup}\n");
        let files = [home, ("u.py", text.as_str(), text.as_str(), more.as_str())];
        assert_silent("already broken", &files);
        // One side did both.
        assert_silent("one side", &[home, ("u.py", NO_USE, &text, NO_USE)]);
        // Both sides removed it.
        let both = ("a.py", HOME, removed.as_str(), removed.as_str());
        assert_silent("both", &[both, ("u.py", NO_USE, NO_USE, &text)]);
    }
}

#[test]
fn silent_when_the_module_or_the_enum_may_be_changed() {
    for body in [
        "def f(a):\n    return a.E['A']\n",
        "a = make()\nX = a.E['A']\n",
        "a.E = Y\nX = a.E['A']\n",
        "a.other = Y\nX = a.E['A']\n",
        "del a.E\nX = a.E['A']\n",
        "extend(a)\nX = a.E['A']\n",
        "extend(a.E)\nX = a.E['A']\n",
        "m = a\nX = a.E['A']\n",
        "patch('a.E')\nX = a.E['A']\n",
        "patch('u.a')\nX = a.E['A']\n",
        "from b import a\nX = a.E['A']\n",
        "from c import *\nX = a.E['A']\n",
        "def f():\n    import a\n    return a.E['A']\n",
    ] {
        assert_silent_reader(&format!("import a\n\n{body}"));
    }
}

#[test]
fn silent_for_code_that_is_no_sure_lookup() {
    for body in [
        "X = a.E['A'] if 'A' in a.E else None\n",
        "X = a.E['A'] if 'A' in [m.name for m in a.E] else None\n",
        "def f(name):\n    return a.E[name]\n",
        "X = a.E['B'], a.E('b'), a.E('A'), a.E['a'], a.E['A',]\n",
        "X = b.a.E['A'], b.E['A'], a.b.E['A'], a().E['A']\n",
        "x: a.E['A'] = None\n",
    ] {
        assert_silent_reader(&format!("import a\n\n{body}"));
    }
}

/// The limits that the module's doc comment names.
#[test]
fn silent_for_other_imports() {
    for text in [
        "import a as m\n\nX = m.E['A']\n",
        "from p import a\n\nX = a.E['A']\n",
        "import p.a\n\nX = p.a.E['A']\n",
        "def f():\n    import a\n\n    return a.E['A']\n",
        "if X:\n    import a\nX = a.E['A']\n",
        "import a\nfrom a import E\n\nX = a.E['A']\n",
    ] {
        assert_silent_reader(text);
    }
    // `import a` in a package is no import of its own module `a`.
    let removed = without(HOME, "A = ");
    let text = reader("a.E['A']");
    let files = [
        ("p/a.py", HOME, removed.as_str(), HOME),
        ("p/u.py", NO_USE, NO_USE, text.as_str()),
    ];
    assert_silent("package", &files);
}
