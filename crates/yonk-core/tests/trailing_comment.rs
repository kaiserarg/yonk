//! A comment one side added to the first line of a call from which the other
//! side removed a keyword argument (bead yonk-cw5k9.37): what merges, and what
//! must stay a conflict.

use std::path::Path;
use yonk_core::line::{merge_lines, DiffAlgorithm, Labels};
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

/// Merge in both side orders, with the default diff and with the merge
/// driver's (histogram). The line merge must conflict: else no rule is asked.
fn each_way([base, ours, theirs]: [&str; 3], mut check: impl FnMut(&str, MergeOutcome)) {
    assert!(
        merge_lines(base, ours, theirs, &Labels::default()).conflicts > 0,
        "the line merge is clean, so this tests nothing"
    );
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        for (order, [o, t]) in [("as is", [ours, theirs]), ("swapped", [theirs, ours])] {
            let mut opts = MergeOptions::default();
            opts.line.diff_algorithm = diff;
            let got = merge_files(Path::new("a.py"), base, o, t, &opts).expect("never errors");
            check(&format!("{order}, {diff:?}"), got);
        }
    }
}

fn assert_clean(texts: [&str; 3], want: &str) {
    each_way(texts, |how, got| match got {
        MergeOutcome::Clean(text) => assert_eq!(text, want, "{how}"),
        MergeOutcome::Conflict { merged, .. } => panic!("{how} conflicts:\n{merged}"),
    });
}

fn assert_conflict(texts: [&str; 3]) {
    each_way(texts, |how, got| {
        if let MergeOutcome::Clean(text) = got {
            panic!("{how} merges clean:\n{text}");
        }
    });
}

/// `text` with each `from` made `to`; `from` must be there.
fn edit(text: &str, edits: &[(&str, &str)]) -> String {
    edits.iter().fold(text.to_owned(), |text, (from, to)| {
        assert!(text.contains(from), "no {from:?} in:\n{text}");
        text.replace(from, to)
    })
}

const BASE: &str = "\
async def nightly(queue):
    \"\"\"Run the nightly job.\"\"\"
    job = await queue.start(
        \"nightly\", owner=\"ops\", retries=0
    )
    assert job.done
";
const OPEN: &str = "queue.start(\n";
const COMMENTED: &str = "queue.start(  # pylint: disable=slow-start\n";
const DROPS: (&str, &str) = (", retries=0", "");

/// The commenter only comments the call in [`BASE`]; the coder makes `edits`.
fn coder(edits: &[(&str, &str)]) -> [String; 3] {
    commented(COMMENTED, edits)
}

/// As [`coder`], with another opening line for the commenter.
fn commented(line: &str, edits: &[(&str, &str)]) -> [String; 3] {
    [
        BASE.to_owned(),
        edit(BASE, &[(OPEN, line)]),
        edit(BASE, edits),
    ]
}

fn conflict(texts: [String; 3]) {
    assert_conflict(texts.each_ref().map(String::as_str));
}

/// The result must be the coder's file with the opening line `line`.
fn clean(line: &str, texts: [String; 3]) {
    let want = edit(&texts[2], &[(OPEN, line)]);
    assert_clean(texts.each_ref().map(String::as_str), &want);
}

#[test]
fn a_removed_keyword_argument_and_a_comment_merge() {
    clean(COMMENTED, coder(&[DROPS]));
    clean(COMMENTED, coder(&[(", owner=\"ops\", retries=0", "")]));
    // Prose that names nothing removed; the spacing stays as written.
    let prose = "queue.start( \t# may be slow, see owner\n";
    clean(prose, commented(prose, &[DROPS]));
}

#[test]
fn a_plain_call_and_an_assignment_without_await_merge() {
    for open in ["    queue.start(\n", "    job = queue.start(\n"] {
        let own = |texts: [String; 3]| {
            texts.map(|t| {
                edit(&t, &[("    job = await queue.start(", open.trim_end_matches('\n'))])
            })
        };
        clean(COMMENTED, own(coder(&[DROPS])));
    }
}

#[test]
fn a_method_merges() {
    let class = |text: &String| {
        let body: String = text.lines().map(|l| format!("    {l}\n")).collect();
        format!("class Jobs:\n    limit = 3\n\n{body}")
    };
    clean(COMMENTED, coder(&[DROPS]).each_ref().map(class));
}

#[test]
fn three_functions_in_one_file_merge() {
    let thrice = |text: &String| {
        ["nightly", "weekly", "monthly"]
            .map(|name| text.replace("nightly", name))
            .join("\n\n")
    };
    clean(COMMENTED, coder(&[DROPS]).each_ref().map(thrice));
}

