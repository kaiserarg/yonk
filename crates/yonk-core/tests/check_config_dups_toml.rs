//! `yonk check` reports a key both sides add to one TOML table: git merges
//! the two additions cleanly and no parser reads the file.

use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind};
use yonk_core::line::{merge_lines, Labels};

const PATH: &str = "pyproject.toml";

type Case = [String; 3];

fn versions([base, ours, theirs]: [&str; 3], merged: &str) -> Vec<Finding> {
    check_merge(&[FileVersions {
        path: PATH,
        base,
        ours,
        theirs,
        merged,
    }])
}

/// Git's merge of the case in both side orders, with the findings for it.
fn both_orders(name: &str, case: &Case) -> Vec<(String, Vec<Finding>)> {
    let [b, o, t] = case.each_ref().map(String::as_str);
    [[b, o, t], [b, t, o]]
        .into_iter()
        .map(|sides| {
            let lm = merge_lines(sides[0], sides[1], sides[2], &Labels::default());
            assert!(lm.is_clean(), "{name}: git is clean\n{}", lm.text);
            let findings = versions(sides, &lm.text);
            (lm.text, findings)
        })
        .collect()
}

/// `head`, `body` and `tail`; ours adds `x` before the body, theirs `y` after.
fn case(head: &str, x: &str, body: &str, y: &str, tail: &str) -> Case {
    [
        format!("{head}{body}{tail}"),
        format!("{head}{x}{body}{tail}"),
        format!("{head}{body}{y}{tail}"),
    ]
}

fn assert_reported(name: &str, case: &Case, symbol: &str, lines: [usize; 2]) {
    for (merged, findings) in both_orders(name, case) {
        let [f] = &findings[..] else {
            panic!("{name}: {findings:?}\n{merged}");
        };
        assert_eq!(f.kind, FindingKind::DuplicateDefinition, "{name}");
        assert_eq!(f.path.as_deref(), Some(PATH), "{name}");
        assert_eq!(f.symbol, symbol, "{name}");
        assert_eq!(f.side, None, "{name}");
        assert_eq!(
            f.message,
            format!(
                "the merged file has the key `{symbol}` 2 times in one table (lines {} and {}); \
                 TOML parsers reject the file",
                lines[0], lines[1]
            ),
            "{name}"
        );
    }
}

fn assert_silent(name: &str, case: &Case) {
    for (merged, findings) in both_orders(name, case) {
        assert_eq!(findings, [], "{name}\n{merged}");
    }
}

const BODY: &str = "b = 2\nc = 3\nd = 4\ne = 5\n";

/// The bead's case.
fn license() -> Case {
    case(
        "[project]\n",
        "license = \"MIT\"\n",
        "name = \"x\"\nversion = \"1\"\ndescription = \"d\"\nreadme = \"r\"\nkeywords = []\n",
        "license = \"Apache-2.0\"\n",
        "",
    )
}

/// Both sides add `n` to the table `head` opens.
fn twice(head: &str, tail: &str) -> Case {
    case(head, "n = 1\n", BODY, "n = 9\n", tail)
}

#[test]
fn a_key_added_twice_is_reported() {
    let table = "[tool.x]\nn = 1\nm = 2\n\n";
    let tables = "[a]\nb = 1\nc = 1\n\n[d]\ne = 1\n\n";
    let cases = [
        ("the bead's case", license(), "project.license", [2, 8]),
        (
            "crlf",
            license().map(|s| s.replace('\n', "\r\n")),
            "project.license",
            [2, 8],
        ),
        ("root key", twice("", "[t]\nn = 1\n"), "n", [1, 6]),
        (
            "equal values",
            case("[t]\n", "n = 1\n", BODY, "n = 1\n", ""),
            "t.n",
            [2, 7],
        ),
        (
            "quoted and bare",
            case("[t]\n", "n = 1\n", BODY, "\"n\" = 1\n", ""),
            "t.n",
            [2, 7],
        ),
        (
            "dotted key",
            case("[t]\n", "n.m = 1\n", BODY, "n.m = 2\n", ""),
            "t.n.m",
            [2, 7],
        ),
        (
            "one entry of an array of tables",
            twice("[[x]]\nn = 0\n[[x]]\n", "[[x]]\nn = 3\n"),
            "x.n",
            [4, 9],
        ),
        // One finding, not one for each key under it.
        (
            "a whole table",
            case("", table, tables, table, "[z]\n"),
            "tool.x",
            [1, 12],
        ),
        (
            "after a multi-line string",
            twice("s = \"\"\"\nn = 1\n[\"\"\"\n[t]\n", ""),
            "t.n",
            [5, 10],
        ),
    ];
    for (name, case, symbol, lines) in &cases {
        assert_reported(name, case, symbol, *lines);
    }
}

