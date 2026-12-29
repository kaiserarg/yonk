//! Both sides add one name to a block of a `.proto` file, at places git's line
//! merge keeps apart: its clean merge holds the name twice, and `protoc`
//! refuses it. Yonk conflicts. Everything else stays exactly as git merges it.

use std::path::Path;

use yonk_core::line::{self, merge_lines_with_options, DiffAlgorithm, Labels};
use yonk_core::merge::{merge_files_report, MergeReport};
use yonk_core::{MergeOptions, MergeOutcome};

const FILE: &str = "a.proto";
const DIFFS: [DiffAlgorithm; 2] = [DiffAlgorithm::Myers, DiffAlgorithm::Histogram];

/// The fields of the bead's case.
const FIELDS: &str = "  int32 b = 1;\n  int32 c = 2;\n  int32 d = 3;\n  int32 e = 4;\n";
const VALUES: &str = "  B = 0;\n  C = 1;\n  D = 2;\n  E = 3;\n";
const METHODS: &str = "  rpc B (Q) returns (R);\n  rpc C (Q) returns (R);\n  rpc D (Q) returns (R);\n";
/// The two lines the sides add in it.
const STRING: &str = "  string n = 11;\n";
const INT: &str = "  int32 n = 12;\n";

fn options(diff_algorithm: DiffAlgorithm) -> MergeOptions {
    MergeOptions {
        line: line::MergeOptions {
            diff_algorithm,
            ..Default::default()
        },
        ..Default::default()
    }
}

fn report(path: &str, [b, o, t]: [&str; 3], diff: DiffAlgorithm) -> MergeReport {
    merge_files_report(Path::new(path), b, o, t, &options(diff)).expect("merges")
}

fn git([b, o, t]: [&str; 3], diff: DiffAlgorithm) -> line::LineMerge {
    merge_lines_with_options(b, o, t, &Labels::default(), &options(diff).line)
}

/// Run `check` for both side orders and both line diffs.
fn each([b, o, t]: [&str; 3], mut check: impl FnMut([&str; 3], DiffAlgorithm)) {
    for diff in DIFFS {
        check([b, o, t], diff);
        check([b, t, o], diff);
    }
}

fn refs(s: &[String; 3]) -> [&str; 3] {
    [&s[0], &s[1], &s[2]]
}

/// `head`, `body` and `tail`, with `top` added above the body by one side and
/// `end` below it by the other.
fn block(head: &str, top: &str, body: &str, end: &str, tail: &str) -> [String; 3] {
    [
        format!("{head}{body}{tail}"),
        format!("{head}{top}{body}{tail}"),
        format!("{head}{body}{end}{tail}"),
    ]
}

/// [`block`] for `message M` with the bead's fields.
fn fields(top: &str, end: &str) -> [String; 3] {
    fields_with(FIELDS, top, end)
}

/// [`block`] for `message M` with `body`.
fn fields_with(body: &str, top: &str, end: &str) -> [String; 3] {
    block("message M {\n", top, body, end, "}\n")
}

fn crlf(sides: &[String; 3]) -> [String; 3] {
    sides.clone().map(|s| s.replace('\n', "\r\n"))
}

/// Git merges `sides` cleanly with both additions; Yonk refuses that with one
/// conflict that names `key`.
fn assert_refused(path: &str, sides: &[String; 3], key: &str) {
    let added = |side: &str| side.len() - sides[0].len();
    each(refs(sides), |sides, diff| {
        let lm = git(sides, diff);
        assert!(lm.is_clean(), "{path}: git is clean: {sides:?}");
        let both = sides[0].len() + added(sides[1]) + added(sides[2]);
        assert_eq!(lm.text.len(), both, "{path}: git keeps both: {sides:?}");
        let r = report(path, sides, diff);
        let MergeOutcome::Conflict { merged, conflicts } = &r.outcome else {
            panic!("{path}, {diff:?}: {r:?}");
        };
        assert_eq!(*conflicts, 1, "{path}");
        assert!(merged.contains(sides[1]), "{path}: keeps ours");
        assert!(merged.contains(sides[2]), "{path}: keeps theirs");
        let marker = format!("<<<<<<< ours (yonk: git's line merge defines key `{key}` twice)");
        assert_eq!(merged.lines().next(), Some(marker.as_str()), "{path}");
        assert!(r.refused_clean, "{path}");
        assert_eq!(r.line_conflicts, Some(0), "{path}");
        assert_eq!((r.breaks, &r.config_break), (0, &None), "{path}");
    });
}

