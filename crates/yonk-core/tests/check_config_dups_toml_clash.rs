//! `yonk check` reports a TOML key one side adds that clashes with a `[table]`
//! the other side adds: git merges the two cleanly and no parser reads the
//! file.

use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind};
use yonk_core::line::{merge_lines, Labels};

const PATH: &str = "c.toml";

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

/// One finding: the key `key` on `lines[0]`, the header of `table` on `lines[1]`.
fn assert_reported(name: &str, case: &Case, key: &str, table: &str, lines: [usize; 2]) {
    for (merged, findings) in both_orders(name, case) {
        let [f] = &findings[..] else {
            panic!("{name}: {findings:?}\n{merged}");
        };
        assert_eq!(f.kind, FindingKind::DuplicateDefinition, "{name}");
        assert_eq!(f.path.as_deref(), Some(PATH), "{name}");
        assert_eq!(f.symbol, table, "{name}");
        assert_eq!(f.side, None, "{name}");
        assert_eq!(
            f.message,
            format!(
                "the merged file has the key `{key}` (line {}) and the table `[{table}]` \
                 (line {}); TOML parsers reject the file",
                lines[0], lines[1]
            ),
            "{name}\n{merged}"
        );
    }
}

fn assert_silent(name: &str, case: &Case) {
    for (merged, findings) in both_orders(name, case) {
        assert_eq!(findings, [], "{name}\n{merged}");
    }
}

/// The bead's cases: `key` under `[tool]`, and `[tool.lint]` with `inner`.
fn bead(key: &str, inner: &str) -> Case {
    case(
        "name = \"x\"\n\n\n[tool]\na = 1\n",
        key,
        "\n\n[z]\nb = 1\n",
        &format!("\n[tool.lint]\n{inner}"),
        "",
    )
}

/// Ours adds `key` to `[tool]`, theirs adds the lines `table` at the end.
fn tool(key: &str, table: &str) -> Case {
    case("[tool]\na = 1\n", key, "\n[z]\nb = 1\nc = 1\n", table, "")
}

#[test]
fn a_key_against_a_table_is_reported() {
    let plain = || bead("lint = \"x\"\n", "c = 1\n");
    let root = "r = 1\ns = 1\n\n[z]\nb = 1\n";
    let cases = [
        ("toml-key-table", plain(), "tool.lint", "tool.lint", [6, 12]),
        (
            "toml-dotted",
            bead("lint.c = 2\n", "d = 1\n"),
            "tool.lint.c",
            "tool.lint",
            [6, 12],
        ),
        (
            "crlf",
            plain().map(|s| s.replace('\n', "\r\n")),
            "tool.lint",
            "tool.lint",
            [6, 12],
        ),
        (
            "quoted",
            bead("\"lint\" = 1\n", "c = 1\n"),
            "tool.lint",
            "tool.lint",
            [6, 12],
        ),
        (
            "root key",
            case("", "lint = 1\n", root, "[lint]\nc = 1\n", ""),
            "lint",
            "lint",
            [1, 7],
        ),
        (
            "dotted root key",
            case("", "tool.lint = 1\n", root, "[tool]\nc = 1\n", ""),
            "tool.lint",
            "tool",
            [1, 7],
        ),
        (
            "the table first",
            case("", "[tool.lint]\nc = 1\n", "[z]\nb = 1\n[tool]\na = 1\n", "lint = 1\n", ""),
            "tool.lint",
            "tool.lint",
            [7, 1],
        ),
        (
            "two dotted keys",
            tool("lint.c = 1\nlint.d = 1\n", "[tool.lint]\ne = 1\n"),
            "tool.lint.c",
            "tool.lint",
            [3, 9],
        ),
    ];
    for (name, case, key, table, lines) in &cases {
        assert_reported(name, case, key, table, *lines);
    }
}

