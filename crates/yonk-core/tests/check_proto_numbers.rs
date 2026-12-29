//! `yonk check` reports a Protocol Buffers number each side gave to a field of
//! its own: git merges the two additions cleanly and protoc rejects the file.

use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::{merge_files, MergeOptions};

const PATH: &str = "m.proto";

type Case = [String; 3];

fn versions(path: &str, [base, ours, theirs]: [&str; 3], merged: &str) -> Vec<Finding> {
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

/// [`case`] in `message M`.
fn message(x: &str, y: &str) -> Case {
    case("message M {\n", x, FIELDS, y, "}\n")
}

/// [`case`] in `enum E`.
fn enumeration(x: &str, y: &str) -> Case {
    case("enum E {\n", x, VALUES, y, "}\n")
}

const FIELDS: &str = "  string m = 10;\n  string n = 11;\n  string o = 12;\n";
const VALUES: &str = "  ZERO = 0;\n  TEN = 10;\n  SIX = 16;\n";

/// The bead's case.
fn bead() -> Case {
    case(
        "syntax = \"proto3\";\n\nmessage M {\n  string a = 1;\n",
        "  string b = 2;\n",
        "\n  // names\n  string m = 10;\n  string n = 11;\n  string o = 12;\n\n  // tail\n  string z = 20;\n",
        "  string q = 2;\n",
        "}\n",
    )
}

fn assert_reported(name: &str, case: &Case, symbol: &str, message: &str) {
    for (merged, findings) in both_orders(name, PATH, case) {
        let [f] = &findings[..] else {
            panic!("{name}: {findings:?}\n{merged}");
        };
        assert_eq!(f.kind, FindingKind::DuplicateDefinition, "{name}");
        assert_eq!(f.path.as_deref(), Some(PATH), "{name}");
        assert_eq!(f.symbol, symbol, "{name}");
        assert_eq!(f.side, None, "{name}");
        assert_eq!(f.message, message, "{name}");
    }
}

fn assert_silent(name: &str, case: &Case) {
    for (merged, findings) in both_orders(name, PATH, case) {
        assert_eq!(findings, [], "{name}\n{merged}");
    }
}

fn fields(scope: &str, n: i64, first: &str, second: &str) -> String {
    format!(
        "both sides gave a field of `{scope}` the number {n} (`{first}` and `{second}`); \
         protoc rejects that, and a wire format can't undo it"
    )
}

fn reserved(kind: &str, name: &str, scope: &str, n: i64) -> String {
    format!(
        "one side gave the {kind} `{name}` of `{scope}` the number {n}, \
         which the other side made `reserved`; protoc rejects that"
    )
}

#[test]
fn the_bead_case_is_reported() {
    assert_reported(
        "bead",
        &bead(),
        "M.q",
        "both sides gave a field of `M` the number 2 (`b` and `q`); \
         protoc rejects that, and a wire format can't undo it",
    );
}

/// The same through the merge that `yonk merge` runs.
#[test]
fn the_bead_case_is_reported_after_yonks_own_merge() {
    let [b, o, t] = bead();
    for sides in [[&b, &o, &t], [&b, &t, &o]] {
        let [base, ours, theirs] = sides.map(String::as_str);
        let opts = MergeOptions::default();
        let out = merge_files(Path::new(PATH), base, ours, theirs, &opts).unwrap();
        let findings = versions(PATH, [base, ours, theirs], out.text());
        let [f] = &findings[..] else {
            panic!("{findings:?}\n{}", out.text());
        };
        assert_eq!(f.message, fields("M", 2, "b", "q"));
    }
}

#[test]
fn fields_with_one_number_are_reported() {
    let cases = [
        ("options", message("  string b = 2 [deprecated = true];\n", "  .a.B q = 2;\n")),
        (
            "oneof",
            message("  oneof x {\n    string b = 2;\n  }\n", "  string q = 2;\n"),
        ),
        (
            "map",
            message("  map<string, a.X> b = 2;\n", "  repeated int32 q = 2;\n"),
        ),
        ("hex", message("  string b = 0x2;\n", "  string q = 2;\n")),
        (
            "group",
            message(
                "  optional group b = 2 {\n    string b = 1;\n  }\n",
                "  optional string q = 2;\n",
            ),
        ),
    ];
    for (name, case) in cases {
        assert_reported(name, &case, "M.q", &fields("M", 2, "b", "q"));
    }
    let nested = case(
        "message M {\n  message N {\n",
        "  string b = 2;\n",
        FIELDS,
        "  string q = 2;\n",
        "  }\n}\n",
    );
    assert_reported("nested", &nested, "M.N.q", &fields("M.N", 2, "b", "q"));
    let crlf = bead().map(|s| s.replace('\n', "\r\n"));
    assert_reported("crlf", &crlf, "M.q", &fields("M", 2, "b", "q"));
}

#[test]
fn enum_values_with_one_number_are_reported() {
    for (n, case) in [
        (2, enumeration("  B = 2;\n", "  Q = 2;\n")),
        (-1, enumeration("  B = -1;\n", "  Q = -1;\n")),
    ] {
        assert_reported(
            "enum",
            &case,
            "E.Q",
            &format!(
                "both sides gave a value of `E` the number {n} (`B` and `Q`); \
                 protoc rejects that without `allow_alias`"
            ),
        );
    }
}

#[test]
fn a_number_the_other_side_reserved_is_reported() {
    for range in ["2", "7, 2", "2 to 4", "1 to 3, 30", "\"x\";\n  reserved 2"] {
        let case = message(&format!("  reserved {range};\n"), "  string q = 2;\n");
        assert_reported(range, &case, "M.q", &reserved("field", "q", "M", 2));
    }
    let max = message("  reserved 100 to max;\n", "  string q = 200;\n");
    assert_reported("max", &max, "M.q", &reserved("field", "q", "M", 200));
    // `allow_alias` allows two values with one number, not a reserved one.
    for option in ["", "  option allow_alias = true;\n"] {
        let head = format!("enum E {{\n{option}");
        let case = case(&head, "  reserved -5 to -1;\n", VALUES, "  Q = -2;\n", "}\n");
        assert_reported("enum", &case, "E.Q", &reserved("value", "Q", "E", -2));
    }
}

#[test]
fn numbers_in_different_scopes_are_not_reported() {
    let two = |open: &str, x: &str, between: &str, y: &str, close: &str| {
        case(open, x, between, y, close)
    };
    let cases = [
        (
            "messages",
            two(
                "message A {\n",
                "  string b = 2;\n",
                "  string m = 10;\n}\nmessage B {\n  string n = 11;\n",
                "  string q = 2;\n",
                "}\n",
            ),
        ),
        (
            "enums",
            two(
                "enum A {\n",
                "  B = 2;\n",
                "  M = 0;\n}\nenum B {\n  N = 0;\n",
                "  Q = 2;\n",
                "}\n",
            ),
        ),
        (
            "nested message",
            two(
                "message A {\n",
                "  string b = 2;\n",
                "  string m = 10;\n  message N {\n    string n = 11;\n",
                "    string q = 2;\n",
                "  }\n}\n",
            ),
        ),
        (
            "reserved elsewhere",
            two(
                "message A {\n",
                "  reserved 2;\n",
                "  string m = 10;\n}\nmessage B {\n  string n = 11;\n",
                "  string q = 2;\n",
                "}\n",
            ),
        ),
        ("different numbers", message("  string b = 2;\n", "  string q = 3;\n")),
        ("same path twice", {
            let other = "}\nmessage M {\n  string n = 11;\n  string o = 12;\n";
            two("message M {\n", "  string b = 2;\n", other, "  string q = 2;\n", "}\n")
        }),
    ];
    for (name, case) in cases {
        assert_silent(name, &case);
    }
}

#[test]
fn an_enum_with_allow_alias_is_not_reported() {
    let head = "enum E {\n  option allow_alias = true;\n";
    let both = case(head, "  B = 2;\n", VALUES, "  Q = 2;\n", "}\n");
    assert_silent("in base", &both);
    let one = enumeration("  option allow_alias = true;\n  B = 2;\n", "  Q = 2;\n");
    assert_silent("from one side", &one);
}

#[test]
fn a_clash_from_before_the_merge_is_not_reported() {
    let head = "message M {\n  string c = 2;\n  string d = 2;\n";
    let base = case(head, "  string b = 3;\n", FIELDS, "  string q = 4;\n", "}\n");
    assert_silent("in base", &base);
    let third = case(head, "  string b = 2;\n", FIELDS, "  string q = 2;\n", "}\n");
    assert_silent("in base, and more", &third);
    let head = "message M {\n  reserved 2;\n";
    let taken = case(head, "  string b = 2;\n", FIELDS, "  string q = 3;\n", "}\n");
    assert_silent("reserved in base", &taken);
    let side = message("  string b = 2;\n  string c = 2;\n", "  string q = 3;\n");
    assert_silent("in one side", &side);
    let side = message("  string b = 2;\n  reserved 2;\n", "  string q = 3;\n");
    assert_silent("reserved in one side", &side);
}

#[test]
fn a_change_on_one_side_only_is_not_reported() {
    let add = "  string b = 2;\n  string q = 2;\n";
    assert_silent("other side unchanged", &message(add, ""));
    assert_silent("other side elsewhere", &message(add, "  string r = 3;\n"));
    // Both sides add the same field.
    let same = message("  string b = 2;\n", "  string b = 2;\n");
    assert_silent("same field", &same);
}

#[test]
fn a_number_both_sides_reserve_is_not_reported() {
    let case = message("  reserved 2;\n", "  reserved 2;\n");
    assert_silent("both reserve", &case);
}

#[test]
fn a_field_moved_into_a_oneof_is_not_reported() {
    let head = "message M {\n";
    let tail = "}\n";
    let case = [
        format!("{head}  string b = 2;\n{FIELDS}{tail}"),
        format!("{head}  oneof x {{\n    string b = 2;\n  }}\n{FIELDS}{tail}"),
        format!("{head}  string b = 2;\n{FIELDS}  string q = 3;\n{tail}"),
    ];
    assert_silent("moved into a oneof", &case);
}

#[test]
fn numbers_that_are_no_field_numbers_are_not_reported() {
    let cases = [
        ("comment", "  // string b = 2;\n"),
        ("block comment", "  /*\n  string b = 2;\n  */\n"),
        ("string", "  option (x) = \"string b = 2;\";\n"),
        ("default", "  optional int32 b = 3 [default = 2];\n"),
        ("extend", "  extend X {\n    string b = 2;\n  }\n"),
        ("extensions", "  extensions 100 to 200;\n"),
        ("reserved name", "  reserved \"b2\";\n"),
    ];
    for (name, x) in cases {
        assert_silent(name, &message(x, "  string q = 2;\n"));
    }
}

#[test]
fn only_proto_files_are_read() {
    for path in ["m.txt", "proto", "m.proto.md"] {
        for (merged, findings) in both_orders(path, path, &bead()) {
            assert_eq!(findings, [], "{path}\n{merged}");
        }
    }
}

#[test]
fn a_file_that_cannot_be_read_is_not_reported() {
    let lines = [
        "{{ x }}\n",
        "message X {\n",
        "option x = \"a\n",
        "message X { string a = 99999999999999999999; }\n",
        "what is this;\n",
    ];
    for line in lines {
        // In every version, then only in one of the inputs or the merge.
        assert_silent(line, &bead().map(|s| format!("{line}{s}")));
        let [b, o, t] = bead();
        let merged = both_orders("bead", PATH, &bead())[0].0.clone();
        for broken in 0..4 {
            let mut v = [b.clone(), o.clone(), t.clone(), merged.clone()];
            v[broken].insert_str(0, line);
            let found = versions(PATH, [&v[0], &v[1], &v[2]], &v[3]);
            assert_eq!(found, [], "{line:?} in version {broken}");
        }
    }
    let [b, o, t] = bead();
    let merged = both_orders("bead", PATH, &bead())[0].0.clone();
    for tail in ["/* a\n", "<<<<<<< ours\n=======\n>>>>>>> theirs\n"] {
        let found = versions(PATH, [&b, &o, &t], &format!("{merged}{tail}"));
        assert_eq!(found, [], "{tail:?}");
    }
}

/// Each nested message's path repeats the name around it: 12 GB for this file
/// of under 1 MB, were they all built.
#[test]
fn a_long_name_around_many_messages_is_not_read() {
    let nested: String = (0..24_000).map(|i| format!("message N{i} {{}}\n")).collect();
    let head = format!("message {} {{\n", "M".repeat(500_000));
    let long = case(&head, "string b = 2;\n", &nested, "string q = 2;\n", "}\n");
    assert!(long.iter().all(|s| s.len() < 1_000_000));
    assert_silent("long name", &long);
}

/// A cut-off file never panics, and is only reported when all that is missing
/// is the newline after the last `}`.
#[test]
fn every_prefix_of_the_merged_file() {
    let [b, o, t] = bead();
    let merged = both_orders("bead", PATH, &bead())[0].0.clone();
    for (end, _) in merged.char_indices() {
        let found = versions(PATH, [&b, &o, &t], &merged[..end]);
        let whole = merged[..end].ends_with('}');
        assert_eq!(found.len(), usize::from(whole), "{:?}", &merged[..end]);
    }
}
