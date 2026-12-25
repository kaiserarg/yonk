//! `yonk check` reports a Protocol Buffers `rpc` whose request or response
//! type the other side renamed or removed: git merges both changes cleanly,
//! often in two files, and protoc then rejects the `rpc`.

use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};

/// A path with its base, the version of the side that loses the type and the
/// version of the side that adds the `rpc`.
type File = (&'static str, [String; 3]);

const REQ: &str = "message Req {\n  string id = 1;\n}\n";
const LOAD_REQUEST: &str = "message LoadRequest {\n  string id = 1;\n}\n";
const OTHER: &str = "message Other {\n  string id = 1;\n}\n";
const HEAD: &str = "package p;\nimport \"m.proto\";\n";
const LOAD: &str = "  rpc Load(Req) returns (Other);\n";

fn file(path: &'static str, versions: [&str; 3]) -> File {
    (path, versions.map(|v| format!("syntax = \"proto3\";\n{v}")))
}

/// A file neither side changed.
fn same(path: &'static str, text: &str) -> File {
    file(path, [text; 3])
}

/// `m.proto` of package `p`, whose text one side changes from `old` to `new`.
fn lost(old: &str, new: &str) -> File {
    let [old, new] = [old, new].map(|t| format!("package p;\n{t}{OTHER}"));
    file("m.proto", [&old, &new, &old])
}

fn renamed() -> File {
    lost(REQ, LOAD_REQUEST)
}

/// The text of `s.proto`; `rpcs` starts on line 6 when `head` is [`HEAD`].
fn service(head: &str, rpcs: &str) -> String {
    format!("{head}service S {{\n  rpc A(Other) returns (Other);\n{rpcs}}}\n")
}

/// `s.proto`, to whose service one side adds `rpcs`.
fn user(head: &str, rpcs: &str) -> File {
    let old = service(head, "");
    file("s.proto", [&old, &old, &service(head, rpcs)])
}

fn check(files: &[(&str, [&str; 4])]) -> Vec<Finding> {
    let files: Vec<FileVersions> = files
        .iter()
        .map(|&(path, [base, ours, theirs, merged])| FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        })
        .collect();
    check_merge(&files)
}

/// The findings of git's merge, first with the losing side as ours.
fn both_orders(name: &str, files: &[File]) -> [(MergeSide, Vec<Finding>); 2] {
    [MergeSide::Ours, MergeSide::Theirs].map(|loser| {
        let merged: Vec<(&str, [&str; 3], String)> = files
            .iter()
            .map(|(path, versions)| {
                let [b, l, a] = versions.each_ref().map(String::as_str);
                let sides = match loser {
                    MergeSide::Ours => [b, l, a],
                    MergeSide::Theirs => [b, a, l],
                };
                let lm = merge_lines(sides[0], sides[1], sides[2], &Labels::default());
                assert!(lm.is_clean(), "{name}: git is clean\n{}", lm.text);
                (*path, sides, lm.text)
            })
            .collect();
        let four: Vec<(&str, [&str; 4])> = merged
            .iter()
            .map(|(path, [b, o, t], m)| (*path, [*b, *o, *t, m.as_str()]))
            .collect();
        (loser, check(&four))
    })
}

struct Want {
    path: &'static str,
    symbol: &'static str,
    /// "message `p.Req` (m.proto)"
    lost: &'static str,
    /// "rpc `Load` with that type to `S` (line 6)"
    added: &'static str,
}

const WANT: Want = Want {
    path: "s.proto",
    symbol: "Req",
    lost: "message `p.Req` (m.proto)",
    added: "rpc `Load` with that type to `S` (line 6)",
};

