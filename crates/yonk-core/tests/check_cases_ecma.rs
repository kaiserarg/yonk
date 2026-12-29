//! A `case` both sides add to one TS/JS `switch` with different bodies: git
//! merges it clean and one side's branch never runs (bead yonk-7w6v5).
use yonk_core::checks::{check, check_merge, FileVersions, Finding, FindingKind};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::Language;

const LANGS: [Language; 3] = [Language::TypeScript, Language::Tsx, Language::JavaScript];

/// The bead's file, with `one` added after `case 1` and `three` after `case 3`.
fn switch(one: &str, three: &str) -> String {
    format!(
        "function f(x) {{\n  switch (x) {{\n    case 1:\n      return a;\n{one}    case 2:\n      \
         return b;\n    case 3:\n      return c;\n{three}    default:\n      return d;\n  }}\n}}\n"
    )
}

/// `case <key>:` with `body` as its only line, none when empty.
fn case(key: &str, body: &str) -> String {
    let body = if body.is_empty() {
        String::new()
    } else {
        format!("      {body}\n")
    };
    format!("    case {key}:\n{body}")
}

fn git_merge(name: &str, base: &str, ours: &str, theirs: &str) -> String {
    let merged = merge_lines(base, ours, theirs, &Labels::default());
    assert!(merged.is_clean(), "{name}: git conflicts\n{}", merged.text);
    merged.text
}

fn duplicates(lang: Language, [base, ours, theirs, merged]: [&str; 4]) -> Vec<Finding> {
    let mut found = check(lang, base, ours, theirs, merged);
    found.retain(|f| f.kind == FindingKind::DuplicateDefinition);
    found
}

/// The symbols found on git's merged text, in both side orders.
fn assert_symbols(name: &str, base: &str, a: &str, b: &str, want: &[&str]) {
    for (ours, theirs) in [(a, b), (b, a)] {
        let merged = git_merge(name, base, ours, theirs);
        for lang in LANGS {
            let found = duplicates(lang, [base, ours, theirs, &merged]);
            let symbols: Vec<&str> = found.iter().map(|f| f.symbol.as_str()).collect();
            assert_eq!(symbols, want, "{name}, {lang:?}\n{merged}\n{found:?}");
        }
    }
}

#[test]
fn both_sides_add_a_case() {
    let base = switch("", "");
    let a = switch(&case("9", "return y;"), "");
    let b = switch("", &case("9", "return z;"));
    let merged = git_merge("bead", &base, &a, &b);
    assert_eq!(merged.matches("case 9:").count(), 2, "{merged}");
    assert_symbols("bead", &base, &a, &b, &["case 9"]);

    let found = duplicates(Language::TypeScript, [&base, &a, &b, &merged]);
    assert_eq!(
        found[0].message,
        "the merged `switch` has `case 9` twice with different bodies (lines 5 and 11); \
         only the first can match"
    );
}

/// A name, the case (key, body) each side adds, and the symbols found.
type Forms<'a> = (
    &'a str,
    (&'a str, &'a str),
    (&'a str, &'a str),
    &'a [&'a str],
);

