//! Members named by a member expression (`[Symbol.iterator]`, `[A.b]`) split
//! an interface or a class like any other, and a conflict in an interface
//! stays between its braces.

use std::path::Path;
use yonk_core::line::ConflictStyle;
use yonk_core::merge::merge_files;
use yonk_core::parse::parse_entities;
use yonk_core::{Language, MergeOptions, MergeOutcome};

const INTERFACE: &str = "interface A {";
const CLASS: &str = "class A {";
const FIELDS: [&str; 2] = ["first: string;", "last: string;"];
const EXTRA: &str = "extra: number;";

/// `head`, one member a line, `}`, and a function after it.
fn body(head: &str, members: &[&str]) -> String {
    let members: String = members.iter().map(|m| format!("  {m}\n")).collect();
    format!("{head}\n{members}}}\n\nfunction after() {{\n  return 1;\n}}\n")
}

/// `members` with `new` put before the one at `at`.
fn with<'a>(members: &[&'a str], at: usize, new: &'a str) -> Vec<&'a str> {
    let mut out = members.to_vec();
    out.insert(at, new);
    out
}

fn merge_as(style: ConflictStyle, base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    let mut opts = MergeOptions::default();
    opts.line.style = style;
    merge_files(Path::new("a.ts"), base, ours, theirs, &opts).unwrap()
}

fn merge(base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    merge_as(ConflictStyle::Merge, base, ours, theirs)
}

/// Both side orders conflict, in every style, and all markers are between the
/// braces of the type that `head` opens.
fn assert_conflict_inside(head: &str, base: &str, one: &str, other: &str) {
    for style in [
        ConflictStyle::Merge,
        ConflictStyle::Diff3,
        ConflictStyle::Zdiff3,
    ] {
        for (ours, theirs) in [(one, other), (other, one)] {
            let MergeOutcome::Conflict { merged, .. } = merge_as(style, base, ours, theirs) else {
                panic!("clean:\nbase:\n{base}ours:\n{ours}theirs:\n{theirs}");
            };
            let lines: Vec<&str> = merged.lines().collect();
            let at = |start: &str| lines.iter().position(|l| l.starts_with(start)).unwrap();
            let last = lines
                .iter()
                .rposition(|l| l.starts_with(">>>>>>>"))
                .unwrap();
            assert_eq!(lines.iter().filter(|l| **l == head).count(), 1, "{merged}");
            let open = at(head);
            let close = open + lines[open..].iter().position(|l| *l == "}").unwrap();
            assert!(open < at("<<<<<<<") && last < close, "{merged}");
        }
    }
}

/// `new` added first, in the middle and last, against [`EXTRA`] at the end:
/// clean, with the exact text. Added last, both are at one place, ours first.
fn assert_adds_merge(head: &str, members: &[&str], new: &str) {
    let base = body(head, members);
    let end = members.len();
    let other = body(head, &with(members, end, EXTRA));
    for at in 0..=end {
        let one = with(members, at, new);
        let text = body(head, &one);
        let new_first = body(head, &with(&one, end + 1, EXTRA));
        let extra_first = if at == end {
            body(head, &with(&with(members, end, EXTRA), end + 1, new))
        } else {
            new_first.clone()
        };
        for (ours, theirs, want) in [(&text, &other, new_first), (&other, &text, extra_first)] {
            assert_eq!(
                merge(&base, ours, theirs),
                MergeOutcome::Clean(want),
                "{new} at {at}"
            );
        }
    }
}

#[test]
fn a_computed_member_merges_with_an_addition_at_the_end() {
    for new in [
        "[Symbol.iterator](): Iterator<string>;",
        "[A.b]: number;",
        "readonly [A.b.c]?: number;",
        "get [A.b](): number;",
        "['x.y']: number;",
    ] {
        assert_adds_merge(INTERFACE, &FIELDS, new);
        assert_adds_merge("type A = {", &FIELDS, new);
    }
    // Beside members that are not plain properties.
    let mixed = ["first: string;", "[KEY]: string;", "run(): void;"];
    assert_adds_merge(INTERFACE, &mixed, "[Symbol.iterator](): Iterator<string>;");
    for new in [
        "*[Symbol.iterator]() { yield 1; }",
        "[A.b]() { return 1; }",
        "['x.y']() { return 1; }",
        "static [A.b] = 1;",
    ] {
        assert_adds_merge(CLASS, &FIELDS, new);
    }
}