#[test]
fn valid_toml_is_silent() {
    let z = "[z]\nb = 1\nc = 1\n";
    let entries = "[[x]]\na = 1\n[[x]]\nb = 1\n";
    let cases = [
        ("[a.b] before [a]", case("", "[a.b]\nc = 1\n", z, "[a]\nd = 1\n", "")),
        ("[a.b] after [a]", case("", "[a]\nd = 1\n", z, "[a.b]\nc = 1\n", "")),
        (
            "two entries of an array of tables",
            case("[[x]]\n", "y = 1\n", entries, "[x.y]\nc = 1\n", ""),
        ),
        (
            "a table in what a dotted key defines",
            tool("lint.c = 2\n", "[tool.lint.sub]\nd = 1\n"),
        ),
        ("a longer name", tool("linter = 1\n", "[tool.lint]\nd = 1\n")),
        (
            "a quoted dot",
            case("", "\"a.b\" = 1\n", "r = 1\ns = 1\n", "[a.b]\nc = 1\n", ""),
        ),
        (
            "another table",
            case("[z]\n", "lint = 1\n", "b = 1\nc = 1\n", "[tool.lint]\nd = 1\n", ""),
        ),
    ];
    for (name, case) in &cases {
        assert_silent(name, case);
    }
}

#[test]
fn files_the_reader_cannot_follow_are_silent() {
    for (name, line) in [
        ("template line", "{% if x %}\n"),
        ("unclosed string", "s = \"\"\"\n"),
    ] {
        let mut case = tool("lint = 1\n", "[tool.lint]\nd = 1\n");
        for text in &mut case {
            text.push_str("\n[end]\n");
            text.push_str(line);
        }
        assert_silent(name, &case);
        // Only one input can't be read, and the merged file can.
        let case = tool("lint = 1\n", "[tool.lint]\nd = 1\n");
        let [b, o, t] = case.each_ref().map(String::as_str);
        let merged = merge_lines(b, o, t, &Labels::default()).text;
        assert_eq!(versions([b, o, t], &merged).len(), 1, "{name}");
        let bad = format!("{b}{line}");
        assert_eq!(versions([&bad, o, t], &merged), [], "{name}");
        assert_eq!(versions([b, &bad, t], &merged), [], "{name}");
        assert_eq!(versions([b, o, &bad], &merged), [], "{name}");
    }
}

#[test]
fn a_clash_on_one_side_or_from_before_is_silent() {
    let table = "[tool.lint]\nd = 1\n";
    let both = "[tool]\nlint = 1\n[tool.lint]\nd = 1\n";
    let z = "[z]\nb = 1\nc = 1\n";
    let cases = [
        ("only the key", tool("lint = 1\n", "")),
        ("only the table", tool("", table)),
        ("the key and another table", tool("lint = 1\n", "[tool.fmt]\nd = 1\n")),
        ("the table and another key", tool("fmt = 1\n", table)),
        ("one side adds both", case("", both, z, "", "")),
        (
            "one side adds both, the other something else",
            case("", both, z, "[y]\nd = 1\n", ""),
        ),
        (
            "base has it",
            case(both, "e = 1\n", "\n[z]\nb = 1\n", "f = 1\n", ""),
        ),
    ];
    for (name, case) in &cases {
        assert_silent(name, case);
    }
}

/// Rejected by parsers as well; the module docs list them as missed.
#[test]
fn clashes_that_are_still_missed() {
    assert_silent("deeper header", &tool("lint = 1\n", "[tool.lint.sub]\nd = 1\n"));
    assert_silent("deeper array of tables", &tool("lint = 1\n", "[[tool.lint.sub]]\nd = 1\n"));
}

#[test]
fn odd_input_never_panics() {
    let dotted = format!("{}a = 1\n[a]\n", "a.".repeat(10_000));
    let odd = [
        "",
        "\"\"=1\n[\"\"]",
        "[\"\"]\n\"\"=1\n[\"\".\"\"]",
        "\"\".\"\"=1\n[\"\"]",
        "[a.",
        "[a.]",
        "a=1\n[a",
        "a=1\n[a]",
        "\"é\".b=1\n['é']",
        "[a]\nb=1\n[a.b]\n[[a]]",
        &dotted,
    ];
    for merged in odd {
        for side in odd {
            versions([side, "", ""], merged);
            versions(["", side, merged], &format!("{side}\n{merged}"));
        }
    }
}
