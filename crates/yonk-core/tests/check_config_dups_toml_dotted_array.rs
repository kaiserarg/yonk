//! `yonk check` reports a TOML key one side adds that clashes with a dotted
//! key (`a = 1` with `a.b = 2`) or an array of tables (`[[a]]`) the other side
//! adds: git merges the two cleanly and no parser reads the file.

use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind};
use yonk_core::line::{merge_lines, Labels};

const PATH: &str = "x.toml";
/// Lines that keep the two sides' changes apart.
const BODY: &str = "z = 1\ny = 2\nw = 3\nv = 4\nu = 5\n";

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

/// Ours adds `x` at the start of `[t]`, theirs `y` at its end.
fn in_table(x: &str, y: &str) -> Case {
    case("[t]\n", x, BODY, y, "")
}

/// Ours adds `x` at the start of the file, theirs `y` at its end.
fn at_root(x: &str, y: &str) -> Case {
    case("", x, BODY, y, "")
}

/// One finding for `symbol`, whose message is `clash` between fixed words.
fn assert_reported(name: &str, case: &Case, symbol: &str, clash: &str) {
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
            format!("the merged file has {clash}; TOML parsers reject the file"),
            "{name}\n{merged}"
        );
    }
}

fn assert_silent(name: &str, case: &Case) {
    for (merged, findings) in both_orders(name, case) {
        assert_eq!(findings, [], "{name}\n{merged}");
    }
}

#[test]
fn a_key_against_a_dotted_key_is_reported() {
    let inline = || in_table("a = 1\n", "a.b = 2\n");
    let in_t = "the key `t.a` (line 2) and the key `t.a.b` (line 8)";
    let cases = [
        ("toml-inline", inline(), "t.a", in_t),
        (
            "crlf",
            inline().map(|s| s.replace('\n', "\r\n")),
            "t.a",
            in_t,
        ),
        ("quoted", in_table("\"a\" = 1\n", "a.b = 2\n"), "t.a", in_t),
        (
            "inline table",
            in_table("a = {x = 1}\n", "a.b = 2\n"),
            "t.a",
            in_t,
        ),
        (
            "two dotted keys",
            in_table("a = 1\n", "a.b = 2\na.c = 3\n"),
            "t.a",
            in_t,
        ),
        (
            "the dotted key first",
            in_table("a.b = 2\n", "a = 1\n"),
            "t.a",
            "the key `t.a` (line 8) and the key `t.a.b` (line 2)",
        ),
        (
            "at the root",
            at_root("a = 1\n", "a.b = 2\n"),
            "a",
            "the key `a` (line 1) and the key `a.b` (line 7)",
        ),
        (
            "both dotted",
            at_root("a.b = 1\n", "a.b.c = 2\n"),
            "a.b",
            "the key `a.b` (line 1) and the key `a.b.c` (line 7)",
        ),
        (
            "in one entry of an array of tables",
            case("[[x]]\n", "a = 1\n", BODY, "a.b = 2\n", "[[x]]\nq = 1\n"),
            "x.a",
            "the key `x.a` (line 2) and the key `x.a.b` (line 8)",
        ),
    ];
    for (name, case, symbol, clash) in &cases {
        assert_reported(name, case, symbol, clash);
    }
}

#[test]
fn a_key_against_an_array_of_tables_is_reported() {
    let deep = || at_root("a = 1\n", "\n[[a]]\nq = 1\n");
    let at_8 = "the key `a` (line 1) and the array of tables `[[a]]` (line 8)";
    let cases = [
        ("toml-deep", deep(), "a", at_8),
        ("crlf", deep().map(|s| s.replace('\n', "\r\n")), "a", at_8),
        (
            "quoted",
            at_root("\"a\" = 1\n", "\n[['a']]\nq = 1\n"),
            "a",
            at_8,
        ),
        (
            "two entries",
            at_root("a = 1\n", "\n[[a]]\nq = 1\n[[a]]\nq = 2\n"),
            "a",
            at_8,
        ),
        (
            "a dotted key",
            at_root("a.b = 2\n", "\n[[a]]\nq = 1\n"),
            "a",
            "the key `a.b` (line 1) and the array of tables `[[a]]` (line 8)",
        ),
        (
            "below a table",
            in_table("a = 1\n", "\n[[t.a]]\nq = 1\n"),
            "t.a",
            "the key `t.a` (line 2) and the array of tables `[[t.a]]` (line 9)",
        ),
        (
            "the array first",
            case(
                "",
                "[[t.a]]\nq = 1\n",
                &format!("[t]\n{BODY}"),
                "a = 1\n",
                "",
            ),
            "t.a",
            "the key `t.a` (line 9) and the array of tables `[[t.a]]` (line 1)",
        ),
    ];
    for (name, case, symbol, clash) in &cases {
        assert_reported(name, case, symbol, clash);
    }
}