#[test]
fn an_unreadable_name_keeps_the_whole_interface_in_every_version() {
    let methods = ["first: string;", "last: string;", "run(): void;"];
    for (members, new) in [
        (&FIELDS[..], "[a?.b]: number;"),
        (&FIELDS[..], "'x/y': number;"),
        (&FIELDS[..], "'x.y'(): number;"),
        (&FIELDS[..], "[`x.y`]: number;"),
        // Two members on one line.
        (&FIELDS[..], "x: number; y: number;"),
        // A dotted string splits only a type of plain properties.
        (&methods[..], "['x.y']: number;"),
    ] {
        let base = body(INTERFACE, members);
        let end = members.len();
        let other = body(INTERFACE, &with(members, end, EXTRA));
        for at in 0..end {
            let one = with(members, at, new);
            let want = MergeOutcome::Clean(body(INTERFACE, &with(&one, end + 1, EXTRA)));
            let one = body(INTERFACE, &one);
            assert_eq!(merge(&base, &one, &other), want, "{new} at {at}");
            assert_eq!(merge(&base, &other, &one), want, "{new} at {at}");
        }
        // At one place, only git's line merge is left.
        let one = body(INTERFACE, &with(members, end, new));
        assert_conflict_inside(INTERFACE, &base, &one, &other);
    }
}

#[test]
fn one_computed_name_added_with_two_types_conflicts() {
    for (head, one, other) in [
        (
            INTERFACE,
            "[Symbol.iterator](): Iterator<string>;",
            "[Symbol.iterator](): Iterator<number>;",
        ),
        (INTERFACE, "[A.b]: number;", "[A.b]: string;"),
        (INTERFACE, "[A.b]: number;", "[ A . b ]: string;"),
        (INTERFACE, "['x.y']: number;", "['x.y']: string;"),
        (INTERFACE, "['x.y']: number;", "\"x.y\": string;"),
        (CLASS, "[A.b]() { return 1; }", "[A.b]() { return 2; }"),
        (CLASS, "['x.y']() { return 1; }", "['x.y']() { return 2; }"),
    ] {
        let base = body(head, &FIELDS);
        for (i, j) in [(0, 0), (1, 1), (2, 2), (0, 2), (2, 0), (1, 2)] {
            let ours = body(head, &with(&FIELDS, i, one));
            let theirs = body(head, &with(&FIELDS, j, other));
            assert_conflict_inside(head, &base, &ours, &theirs);
        }
    }
}

#[test]
fn a_dotted_string_against_a_name_it_may_be_conflicts_inside() {
    let base = body(INTERFACE, &FIELDS);
    for other in ["[KEY]: string;", "run(): void;", "[k: string]: string;"] {
        for (i, j) in [(0, 2), (2, 0), (2, 2)] {
            let ours = body(INTERFACE, &with(&FIELDS, i, "['x.y']: string;"));
            let theirs = body(INTERFACE, &with(&FIELDS, j, other));
            assert_conflict_inside(INTERFACE, &base, &ours, &theirs);
        }
    }
}

#[test]
fn edits_of_one_computed_member_conflict_and_others_merge() {
    for (head, old, one, other) in [
        (
            INTERFACE,
            "[A.b]: number;",
            "[A.b]: string;",
            "[A.b]: boolean;",
        ),
        (
            CLASS,
            "[A.b]() { return 1; }",
            "[A.b]() { return 2; }",
            "[A.b]() { return 3; }",
        ),
    ] {
        let of = |m: &str, end: &str| body(head, &["first: string;", m, end]);
        let base = of(old, "last: string;");
        assert_conflict_inside(
            head,
            &base,
            &of(one, "last: string;"),
            &of(other, "last: string;"),
        );
        let theirs = of(old, "last: number;");
        let want = MergeOutcome::Clean(of(one, "last: number;"));
        assert_eq!(merge(&base, &of(one, "last: string;"), &theirs), want);
        assert_eq!(merge(&base, &theirs, &of(one, "last: string;")), want);
    }
}

