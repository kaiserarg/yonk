//! Members both sides add to or remove from a TypeScript union of string
//! literals (bead yonk-cw5k9.69): merged as a set, and what must stay a
//! conflict.

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

fn merge([base, ours, theirs]: [&str; 3], diff: DiffAlgorithm) -> MergeOutcome {
    let mut opts = MergeOptions::default();
    opts.line.diff_algorithm = diff;
    merge_files(Path::new("modes.ts"), base, ours, theirs, &opts).expect("merge never errors")
}

/// Merge with the default diff and with the merge driver's (histogram).
fn each_diff(texts: [&str; 3], check: impl Fn(&str, MergeOutcome)) {
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        check(&format!("{diff:?}"), merge(texts, diff));
    }
}

fn assert_merges(texts: [&str; 3], want: &str) {
    each_diff(texts, |how, got| match got {
        MergeOutcome::Clean(text) => assert_eq!(text, want, "{how}"),
        MergeOutcome::Conflict { merged, .. } => panic!("{how} conflicts:\n{merged}"),
    });
}

/// `wants`: the result, and the one with the sides swapped.
fn assert_clean([base, ours, theirs]: [&str; 3], wants: [&str; 2]) {
    assert_merges([base, ours, theirs], wants[0]);
    assert_merges([base, theirs, ours], wants[1]);
}

fn assert_conflict([base, ours, theirs]: [&str; 3]) {
    for texts in [[base, ours, theirs], [base, theirs, ours]] {
        each_diff(texts, |how, got| {
            if let MergeOutcome::Clean(text) = got {
                panic!("{how} merges clean:\n{text}");
            }
        });
    }
}

/// The members' lines, `a b` for `'a'` and `'b'`. A word that starts with `=`
/// is a member as it is.
fn lines(members: &str, indent: &str) -> String {
    let lines: Vec<String> = members
        .split(' ')
        .map(|m| match m.strip_prefix('=') {
            Some(as_is) => format!("{indent}| {as_is}"),
            None => format!("{indent}| '{m}'"),
        })
        .collect();
    lines.join("\n")
}

/// A file with such a union and a function that takes it.
fn file(members: &str) -> String {
    format!(
        "import {{ run }} from './run';\n\nexport type Mode =\n{};\n\nexport function start(mode: Mode) {{\n  return run(mode);\n}}\n",
        lines(members, "  ")
    )
}

fn clean_in(render: impl Fn(&str) -> String, lists: [&str; 3], wants: [&str; 2]) {
    let [b, o, t] = lists.map(&render);
    let wants = wants.map(&render);
    assert_clean([&b, &o, &t], [&wants[0], &wants[1]]);
}

fn clean(lists: [&str; 3], wants: [&str; 2]) {
    clean_in(file, lists, wants);
}

fn conflict(lists: [&str; 3]) {
    let [b, o, t] = lists.map(file);
    assert_conflict([&b, &o, &t]);
}

#[test]
fn members_added_at_one_place_are_both_kept_ours_first() {
    clean(["a b", "a b x", "a b y"], ["a b x y", "a b y x"]);
    clean(["a b", "a x b", "a y b"], ["a x y b", "a y x b"]);
    clean(["a b", "x a b", "y a b"], ["x y a b", "y x a b"]);
    clean(["a b", "a b x z", "a b y"], ["a b x z y", "a b y x z"]);
}

#[test]
fn a_member_one_side_removes_or_renames_is_dropped() {
    clean(["a b c", "a c x", "a b c y"], ["a c x y", "a c y x"]);
    clean(["a b c", "a n c x", "a b c y"], ["a n c x y", "a n c y x"]);
    clean(["a b c", "a b", "a b c y"], ["a b y"; 2]);
    clean(["a b c", "a b n", "a b c y"], ["a b n y"; 2]);
}

#[test]
fn neighbours_that_each_side_removes_are_both_dropped() {
    clean(["a b c d", "a c d", "a b d"], ["a d"; 2]);
}

#[test]
fn a_member_both_add_is_kept_once() {
    clean(["a b", "a b s x", "a b s y"], ["a b s x y", "a b s y x"]);
    clean(["a b", "a b x s", "a b s y"], ["a b x s y", "a b s y x"]);
}

/// The shape of the real files.
#[test]
fn a_union_in_a_declared_module_is_merged() {
    let module = |members: &str| {
        format!(
            "import \"flags\";\n\ndeclare module \"flags\" {{\n  export type OnOff =\n{};\n  export type Amount = never;\n}}\n",
            lines(members, "    ").replace('\'', "\"")
        )
    };
    let lists = ["ui.a ui.b c", "ui.a ui.n c x", "ui.a ui.b c y"];
    let wants = ["ui.a ui.n c x y", "ui.a ui.n c y x"];
    clean_in(module, lists, wants);
}

#[test]
fn line_ends_and_a_missing_semicolon_are_kept() {
    let (lists, wants) = (["a b", "a b x", "a b y"], ["a b x y", "a b y x"]);
    clean_in(|m| file(m).replace('\n', "\r\n"), lists, wants);
    clean_in(|m| file(m).replacen("';\n\n", "'\n\n", 2), lists, wants);
}