#[test]
fn case_forms() {
    // Name, first case, second case, symbols.
    #[rustfmt::skip]
    let table: &[Forms] = &[
        ("string", ("'a'", "return y;"), ("'a'", "return z;"), &["case 'a'"]),
        ("dotted name", ("A.B", "return y;"), ("A . B", "return z;"), &["case A.B"]),
        ("this member", ("this.a.b", "return y;"), ("this.a.b", "return z;"), &["case this.a.b"]),
        ("negative", ("-1", "return y;"), ("-1", "return z;"), &["case -1"]),
        ("parentheses", ("(9)", "return y;"), ("9", "return z;"), &["case 9"]),
        ("comment", ("/* c */ 9", "return y;"), ("9", "return z;"), &["case 9"]),
        ("comment in parentheses", ("(/* c */ 9)", "return y;"), ("9", "return z;"), &["case 9"]),
        ("fallthrough", ("9", ""), ("9", "return z;"), &["case 9"]),
        ("string whitespace", ("9", "return 'a b';"), ("9", "return 'a  b';"), &["case 9"]),
        ("block", ("9", "{ return y; }"), ("9", "{ return z; }"), &["case 9"]),
        ("call", ("f()", "return y;"), ("f()", "return z;"), &[]),
        ("optional chain", ("a?.b", "return y;"), ("a?.b", "return z;"), &[]),
        ("nested optional chain", ("a?.b.c", "return y;"), ("a?.b.c", "return z;"), &[]),
        ("member of a call", ("f().b", "return y;"), ("f().b", "return z;"), &[]),
        ("subscript", ("a[0]", "return y;"), ("a[0]", "return z;"), &[]),
        ("NaN", ("NaN", "return y;"), ("NaN", "return z;"), &[]),
        ("template", ("`a`", "return y;"), ("`a`", "return z;"), &[]),
        ("sequence", ("(1, 9)", "return y;"), ("(1, 9)", "return z;"), &[]),
        ("different cases", ("8", "return y;"), ("9", "return z;"), &[]),
        ("same body", ("9", "return y;"), ("9", "return y;"), &[]),
        ("same body, comment", ("9", "return y; // c"), ("9", "return y;"), &[]),
        ("same body, whitespace", ("9", "return g(y, 1);"), ("9", "return  g( y,1 )"), &[]),
        ("same body, block", ("9", "{ return y; }"), ("9", "return y;"), &[]),
        ("same body, fallthrough", ("9", "return d;"), ("9", ""), &[]),
    ];
    let base = switch("", "");
    for (name, one, three, want) in table {
        let a = switch(&case(one.0, one.1), "");
        let b = switch("", &case(three.0, three.1));
        assert_symbols(name, &base, &a, &b, want);
    }
}

#[test]
fn different_switches() {
    let two = |one: &str, other: &str| {
        format!(
            "{}\n{}",
            switch(one, ""),
            switch("", other).replace("f(x)", "g(x)")
        )
    };
    let nested = |outer: &str, inner: &str| {
        format!(
            "function f(x, y) {{\n  switch (x) {{\n    case 1:\n      return a;\n{outer}    case 2:\n      \
             switch (y) {{\n        case 3:\n          return b;\n{inner}        default:\n          \
             return c;\n      }}\n    default:\n      return d;\n  }}\n}}\n"
        )
    };
    let (y, z) = (case("9", "return y;"), case("9", "return z;"));
    assert_symbols(
        "two switches",
        &two("", ""),
        &two(&y, ""),
        &two("", &z),
        &[],
    );
    assert_symbols(
        "nested",
        &nested("", ""),
        &nested(&y, ""),
        &nested("", &z),
        &[],
    );
}

#[test]
fn merged_to_one() {
    let base = switch("", "");
    let side = switch(&case("9", "return y;"), "");
    // Each side also has an edit of its own, so the merge equals neither.
    let a = format!("// ours\n{side}");
    let b = format!("{side}// theirs\n");
    let merged = git_merge("merged to one", &base, &a, &b);
    assert_eq!(merged.matches("case 9:").count(), 1, "{merged}");
    assert_symbols("merged to one", &base, &a, &b, &[]);
}

#[test]
fn already_there() {
    let twice = switch(&case("9", "return y;"), &case("9", "return z;"));
    let head = |s: &str| format!("// ours\n{s}");
    let tail = |s: &str| format!("{s}// theirs\n");
    assert_symbols("in base", &twice, &head(&twice), &tail(&twice), &[]);
    let base = switch("", "");
    assert_symbols("in one side", &base, &head(&twice), &tail(&base), &[]);
}

#[test]
fn merged_does_not_parse() {
    let base = switch("", "");
    let a = switch(&case("9", "return y;"), "");
    let b = switch("", &case("9", "return z;"));
    let broken = format!("{}}}}} (\n", git_merge("broken", &base, &a, &b));
    for lang in LANGS {
        for (ours, theirs) in [(&a, &b), (&b, &a)] {
            assert_eq!(duplicates(lang, [&base, ours, theirs, &broken]), []);
        }
    }
}

#[test]
fn check_merge_sets_the_path() {
    let base = switch("", "");
    let a = switch(&case("9", "return y;"), "");
    let b = switch("", &case("9", "return z;"));
    for (ours, theirs) in [(&a, &b), (&b, &a)] {
        let merged = git_merge("path", &base, ours, theirs);
        let mut found = check_merge(&[FileVersions {
            path: "x.ts",
            base: &base,
            ours,
            theirs,
            merged: &merged,
        }]);
        found.retain(|f| f.kind == FindingKind::DuplicateDefinition);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].path.as_deref(), Some("x.ts"));
    }
}