/// Taking the side that deleted the interface must leave none of it, so the
/// block holds the whole interface and nothing around it.
#[test]
fn deleting_the_interface_against_a_computed_member_conflicts() {
    let after = "function after() {\n  return 1;\n}\n";
    for new in [
        "[Symbol.iterator](): Iterator<string>;",
        "[A.b]: number;",
        "['x.y']: number;",
        "[a?.b]: number;",
    ] {
        let base = body(INTERFACE, &FIELDS);
        for at in 0..=2 {
            let changed = body(INTERFACE, &with(&FIELDS, at, new));
            for (ours, theirs) in [(after, &changed[..]), (&changed[..], after)] {
                let MergeOutcome::Conflict { merged, .. } = merge(&base, ours, theirs) else {
                    panic!("clean: {new} at {at}");
                };
                let end = merged.find(">>>>>>>").unwrap();
                let block = &merged[merged.find("<<<<<<<").unwrap()..end];
                assert!(
                    block.contains(changed.split("}\n").next().unwrap()),
                    "{merged}"
                );
                assert!(merged[end..].ends_with(after), "{merged}");
            }
        }
    }
}

#[test]
fn the_keys_and_their_display() {
    for (src, want) in [
        (
            "interface T {\n  [A . b]: 1;\n  get [this.x.y](): 1;\n  [KEY]: 1;\n}\n",
            vec!["T.[A%2Eb]", "T.get [this%2Ex%2Ey]", "T.[KEY]"],
        ),
        (
            "class T {\n  [A.b] = 1;\n  ['x.y']() {}\n  #p = 1;\n}\n",
            vec!["T.[A.b]", "T.'x.y'", "T.#p"],
        ),
    ] {
        let names: Vec<String> = (parse_entities(Language::TypeScript, src)
            .unwrap()
            .into_iter())
        .map(|e| e.name)
        .filter(|n| n.starts_with("T.") && !n.ends_with("|$"))
        .collect();
        assert_eq!(names, want);
    }
    assert_eq!(
        Language::TypeScript.display_name("method", "T.[Symbol%2Eiterator]"),
        Some("T.[Symbol.iterator]".to_string())
    );
}

#[test]
fn rival_changes_of_one_member_of_a_whole_interface_conflict() {
    let base = body(
        INTERFACE,
        &["first: string;", "mid: string;", "last: string;"],
    );
    // `[a?.b]` keeps the interface whole.
    for (ours, theirs) in [
        // Both add one index signature, or one method.
        (
            &[
                "[k: string]: number;",
                "first: string;",
                "mid: string;",
                "last: string;",
            ][..],
            &[
                "first: string;",
                "mid: string;",
                "[k: string]: string;",
                "[a?.b]: 1;",
                "last: string;",
            ][..],
        ),
        (
            &[
                "run(): number;",
                "first: string;",
                "mid: string;",
                "last: string;",
            ],
            &[
                "first: string;",
                "mid: string;",
                "run(): string;",
                "[a?.b]: 1;",
                "last: string;",
            ],
        ),
        // One edits what the other deletes, beside one addition of both.
        (
            &[
                "first: number;",
                "[a?.b]: 1;",
                "mid: string;",
                "last: string;",
            ],
            &["[a?.b]: 1;", "mid: string;", "last: string;"],
        ),
        // One deletes what the other moves.
        (
            &["mid: string;", "last: string;"],
            &[
                "mid: string;",
                "[a?.b]: 1;",
                "first: string;",
                "last: string;",
            ],
        ),
    ] {
        assert_conflict_inside(
            INTERFACE,
            &base,
            &body(INTERFACE, ours),
            &body(INTERFACE, theirs),
        );
    }
}

