//! `yonk check` reports a Protocol Buffers field whose message or enum type
//! the other side renamed or removed: git merges both changes cleanly, often
//! in two files, and protoc then rejects the field.

use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};

/// A path with its base, the version of the side that loses the type and the
/// version of the side that adds the field.
type File = (&'static str, [String; 3]);

const A: &str = "message A {\n  int32 x = 1;\n}\n";
const AA: &str = "message AA {\n  int32 x = 1;\n}\n";
const IMPORT: &str = "import \"a.proto\";\n";

fn file(path: &'static str, versions: [&str; 3]) -> File {
    (path, versions.map(|v| format!("syntax = \"proto3\";\n{v}")))
}

/// `a.proto`, whose text one side changes from `old` to `new`.
fn lost(old: &str, new: &str) -> File {
    file("a.proto", [old, new, old])
}

/// `b.proto` with `head` above `message B`, to which one side adds `field`.
fn user(head: &str, field: &str) -> File {
    let text = |field: &str| format!("{head}message B {{\n  int32 y = 1;\n{field}}}\n");
    file("b.proto", [&text(""), &text(""), &text(field)])
}

/// A file neither side changed.
fn same(path: &'static str, text: &str) -> File {
    file(path, [text; 3])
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
    /// "message `A` (a.proto)"
    lost: &'static str,
    /// "field `a` of that type to `B` (line 5)"
    added: &'static str,
}

const BEAD: Want = Want {
    path: "b.proto",
    symbol: "A",
    lost: "message `A` (a.proto)",
    added: "field `a` of that type to `B` (line 5)",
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

fn bead() -> Vec<File> {
    vec![lost(A, AA), user(IMPORT, "  A a = 2;\n")]
}

#[test]
fn a_field_of_a_renamed_message_is_reported() {
    assert_reported("bead", &bead(), &BEAD);
}

#[test]
fn a_field_of_a_lost_type_is_reported() {
    let other = "message Z {}\n";
    let enumeration = "enum A {\n  ZERO = 0;\n}\n";
    let nested = "message A {\n  message N {}\n}\n";
    let packaged = |text: &str| format!("package p;\n{text}");
    let p_import = format!("package p;\n{IMPORT}");
    let want = |symbol, lost, added| Want {
        symbol,
        lost,
        added,
        ..BEAD
    };
    let in_p = || lost(&packaged(A), &packaged(AA));
    let cases: Vec<(&str, Vec<File>, Want)> = vec![
        (
            "deleted",
            vec![lost(&format!("{other}{A}"), other), user(IMPORT, "  A a = 2;\n")],
            BEAD,
        ),
        (
            "enum",
            vec![
                lost(enumeration, &enumeration.replace('A', "AA")),
                user(IMPORT, "  A a = 2;\n"),
            ],
            want("A", "enum `A` (a.proto)", BEAD.added),
        ),
        (
            "nested",
            vec![
                lost(nested, &nested.replace('N', "NN")),
                user(IMPORT, "  A.N a = 2;\n"),
            ],
            want("A.N", "message `A.N` (a.proto)", BEAD.added),
        ),
        (
            "same package",
            vec![in_p(), user(&p_import, "  A a = 2;\n")],
            want("A", "message `p.A` (a.proto)", "field `a` of that type to `B` (line 6)"),
        ),
        (
            "full name",
            vec![in_p(), user(IMPORT, "  .p.A a = 2;\n")],
            want(".p.A", "message `p.A` (a.proto)", BEAD.added),
        ),
        (
            "package renamed",
            vec![lost(&packaged(A), &format!("package q;\n{A}")), user(IMPORT, "  p.A a = 2;\n")],
            want("p.A", "message `p.A` (a.proto)", BEAD.added),
        ),
        ("repeated", vec![lost(A, AA), user(IMPORT, "  repeated A a = 2;\n")], BEAD),
        ("map", vec![lost(A, AA), user(IMPORT, "  map<string, A> a = 2;\n")], BEAD),
        (
            "oneof",
            vec![lost(A, AA), user(IMPORT, "  oneof o {\n    A a = 2;\n  }\n")],
            want("A", BEAD.lost, "field `a` of that type to `B` (line 6)"),
        ),
        (
            "retyped",
            vec![
                lost(A, AA),
                file(
                    "b.proto",
                    ["int32", "int32", "A"]
                        .map(|t| format!("{IMPORT}message B {{\n  {t} a = 1;\n}}\n"))
                        .each_ref()
                        .map(String::as_str),
                ),
            ],
            want("A", BEAD.lost, "field `a` of that type to `B` (line 4)"),
        ),
        (
            "one file",
            vec![file(
                "b.proto",
                [(A, ""), (AA, ""), (A, "  A a = 2;\n")]
                    .map(|(a, field)| {
                        format!("{a}\nmessage B {{\n  int32 y = 1;\n  int32 z = 3;\n{field}}}\n")
                    })
                    .each_ref()
                    .map(String::as_str),
            )],
            want("A", "message `A` (b.proto)", "field `a` of that type to `B` (line 9)"),
        ),
        (
            "public import",
            vec![
                lost(A, AA),
                same("c.proto", "import public \"a.proto\";\n"),
                user("import \"c.proto\";\n", "  A a = 2;\n"),
            ],
            BEAD,
        ),
        (
            "well-known import",
            vec![
                lost(A, AA),
                user(
                    &format!("import \"google/protobuf/timestamp.proto\";\n{IMPORT}"),
                    "  A a = 2;\n",
                ),
            ],
            want("A", BEAD.lost, "field `a` of that type to `B` (line 6)"),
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
fn a_new_file_that_uses_a_lost_type_is_reported() {
    let text = format!("{IMPORT}message B {{\n  A a = 2;\n}}\n");
    let (path, [_, _, added]) = file("b.proto", ["", "", &text]);
    let new = (path, [String::new(), String::new(), added]);
    let added = "field `a` of that type to `B` (line 4)";
    assert_reported("new file", &[lost(A, AA), new], &Want { added, ..BEAD });
}

/// Do not flag: a name the merge still declares where it could resolve.
#[test]
fn a_name_still_declared_is_not_reported() {
    let field = "  A a = 2;\n";
    let outer = |field: &str| {
        format!("{IMPORT}message O {{\n  message A {{}}\n  message B {{\n    int32 y = 1;\n{field}  }}\n}}\n")
    };
    let cases: Vec<(&str, Vec<File>)> = vec![
        (
            "nested in the message",
            vec![lost(A, AA), user(IMPORT, "  message A {}\n  A a = 2;\n")],
        ),
        (
            "outer message",
            vec![lost(A, AA), file("b.proto", [&outer(""), &outer(""), &outer(field)])],
        ),
        (
            "outer package",
            vec![
                lost(&format!("package p.q;\n{A}"), &format!("package p.q;\n{AA}")),
                same("c.proto", &format!("package p;\n{A}")),
                user(&format!("package p.q;\n{IMPORT}import \"c.proto\";\n"), field),
            ],
        ),
        (
            "moved to an imported file",
            vec![
                lost(A, "import public \"c.proto\";\n"),
                file("c.proto", ["message C {}\n", &format!("message C {{}}\n{A}"), "message C {}\n"]),
                user(IMPORT, field),
            ],
        ),
        (
            "moved to another file",
            vec![
                lost(A, "message Z {}\n"),
                file("c.proto", ["message C {}\n", &format!("message C {{}}\n{A}"), "message C {}\n"]),
                user(IMPORT, field),
            ],
        ),
        (
            "moved to a file that can't be read",
            vec![
                lost(A, "message Z {}\n"),
                file("c.proto", ["{{ x }}\n", &format!("{{{{ x }}}}\n{A}"), "{{ x }}\n"]),
                user(IMPORT, field),
            ],
        ),
    ];
    for (name, files) in cases {
        assert_silent(name, &files);
    }
}

/// Do not flag: a type from an import the merge does not show.
#[test]
fn an_import_outside_the_merge_is_not_reported() {
    let field = "  A a = 2;\n";
    assert_silent(
        "direct",
        &[lost(A, AA), user(&format!("{IMPORT}import \"c.proto\";\n"), field)],
    );
    assert_silent(
        "public, by the losing side",
        &[lost(A, "import public \"c.proto\";\n"), user(IMPORT, field)],
    );
    // A well-known import may declare a `google.` name.
    let google = |text: &str| format!("package google.x;\n{text}");
    let head = google(&format!("import \"google/protobuf/any.proto\";\n{IMPORT}"));
    assert_silent(
        "google package",
        &[lost(&google(A), &google(AA)), user(&head, field)],
    );
}

/// Do not flag: scalar types, even beside a message that had the name.
#[test]
fn scalar_types_are_not_reported() {
    let named = "message string {}\n";
    for field in ["  string a = 2;\n", "  map<int32, string> a = 2;\n"] {
        let files = [lost(named, "message Z {}\n"), user(IMPORT, field)];
        assert_silent(field, &files);
    }
}

/// Do not flag: a file the scanner gives up on.
#[test]
fn a_file_that_cant_be_read_is_not_reported() {
    let bead = bead();
    let [a, b] = &bead[..] else {
        panic!("two files")
    };
    let four = |(_, [base, lose, add]): &File| {
        let lm = merge_lines(base, lose, add, &Labels::default());
        [base.clone(), lose.clone(), add.clone(), lm.text]
    };
    let good = [four(a), four(b)];
    let run = |v: &[[String; 4]; 2]| {
        check(&[
            ("a.proto", v[0].each_ref().map(String::as_str)),
            ("b.proto", v[1].each_ref().map(String::as_str)),
        ])
    };
    assert_eq!(run(&good).len(), 1);
    for f in 0..2 {
        for v in 0..4 {
            for bad in ["{{ x }}\n", "import \"a\" \"b\";\n"] {
                let mut versions = good.clone();
                versions[f][v].push_str(bad);
                assert_eq!(run(&versions), [], "file {f}, version {v}: {bad}");
            }
        }
    }
}

/// Do not flag: anything unclear.
#[test]
fn doubt_is_not_reported() {
    let field = "  A a = 2;\n";
    let (_, a) = lost(A, AA);
    let (_, b) = user(IMPORT, field);
    let copies = vec![
        ("v1/a.proto", a.clone()),
        ("v2/a.proto", same("", A).1),
        ("v2/b.proto", b.clone()),
    ];
    assert_silent("versioned copies", &copies);
    assert_silent(
        "another version's file",
        &[("v1/a.proto", a.clone()), ("v2/b.proto", b)],
    );
    let deleted = [a[0].clone(), String::new(), a[2].clone()];
    assert_silent("deleted file", &[("a.proto", deleted), user(IMPORT, field)]);
    assert_silent(
        "defined twice",
        &[lost(&format!("{A}{A}"), "message Z {}\n"), user(IMPORT, field)],
    );
}

#[test]
fn a_use_already_broken_on_one_side_is_not_reported() {
    let field = "  A a = 2;\n";
    let with = format!("{IMPORT}message B {{\n  A a = 2;\n}}\n");
    let more = format!("{with}message C {{}}\n");
    assert_silent(
        "the use is in base",
        &[lost(A, AA), file("b.proto", [&with, &with, &more])],
    );
    assert_silent(
        "never declared",
        &[lost(A, AA), user(IMPORT, "  Missing a = 2;\n")],
    );
    assert_silent("not imported", &[lost(A, AA), user("", field)]);
    let still = format!("{IMPORT}message C {{\n  A a = 1;\n}}\n");
    assert_silent(
        "the losing side still uses it",
        &[lost(A, AA), same("c.proto", &still), user(IMPORT, field)],
    );
    let nested = "message A {\n  message N {}\n}\n";
    assert_silent(
        "an inner scope hides the first part",
        &[
            lost(nested, "message Z {}\n"),
            user(IMPORT, "  message A {}\n  A.N a = 2;\n"),
        ],
    );
}

#[test]
fn a_change_by_one_side_alone_is_not_reported() {
    let field = "  A a = 2;\n";
    assert_silent("only the field", &[same("a.proto", A), user(IMPORT, field)]);
    assert_silent("only the rename", &[lost(A, AA), user(IMPORT, "")]);
    let (_, [base, _, used]) = user(IMPORT, field);
    let one_side = [
        file("a.proto", [A, A, AA]),
        ("b.proto", [base.clone(), base, used]),
    ];
    assert_silent("both by one side", &one_side);
}

#[test]
fn cut_off_files_do_not_panic() {
    let bead = bead();
    let merged: Vec<String> = bead
        .iter()
        .map(|(_, [b, o, t])| merge_lines(b, o, t, &Labels::default()).text)
        .collect();
    for (cut, text) in merged.iter().enumerate() {
        for end in 0..=text.len() {
            let files: Vec<(&str, [&str; 4])> = bead
                .iter()
                .enumerate()
                .map(|(i, (path, [b, o, t]))| {
                    let end = if i == cut { end } else { merged[i].len() };
                    (*path, [b.as_str(), o, t, &merged[i][..end]])
                })
                .collect();
            let _ = check(&files);
        }
    }
}
