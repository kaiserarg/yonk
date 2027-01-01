//! One side puts a new member in an `#if`, so its type stays whole while it
//! splits in the other versions, and the other side edits a member. The new
//! member may share lines with the edited one: nothing moved, so the edit is
//! not half made where git merges cleanly.

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

const SHARED: &str = "SELECT p.Id, p.Bool, p.Ints, p.Strings FROM Entity AS p";

fn method(name: &str, sql: &str) -> String {
    format!("    public override void {name}()\n    {{\n        base.{name}();\n\n        AssertSql(\n            \"\"\"\n{sql}\n\"\"\");\n    }}\n")
}

fn class(members: &[&str]) -> String {
    let members = members.join("\n");
    format!("using System;\n\npublic class ATest : Base\n{{\n    public ATest(Fixture fixture)\n        : base(fixture)\n    {{\n    }}\n\n{members}}}\n")
}

fn concat(param: &str, alias: &str) -> String {
    method(
        "Concat",
        &format!("{param}='[11,111]' (Size = 8)\n\n{SHARED}\nWHERE (\n    SELECT COUNT(*)\n    FROM json_each({param}) AS {alias}) = 2"),
    )
}

fn contains() -> String {
    method("Contains", &format!("{SHARED}\nWHERE p.Int IN (10, 999)"))
}

fn in_if(member: &str) -> String {
    format!("#if NET10_0_OR_GREATER\n{member}#endif\n")
}

/// Merges in both side orders, with both diffs and both line endings: each
/// must be clean with `want`, or conflict if that is `None`.
fn check(name: &str, [base, ours, theirs]: [&str; 3], want: Option<&str>) {
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        for [ours, theirs] in [[ours, theirs], [theirs, ours]] {
            for end in ["\n", "\r\n"] {
                let to = |s: &str| s.replace('\n', end);
                let mut opts = MergeOptions::default();
                opts.line.diff_algorithm = diff;
                let path = Path::new("ATest.cs");
                let got = merge_files(path, &to(base), &to(ours), &to(theirs), &opts);
                let got = match got.expect("merge never errors") {
                    MergeOutcome::Clean(text) => Some(text),
                    MergeOutcome::Conflict { .. } => None,
                };
                assert_eq!(got, want.map(to), "{name}, {diff:?}, {end:?}");
            }
        }
    }
}

#[test]
fn an_edit_beside_a_new_member_in_an_if_that_shares_a_line_merges() {
    let (old, new) = (concat("@ints", "i"), concat("@p", "p0"));
    let (added, last) = (in_if(&contains()), method("Last", "SELECT 1"));
    for (name, was, edited, grown, want) in [
        (
            "before it",
            class(&[&old, &last]),
            class(&[&new, &last]),
            class(&[&added, &old, &last]),
            class(&[&added, &new, &last]),
        ),
        (
            "after it",
            class(&[&old, &last]),
            class(&[&new, &last]),
            class(&[&old, &added, &last]),
            class(&[&new, &added, &last]),
        ),
        (
            "elsewhere",
            class(&[&old, &last]),
            class(&[&new, &last]),
            class(&[&old, &last, &added]),
            class(&[&new, &last, &added]),
        ),
    ] {
        check(name, [&was, &edited, &grown], Some(&want));
        // The same in a type within another.
        let nest =
            |s: &str| s.replace("public class ATest", "class Outer\n{\npublic class ATest") + "}\n";
        let [was, edited, grown, want] = [&was, &edited, &grown, &want].map(|s| nest(s));
        check(
            &format!("{name}, nested"),
            [&was, &edited, &grown],
            Some(&want),
        );
    }
}

#[test]
fn members_added_beside_a_new_member_in_an_if_merge() {
    let (old, new) = (concat("@ints", "i"), concat("@p", "p0"));
    let (added, last) = (in_if(&contains()), method("Last", "SELECT 1"));
    let mine = method("Mine", &format!("{SHARED}\nLIMIT 2"));
    let nested =
        "    public class Row\n    {\n        public int Id;\n\n        void Clear() { }\n    }\n";
    let base = class(&[&old, &last]);
    let grown = class(&[&added, &old, &last]);
    for (name, members) in [
        ("between", vec![&*new, &mine, &last]),
        ("last", vec![&*new, &last, &mine]),
        ("a nested type", vec![&*new, nested, &last]),
        ("one renamed", vec![&*new, &mine]),
    ] {
        let want = [vec![&*added], members.clone()].concat();
        check(name, [&base, &class(&members), &grown], Some(&class(&want)));
    }
}

