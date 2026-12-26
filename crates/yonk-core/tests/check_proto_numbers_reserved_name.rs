//! `yonk check` reports a Protocol Buffers field one side added while the
//! other side reserved its name: git merges the two changes cleanly and protoc
//! rejects the file.

use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::{merge_files, MergeOptions};

const PATH: &str = "a.proto";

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

const FIELDS: &str = "  int32 a = 1;\n  int32 b = 2;\n  int32 c = 3;\n";
const VALUES: &str = "  ZERO = 0;\n  ONE = 1;\n  TWO = 2;\n";
const PROTO3: &str = "syntax = \"proto3\";\n\nmessage M {\n";
const PROTO2: &str = "syntax = \"proto2\";\n\nmessage M {\n";
const EDITION: &str = "edition = \"2023\";\n\nmessage M {\n";
const NAME: &str = "  reserved \"d\";\n";
const FIELD: &str = "  int32 d = 4;\n";

/// [`case`] in `message M` of a proto3 file.
fn message(x: &str, y: &str) -> Case {
    case(PROTO3, x, FIELDS, y, "}\n")
}

/// The bead's case.
fn bead() -> Case {
    [
        "syntax = \"proto3\";\n\nmessage M {\n  int32 a = 1;\n  int32 b = 2;\n  int32 c = 3;\n}\n",
        "syntax = \"proto3\";\n\nmessage M {\n  reserved \"d\";\n  int32 a = 1;\n  int32 b = 2;\n  int32 c = 3;\n}\n",
        "syntax = \"proto3\";\n\nmessage M {\n  int32 a = 1;\n  int32 b = 2;\n  int32 c = 3;\n  int32 d = 4;\n}\n",
    ]
    .map(str::to_owned)
}

fn assert_finding(name: &str, findings: &[Finding], symbol: &str, message: &str) {
    let [f] = findings else {
        panic!("{name}: {findings:?}");
    };
    assert_eq!(f.kind, FindingKind::DuplicateDefinition, "{name}");
    assert_eq!(f.path.as_deref(), Some(PATH), "{name}");
    assert_eq!(f.symbol, symbol, "{name}");
    assert_eq!(f.side, None, "{name}");
    assert_eq!(f.message, message, "{name}");
}

fn assert_reported(name: &str, case: &Case, symbol: &str, message: &str) {
    for (merged, findings) in both_orders(name, PATH, case) {
        assert_finding(&format!("{name}\n{merged}"), &findings, symbol, message);
    }
}

fn assert_silent(name: &str, case: &Case) {
    for (merged, findings) in both_orders(name, PATH, case) {
        assert_eq!(findings, [], "{name}\n{merged}");
    }
}

fn reserved(kind: &str, name: &str, scope: &str) -> String {
    format!(
        "one side added the {kind} `{name}` to `{scope}`, a name the other side \
         made `reserved`; protoc rejects that"
    )
}

const BEAD_MESSAGE: &str = "one side added the field `d` to `M`, a name the other side \
                            made `reserved`; protoc rejects that";

#[test]
fn the_bead_case_is_reported() {
    assert_reported("bead", &bead(), "M.d", BEAD_MESSAGE);
    let crlf = bead().map(|s| s.replace('\n', "\r\n"));
    assert_reported("crlf", &crlf, "M.d", BEAD_MESSAGE);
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
        assert_finding(out.text(), &findings, "M.d", BEAD_MESSAGE);
    }
}

#[test]
fn a_field_with_a_reserved_name_is_reported() {
    let cases = [
        ("list", message("  reserved \"x\", 'd';\n", FIELD)),
        ("two statements", message("  reserved \"x\";\n  reserved \"d\";\n", FIELD)),
        ("beside numbers", message("  reserved 7;\n  reserved \"d\";\n", FIELD)),
        ("oneof member", message(NAME, "  oneof o {\n    int32 d = 4;\n  }\n")),
        ("map", message(NAME, "  map<string, int32> d = 4;\n")),
        ("proto2", case(PROTO2, NAME, FIELDS, "  optional int32 d = 4;\n", "}\n")),
        ("edition", case(EDITION, "  reserved x, d;\n", FIELDS, FIELD, "}\n")),
    ];
    for (name, case) in &cases {
        assert_reported(name, case, "M.d", BEAD_MESSAGE);
    }
}

#[test]
fn a_field_of_a_nested_message_is_reported() {
    let head = "message M {\n  message N {\n";
    let nested = case(head, NAME, FIELDS, FIELD, "  }\n}\n");
    assert_reported("nested", &nested, "M.N.d", &reserved("field", "d", "M.N"));
}

#[test]
fn a_field_renamed_to_a_reserved_name_is_reported() {
    let base = format!("{PROTO3}{FIELDS}}}\n");
    let ours = format!("{PROTO3}{NAME}{FIELDS}}}\n");
    let theirs = base.replace("int32 c = 3", "int32 d = 3");
    assert_reported("rename", &[base, ours, theirs], "M.d", BEAD_MESSAGE);
}

#[test]
fn an_enum_value_with_a_reserved_name_is_reported() {
    for alias in ["", "  option allow_alias = true;\n"] {
        let head = format!("enum E {{\n{alias}");
        let case = case(&head, "  reserved \"D\";\n", VALUES, "  D = 3;\n", "}\n");
        assert_reported(alias, &case, "E.D", &reserved("value", "D", "E"));
    }
}