const CALL: &str = "    job = await queue.start(\n        \"nightly\", owner=\"ops\", retries=0\n    )\n";
const TWIN: &str = "    job = await queue.start(\n        \"warmup\"\n    )\n    assert job.ready\n";

/// [`TWIN`], a call with the same first line, put before `call`.
fn with_twin(call: &str) -> String {
    edit(BASE, &[(CALL, &[TWIN, call].concat())])
}

#[test]
fn a_twin_call_above_gets_no_comment() {
    let base = with_twin(CALL);
    let commented = with_twin(&edit(CALL, &[(OPEN, COMMENTED)]));
    let ours = with_twin(&edit(CALL, &[DROPS]));
    let want = with_twin(&edit(CALL, &[DROPS, (OPEN, COMMENTED)]));
    assert_clean([&base, &commented, &ours], &want);
}

#[test]
fn statements_added_after_the_call_and_a_removed_comment_above_it_merge() {
    let above = "    # This ends the other one.\n    job = await";
    let base = edit(BASE, &[("    job = await", above)]);
    let commented = edit(&base, &[(OPEN, COMMENTED)]);
    let ours = edit(
        &base,
        &[
            (above, "    job = await"),
            DROPS,
            (
                "    assert job.done\n",
                "    assert job.waits\n\n    # This ends the other one.\n    job = await queue.resume(job.id)\n    assert job.done\n",
            ),
        ],
    );
    let want = edit(&ours, &[(OPEN, COMMENTED)]);
    assert_clean([&base, &commented, &ours], &want);
}

#[test]
fn a_pylint_rule_with_the_arguments_name_in_it_merges() {
    let line = "queue.start(  # pylint: disable=job-without-retries\n";
    clean(line, commented(line, &[DROPS]));
}

#[test]
fn both_sides_changing_the_code_conflicts() {
    let [base, _, ours] = coder(&[DROPS]);
    let theirs = edit(&base, &[(OPEN, COMMENTED), ("job.done", "job.over")]);
    assert_conflict([&base, &theirs, &ours]);
}

#[test]
fn one_argument_changed_on_both_sides_conflicts() {
    let [base, _, ours] = coder(&[("retries=0", "retries=1")]);
    let theirs = edit(&base, &[(OPEN, COMMENTED), ("retries=0", "retries=2")]);
    assert_conflict([&base, &theirs, &ours]);
}

#[test]
fn a_changed_or_added_argument_conflicts() {
    conflict(coder(&[("retries=0", "retries=1")]));
    conflict(coder(&[("retries=0", "retries=0, wait=1")]));
    conflict(coder(&[("\"nightly\"", "\"weekly\""), DROPS]));
    conflict(coder(&[(
        "owner=\"ops\", retries=0",
        "retries=0, owner=\"ops\"",
    )]));
}

#[test]
fn two_different_comments_conflict() {
    conflict(coder(&[(OPEN, "queue.start(  # slow\n")]));
    conflict(coder(&[(OPEN, "queue.start(  # slow\n"), DROPS]));
}

#[test]
fn an_opening_line_that_is_gone_conflicts() {
    conflict(coder(&[(CALL, "")]));
    conflict(coder(&[("queue.start(", "queue.launch("), DROPS]));
    conflict(coder(&[("job = await", "run = await"), DROPS]));
}

#[test]
fn an_opening_line_that_is_there_twice_conflicts() {
    let twice = [&edit(CALL, &[DROPS]), CALL].concat();
    conflict(coder(&[(CALL, &twice)]));
}

#[test]
fn an_opening_line_that_is_also_in_a_string_conflicts() {
    let text = "    \"\"\"Run the nightly job.\n\n    job = await queue.start(\n    \"\"\"\n";
    conflict(coder(&[
        ("    \"\"\"Run the nightly job.\"\"\"\n", text),
        DROPS,
    ]));
}

#[test]
fn a_deleted_twin_conflicts() {
    let base = with_twin(CALL);
    let commented = with_twin(&edit(CALL, &[(OPEN, COMMENTED)]));
    let ours = edit(BASE, &[DROPS]);
    assert_conflict([&base, &commented, &ours]);
}

#[test]
fn a_twin_that_changed_too_conflicts() {
    let base = with_twin(CALL);
    let commented = with_twin(&edit(CALL, &[(OPEN, COMMENTED)]));
    let ours = edit(&with_twin(&edit(CALL, &[DROPS])), &[("\"warmup\"", "\"cold\"")]);
    assert_conflict([&base, &commented, &ours]);
}