#[test]
fn a_member_added_where_the_other_side_changed_the_type_conflicts() {
    let (old, last) = (concat("@ints", "i"), method("Last", "SELECT 1"));
    let mine = method("Mine", "SELECT 2");
    let base = class(&[&old, &last, &method("End", "SELECT 3")]);
    let longer = class(&[&old, &mine, &last, &method("End", "SELECT 3")]);
    // Both members around it are in an `#if` now, and it would be too.
    let both = in_if(&format!("{old}\n{last}"));
    let wrapped = class(&[&both, &method("End", "SELECT 3")]);
    check("wrapped", [&base, &longer, &wrapped], None);
    // The type is gone, and its `#if` is in the one before it.
    let two = |a: &[&str], b: &[&str]| {
        let b = class(b).replace("using System;\n\n", "");
        class(a) + "\n" + &b.replace("ATest", "BTest")
    };
    let (x, y) = (method("X", "SELECT 4"), method("Y", "SELECT 5"));
    let base = two(&[&x, &y], &[&old, &last]);
    let longer = two(&[&x, &y], &[&old, &mine, &last]);
    let gone = class(&[&in_if(&contains()), &x, &old, &last]);
    check("deleted", [&base, &longer, &gone], None);
}

#[test]
fn an_edit_to_a_member_that_did_not_stay_as_it_was_still_conflicts() {
    let (old, new) = (concat("@ints", "i"), concat("@p", "p0"));
    let last = method("Last", "SELECT 1");
    let base = class(&[&old, &last]);
    let edited = class(&[&new, &last]);
    // The new member took the edited one's place.
    let replaced = class(&[&in_if(&contains()), &last]);
    check("deleted", [&base, &edited, &replaced], None);
    // The `#if` has the member as it was, the `#else` another version of it.
    let twin = old.replace("= 2", "= 3");
    let both = format!("#if X\n{old}#else\n{twin}#endif\n");
    check(
        "two branches",
        [&base, &edited, &class(&[&both, &last])],
        None,
    );
}

#[test]
fn an_edit_to_a_member_with_another_version_in_an_else_conflicts() {
    let (old, new) = (concat("@ints", "i"), concat("@p", "p0"));
    let (last, mine) = (method("Last", "SELECT 1"), method("Mine", "SELECT 2"));
    let twin = old.replace("= 2", "= 3");
    let short = method("Concat", "SELECT 3");
    let params = twin.replace("void Concat()", "Task Concat(int n)");
    let base = class(&[&old, &last]);
    let either = |one: &str, rest: &str| class(&[&format!("#if X\n{one}{rest}#endif\n"), &last]);
    let edited = class(&[&new, &last, &mine]);
    let renamed = class(&[&new.replace("Concat", "Join"), &last, &mine]);
    let deleted = class(&[&last, &mine]);
    for (name, whole) in [
        ("another body", either(&old, &format!("#else\n{short}"))),
        ("#else", either(&old, &format!("#else\n{twin}"))),
        ("#elif", either(&old, &format!("#elif Y\n{twin}"))),
        (
            "#elif and #else",
            either(&old, &format!("#elif Y\n{}#else\n{twin}", contains())),
        ),
        ("other parameters", either(&old, &format!("#else\n{params}"))),
        ("as it was in the #else", either(&twin, &format!("#else\n{old}"))),
        (
            "as it was in the #else, other parameters",
            either(&params, &format!("#else\n{old}")),
        ),
    ] {
        check(&format!("{name}, edited"), [&base, &edited, &whole], None);
        check(&format!("{name}, renamed"), [&base, &renamed, &whole], None);
        check(&format!("{name}, deleted"), [&base, &deleted, &whole], None);
    }
}

#[test]
fn an_edit_to_a_member_with_nothing_of_it_in_the_else_merges() {
    let (old, new) = (concat("@ints", "i"), concat("@p", "p0"));
    let (last, mine) = (method("Last", "SELECT 1"), method("Mine", "SELECT 2"));
    let base = class(&[&old, &last]);
    let edited = class(&[&new, &last, &mine]);
    let other = contains().replace("base.Contains();", "Concat();\n        Concat2();");
    let branches = format!("#if X\n{}#else\n{other}#endif\n", contains());
    for (name, whole, want) in [
        (
            "wrapped",
            class(&[&in_if(&old), &last]),
            class(&[&in_if(&new), &last, &mine]),
        ),
        (
            "an #else that calls it",
            class(&[&branches, &old, &last]),
            class(&[&branches, &new, &last, &mine]),
        ),
        (
            "wrapped, with an unrelated #else",
            class(&[&format!("#if X\n{old}#else\n{}#endif\n", contains()), &last]),
            class(&[
                &format!("#if X\n{new}#else\n{}#endif\n", contains()),
                &last,
                &mine,
            ]),
        ),
    ] {
        check(name, [&base, &edited, &whole], Some(&want));
    }
}

/// A short method whose lines stand in other methods too.
fn short(name: &str, lines: &[&str]) -> String {
    let lines: String = lines.iter().map(|l| format!("        {l}\n")).collect();
    format!("    void {name}()\n    {{\n{lines}    }}\n")
}