#[test]
fn two_tables_are_silent() {
    assert_silent("two tables", &twice("[t]\n", "").map(|s| s.replace("d = 4", "[u]")));
    assert_silent("a table in it", &twice("[t]\n", "").map(|s| s.replace("d = 4", "[t.u]")));
}

#[test]
fn two_entries_of_an_array_of_tables_are_silent() {
    assert_silent("entries", &twice("[[x]]\n", "").map(|s| s.replace("d = 4", "[[x]]")));
    let sub = "[x.y]\nn = 1\n";
    let entries = "[[x]]\na = 1\nb = 1\nc = 1\n";
    assert_silent("a table in each", &case("[[x]]\n", sub, entries, sub, ""));
}

#[test]
fn dotted_keys_that_extend_one_table_are_silent() {
    assert_silent("dotted", &case("[t]\n", "n.a = 1\n", BODY, "n.b = 1\n", ""));
    assert_silent("quoted dot", &case("[t]\n", "n.a = 1\n", BODY, "\"n.a\" = 1\n", ""));
}

#[test]
fn text_of_multi_line_strings_is_silent() {
    for quotes in ["\"\"\"", "'''"] {
        let case = twice(&format!("s = {quotes}\n"), &format!("{quotes}\nz = 1\n"));
        assert_silent(quotes, &case);
    }
}

#[test]
fn files_the_reader_cannot_follow_are_silent() {
    let cases = [
        ("unclosed string", twice("[t]\n", "s = \"\"\"\n")),
        ("unclosed array", twice("[t]\n", "s = [\n")),
        ("template comment", twice("[t]\n# {% if x %}\n", "# {% endif %}\n")),
        ("template line", twice("[t]\n{% if x %}\n", "{% endif %}\n")),
        ("escaped key", twice("[t]\n\"\\u0061\" = 1\n", "")),
        ("no value", twice("[t]\na =\n", "")),
    ];
    for (name, case) in &cases {
        assert_silent(name, case);
    }
}

#[test]
fn a_key_on_one_side_or_repeated_before_is_silent() {
    let cases = [
        ("one side adds it", case("[t]\n", "n = 1\n", BODY, "", "")),
        (
            "one side adds it, the other another key",
            case("[t]\n", "n = 1\n", BODY, "m = 1\n", ""),
        ),
        (
            "base repeats it",
            case("[t]\nn = 1\nn = 2\n", "o = 1\n", BODY, "p = 1\n", ""),
        ),
        (
            "one side repeats it",
            case("[t]\n", "n = 1\nn = 2\n", BODY, "p = 1\n", ""),
        ),
        (
            "one side repeats it, the other adds it",
            case("[t]\n", "n = 1\nn = 2\n", BODY, "n = 3\n", ""),
        ),
    ];
    for (name, case) in &cases {
        assert_silent(name, case);
    }
}

#[test]
fn odd_input_never_panics() {
    let deep = "[".repeat(10_000);
    let dotted = "a.".repeat(10_000);
    let odd = [
        "",
        "\n",
        "\r",
        "[",
        "[[",
        "[a",
        "[a]",
        "[[a]]",
        "[a]]",
        "a",
        "a.",
        "a=",
        "a=1",
        "a=1\na=2",
        "a=[",
        "a=]",
        "a={",
        "a=é",
        "\"",
        "\"é\"=1",
        "'",
        "\"\"\"",
        "'''",
        "a=\"\"\"é\"\"",
        "a=\"\\",
        "a=\"é\\é",
        "a=\"\"\"\\é",
        "é=1",
        "#",
        "#é",
        "=",
        "\u{feff}",
        &deep,
        &dotted,
    ];
    for merged in odd {
        for side in odd {
            versions([side, "", ""], merged);
            versions(["", side, merged], &format!("{side}{merged}"));
            versions(["", side, merged], &format!("{side}\n{merged}"));
        }
    }
}