/// Git's line merge keeps both copies of a member that each side moved.
#[test]
fn one_member_of_a_whole_interface_moved_to_two_places_conflicts() {
    let (k, a, b, c, d) = (
        "[k: string]: 1;",
        "a: 1;",
        "[KEY]: 1;",
        "[a?.b]: 1;",
        "z: 1;",
    );
    let base = body(INTERFACE, &[d, k, a, b, c]);
    let ours = body(INTERFACE, &[d, a, b, k, c]);
    let theirs = body(INTERFACE, &[d, a, k, b, c]);
    assert_conflict_inside(INTERFACE, &base, &ours, &theirs);
    // Both moved it to one place.
    assert_eq!(merge(&base, &ours, &ours), MergeOutcome::Clean(ours));
}

/// The spellings of one name: spacing, comments and parentheses.
const SPELLINGS: [&str; 5] = [
    "[A.b]",
    "[ A . b ]",
    "[(A.b)]",
    "[A /*c*/ .b]",
    "[(A) /* x/y.z# */ . b]",
];

/// The shells a member stands in: the path, the opening line and what follows
/// the name in two versions.
const SHELLS: [(&str, &str, [&str; 2]); 6] = [
    ("a.ts", INTERFACE, [": number;", ": string;"]),
    ("a.ts", INTERFACE, ["(): number;", "(): string;"]),
    ("a.ts", "type A = {", [": number;", ": string;"]),
    ("a.ts", CLASS, [" = 1;", " = 2;"]),
    ("a.js", CLASS, [" = 1;", " = 2;"]),
    ("a.js", CLASS, ["() { return 1; }", "() { return 2; }"]),
];

/// Members that `path` can hold.
fn plain(path: &str) -> [&'static str; 2] {
    match path {
        "a.js" => ["first = 1;", "last = 1;"],
        _ => FIELDS,
    }
}

fn merge_at(path: &str, base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    merge_files(
        Path::new(path),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .unwrap()
}

#[test]
fn every_spelling_of_a_member_expression_has_one_key() {
    for (path, head, [end, _]) in SHELLS {
        for name in SPELLINGS {
            let member = format!("{name}{end}");
            let src = body(head, &with(&plain(path), 1, &member));
            let lang = Language::from_path(Path::new(path)).unwrap();
            let entities = parse_entities(lang, &src).unwrap();
            // A type's key writes the dot `%2E`.
            let key = if head == CLASS {
                "A.[A.b]"
            } else {
                "A.[A%2Eb]"
            };
            assert!(
                entities.iter().any(|e| e.name == key),
                "{path} {member}: {entities:?}"
            );
        }
    }
}

#[test]
fn one_member_expression_added_in_two_spellings_conflicts() {
    for (path, head, [end, other_end]) in SHELLS {
        let fields = plain(path);
        let base = body(head, &fields);
        for other in SPELLINGS {
            let one = format!("[A.b]{end}");
            let other = format!("{other}{other_end}");
            for (i, j) in [(0, 0), (2, 2), (0, 2), (2, 0), (1, 2)] {
                let ours = body(head, &with(&fields, i, &one));
                let theirs = body(head, &with(&fields, j, &other));
                for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
                    let got = merge_at(path, &base, o, t);
                    assert!(
                        matches!(got, MergeOutcome::Conflict { .. }),
                        "{path}\nours:\n{o}theirs:\n{t}got: {got:?}"
                    );
                }
            }
        }
    }
}

/// `[a?.b]` keeps the type whole; the rivals in it are still found.
#[test]
fn two_spellings_in_a_whole_type_conflict() {
    let whole = ["first: string;", "[a?.b]: 1;", "mid: 1;", "last: string;"];
    for head in [INTERFACE, "type A = {"] {
        for end in [": number;", "(): number;"] {
            for (one, other) in [
                ("[A.b]", "[ A . b ]"),
                ("[A.b]", "[(A.b)]"),
                ("[A.b]", "[A /*c*/ .b]"),
                ("[KEY]", "[ KEY ]"),
                ("[KEY]", "[(KEY)]"),
                ("[a?.c]", "[ a /* c */ ?.c ]"),
                ("['x.y']", "[('x.y')]"),
                ("'x.y'", "[('x.y')]"),
            ] {
                let one = format!("{one}{end}");
                let other = format!("{other}{}", end.replace("number", "string"));
                // Added by both sides at different places.
                let base = body(head, &whole);
                for (i, j) in [(0, 4), (4, 0), (1, 3), (0, 0), (4, 4)] {
                    let ours = body(head, &with(&whole, i, &one));
                    let theirs = body(head, &with(&whole, j, &other));
                    assert_conflict_inside(head, &base, &ours, &theirs);
                }
                // Moved by one side, spelled anew and edited by the other.
                let at = |i, m: &str| body(head, &with(&whole, i, m));
                assert_conflict_inside(head, &at(0, &one), &at(4, &one), &at(0, &other));
            }
        }
    }
}