#[test]
fn a_call_moved_to_another_branch_conflicts() {
    let indented = |call: &str| -> String { call.lines().map(|l| format!("    {l}\n")).collect() };
    let branches = |first: &str, second: &str| {
        let body = format!("    if queue.idle:\n{first}    else:\n{second}");
        edit(BASE, &[(CALL, &body)])
    };
    let skip = "        job = queue.last\n";
    let (call, dropped) = (indented(CALL), indented(&edit(CALL, &[DROPS])));
    let base = branches(&call, skip);
    let commented = edit(&base, &[(OPEN, COMMENTED)]);
    assert_conflict([&base, &commented, &branches(skip, &dropped)]);
    // The same branch, under another condition.
    let ours = edit(&branches(&dropped, skip), &[("queue.idle", "queue.busy")]);
    assert_conflict([&base, &commented, &ours]);
}

#[test]
fn a_comment_on_the_line_the_other_side_removes_conflicts() {
    let own_line = (", retries=0", ",\n        retries=0,");
    let base = edit(BASE, &[own_line]);
    let commented = edit(&base, &[("retries=0,", "retries=0,  # never again")]);
    let ours = edit(&base, &[("        retries=0,\n", "")]);
    assert_conflict([&base, &commented, &ours]);
    // On the argument line that loses an argument.
    let commented = edit(BASE, &[("retries=0\n", "retries=0  # pylint: disable=slow\n")]);
    assert_conflict([BASE, &commented, &edit(BASE, &[DROPS])]);
}

#[test]
fn a_removed_positional_argument_conflicts() {
    conflict(coder(&[("\"nightly\", ", "")]));
}

/// [`coder`], with `extra` among the arguments of the call in all versions.
fn with_argument(extra: &str) -> [String; 3] {
    coder(&[DROPS]).map(|t| edit(&t, &[("\"nightly\"", &format!("\"nightly\", {extra}"))]))
}

#[test]
fn star_args_conflict() {
    conflict(with_argument("*names"));
}

#[test]
fn star_star_kwargs_conflict() {
    // After the keyword arguments, where Python wants it.
    let texts = coder(&[DROPS]).map(|t| edit(&t, &[("owner=\"ops\"", "owner=\"ops\", **extra")]));
    conflict(texts);
    conflict(coder(&[("retries=0", "**extra")]));
}

#[test]
fn a_comment_in_the_call_conflicts() {
    let texts =
        coder(&[DROPS]).map(|t| edit(&t, &[("\n    )\n", "\n        # the default owner\n    )\n")]));
    conflict(texts);
}

#[test]
fn a_comment_for_a_checker_conflicts() {
    for comment in [
        "# noqa: F401",
        "#NOQA",
        "# type: ignore[call-arg]",
        "# mypy: ignore",
        "# pyright: ignore",
        "# nosec",
        "# slow  # noqa: F401",
        "# pylint: disable=slow-start  # noqa",
    ] {
        let line = format!("queue.start(  {comment}\n");
        conflict(commented(&line, &[DROPS]));
    }
}

#[test]
fn a_comment_that_names_the_removed_argument_conflicts() {
    for comment in ["# no retries here", "# Retries: none", "# (no-retries)"] {
        let line = format!("queue.start(  {comment}\n");
        conflict(commented(&line, &[DROPS]));
    }
}

#[test]
fn a_comment_that_names_something_else_the_other_side_removed_conflicts() {
    let line = "queue.start(  # before the assert on done\n";
    conflict(commented(line, &[DROPS, ("job.done", "job.over")]));
    // Removed outside the function.
    let [base, theirs, ours] =
        commented("queue.start(  # as long as LIMIT\n", &[DROPS]);
    let limit = "LIMIT = 3\n\n\n";
    assert_conflict([
        &[limit, &base].concat(),
        &[limit, &theirs].concat(),
        &ours,
    ]);
}

#[test]
fn a_commenter_that_changed_another_function_conflicts() {
    let other = "\n\ndef start(name, owner, retries=None):\n    return name\n";
    let [base, theirs, ours] = coder(&[DROPS]).map(|t| t + other);
    let theirs = edit(&theirs, &[("retries=None", "retries")]);
    assert_conflict([&base, &theirs, &ours]);
}

#[test]
fn a_hash_in_a_string_conflicts() {
    let quoted = |t: String| {
        edit(
            &t,
            &[("    job = await", "    text = \"\"\"\n    job = await"), ("    )\n", "    )\n    \"\"\"\n")],
        )
    };
    conflict(coder(&[DROPS]).map(quoted));
}