#[test]
fn a_reserved_number_and_name_are_one_finding() {
    let both = message("  reserved 4;\n  reserved \"d\";\n", FIELD);
    let number = "one side gave the field `d` of `M` the number 4, \
                  which the other side made `reserved`; protoc rejects that";
    assert_reported("number and name", &both, "M.d", number);
}

#[test]
fn a_name_reserved_in_base_is_silent() {
    let head = format!("{PROTO3}{NAME}");
    let taken = case(&head, "  int32 e = 5;\n", FIELDS, FIELD, "}\n");
    assert_silent("reserved in base", &taken);
    let again = case(&head, "  reserved \"d\", \"e\";\n", FIELDS, FIELD, "}\n");
    assert_silent("reserved in base and again", &again);
}

#[test]
fn a_name_of_another_scope_is_silent() {
    let other = "}\n\nmessage Other {\n  int32 d = 4;\n";
    let cases = [
        ("nested", message(NAME, "  message N {\n    int32 d = 4;\n  }\n")),
        ("other message", message(NAME, other)),
        ("oneof name", message(NAME, "  oneof d {\n    int32 e = 4;\n  }\n")),
        ("message name", message(NAME, "  message d {\n    int32 e = 4;\n  }\n")),
        ("enum value", message(NAME, "  enum N {\n    d = 0;\n  }\n")),
    ];
    for (name, case) in &cases {
        assert_silent(name, case);
    }
}

#[test]
fn a_break_of_one_side_is_silent() {
    let broken = "  reserved \"d\";\n  int32 d = 4;\n";
    let base = message("", "")[0].clone();
    let alone = [base.clone(), message(broken, "")[1].clone(), base];
    assert_silent("other side unchanged", &alone);
    let head = format!("{PROTO3}{broken}");
    let in_base = case(&head, "  int32 e = 5;\n", FIELDS, "  int32 f = 6;\n", "}\n");
    let cases = [
        ("other side changed", message(broken, "  int32 e = 5;\n")),
        ("other side reserves too", message(broken, NAME)),
        ("broken in base", in_base),
        ("both reserve it", message(NAME, NAME)),
    ];
    for (name, case) in &cases {
        assert_silent(name, case);
    }
}

#[test]
fn another_name_is_silent() {
    let group = "  optional group D = 4 {\n  }\n";
    let upper = "  reserved \"D\";\n";
    let cases = [
        ("case", message(upper, FIELD)),
        ("longer", message("  reserved \"dd\";\n", FIELD)),
        // The field of `group D` is named `d`.
        ("group", case(PROTO2, upper, FIELDS, group, "}\n")),
    ];
    for (name, case) in &cases {
        assert_silent(name, case);
    }
}

#[test]
fn doubt_is_silent() {
    let twice = format!("message M {{\n  int32 z = 9;\n}}\n\n{}", &PROTO3[20..]);
    let cases = [
        ("escape", message("  reserved \"\\x64\";\n", FIELD)),
        ("escape beside it", message("  reserved \"d\", \"\\x65\";\n", FIELD)),
        ("joined", message("  reserved \"d\" \"\";\n", FIELD)),
        ("identifier in proto3", message("  reserved d;\n", FIELD)),
        ("string in an edition", case(EDITION, NAME, FIELDS, FIELD, "}\n")),
        ("line comment", message("  // reserved \"d\";\n", FIELD)),
        ("block comment", message("  /* reserved \"d\"; */\n", FIELD)),
        ("defined twice", case(&twice, NAME, FIELDS, FIELD, "}\n")),
        ("unreadable", case(PROTO3, NAME, FIELDS, FIELD, "  {{ more }}\n}\n")),
    ];
    for (name, case) in &cases {
        assert_silent(name, case);
    }
    for (merged, findings) in both_orders("path", "a.txt", &bead()) {
        assert_eq!(findings, [], "not a .proto file\n{merged}");
    }
}

/// Names that can't be read don't hide a number given out twice.
#[test]
fn unclear_names_keep_the_numbers() {
    let head = "message M {\n  reserved \"a\" \"b\";\n";
    let body = "  int32 m = 10;\n  int32 n = 11;\n  int32 o = 12;\n";
    let numbers = case(head, "  int32 p = 2;\n", body, "  int32 q = 2;\n", "}\n");
    let message = "both sides gave a field of `M` the number 2 (`p` and `q`); \
                   protoc rejects that, and a wire format can't undo it";
    assert_reported("numbers", &numbers, "M.q", message);
}

/// More reserved names than are looked into don't hide a number either.
#[test]
fn many_clashing_names_keep_the_numbers() {
    let names: String = (0..101).map(|i| format!("  reserved \"f{i}\";\n")).collect();
    let fields: String = (0..101).map(|i| format!("  int32 f{i} = {};\n", i + 100)).collect();
    assert_silent("names alone", &message(&names, &fields));
    let ours = format!("{names}  int32 p = 9;\n");
    let theirs = format!("{fields}  int32 q = 9;\n");
    let message = message(&ours, &theirs);
    let want = "both sides gave a field of `M` the number 9 (`p` and `q`); \
                protoc rejects that, and a wire format can't undo it";
    assert_reported("numbers", &message, "M.q", want);
}