/// One side edits `[A.b]`, the other the same member as `[(A.b)]`.
#[test]
fn edits_of_one_member_in_two_spellings() {
    for (path, head, [end, other_end]) in SHELLS {
        let [first, last] = plain(path);
        let third = other_end.replace('2', "3").replace("string", "boolean");
        for spelling in &SPELLINGS[1..] {
            let of = |m: &str, last: &str| body(head, &[first, m, last]);
            let old = format!("[A.b]{end}");
            let base = of(&old, last);
            let edited = format!("[A.b]{other_end}");
            let ours = of(&edited, last);
            // Both changed what the member is.
            let theirs = of(&format!("{spelling}{third}"), last);
            // The other side only spelled it anew, and edited another member.
            let changed = last.replace("string", "number").replace('1', "5");
            let beside = of(&old, &changed);
            for swap in [false, true] {
                let merge = |x: &str, y: &str| match swap {
                    false => merge_at(path, &base, x, y),
                    true => merge_at(path, &base, y, x),
                };
                let got = merge(&ours, &theirs);
                assert!(
                    matches!(got, MergeOutcome::Conflict { .. }),
                    "{path} {spelling}: {got:?}"
                );
                let respelled = of(&format!("{spelling}{end}"), last);
                let want = of(&format!("{spelling}{end}"), &changed);
                assert_eq!(merge(&respelled, &beside), MergeOutcome::Clean(want));
            }
        }
    }
}

/// A comment in a computed name can hold what an unreadable name does.
#[test]
fn an_unreadable_name_stays_unreadable_in_every_spelling() {
    for name in ["[a?.b]", "[ a /* c */ ?.b ]", "[(a?.b)]", "[(a?.b).c]"] {
        let base = body(INTERFACE, &FIELDS);
        let new = format!("{name}: number;");
        let one = with(&FIELDS, 1, &new);
        let src = body(INTERFACE, &one);
        let entities = parse_entities(Language::TypeScript, &src).unwrap();
        assert!(entities.iter().all(|e| !e.name.starts_with("A.")), "{name}");
        let other = body(INTERFACE, &with(&FIELDS, 2, EXTRA));
        let want = MergeOutcome::Clean(body(INTERFACE, &with(&one, 3, EXTRA)));
        assert_eq!(merge(&base, &src, &other), want, "{name}");
        assert_eq!(merge(&base, &other, &src), want, "{name}");
    }
}

/// `[A['b']]` is `[A.b]`, also where the name keeps the type whole.
#[test]
fn a_property_read_in_brackets_is_the_one_after_a_dot() {
    let whole = ["first: string;", "[a?.b]: 1;", "last: string;"];
    for (one, other) in [
        ("[A.b]: 1;", "[A['b']]: 2;"),
        ("[f().b]: 1;", "[f()['b']]: 2;"),
        ("[f().b](): 1;", "[f()[\"b\"]](): 2;"),
    ] {
        for members in [&FIELDS[..], &whole[..]] {
            let base = body(INTERFACE, members);
            let end = members.len();
            for (i, j) in [(0, end), (end, 0), (1, end), (end, end)] {
                let ours = body(INTERFACE, &with(members, i, one));
                let theirs = body(INTERFACE, &with(members, j, other));
                assert_conflict_inside(INTERFACE, &base, &ours, &theirs);
            }
        }
    }
}