#[test]
fn a_member_renamed_while_the_other_side_edits_it_keeps_the_conflict() {
    // Git puts the edit that came with the new name into the copy in the `#if`.
    let old = ["Open();", "Open();", "Log(1);", "Run();"];
    let base = class(&[&short("A", &["Log(1);", "Run();"]), &short("B", &old)]);
    let renamed = class(&[
        &short("A", &["Log(1);", "a();"]),
        &short("C", &["Open();", "Open();", "c();", "Run();"]),
    ]);
    let edited = class(&[
        &short("A", &["Log(1);", "Run();"]),
        &short("B", &["b();", "Open();", "Log(1);", "Run();"]),
        &in_if(&short("N", &old)),
    ]);
    check("renamed", [&base, &renamed, &edited], None);
}

/// A file of types, each with its members and nothing else.
fn types(types: &[(&str, &[&str])]) -> String {
    let types = types.iter().map(|(name, members)| {
        let members = members.join("\n");
        format!("\nclass {name}\n{{\n{members}}}\n")
    });
    format!("using System;\n{}", types.collect::<String>())
}

// In these, git lines the code in the `#if` up with a member that looks like
// it, and the member as it was in base comes back or stays.

#[test]
fn a_member_deleted_while_the_other_side_moves_it_does_not_come_back() {
    let (one, two) = (["Run();", "Sql();", "Close();", "Run();"], ["Close();"]);
    let (three, four) = (["Run();", "Open();", "Sql();", "Run();"], ["Sql();", "Open();"]);
    let edited = short("M3", &["Run();", "o();", "Sql();", "Run();"]);
    let [m1, m2] = [short("M1", &one), short("M2", &two)];
    let [m3, m4] = [short("M3", &three), short("M4", &four)];
    let base = types(&[("A", &[&m1, &m2, &m3, &m4])]);
    let deleted = types(&[("A", &[&short("N1", &one), &m2, &edited])]);
    let added = in_if(&short("New", &four));
    let moved = types(&[("A", &[&m1, &added, &m2, &m4, &m3])]);
    check("deleted", [&base, &deleted, &moved], None);
}

#[test]
fn a_member_renamed_while_the_other_side_moves_it_is_not_there_twice() {
    let twins = |name: &str, one: &[&str], two: &[&str]| {
        format!("#if X\n{}#else\n{}#endif\n", short(name, one), short(name, two))
    };
    // The side without the `#if` renames it.
    let five = ["Sql();", "Log(1);", "Run();", "Open();"];
    let m5 = short("M5", &five);
    let m6 = short("M6", &["Run();", "Open();"]);
    let edited = short("M6", &["o();", "Open();"]);
    let m7 = short("M7", &["Open();", "Log(1);", "Sql();", "Close();"]);
    let [old, new] = ["M8", "N8"].map(|n| short(n, &["Close();", "Open();"]));
    let both = twins("M5", &five, &["Open();"; 4]);
    let base = types(&[("A", &[]), ("B", &[&m5, &m6, &m7, &old])]);
    let renamed = types(&[("A", &[]), ("B", &[&m5, &edited, &new, &m7])]);
    let other = short("Other", &["Open();", "Log(1);", "Open();", "Close();"]);
    let moved = types(&[("A", &[&other]), ("B", &[&old, &both, &m6, &m7])]);
    check("beside the #if", [&base, &renamed, &moved], None);
    // The side with the `#if` does.
    let [old, new] = ["M1", "N1"].map(|n| short(n, &["Open();", "Log(1);"]));
    let m2 = short("M2", &["Log(1);", "Open();", "Run();", "Log(1);"]);
    let edited = short("M2", &["Log(1);", "Open();", "Run();", "o();"]);
    let (one, two) = (["Run();", "Run();", "Run();", "Log(1);"], ["Run();", "Log(1);"]);
    let base = types(&[("A", &[&old, &m2])]);
    let moved = types(&[("A", &[&edited, &old])]);
    let renamed = types(&[("A", &[&m2, &twins("New", &one, &two), &new])]);
    check("with the #if", [&base, &moved, &renamed], None);
}

#[test]
fn a_member_moved_into_the_type_is_not_left_where_it_was() {
    let six = ["Log(1);", "Run();", "Open();", "Run();"];
    let [m1, m2] = [short("M1", &["Run();", "Run();"]), short("M2", &["Log(1);"])];
    let [m3, m4, m5] = ["M3", "M4", "M5"].map(|m| short(m, &["Run();"]));
    let m6 = short("M6", &six);
    let new = short("New", &["Log(1);", "Open();", "Open();", "Run();"]);
    let base = types(&[("A", &[&m1, &m2, &m3]), ("B", &[&m4, &m5, &m6])]);
    let out = types(&[("A", &[&m1, &m3]), ("B", &[&m2, &m4, &m5, &m6, &new])]);
    let added = in_if(&short("Other", &six));
    let up = types(&[("A", &[&m2, &m1, &m3]), ("B", &[&m4, &m5, &added, &m6])]);
    check("moved twice", [&base, &out, &up], None);
}