/// Git merges `sides` cleanly, and Yonk keeps that byte for byte.
fn assert_as_git(path: &str, sides: &[String; 3]) {
    each(refs(sides), |sides, diff| {
        let lm = git(sides, diff);
        assert!(lm.is_clean(), "{path}: git is clean: {sides:?}");
        let r = report(path, sides, diff);
        assert_eq!(r.outcome, MergeOutcome::Clean(lm.text), "{path}, {diff:?}");
        assert!(!r.refused_clean, "{path}");
    });
}

#[test]
fn different_types_and_numbers_conflict() {
    let sides = fields(STRING, INT);
    for path in [FILE, "api/v1/a.proto"] {
        assert_refused(path, &sides, "M.n");
        assert_refused(path, &crlf(&sides), "M.n");
    }
}

#[test]
fn every_kind_of_block_conflicts() {
    let nested = |keyword: &str| format!("syntax = \"proto3\";\n\nmessage Outer {{\n{STRING}  {keyword} {{\n");
    let tail = format!("  }}\n}}\n\nmessage Z {{\n{INT}}}\n");
    let rpc = "  rpc N (Q) returns (R);\n";
    let rpc_body = "  rpc N (stream Q) returns (stream R) {\n    option (h) = { get: \"/n\" };\n  }\n";
    let oneof = "  oneof o {\n    int32 n = 12;\n    int32 m = 13;\n  }\n";
    let group = "  optional group N = 11 {\n    optional int32 a = 1;\n  }\n";
    for (sides, key) in [
        (
            block(&nested("message Inner"), STRING, FIELDS, INT, &tail),
            "Outer.Inner.n",
        ),
        (
            block(&nested("enum E"), "  N = 8;\n", VALUES, "  N = -9;\n", &tail),
            "Outer.E.N",
        ),
        (
            block(&nested("extend a.T"), STRING, FIELDS, INT, &tail),
            "Outer.T.n",
        ),
        // The fields of a oneof are the message's.
        (
            block(&nested("oneof o"), "  int32 m = 11;\n", FIELDS, "  int32 m = 12;\n", &tail),
            "Outer.m",
        ),
        (fields(STRING, oneof), "M.n"),
        (
            block("enum E {\n", "  N = 8;\n", VALUES, "  N = 9;\n", "}\n"),
            "E.N",
        ),
        (block("service S {\n", rpc, METHODS, rpc_body, "}\n"), "S.N"),
        (
            block("extend .a.T {\n", STRING, FIELDS, INT, "}\n"),
            "T.n",
        ),
        (fields("  map<string, a.B> n = 11;\n", INT), "M.n"),
        (fields(group, "  repeated group N = 12 {\n  }\n"), "M.N"),
        (
            fields("  string n = 11 [\n    deprecated = true,\n    (o) = { n: 1 }\n  ];\n", INT),
            "M.n",
        ),
        (
            fields("  /* Text; with\n   * } \"signs\n   */\n  string n = 11; // it's\n", INT),
            "M.n",
        ),
        // Of several names, the first.
        (
            fields(
                "  int32 z = 11;\n  int32 n = 12;\n",
                "  int64 n = 13;\n  int64 z = 14;\n",
            ),
            "M.n",
        ),
    ] {
        assert_refused(FILE, &sides, key);
        assert_refused(FILE, &crlf(&sides), key);
    }
}

#[test]
fn the_same_line_is_never_kept_twice() {
    assert_refused(FILE, &fields(INT, INT), "M.n");
    // Added at the same place, git keeps it once.
    let [base, _, theirs] = fields("", INT);
    let ours = theirs.replace("message M {\n", "message M {\n  int32 a = 9;\n");
    let same = [base, ours, theirs];
    assert_as_git(FILE, &same);
    let merged = git(refs(&same), DiffAlgorithm::Myers).text;
    assert_eq!(merged.matches(INT).count(), 1, "{merged}");
}

#[test]
fn blocks_are_not_mixed_up() {
    // One side adds `n` to the first block, the other to the second.
    let two = |first: &str, between: &str, tail: &str| {
        let body = format!("{FIELDS}{between}{FIELDS}");
        block(first, STRING, &body, INT, tail)
    };
    for sides in [
        two("message M {\n", "}\n\nmessage U {\n", "}\n"),
        two("message M {\n", "}\n\nmessage M {\n", "}\n"),
        two("extend T {\n", "}\n\nextend T {\n", "}\n"),
        two(
            "message A {\n  message X {\n",
            "  }\n}\nmessage B {\n  message X {\n",
            "  }\n}\n",
        ),
        // A message and one nested in it, also after its end.
        two("message M {\n", "  message N {\n", "  }\n}\n"),
        two("message M {\n  message N {\n", "  }\n", "}\n"),
        two("message M {\n", "  extend N {\n", "  }\n}\n"),
    ] {
        assert_as_git(FILE, &sides);
        assert_as_git(FILE, &crlf(&sides));
    }
}