fn assert_reported(name: &str, files: &[File], want: &Want) {
    for (loser, findings) in both_orders(name, files) {
        let [f] = &findings[..] else {
            panic!("{name}, lost by {loser:?}: {findings:?}");
        };
        let (l, a) = match loser {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        assert_eq!(f.kind, FindingKind::BrokenReference, "{name}");
        assert_eq!(f.path.as_deref(), Some(want.path), "{name}");
        assert_eq!(f.symbol, want.symbol, "{name}");
        assert_eq!(f.side, Some(loser), "{name}");
        let message = format!(
            "{l} renamed or removed the {}, but {a} added the {}; protoc rejects that",
            want.lost, want.added
        );
        assert_eq!(f.message, message, "{name}");
    }
}

fn assert_silent(name: &str, files: &[File]) {
    for (loser, findings) in both_orders(name, files) {
        assert_eq!(findings, [], "{name}, lost by {loser:?}");
    }
}

/// The bead's files, byte for byte.
#[test]
fn an_rpc_of_a_renamed_message_is_reported() {
    let m = |name: &str| {
        format!(
            "syntax = \"proto3\";\n\npackage p;\n\nmessage {name} {{\n  string id = 1;\n}}\n\n\
             message Other {{\n  string id = 1;\n}}\n"
        )
    };
    let s = |rpc: &str| {
        format!(
            "syntax = \"proto3\";\n\npackage p;\n\nimport \"m.proto\";\n\n\
             service S {{\n  rpc A(Other) returns (Other);\n{rpc}}}\n"
        )
    };
    let files = [
        ("m.proto", [m("Req"), m("LoadRequest"), m("Req")]),
        ("s.proto", [s(""), s(""), s(LOAD)]),
    ];
    let added = "rpc `Load` with that type to `S` (line 9)";
    assert_reported("bead", &files, &Want { added, ..WANT });
}

#[test]
fn an_rpc_of_a_lost_type_is_reported() {
    let with = |rpcs: &str| vec![renamed(), user(HEAD, rpcs)];
    let nested = |name: &str| format!("message Outer {{\n  message {name} {{}}\n}}\n");
    let retyped = ["Other", "Other", "Req"]
        .map(|t| service(HEAD, &format!("  rpc Load({t}) returns (Other);\n")));
    let new_service = format!("service T {{\n{LOAD}}}\n");
    let old = service(HEAD, "");
    let one_file = [
        (REQ, ""),
        (LOAD_REQUEST, ""),
        (REQ, "  rpc Load(Req) returns (Other);\n"),
    ]
    .map(|(m, rpc)| format!("package p;\n{m}{OTHER}{}", service("", rpc)));
    let cases: Vec<(&str, Vec<File>, Want)> = vec![
        ("request", with(LOAD), WANT),
        ("response", with("  rpc Load(Other) returns (Req);\n"), WANT),
        ("stream request", with("  rpc Load(stream Req) returns (Other);\n"), WANT),
        ("stream response", with("  rpc Load(Other) returns (stream Req);\n"), WANT),
        ("same type twice", with("  rpc Load(Req) returns (stream Req);\n"), WANT),
        (
            "option body",
            with("  rpc Load(Req) returns (Other) {\n    option (h) = { get: \"/x\" };\n  }\n"),
            WANT,
        ),
        (
            "full name",
            with("  rpc Load(.p.Req) returns (Other);\n"),
            Want { symbol: ".p.Req", ..WANT },
        ),
        (
            "with the package",
            with("  rpc Load(p.Req) returns (Other);\n"),
            Want { symbol: "p.Req", ..WANT },
        ),
        (
            "nested",
            vec![
                lost(&nested("Req"), &nested("LoadRequest")),
                user(HEAD, "  rpc Load(Outer.Req) returns (Other);\n"),
            ],
            Want {
                symbol: "Outer.Req",
                lost: "message `p.Outer.Req` (m.proto)",
                ..WANT
            },
        ),
        ("deleted", vec![lost(REQ, ""), user(HEAD, LOAD)], WANT),
        (
            "retyped",
            vec![renamed(), file("s.proto", retyped.each_ref().map(String::as_str))],
            WANT,
        ),
        (
            "new service",
            vec![
                renamed(),
                file("s.proto", [&old, &old, &format!("{old}{new_service}")]),
            ],
            Want {
                added: "rpc `Load` with that type to `T` (line 8)",
                ..WANT
            },
        ),
        (
            "one file",
            vec![file("s.proto", one_file.each_ref().map(String::as_str))],
            Want {
                lost: "message `p.Req` (s.proto)",
                added: "rpc `Load` with that type to `S` (line 11)",
                ..WANT
            },
        ),
    ];
    for (name, files, want) in cases {
        assert_reported(name, &files, &want);
        let crlf: Vec<File> = files
            .into_iter()
            .map(|(path, v)| (path, v.map(|v| v.replace('\n', "\r\n"))))
            .collect();
        assert_reported(&format!("{name}, CRLF"), &crlf, &want);
    }
}

#[test]
fn a_new_file_with_an_rpc_of_a_lost_type_is_reported() {
    let (path, [_, _, added]) = user(HEAD, LOAD);
    let new = (path, [String::new(), String::new(), added]);
    assert_reported("new file", &[renamed(), new], &WANT);
}

/// Two lost types of one `rpc` are two findings.
#[test]
fn each_lost_type_of_an_rpc_is_reported() {
    let resp = "message Resp {}\n";
    let files = [
        lost(&format!("{REQ}{resp}"), LOAD_REQUEST),
        user(HEAD, "  rpc Load(Req) returns (Resp);\n"),
    ];
    for (_, findings) in both_orders("both types", &files) {
        let symbols: Vec<&str> = findings.iter().map(|f| f.symbol.as_str()).collect();
        assert_eq!(symbols, ["Req", "Resp"]);
    }
}

/// Do not flag: a type whose import is not in the merge.
#[test]
fn an_import_outside_the_merge_is_not_reported() {
    let head = format!("{HEAD}import \"gone.proto\";\n");
    assert_silent("direct", &[renamed(), user(&head, LOAD)]);
    assert_silent(
        "the type's own file",
        &[user(HEAD, LOAD), same("z.proto", "package p;\n")],
    );
}

/// Do not flag: a name that the merge still declares in a scope that fits.
#[test]
fn a_name_still_declared_is_not_reported() {
    let in_q = |m: &str| format!("package p.q;\n{m}{OTHER}");
    let outer = vec![
        file("m.proto", [&in_q(REQ), &in_q(LOAD_REQUEST), &in_q(REQ)]),
        same("o.proto", &format!("package p;\n{REQ}")),
        user(
            "package p.q;\nimport \"m.proto\";\nimport \"o.proto\";\n",
            LOAD,
        ),
    ];
    assert_silent("outer package", &outer);
    let c = "package p;\nmessage C {}\n";
    let moved = vec![
        lost(REQ, ""),
        file("c.proto", [c, &format!("{c}{REQ}"), c]),
        user(HEAD, LOAD),
    ];
    assert_silent("moved to another file", &moved);
}

/// Do not flag: an `rpc` that both sides already had.
#[test]
fn an_rpc_both_sides_had_is_not_reported() {
    let old = service(HEAD, LOAD);
    let more = service(HEAD, &format!("{LOAD}  rpc B(Other) returns (Other);\n"));
    assert_silent(
        "in base",
        &[renamed(), file("s.proto", [&old, &old, &more])],
    );
}

#[test]
fn a_change_by_one_side_alone_is_not_reported() {
    let m = format!("package p;\n{REQ}{OTHER}");
    assert_silent("only the rpc", &[same("m.proto", &m), user(HEAD, LOAD)]);
    assert_silent("only the rename", &[renamed(), user(HEAD, "")]);
    let new = format!("package p;\n{LOAD_REQUEST}{OTHER}");
    let both = [file("m.proto", [&m, &m, &new]), user(HEAD, LOAD)];
    assert_silent("both by one side", &both);
}

#[test]
fn an_rpc_already_broken_is_not_reported() {
    let missing = "  rpc Load(Missing) returns (Other);\n";
    assert_silent("never declared", &[renamed(), user(HEAD, missing)]);
    let string = "  rpc Load(string) returns (Other);\n";
    assert_silent(
        "scalar",
        &[lost("message string {}\n", ""), user(HEAD, string)],
    );
    assert_silent("not imported", &[renamed(), user("package p;\n", LOAD)]);
    let enumeration = "enum Req {\n  ZERO = 0;\n}\n";
    assert_silent("enum", &[lost(enumeration, ""), user(HEAD, LOAD)]);
    let named = "  rpc Req(Req) returns (Other);\n";
    assert_silent("named like its type", &[renamed(), user(HEAD, named)]);
    let method = "  rpc Req(Other) returns (Other);\n  rpc Load(Req) returns (Other);\n";
    assert_silent("a method hides the type", &[renamed(), user(HEAD, method)]);
    let in_package = [
        renamed(),
        same("q.proto", "package p.q.Req;\nmessage Z {}\n"),
        user("package p.q;\nimport \"m.proto\";\nimport \"q.proto\";\n", LOAD),
    ];
    assert_silent("a package hides the type", &in_package);
    let still = [
        ("rpc", "service T {\n  rpc T(Other) returns (Req);\n}\n"),
        ("field", "message T {\n  Req r = 1;\n}\n"),
    ];
    for (name, still) in still {
        let still = same("t.proto", &format!("{HEAD}{still}"));
        let files = [renamed(), still, user(HEAD, LOAD)];
        assert_silent(&format!("the losing side still has a {name}"), &files);
    }
}

/// The four versions of `files`, the losing side as ours.
fn four(files: &[File; 2]) -> [[String; 4]; 2] {
    files.each_ref().map(|(_, [b, l, a])| {
        let merged = merge_lines(b, l, a, &Labels::default()).text;
        [b.clone(), l.clone(), a.clone(), merged]
    })
}

fn check_four(v: &[[String; 4]; 2]) -> Vec<Finding> {
    check(&[
        ("m.proto", v[0].each_ref().map(String::as_str)),
        ("s.proto", v[1].each_ref().map(String::as_str)),
    ])
}

/// Do not flag: a service that is not certain.
#[test]
fn an_unclear_service_is_not_reported() {
    let good = four(&[renamed(), user(HEAD, LOAD)]);
    assert_eq!(check_four(&good).len(), 1);
    for v in 0..4 {
        let mut twice = good.clone();
        twice[1][v].push_str("service S {}\n");
        assert_eq!(check_four(&twice), [], "defined twice in version {v}");
        let mut unreadable = good.clone();
        unreadable[1][v] = good[1][v].replace("service S {\n", "service S {\n  what Req;\n");
        assert_ne!(unreadable, good);
        assert_eq!(check_four(&unreadable), [], "unreadable in version {v}");
    }
}

/// A service that can't be read doesn't hide a lost type of a field, unless
/// it may use that type itself.
#[test]
fn a_field_beside_an_unclear_service_is_still_reported() {
    let text = |odd: &str, field: &str| {
        format!("{HEAD}service S {{\n  what {odd};\n}}\nmessage B {{\n{field}}}\n")
    };
    let files = |odd: &str| {
        let old = text(odd, "");
        [
            renamed(),
            file("s.proto", [&old, &old, &text(odd, "  Req r = 1;\n")]),
        ]
    };
    let added = "field `r` of that type to `B` (line 8)";
    assert_reported("not mentioned", &files("Other"), &Want { added, ..WANT });
    assert_silent("mentioned", &files("Req"));
}

#[test]
fn cut_off_files_do_not_panic() {
    let rpc = "  rpc Load(stream .p.Req) returns (stream Req) { option (h) = {}; };\n";
    let good = four(&[renamed(), user(HEAD, rpc)]);
    for file in 0..2 {
        for end in 0..=good[file][3].len() {
            let mut cut = good.clone();
            cut[file][3].truncate(end);
            let _ = check_four(&cut);
        }
    }
}
