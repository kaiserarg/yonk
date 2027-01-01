//! One computed member name spelled in two ways: `[KEY]`, `[ KEY ]`, `[(KEY)]`,
//! `[KEY /* c */]` and `[KEY!]` are one name, and so are `['k']`, `["k"]` and
//! `` [`k`] ``, `[A.b]` and `[A['b']]`, `[A[0]]`, `[A[0n]]` and `[A['0']]`, and
//! `[A[null]]` and `[A.null]`, and `[0n]` and `['0']`, and `` [`a${b}`] `` and
//! `` [`a${ b }`] ``, so two members of it can't both stay.

use std::path::Path;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

/// A list of members: its path, its opening line, a plain member, and what
/// follows the name of a member in ours and in theirs.
type Shell = (
    &'static str,
    &'static str,
    fn(&str) -> String,
    [&'static str; 2],
);

fn property(name: &str) -> String {
    format!("  {name}: string;\n")
}

fn field(name: &str) -> String {
    format!("  {name} = 0;\n")
}

fn method(name: &str) -> String {
    format!("  {name}() {{}}\n")
}

fn enum_member(name: &str) -> String {
    format!("  {name} = 'x',\n")
}

const SHELLS: &[Shell] = &[
    ("a.ts", "interface A {\n", property, [": 1;", ": 2;"]),
    ("a.tsx", "interface A {\n", property, ["(): 1;", "(): 2;"]),
    ("a.ts", "type A = {\n", property, [": 1;", ": 2;"]),
    ("a.ts", "enum A {\n", enum_member, [" = 1,", " = 2,"]),
    ("a.ts", "class A {\n", field, [" = 1;", " = 2;"]),
    ("a.js", "class A {\n", field, [" = 1;", " = 2;"]),
    (
        "a.js",
        "class A {\n",
        method,
        ["() { return 1; }", "() { return 2; }"],
    ),
    // No unit of its own: only the check of the result sees the members.
    (
        "a.ts",
        "function f() {\nclass A {\n",
        field,
        [" = 1;", " = 2;"],
    ),
];

const SPELLINGS: &[(&str, &str)] = &[
    ("[KEY]", "[ KEY ]"),
    ("[KEY]", "[(KEY)]"),
    ("[KEY]", "[KEY /* c */]"),
    ("[KEY]", "[\n    KEY\n  ]"),
    ("[A.b]", "[ A.b ]"),
    ("[A.b]", "[(A.b)]"),
    ("[A.b]", "[A /*c*/ .b]"),
    ("['k']", "[('k')]"),
    ("['k']", "[\"k\"]"),
    ("['k']", "[`k`]"),
    ("[A['b']]", "[A[\"b\"]]"),
    ("[A['b']]", "[A[`b`]]"),
    ("[A.b]", "[A['b']]"),
    ("[A.b.c]", "[A['b'][\"c\"]]"),
    ("[A.b.c]", "[(A['b']).c]"),
    ("[A[0]]", "[A['0']]"),
    ("[A[0]]", "[A[`0`]]"),
    ("[A[1]]", "[A[0x1]]"),
    ("[A[10]]", "[A[1_0]]"),
    ("[A[-1]]", "[A['-1']]"),
    ("[A[0][1]]", "[(A['0'])[\"1\"]]"),
    ("[A[0n]]", "[A['0']]"),
    ("[A[0n]]", "[A[0]]"),
    ("[A[-1n]]", "[A['-1']]"),
    ("[A[null]]", "[A.null]"),
    ("[A[null]]", "[A['null']]"),
    ("[A[true]]", "[A.true]"),
    ("[A[undefined]]", "[A.undefined]"),
    ("[A[1e21]]", "[A['1e+21']]"),
    ("[`a${b}`]", "[`a${ b }`]"),
    ("[`a ${b} c ${A.d}`]", "[`a ${ b /* c */ } c ${A['d']}`]"),
    ("[`${`a ${b}`}`]", "[`${ `a ${(b)}` }`]"),
    ("[f(`a${b}`)]", "[f( `a${ b }` )]"),
    ("[f`a${b}`]", "[f`a${ b }`]"),
];

/// A number, a bigint, `null`, `undefined`, `true` and `false` name the member
/// that they print as.
const LITERALS: &[(&str, &str)] = &[
    ("[0]", "['0']"),
    ("[0n]", "['0']"),
    ("[0n]", "[0]"),
    ("[0x1_0n]", "['16']"),
    ("[(0n)]", "[`0`]"),
    ("[null]", "['null']"),
    ("[null]", "null"),
    ("[undefined]", "['undefined']"),
    ("[true]", "['true']"),
    ("[false]", "false"),
    ("[-1]", "['-1']"),
    ("[-1]", "[-1n]"),
    ("[- /* c */ (1)]", "'-1'"),
    ("[-0]", "[0]"),
    ("[+1]", "['1']"),
    ("[1e21]", "['1e+21']"),
    ("[1e21]", "[10e20]"),
    ("[1e-7]", "['1e-7']"),
    ("[-1.5e300]", "['-1.5e+300']"),
    // No float is 2^53 + 1.
    ("[9007199254740993]", "['9007199254740992']"),
    // Not computed.
    ("1e21", "'1e+21'"),
    ("1e21", "1_000_000_000_000_000_000_000"),
    ("0x20000000000000", "'9007199254740992'"),
    ("0n", "'0'"),
    ("0n", "0"),
];

/// Only TypeScript has these.
const ASSERTED: &[(&str, &str)] = &[
    ("[KEY]", "[KEY!]"),
    ("[KEY]", "[KEY as any]"),
    ("[KEY]", "[KEY satisfies string]"),
    ("[KEY!]", "[(KEY as any)]"),
    ("[A.b]", "[(A as any).b]"),
    ("['k']", "[`k` as const]"),
];

/// The type with `first` after its first member and `last` after its last one.
fn list(shell: &Shell, first: &str, last: &str) -> String {
    let (_, open, member, _) = shell;
    let close = "}\n".repeat(open.lines().count());
    let [one, two, three] = ["first", "middle", "last"].map(member);
    format!("{open}{one}{first}{two}{three}{last}{close}")
}

fn both_orders(path: &str, base: &str, ours: &str, theirs: &str) -> [MergeOutcome; 2] {
    [(ours, theirs), (theirs, ours)]
        .map(|(o, t)| merge_files(Path::new(path), base, o, t, &MergeOptions::default()).unwrap())
}

#[test]
fn one_name_added_in_two_spellings_conflicts() {
    for shell in SHELLS {
        let (path, _, _, [end, other_end]) = shell;
        let base = list(shell, "", "");
        let asserted = ASSERTED.iter().filter(|_| *path != "a.js");
        for (one, other) in SPELLINGS.iter().chain(asserted) {
            let one = format!("  {one}{end}\n");
            let other = format!("  {other}{other_end}\n");
            let ours = list(shell, "", &one);
            for (first, last) in [("", other.as_str()), (&other, "")] {
                // Two signatures of a method can be overloads, and a type with
                // `[A.b]` is one unit: apart, they stay, also if spelled alike.
                if *path == "a.tsx" && !first.is_empty() && one.contains('.') {
                    continue;
                }
                let theirs = list(shell, first, last);
                for r in both_orders(path, &base, &ours, &theirs) {
                    assert!(
                        matches!(r, MergeOutcome::Conflict { .. }),
                        "{path}\nours:\n{ours}theirs:\n{theirs}got: {r:?}"
                    );
                }
            }
        }
    }
}

#[test]
fn a_literal_and_the_name_it_prints_as_conflict() {
    let mut wrong = Vec::new();
    // Two signatures of a method can be overloads.
    for shell in SHELLS.iter().filter(|s| s.0 != "a.tsx") {
        let (path, _, _, [end, other_end]) = shell;
        let base = list(shell, "", "");
        for (one, other) in LITERALS {
            let one = format!("  {one}{end}\n");
            let other = format!("  {other}{other_end}\n");
            for (ours, theirs) in [(&one, &other), (&other, &one)] {
                let ours = list(shell, ours, "");
                let theirs = list(shell, "", theirs);
                for r in both_orders(path, &base, &ours, &theirs) {
                    if !matches!(r, MergeOutcome::Conflict { .. }) {
                        wrong.push(format!("{path} {}{one}{other}", shell.1));
                    }
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn two_names_still_merge() {
    for shell in &SHELLS[..7] {
        let (path, _, _, [end, other_end]) = shell;
        let base = list(shell, "", "");
        for (one, other) in [
            ("[KEY]", "[ OTHER ]"),
            ("[ (KEY) ]", "[KEY2]"),
            ("['j']", "[\"k\"]"),
            ("[`j`]", "[`k`]"),
            ("[A.b]", "[A['c']]"),
            ("[A.b]", "[A[b]]"),
            ("[A['b']]", "[A['c']]"),
            ("[A['b']]", "[OTHER]"),
            ("[A[0]]", "[A['1']]"),
            ("[A[1]]", "[A['01']]"),
            ("[A[1]]", "[A['0x1']]"),
            ("[A[1]]", "[A[-1]]"),
            ("[A[0n]]", "[A['1']]"),
            ("[A[1n]]", "[A['1n']]"),
            ("[A[null]]", "[A['undefined']]"),
            ("[A[null]]", "[A[nil]]"),
            ("[0n]", "['1']"),
            ("[1n]", "['1n']"),
            ("[-1]", "[1]"),
            ("[-1]", "['- 1']"),
            ("[+1]", "['+1']"),
            ("[-0]", "['-0']"),
            ("[null]", "['undefined']"),
            ("[null]", "[nil]"),
            ("[true]", "[false]"),
            // `+1n` throws, and `~1` and `!1` are not read.
            ("[+1n]", "['1']"),
            ("[~1]", "['1']"),
            ("[1e21]", "['1e21']"),
            ("[1e21]", "[1e22]"),
            ("[`a${b}`]", "[`a ${b}`]"),
            ("[`a${b}`]", "[`a${c}`]"),
        ] {
            // A type with `[A.b]` is one unit.
            if one.contains('.') && !shell.1.starts_with("class") {
                continue;
            }
            let one = format!("  {one}{end}\n");
            let other = format!("  {other}{other_end}\n");
            let ours = list(shell, "", &one);
            for r in both_orders(path, &base, &ours, &list(shell, &other, "")) {
                let want = list(shell, &other, &one);
                assert_eq!(r, MergeOutcome::Clean(want), "{path} {one}{other}");
            }
        }
    }
}

/// What both sides do to a type below the line `constant`: one adds `[K]`,
/// the other `name`.
fn added_below(shell: &Shell, constant: &str, name: &str) -> Vec<(MergeOutcome, String)> {
    let (path, _, _, [end, other_end]) = shell;
    let file = |first: &str, last: &str| format!("{constant}\n\n{}", list(shell, first, last));
    let key = format!("  [K]{end}\n");
    let other = format!("  {name}{other_end}\n");
    let base = file("", "");
    [(&key, &other), (&other, &key)]
        .into_iter()
        .flat_map(|(first, last)| {
            let both = file(first, last);
            both_orders(path, &base, &file(first, ""), &file("", last)).map(|r| (r, both.clone()))
        })
        .collect()
}

#[test]
fn a_constant_and_the_literal_it_holds_conflict() {
    let mut wrong = Vec::new();
    // Two signatures of a method can be overloads.
    for shell in SHELLS.iter().filter(|s| s.0 != "a.tsx") {
        for (constant, name) in [
            ("const K = 'k';", "['k']"),
            ("const K = 1;", "['1']"),
            ("const K = -1;", "['-1']"),
            ("const K = -1;", "[-1]"),
            ("const K = - 0x1;", "'-1'"),
            ("const K = +1;", "['1']"),
            ("const K = -0;", "['0']"),
            ("const K = -1n;", "['-1']"),
            ("const K = null;", "['null']"),
            ("const K = null;", "null"),
            ("const K = undefined;", "['undefined']"),
            ("const K = true;", "['true']"),
            ("const K = false;", "['false']"),
            ("const K = `k`;", "['k']"),
            ("const K = `k`;", "k"),
            ("export const K = -1;", "['-1']"),
            ("const J = 2, K = null;", "['null']"),
            ("const K = `k` as const;", "['k']"),
            ("const K = -1 as const;", "['-1']"),
        ] {
            if shell.0 == "a.js" && constant.contains(" as ") {
                continue;
            }
            for (r, both) in added_below(shell, constant, name) {
                if !matches!(r, MergeOutcome::Conflict { .. }) {
                    wrong.push(both);
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

#[test]
fn a_constant_and_another_name_still_merge() {
    for shell in &SHELLS[..7] {
        for (constant, name) in [
            ("const K = -1;", "['1']"),
            ("const K = -0;", "['-0']"),
            ("const K = null;", "['undefined']"),
            ("const K = true;", "['false']"),
            ("const K = `k`;", "['j']"),
            // Not known: what it holds, or which `K` it is.
            ("const K = `${k}`;", "['${k}']"),
            ("const K = -k;", "['-k']"),
            ("const K = !1;", "['false']"),
            ("let K = -1;", "['-1']"),
            ("const K = null;\nfunction g(K) {}", "['null']"),
        ] {
            for (r, both) in added_below(shell, constant, name) {
                assert_eq!(r, MergeOutcome::Clean(both), "{} {constant} {name}", shell.0);
            }
        }
    }
}

/// A side that only respaces a name still has the same member.
#[test]
fn a_respaced_name_is_the_same_member() {
    for shell in &SHELLS[..7] {
        let (path, _, member, [end, other_end]) = shell;
        let with = |name: &str, end: &str| list(shell, &format!("  {name}{end}\n"), "");
        let base = with("[KEY]", end);
        let respaced = with("[ KEY ]", end);
        for r in both_orders(path, &base, &respaced, &list(shell, "", "")) {
            assert!(matches!(r, MergeOutcome::Conflict { .. }), "{path} {r:?}");
        }
        // As for any edit: one of the spacing alone gives way to a real one.
        let edited = with("[KEY]", other_end);
        for r in both_orders(path, &base, &respaced, &edited) {
            assert_eq!(r, MergeOutcome::Clean(edited.clone()), "{path}");
        }
        let added = list(shell, &format!("  [KEY]{end}\n"), &member("added"));
        let want = list(shell, &format!("  [ KEY ]{end}\n"), &member("added"));
        for r in both_orders(path, &base, &respaced, &added) {
            assert_eq!(r, MergeOutcome::Clean(want.clone()), "{path}");
        }
    }
}

/// Theirs edits the member that ours writes in the other way: one member, so
/// it doesn't stay twice, once as each side has it.
#[test]
fn a_property_read_in_the_other_way_is_the_same_member() {
    for shell in SHELLS.iter().filter(|s| s.1.starts_with("class")) {
        let (path, _, _, [end, other_end]) = shell;
        let with = |name: &str, end: &str| list(shell, &format!("  {name}{end}\n"), "");
        for (one, other) in [("[A.b]", "[A['b']]"), ("[A['b']]", "[A.b]")] {
            let base = with(one, end);
            let rewritten = with(other, end);
            let edited = with(one, other_end);
            // Clean only with both edits: the new spelling and the new value.
            let both = MergeOutcome::Clean(with(other, other_end));
            for r in both_orders(path, &base, &rewritten, &edited) {
                assert!(
                    r == both || matches!(r, MergeOutcome::Conflict { .. }),
                    "{path} {r:?}"
                );
            }
            for r in both_orders(path, &base, &rewritten, &list(shell, "", "")) {
                assert!(matches!(r, MergeOutcome::Conflict { .. }), "{path} {r:?}");
            }
        }
    }
}

/// Object literals: a path, what stands before the entries and what after.
const OBJECTS: &[(&str, &str, &str)] = &[
    ("a.ts", "const a = {\n", "};\n"),
    ("a.js", "export const a = {\n", "};\n"),
    ("a.ts", "const a = {\nin: {\n", "},\n};\n"),
    ("a.js", "function f() {\nreturn {\n", "};\n}\n"),
    ("a.tsx", "const a = f({\n", "});\n"),
];

fn object((_, open, close): &(&str, &str, &str), first: &str, last: &str) -> String {
    format!("{open}  first: 0,\n{first}  mid: 0,\n  last: 0,\n{last}{close}")
}

/// Whether the entries `one` and `other` conflict in each literal, added at
/// different places. Where they don't, both must be there.
fn in_objects(objects: &[(&str, &str, &str)], one: &str, other: &str, conflict: bool) {
    let (one, other) = (format!("  {one},\n"), format!("  {other},\n"));
    for shell in objects {
        let base = object(shell, "", "");
        for (first, last) in [(&one, &other), (&other, &one)] {
            let (ours, theirs) = (object(shell, first, ""), object(shell, "", last));
            for r in both_orders(shell.0, &base, &ours, &theirs) {
                if conflict {
                    assert!(
                        matches!(r, MergeOutcome::Conflict { .. }),
                        "{shell:?}{first}{last}{r:?}"
                    );
                } else {
                    let want = object(shell, first, last);
                    assert_eq!(r, MergeOutcome::Clean(want), "{shell:?}{first}{last}");
                }
            }
        }
    }
}

#[test]
fn one_key_added_to_an_object_in_two_spellings_conflicts() {
    for (one, other) in SPELLINGS {
        in_objects(OBJECTS, &format!("{one}: 1"), &format!("{other}: 2"), true);
        in_objects(OBJECTS, &format!("{one}() {{}}"), &format!("{other}: 2"), true);
    }
    for (one, other) in ASSERTED {
        let ts = [OBJECTS[0], OBJECTS[2], OBJECTS[4]];
        in_objects(&ts, &format!("{one}: 1"), &format!("{other}: 2"), true);
    }
    let keys = [
        ("['k']", "k"),
        ("[0]", "'0'"),
        ("0x1", "1"),
        ("\\u006b", "k"),
        ("'\\x6b'", "k"),
        ("''", "[\"\"]"),
        ("['__proto__']", "[`__proto__`]"),
    ];
    for (one, other) in LITERALS.iter().chain(&keys) {
        in_objects(OBJECTS, &format!("{one}: 1"), &format!("{other}: 2"), true);
        in_objects(OBJECTS, &format!("{one}() {{}}"), &format!("{other}: 2"), true);
        let getters = [one, other].map(|key| format!("get {key}() {{ return 1; }}"));
        in_objects(OBJECTS, &getters[0], &getters[1], true);
    }
}

/// `__proto__: a` sets the prototype, and JavaScript can't load a file with
/// two of them in one literal.
#[test]
fn two_prototypes_added_to_an_object_conflict() {
    let spellings = ["__proto__", "'__proto__'", "\"__proto__\"", "'\\x5f_proto__'"];
    for one in spellings {
        for other in spellings {
            in_objects(OBJECTS, &format!("{one}: x"), &format!("{other}: y"), true);
        }
        // A method, a shorthand or a computed key is a property of that name.
        let in_calls = &OBJECTS[3..];
        for property in ["__proto__() {}", "__proto__", "['__proto__']: 1"] {
            in_objects(in_calls, &format!("{one}: x"), property, false);
        }
    }
}

#[test]
fn two_keys_added_to_an_object_still_merge() {
    for (one, other) in [
        ("[KEY]", "[ OTHER ]"),
        ("[A.b]", "[A['c']]"),
        ("[A.b]", "[A[b]]"),
        ("['k']", "[k]"),
        ("['k']", "j"),
        ("[0n]", "['1']"),
        ("[-1]", "1"),
        ("[null]", "'undefined'"),
        ("1n", "'1n'"),
        ("['__proto__']", "__proto__"),
        ("1e21", "'1e21'"),
        ("1e20", "1e21"),
        ("[`a${b}`]", "[`a${b} `]"),
    ] {
        in_objects(OBJECTS, &format!("{one}: 1"), &format!("{other}: 2"), false);
    }
    in_objects(
        OBJECTS,
        "get ['k']() { return 1; }",
        "set k(v) {}",
        false,
    );
}

/// Ours only writes the key in another way: it is still one entry.
#[test]
fn a_respelled_key_of_an_object_is_the_same_entry() {
    for shell in &OBJECTS[..3] {
        for (one, other) in [("[KEY]", "[(KEY)]"), ("['k']", "k"), ("[A.b]", "[A['b']]")] {
            let with = |key: &str, value: &str| object(shell, &format!("  {key}: {value},\n"), "");
            let base = with(one, "1");
            let ours = with(other, "1");
            for theirs in [with(one, "2"), object(shell, "", "")] {
                for r in both_orders(shell.0, &base, &ours, &theirs) {
                    assert!(matches!(r, MergeOutcome::Conflict { .. }), "{shell:?}{r:?}");
                }
            }
            // An edit inside the entry's value.
            let base = with(one, "{\n    x: 1,\n    y: 1,\n    z: 1,\n  }");
            let ours = base.replace(one, other);
            let theirs = base.replace("z: 1", "z: 2");
            let want = ours.replace("z: 1", "z: 2");
            for r in both_orders(shell.0, &base, &ours, &theirs) {
                assert_eq!(r, MergeOutcome::Clean(want.clone()), "{shell:?}");
            }
        }
    }
}