#[test]
fn everything_else_stays_as_git_merges_it() {
    let with_base =
        |more: &str, top: &str, end: &str| fields_with(&format!("{more}{FIELDS}"), top, end);
    let (a, z) = ("  int32 a = 13;\n", "  int32 z = 14;\n");
    let twice = format!("{STRING}{INT}");
    let cases = [
        // Different names.
        fields(STRING, "  int32 m = 12;\n"),
        fields(STRING, "  int32 N = 12;\n"),
        block("enum E {\n", "  N = 8;\n", VALUES, "  M = 9;\n", "}\n"),
        block(
            "service S {\n",
            "  rpc N (Q) returns (R);\n",
            METHODS,
            "  rpc M (Q) returns (R);\n",
            "}\n",
        ),
        // One number for two names is another check's.
        fields(STRING, "  int32 m = 11;\n"),
        // Not a field.
        fields("  // string n = 11;\n", INT),
        fields("  /*\n  string n = 11;\n  */\n", INT),
        fields("  string a = 11 [default = \"; string n = 11;\"];\n", INT),
        fields("  reserved \"n\";\n", INT),
        fields("  option (o) = {\n    n: 1\n  };\n", INT),
        // Base or one side repeats it.
        with_base(&twice, a, z),
        with_base(STRING, a, INT),
        fields(&twice, z),
        // Unreadable.
        block("{% if a %}\nmessage M {\n", STRING, FIELDS, INT, "}\n"),
        block("message {{ m }} {\n", STRING, FIELDS, INT, "}\n"),
        block("message M {\n", STRING, FIELDS, INT, "}\nimport \"open\n"),
        block("message M {\n", STRING, FIELDS, INT, "}\n/* open\n"),
        block("message M {\n", STRING, FIELDS, INT, ""),
        block("message M {\n", STRING, FIELDS, INT, "}\n}\n"),
        block("unknown M {\n", STRING, FIELDS, INT, "}\n"),
    ];
    for sides in &cases {
        assert_as_git(FILE, sides);
        assert_as_git(FILE, &crlf(sides));
    }
    // Other files.
    assert_as_git("a.proto.txt", &fields(STRING, INT));
}

/// Where git conflicts, its conflicts are kept byte for byte.
#[test]
fn a_conflict_stays_the_same_conflict() {
    let m = |body: &str| format!("message M {{\n{body}}}\n");
    let changed = |c: &str| FIELDS.replace("int32 c", c);
    let cases = [
        [
            m("  int32 a = 1;\n"),
            m("  int64 a = 1;\n"),
            m("  string a = 1;\n"),
        ],
        [m(""), m(STRING), m(INT)],
        // Also where a name is added twice elsewhere.
        [
            m(FIELDS),
            m(&format!("{STRING}{}", changed("int64 c"))),
            m(&format!("{}{INT}", changed("string c"))),
        ],
    ];
    for case in &cases {
        each(refs(case), |sides, diff| {
            let lm = git(sides, diff);
            assert!(!lm.is_clean(), "{sides:?}");
            let want = MergeOutcome::Conflict {
                merged: lm.text,
                conflicts: lm.conflicts,
            };
            assert_eq!(report(FILE, sides, diff).outcome, want, "{sides:?}");
        });
    }
}

#[test]
fn odd_input_never_panics() {
    let odd = [
        "", "\"", "'\\", "\"\\é", "/", "/*", "/*/", "//", "{", "}", ";", ".", "message",
        "message M", "message M {", "enum E { A =", "rpc", "export", "é", "\u{feff}", "\r",
    ];
    for b in odd {
        for o in odd {
            for t in odd {
                report(FILE, [b, o, t], DiffAlgorithm::Myers);
            }
        }
    }
    // The merge only reads names once git's result is clean: make it so.
    let messages = "message A {".repeat(100_000);
    let brackets = format!("option a = {}", "[".repeat(100_000));
    for x in odd.into_iter().chain([messages.as_str(), &brackets]) {
        for y in odd {
            let head = format!("{x}\nmessage M {{\n");
            let sides = block("", &head, FIELDS, &format!("}}\n{y}"), "");
            each(refs(&sides), |sides, diff| {
                report(FILE, sides, diff);
            });
        }
    }
    // Too deep to judge: git's result.
    for open in [messages, brackets] {
        let head = format!("{open}\nmessage M {{\n");
        assert_as_git(FILE, &block(&head, STRING, FIELDS, INT, "}\n"));
    }
}