#[test]
fn valid_toml_is_silent() {
    let entry = format!("{BODY}[[x]]\n");
    let table = format!("{BODY}[u]\n");
    let text = |q: &str| {
        case(
            "",
            "a = 1\n",
            &format!("{BODY}s = {q}\nk\n"),
            "a.b = 2\n[[a]]\n",
            &format!("{q}\n"),
        )
    };
    let cases = [
        ("one shared table", in_table("a.b = 2\n", "a.c = 3\n")),
        (
            "two tables",
            case("[t]\n", "a = 1\n", &table, "a.b = 2\n", ""),
        ),
        (
            "a table's array",
            case("[t]\n", "a = 1\n", &table, "[[a]]\nq = 1\n", ""),
        ),
        (
            "two entries",
            case("[[x]]\n", "a = 1\n", &entry, "a.b = 2\n", ""),
        ),
        (
            "an array below another entry",
            case("[[x]]\n", "y1 = 1\n", &entry, "[[x.y1]]\nq = 1\n", ""),
        ),
        (
            "entries of one array",
            at_root("[[a]]\nq = 1\n", "[[a]]\nq = 1\n"),
        ),
        ("a quoted dot", in_table("\"a.b\" = 1\n", "a.c = 2\n")),
        (
            "a quoted dot, same words",
            in_table("\"a.b\" = 1\n", "a.b = 2\n"),
        ),
        ("a longer name", in_table("ab = 1\n", "a.b = 2\n")),
        (
            "an array with a longer name",
            at_root("a = 1\n", "[[ab]]\nq = 1\n"),
        ),
        ("a \"\"\" string", text("\"\"\"")),
        ("a ''' string", text("'''")),
    ];
    for (name, case) in &cases {
        assert_silent(name, case);
    }
}

#[test]
fn a_clash_on_one_side_or_from_before_is_silent() {
    for (kind, other) in [("dotted", "a.b = 2\n"), ("array", "[[a]]\nq = 1\n")] {
        let both = format!("a = 1\n{other}");
        // Both sides change something, so git's merge is none of the inputs.
        let cases = [
            ("base has it", case(&both, "e = 1\n", BODY, "f = 1\n", "")),
            ("one side adds both", at_root(&both, "[k]\nf = 1\n")),
            ("only the short key", at_root("a = 1\n", "f = 1\n")),
            ("only the other half", at_root("f = 1\n", other)),
        ];
        for (name, case) in &cases {
            assert_silent(&format!("{kind}: {name}"), case);
        }
    }
}

#[test]
fn files_the_reader_cannot_follow_are_silent() {
    for other in ["a.b = 2\n", "[[a]]\nq = 1\n"] {
        for line in ["{% if x %}\n", "s = \"\"\"\n"] {
            let name = format!("{other:?} {line:?}");
            let case = at_root("a = 1\n", other);
            assert_silent(&name, &case.clone().map(|s| format!("{s}{BODY}[e]\n{line}")));
            // Only one input can't be read, and the merged file can.
            let [b, o, t] = case.each_ref().map(String::as_str);
            let merged = merge_lines(b, o, t, &Labels::default()).text;
            assert_eq!(versions([b, o, t], &merged).len(), 1, "{name}");
            let bad = format!("{b}{line}");
            assert_eq!(versions([&bad, o, t], &merged), [], "{name}");
            assert_eq!(versions([b, &bad, t], &merged), [], "{name}");
            assert_eq!(versions([b, o, &bad], &merged), [], "{name}");
        }
    }
}

#[test]
fn odd_input_never_panics() {
    let dotted = format!("a = 1\n{}a = 1\n[[a]]\n", "a.".repeat(10_000));
    let odd = [
        "",
        "a=1\na.",
        "a=1\na.=2",
        "\"\"=1\n\"\".b=2",
        "\"\"=1\n[[\"\"]]",
        "a=1\n[[a",
        "a=1\n[[a]",
        "a=1\n[[a]]",
        "[[a]]\na=1",
        "[[a]]\n[a]\n[[a.a]]\na=1\na.a=1",
        "\"é\"=1\n\"é\".b=2",
        &dotted,
    ];
    for merged in odd {
        for side in odd {
            versions([side, "", ""], merged);
            versions(["", side, merged], &format!("{side}\n{merged}"));
        }
    }
}
