//! `yonk check` reports a key both sides add to one JSON or YAML mapping: git
//! merges the two additions cleanly and the file holds the key twice.

use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind};
use yonk_core::line::{merge_lines, Labels};

const YAML: &str = "a.yaml";
const JSON: &str = "a.json";

type Case = [String; 3];

fn versions<'a>(
    path: &'a str,
    [base, ours, theirs]: [&'a str; 3],
    merged: &'a str,
) -> Vec<Finding> {
    check_merge(&[FileVersions {
        path,
        base,
        ours,
        theirs,
        merged,
    }])
}

/// Git's merge of the case in both side orders, with the findings for it.
fn both_orders(name: &str, path: &str, case: &Case) -> Vec<(String, Vec<Finding>)> {
    let [b, o, t] = case.each_ref().map(String::as_str);
    [[b, o, t], [b, t, o]]
        .into_iter()
        .map(|sides| {
            let lm = merge_lines(sides[0], sides[1], sides[2], &Labels::default());
            assert!(lm.is_clean(), "{name}: git is clean\n{}", lm.text);
            let findings = versions(path, sides, &lm.text);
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

fn assert_reported(name: &str, path: &str, case: &Case, symbol: &str, lines: [usize; 2]) {
    for (merged, findings) in both_orders(name, path, case) {
        let [f] = &findings[..] else {
            panic!("{name}, {path}: {findings:?}\n{merged}");
        };
        assert_eq!(f.kind, FindingKind::DuplicateDefinition, "{name}");
        assert_eq!(f.path.as_deref(), Some(path), "{name}");
        assert_eq!(f.symbol, symbol, "{name}");
        assert_eq!(f.side, None, "{name}");
        assert_eq!(
            f.message,
            format!(
                "the merged file has the key `{symbol}` 2 times in one mapping (lines {} and {}); \
                 most parsers keep only one value",
                lines[0], lines[1]
            ),
            "{name}"
        );
    }
}

fn assert_silent(name: &str, path: &str, case: &Case) {
    for (merged, findings) in both_orders(name, path, case) {
        assert_eq!(findings, [], "{name}, {path}\n{merged}");
    }
}

const TOP: &str = "b: b2\nc: c3\nd: d4\ne: e5\n";
const NESTED: &str = "  b: b2\n  c: c3\n  d: d4\n  e: e5\n";
const DEEPER: &str = "    b: b2\n    c: c3\n    d: d4\n    e: e5\n";

/// The bead's YAML case.
fn nested() -> Case {
    case("root:\n", "  n: n1\n", NESTED, "  n: n9\n", "")
}

/// The bead's JSON case.
fn nested_json() -> Case {
    let body = "    \"b\": 2,\n    \"c\": 3,\n    \"d\": 4,\n";
    [
        format!("{{\n  \"root\": {{\n{body}    \"e\": 5\n  }}\n}}\n"),
        format!("{{\n  \"root\": {{\n    \"n\": 1,\n{body}    \"e\": 5\n  }}\n}}\n"),
        format!("{{\n  \"root\": {{\n{body}    \"e\": 5,\n    \"n\": 9\n  }}\n}}\n"),
    ]
}

#[test]
fn a_yaml_key_added_twice_is_reported() {
    let crlf = nested().map(|s| s.replace('\n', "\r\n"));
    let job = "  n:\n    runs-on: x\n";
    let jobs = "  b:\n    runs-on: x\n  c:\n    runs-on: x\n  d:\n    runs-on: x\n";
    let workflow = case("on: push\njobs:\n", job, jobs, job, "");
    let item = case(
        "root:\n  - id: 1\n",
        "    n: n1\n",
        DEEPER,
        "    n: n9\n",
        "  - id: 2\n    n: other\n",
    );
    let cases = [
        ("nested", nested(), "root.n", [2, 7]),
        ("crlf", crlf, "root.n", [2, 7]),
        (
            "top level",
            case("", "n: n1\n", TOP, "n: n9\n", ""),
            "n",
            [1, 6],
        ),
        ("workflow", workflow, "jobs.n", [3, 11]),
        ("one list item", item, "root.n", [3, 8]),
        (
            "quoted and plain",
            case("root:\n", "  n: n1\n", NESTED, "  \"n\": n9\n", ""),
            "root.n",
            [2, 7],
        ),
        (
            "equal values",
            case("root:\n", "  n: n1\n", NESTED, "  n: n1\n", ""),
            "root.n",
            [2, 7],
        ),
        (
            "anchor and merge key",
            case(
                "x: &x\n  k: 1\nroot:\n  <<: *x\n",
                "  n: n1\n",
                NESTED,
                "  n: n9\n",
                "",
            ),
            "root.n",
            [5, 10],
        ),
        (
            "after block text",
            case(
                "t: &a |\n  k: 1\n  k: 1\nroot:\n",
                "  n: 1\n",
                NESTED,
                "  n: 9\n",
                "",
            ),
            "root.n",
            [5, 10],
        ),
    ];
    for (name, case, symbol, lines) in &cases {
        for path in [YAML, ".github/workflows/x.yml"] {
            assert_reported(name, path, case, symbol, *lines);
        }
    }
}

#[test]
fn a_json_key_added_twice_is_reported() {
    let top = nested_json().map(|s| s.replace("{\n  \"root\": {", "{").replace("  }\n}", "}"));
    let crlf = nested_json().map(|s| s.replace('\n', "\r\n"));
    let commented = nested_json().map(|s| s.replace("\"b\": 2,", "\"b\": 2, // two\n /* b */"));
    let equal = nested_json().map(|s| s.replace("\"n\": 9", "\"n\": 1"));
    let in_list = nested_json().map(|s| {
        s.replace("\"root\": {", "\"root\": [{\"n\": 0}, {")
            .replace("  }\n}", "  }]\n}")
    });
    let cases = [
        ("nested", nested_json(), "root.n", [3, 8]),
        ("top level", top, "n", [2, 7]),
        ("crlf", crlf, "root.n", [3, 8]),
        ("comments", commented, "root.n", [3, 9]),
        ("equal values", equal, "root.n", [3, 8]),
        ("one list item", in_list, "root.n", [3, 8]),
    ];
    for (name, case, symbol, lines) in &cases {
        for path in [JSON, "tsconfig.jsonc"] {
            assert_reported(name, path, case, symbol, *lines);
        }
    }
}

#[test]
fn other_yaml_merges_are_silent() {
    let twice = |head: &str, tail: &str| case(head, "  n: n1\n", NESTED, "  n: n9\n", tail);
    let two_docs = "a: 1\nb: 1\n---\na: 1\nb: 1\n";
    let cases = [
        (
            "two mappings",
            case(
                "x:\n",
                "  n: 1\n",
                "  a: 1\n  b: 1\ny:\n  a: 1\n  b: 1\n",
                "  n: 2\n",
                "z: 1\n",
            ),
        ),
        (
            "two list items",
            case(
                "l:\n",
                "- n: 1\n  k: 1\n",
                "- a: 1\n  b: 1\n- a: 2\n  b: 2\n",
                "  n: 2\n",
                "",
            ),
        ),
        ("two documents", case("", "n: 1\n", two_docs, "n: 2\n", "")),
        (
            "base repeats the key",
            case("n: 1\nn: 2\n", "o: 1\n", TOP, "t: 1\n", ""),
        ),
        (
            "one side repeats the key",
            case("", "n: 1\nn: 2\n", TOP, "t: 1\n", ""),
        ),
        (
            "one side repeats the key the other adds",
            case("", "n: 1\nn: 2\n", TOP, "n: 3\n", ""),
        ),
        (
            "merge keys",
            case("root:\n", "  <<: *x\n", NESTED, "  <<: *y\n", ""),
        ),
        ("block text", twice("k: |\n", "z: 1\n")),
        ("block text with an anchor", twice("k: &a |\n", "z: 1\n")),
        ("folded text in a list", twice("- >-\n", "- z\n")),
        ("a tab", twice("k:\n\t- 1\nroot:\n", "")),
        (
            "template branches",
            twice("root:\n  {{ if .x }}\n", "  {{ end }}\n"),
        ),
    ];
    for (name, case) in &cases {
        assert_silent(name, YAML, case);
    }
}

#[test]
fn other_json_merges_are_silent() {
    let note = nested_json().map(|s| s.replace("\"n\"", "\"//\""));
    let broken = nested_json().map(|s| s.replace("\"c\": 3,", "\"c\" 3,"));
    let base_repeats = nested_json().map(|s| s.replace("\"c\": 3,", "\"n\": 3, \"n\": 4,"));
    let [b, o, t] = nested_json();
    let side_repeats = [b, o.replace("\"n\": 1,", "\"n\": 1, \"n\": 2,"), t];
    // Ours adds the key to the first mapping, theirs to the second.
    let two = |open: &str, mid: &str, close: &str| {
        let of = |x: &str, y: &str| {
            format!("{open}\n{x}\"a\": 1,\n\"b\": 1\n{mid}\n\"a\": 2,\n{y}\"b\": 2\n{close}\n")
        };
        [of("", ""), of("\"n\": 1,\n", ""), of("", "\"n\": 2,\n")]
    };
    let cases = [
        ("npm comments", note),
        ("broken", broken),
        ("base repeats the key", base_repeats),
        ("one side repeats the key", side_repeats),
        ("two mappings", two("{\"x\": {", "}, \"y\": {", "}}")),
        ("two list items", two("[{", "}, {", "}]")),
    ];
    for (name, case) in &cases {
        assert_silent(name, JSON, case);
    }
}

#[test]
fn conflict_markers_are_silent() {
    let case = nested();
    let sides = case.each_ref().map(String::as_str);
    let merged = "<<<<<<< ours\nroot:\n  n: n1\n  n: n9\n=======\nroot:\n>>>>>>> theirs\n";
    assert_eq!(versions(YAML, sides, merged), []);
}

/// The same texts in a file of another type (the module's own test covers
/// that the type is decided from the path alone).
#[test]
fn other_files_are_not_checked() {
    for path in ["a.txt", "a.toml", "yaml"] {
        assert_silent("nested", path, &nested());
        assert_silent("nested json", path, &nested_json());
    }
}

#[test]
fn odd_input_never_panics() {
    let deep = "[".repeat(10_000);
    let odd = [
        "",
        "\n",
        "-",
        "- ",
        "---",
        "--- a",
        "- - |",
        "- - |\n  x",
        "a: [",
        "a: {\n b: '",
        "[",
        "]",
        "|",
        "a: >",
        "é: 1\né: 2",
        "- é: ü\n  é: 1\n",
        "\"",
        "'a': \"\\",
        "a:\r\n  b: 1\r",
        ":",
        "? a",
        "<%",
        "{{",
        "\t",
        "a: 1\n   b: 1\n  c: 1\n d: 1",
        "…",
        "%",
        "...",
        "- -\n -\n",
        "{",
        "{\"a",
        "{\"a\\",
        "{\"a\\é",
        "/",
        "/é",
        "[[",
        "{\"é\":1,\"é\":2}",
        "a: 1\na: 2",
        "&",
        "!é",
        "\u{feff}",
        "'",
        "''",
        "'''",
        &deep,
    ];
    for path in [JSON, YAML] {
        for merged in odd {
            for side in odd {
                versions(path, [side, "", ""], merged);
                versions(path, ["", side, merged], &format!("{side}{merged}"));
                versions(path, ["", side, merged], &format!("{side}\n{merged}"));
            }
        }
    }
}