#[test]
fn another_kind_of_member_conflicts() {
    for other in ["=number", "=Speed", "=`m-${Speed}`", "=null", "=('q')"] {
        conflict([
            &format!("a {other} b"),
            &format!("a {other} b x"),
            &format!("a {other} b y"),
        ]);
        conflict(["a b", &format!("a b {other}"), "a b y"]);
    }
}

#[test]
fn a_member_one_side_renames_and_the_other_removes_conflicts() {
    conflict(["a b c", "a n c", "a c"]);
    conflict(["a b c", "a n c x", "a c y"]);
    // The new name stands elsewhere, as in a sorted union.
    conflict(["a b c", "a c n", "a c"]);
    conflict(["a b c d", "n a c d x", "a c d y"]);
}

#[test]
fn a_member_both_sides_rename_conflicts() {
    conflict(["a b c", "a n c", "a m c"]);
    conflict(["a b c", "a c n", "a c m"]);
}

#[test]
fn a_member_that_moves_to_two_other_unions_conflicts() {
    let three = |[p, q, r]: [&str; 3]| {
        let [p, q, r] = [p, q, r].map(|m| lines(m, "  "));
        format!(
            "declare module 'm' {{\n  type P =\n{p};\n  type Q =\n{q};\n  type R =\n{r};\n}}\n"
        )
    };
    let b = three(["a b", "c", "d"]);
    let o = three(["a", "c b", "d"]);
    let t = three(["a", "c y", "d b"]);
    assert_conflict([&b, &o, &t]);
}

#[test]
fn a_comment_between_members_conflicts() {
    let own_line = |s: &str| s.replacen("  | 'b'", "  // slow\n  | 'b'", 1);
    let line_end = |s: &str| s.replacen("  | 'b'", "  | 'b' // slow", 1);
    let block = |s: &str| s.replacen("  | 'b'", "  | /* slow */ 'b'", 1);
    let edits: [&dyn Fn(&str) -> String; 3] = [&own_line, &line_end, &block];
    let [b, o, t] = ["a b c", "a b c x", "a b c y"].map(file);
    for edit in edits {
        assert_conflict([&edit(&b), &edit(&o), &edit(&t)]);
        assert_conflict([&b, &edit(&o), &t]);
    }
}

#[test]
fn a_comment_after_the_last_member_conflicts() {
    let [b, o, t] = ["a b", "a b x", "a b y"].map(file);
    let note = |s: &str| s.replacen("';\n\n", "'; // last\n\n", 1);
    // The import ends the same way, so check that the union has the note.
    let edit = |s: &str| {
        let (import, rest) = s.split_once("export type").unwrap();
        format!("{import}export type{}", note(rest))
    };
    assert!(edit(&b).contains("'b'; // last"));
    assert_conflict([&edit(&b), &edit(&o), &edit(&t)]);
    assert_conflict([&b, &edit(&o), &t]);
}

#[test]
fn a_union_on_one_line_conflicts() {
    let [b, o, t] = ["'a' | 'b'", "'a' | 'b' | 'x'", "'a' | 'b' | 'y'"]
        .map(|union| format!("export type Mode = {union};\n"));
    assert_conflict([&b, &o, &t]);
}

#[test]
fn a_moved_member_conflicts() {
    conflict(["a b c", "a c b x", "a b c y"]);
}

#[test]
fn changed_quotes_conflict() {
    conflict(["a b c", "a b =\"c\" x", "a b c y"]);
    conflict(["a b", "a b s x", "a b =\"s\" y"]);
}

#[test]
fn a_member_that_is_there_twice_conflicts() {
    conflict(["a b a", "a b a x", "a b a y"]);
    conflict(["a b =\"a\"", "a b =\"a\" x", "a b =\"a\" y"]);
}

#[test]
fn a_shared_new_name_beside_a_removed_one_conflicts() {
    conflict(["a b c", "a c s x", "a b c s y"]);
}

#[test]
fn a_removed_name_the_other_side_starts_to_use_conflicts() {
    let [b, o, t] = ["a b c", "a c x", "a b c y"].map(file);
    let used = t.replace("return run(mode);", "return run(mode === 'b' ? 'a' : mode);");
    assert_ne!(used, t);
    assert_conflict([&b, &o, &used]);
}

/// The syntax tree nests one level per member. It may merge or conflict.
#[test]
fn a_union_of_thousands_of_members_does_not_crash() {
    let names: Vec<String> = (0..3000).map(|i| format!("m{i}")).collect();
    let base = names.join(" ");
    let [b, o, t] = [base.clone(), format!("{base} x"), format!("{base} y")].map(|m| file(&m));
    if let MergeOutcome::Clean(text) = merge([&b, &o, &t], DiffAlgorithm::Myers) {
        assert_eq!(text, file(&format!("{base} x y")));
    }
}
