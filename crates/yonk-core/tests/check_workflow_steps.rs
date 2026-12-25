//! Bead yonk-1lp83.96: one side renames or removes a step id of a GitHub
//! Actions job, the other adds a `steps.<id>.outputs` to that job. The merge is
//! clean and the expression is silently empty. Every case runs with the
//! removal on either side.

use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::{merge_files, MergeOptions};

const PATH: &str = ".github/workflows/c.yml";
const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

const HEAD: &str = "on: push\njobs:\n  a:\n    runs-on: x\n";
const BUILD: &str = "      - id: build\n        run: make\n";
const COMPILE: &str = "      - id: compile\n        run: make\n";
const ECHOES: &str = "      - run: echo one\n      - run: echo two\n      - run: echo three\n";
const USE: &str = "      - run: echo ${{ steps.build.outputs.v }}\n";

const RENAMED: &str = "{R} renamed the step id `build` to `compile` in `a`, but {A} added `steps.build.outputs` (line 11)";

/// The job `a` with `keys` (whole lines) before its `steps:`, and these steps.
fn flow(keys: &str, steps: &[&str]) -> String {
    format!("{HEAD}{keys}    steps:\n{}", steps.concat())
}

/// The message for a step id that was removed, not renamed.
fn removed(added: &str, line: usize) -> String {
    format!("{{R}} removed the step id `build` from `a`, but {{A}} added `{added}` (line {line})")
}

/// Base, renaming and adding side, where the adding side appends `step`.
fn renamed(step: &str) -> [String; 3] {
    [
        flow("", &[BUILD, ECHOES]),
        flow("", &[COMPILE, ECHOES]),
        flow("", &[BUILD, ECHOES, step]),
    ]
}

fn check_at(path: &str, v: [&str; 4], remover: MergeSide) -> Vec<Finding> {
    let [base, removing, adding, merged] = v;
    let (ours, theirs) = match remover {
        MergeSide::Ours => (removing, adding),
        MergeSide::Theirs => (adding, removing),
    };
    check_merge(&[FileVersions {
        path,
        base,
        ours,
        theirs,
        merged,
    }])
}

fn merged(base: &str, removing: &str, adding: &str, remover: MergeSide) -> String {
    let (ours, theirs) = match remover {
        MergeSide::Ours => (removing, adding),
        MergeSide::Theirs => (adding, removing),
    };
    let merge = merge_lines(base, ours, theirs, &Labels::default());
    assert!(merge.is_clean(), "not a clean merge:\n{}", merge.text);
    merge.text
}

/// Exactly one finding in both side orders. `message` has `R` and `A` for
/// the removing and the adding side.
fn reports(name: &str, base: &str, removing: &str, adding: &str, message: &str) {
    for side in SIDES {
        let (r, a) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let text = merged(base, removing, adding, side);
        let want = Finding {
            path: Some(PATH.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: "build".to_string(),
            side: Some(side),
            message: message.replace("{R}", r).replace("{A}", a),
        };
        let got = check_at(PATH, [base, removing, adding, &text], side);
        assert_eq!(got, [want], "{name}, removed by {r}");
    }
}

fn silent(name: &str, base: &str, removing: &str, adding: &str) {
    for side in SIDES {
        let text = merged(base, removing, adding, side);
        let got = check_at(PATH, [base, removing, adding, &text], side);
        assert_eq!(got, [], "{name}, {side:?}");
    }
}

#[test]
fn an_output_of_a_renamed_step_is_reported() {
    let [base, removing, adding] = renamed(USE);
    reports("bead", &base, &removing, &adding, RENAMED);

    // The same through the merge that `yonk merge` runs.
    for (ours, theirs, side) in [
        (&removing, &adding, MergeSide::Ours),
        (&adding, &removing, MergeSide::Theirs),
    ] {
        let opts = MergeOptions::default();
        let out = merge_files(Path::new(PATH), &base, ours, theirs, &opts).unwrap();
        let got = check_at(PATH, [&base, &removing, &adding, out.text()], side);
        assert_eq!(got.len(), 1, "{}", out.text());
        assert!(got[0].message.ends_with("(line 11)"), "{got:?}");
    }

    let crlf = |s: &str| s.replace('\n', "\r\n");
    reports("CRLF", &crlf(&base), &crlf(&removing), &crlf(&adding), RENAMED);
}

#[test]
fn an_output_of_a_removed_step_is_reported() {
    let [base, _, adding] = renamed(USE);
    let outputs = "steps.build.outputs";
    let gone = flow("", &[ECHOES]);
    reports("step", &base, &gone, &adding, &removed(outputs, 9));
    let no_id = flow("", &["      - run: make\n", ECHOES]);
    reports("id line", &base, &no_id, &adding, &removed(outputs, 10));
    // Two new steps like it: which one it became is unknown.
    let other = COMPILE.replace("compile", "other");
    let two = flow("", &[COMPILE, &other, ECHOES]);
    reports("two candidates", &base, &two, &adding, &removed(outputs, 13));
}

#[test]
fn every_place_that_can_read_a_step_is_checked() {
    for (step, used, line) in [
        ("      - if: steps.build.outputs.v == 'x'\n        run: x\n", "outputs", 11),
        ("      - run: x\n        if: steps.build.outcome == 'success'\n", "outcome", 12),
        ("      - if: always() && steps.build.conclusion\n        run: x\n", "conclusion", 11),
        ("      - uses: a/b@v1\n        with:\n          v: '${{ steps.build.outputs.v }}'\n", "outputs", 13),
        ("      - run: |\n          # v\n\n          echo a\n          echo ${{ steps.build.outputs.v }}\n", "outputs", 15),
        ("      - uses: a/b@v1\n        with:\n          body: |\n            # Release ${{ steps.build.outputs.v }}\n", "outputs", 14),
    ] {
        let [base, removing, adding] = renamed(step);
        let message = RENAMED
            .replace("build.outputs", &format!("build.{used}"))
            .replace("line 11", &format!("line {line}"));
        reports(step, &base, &removing, &adding, &message);
    }

    let [base, removing, _] = renamed("");
    for (keys, line) in [
        ("    outputs:\n      v: ${{ steps.build.outputs.v }}\n", 6),
        ("    environment:\n      name: p\n      url: ${{ steps.build.outputs.v }}\n", 7),
    ] {
        let message = RENAMED.replace("line 11", &format!("line {line}"));
        reports(keys, &base, &removing, &flow(keys, &[BUILD, ECHOES]), &message);
    }
}

#[test]
fn steps_at_the_column_of_their_key_are_read() {
    let left = |s: &String| {
        let (head, steps) = s.split_once("    steps:\n").unwrap();
        let steps: String = steps.lines().map(|l| format!("{}\n", &l[2..])).collect();
        format!("{head}    steps:\n{steps}    timeout-minutes: 5\n")
    };
    let [base, removing, adding] = renamed(USE);
    reports("same column", &left(&base), &left(&removing), &left(&adding), RENAMED);
}

#[test]
fn a_use_beside_one_the_removing_side_updated_is_reported() {
    let new = BUILD.replace("build", "build-image");
    let fixed = USE.replace("build", "build-image");
    let more = USE.replace("echo", "ship");
    let message = RENAMED
        .replace("`compile`", "`build-image`")
        .replace("line 11", "line 12");
    reports(
        "updated",
        &flow("", &[BUILD, USE, ECHOES]),
        &flow("", &[&new, &fixed, ECHOES]),
        &flow("", &[BUILD, USE, ECHOES, &more]),
        &message,
    );
}

#[test]
fn an_id_that_is_still_there_is_silent() {
    let [base, removing, adding] = renamed(USE);
    // The resolution kept the id.
    for side in SIDES {
        let got = check_at(PATH, [&base, &removing, &adding, &adding], side);
        assert_eq!(got, []);
    }
    // Step ids have no case, so this is no rename.
    let upper = flow("", &[&BUILD.replace("build", "Build"), ECHOES]);
    silent("case", &base, &upper, &adding);
    // The step only moved.
    let moved = flow("", &["      - run: first\n        id: build\n", ECHOES]);
    silent("another step has it", &base, &moved, &adding);
}

#[test]
fn a_step_of_another_job_is_silent() {
    let job = |id: &str| format!("  b:\n    runs-on: x\n    steps:\n      - id: {id}\n        run: x\n");
    let text = |id: &str, step: &str| format!("{}{}", flow("", &[ECHOES, step]), job(id));
    silent(
        "other job",
        &text("build", ""),
        &text("compile", ""),
        &text("build", USE),
    );
}

#[test]
fn a_comment_or_a_lookalike_is_silent() {
    for step in [
        "      # ${{ steps.build.outputs.v }}\n      - run: x\n",
        "      - run: x # ${{ steps.build.outputs.v }}\n",
        "      - run: |\n          # ${{ steps.build.outputs.v }}\n          make\n",
        "      - run: |\n          make # ${{ steps.build.outputs.v }}\n",
        "      - run: \"make # ${{ steps.build.outputs.v }}\"\n",
        "      - uses: actions/github-script@v7\n        with:\n          script: |\n            // ${{ steps.build.outputs.v }}\n            f() // ${{ steps.build.outputs.v }}\n",
        "      - run: echo ${{ 'steps.build.outputs.v' }}\n",
        "      - run: echo ${{ steps.build-linux.outputs.v }}\n",
        "      - run: echo ${{ my.steps.build.outputs.v }}\n",
        "      - run: echo steps.build.outputs.v\n",
        "      - run: echo ${{ steps.build }}\n",
        "      - uses: a/b@v1\n        with:\n          if: steps.build.outputs.v\n",
    ] {
        let [base, removing, adding] = renamed(step);
        silent(step, &base, &removing, &adding);
    }
}

/// Actions take scripts under keys of their own, so a `#` or `//` may start a
/// comment under any of them.
#[test]
fn a_comment_in_a_script_under_any_key_is_silent() {
    const E: &str = "${{ steps.build.outputs.v }}";
    for key in ["run", "script", "command", "inlineScript", "cmd"] {
        for lines in [
            format!("# echo {E}\nmake"),
            format!("make # {E}"),
            format!("// {E}\nf()"),
            format!("f() // {E}"),
            format!("/*\n * {E}\n */\nf()"),
            format!("<#\n{E}\n#>\nmake"),
        ] {
            let lines = lines.replace('\n', "\n            ");
            let step = match key {
                "run" => format!("      - run: |\n            {lines}\n"),
                _ => format!("      - uses: n/a@v3\n        with:\n          {key}: |\n            {lines}\n"),
            };
            let [base, removing, adding] = renamed(&step);
            silent(&step, &base, &removing, &adding);
        }
    }
    for step in [
        format!("      - uses: n/a@v3\n        with:\n          command: \"make # {E}\"\n"),
        format!("      - uses: n/a@v3\n        with:\n          body: |\n            <!-- {E} -->\n"),
    ] {
        let [base, removing, adding] = renamed(&step);
        silent(&step, &base, &removing, &adding);
    }
}

#[test]
fn a_use_beside_a_comment_in_a_script_is_reported() {
    for lines in [
        "# note\n            echo ${{ steps.build.outputs.v }}",
        "/* note */\n            echo ${{ steps.build.outputs.v }}",
        "ls dist/*\n            echo ${{ steps.build.outputs.v }}",
        "curl https://x.y\n            echo ${{ steps.build.outputs.v }}",
    ] {
        let step = format!("      - uses: n/a@v3\n        with:\n          command: |\n            {lines}\n");
        let [base, removing, adding] = renamed(&step);
        reports(&step, &base, &removing, &adding, &RENAMED.replace("line 11", "line 15"));
    }
}

#[test]
fn a_script_line_is_no_id() {
    let script = |id: &str| format!("      - run: |\n          id: {id}\n");
    silent(
        "script",
        &flow("", &[&script("build"), ECHOES]),
        &flow("", &[&script("compile"), ECHOES]),
        &flow("", &[&script("build"), ECHOES, USE]),
    );
}

#[test]
fn unreadable_files_and_other_paths_are_silent() {
    let all = renamed(USE);
    let [base, removing, adding] = &all;
    for (name, from, to) in [
        ("anchor", "runs-on: x", "runs-on: &os x"),
        ("template", "    runs-on: x", "    # {% if x %}\n    runs-on: x"),
        ("templated id", "- run: echo two", "- id: ${{ x }}\n        run: echo two"),
        ("inline step", "- run: echo two", "- {id: other, run: echo two}"),
        ("bare dash", "- run: echo two", "-\n        run: echo two"),
        ("two ids", "- run: echo two", "- id: x\n        id: y"),
        ("one id twice", "- run: echo two", "- id: x\n      - id: x"),
        ("inline list", "steps:\n", "steps: []\n"),
    ] {
        let [b, r, a] = all.each_ref().map(|s| s.replace(from, to));
        assert_ne!(&b, base, "{name}");
        silent(name, &b, &r, &a);
    }
    let inline = |id: &str| format!("      - {{id: {id}, run: make}}\n");
    silent(
        "inline id",
        &flow("", &[&inline("build"), ECHOES]),
        &flow("", &[&inline("compile"), ECHOES]),
        &flow("", &[&inline("build"), ECHOES, USE]),
    );

    for side in SIDES {
        let text = merged(base, removing, adding, side);
        let marked = format!("{text}<<<<<<< ours\n=======\n>>>>>>> theirs\n");
        assert_eq!(check_at(PATH, [base, removing, adding, &marked], side), []);
        for path in ["docs/c.yml", "action.yml", ".github/workflows/x/c.yml"] {
            let got = check_at(path, [base, removing, adding, &text], side);
            assert_eq!(got, [], "{path}");
        }
    }
}

#[test]
fn a_use_that_was_already_broken_is_silent() {
    let [base, removing, adding] = renamed(USE);
    let more = USE.replace("echo", "ship");
    silent(
        "the removing side still has a use",
        &flow("", &[BUILD, USE, ECHOES]),
        &flow("", &[COMPILE, USE, ECHOES]),
        &flow("", &[BUILD, USE, ECHOES, &more]),
    );
    let last = |id: &str| format!("      - id: {id}\n        run: make\n");
    silent(
        "before the step",
        &flow("", &[ECHOES, &last("build")]),
        &flow("", &[ECHOES, &last("compile")]),
        &flow("", &[USE, ECHOES, &last("build")]),
    );
    let own = |id: &str, end: &str| {
        format!("      - id: {id}\n        run: make\n        shell: sh\n        env:\n          A: a\n{end}")
    };
    silent(
        "in the step itself",
        &flow("", &[&own("build", ""), ECHOES]),
        &flow("", &[&own("compile", ""), ECHOES]),
        &flow("", &[&own("build", "          V: ${{ steps.build.outputs.v }}\n"), ECHOES]),
    );
    for keys in [
        "    env:\n      V: ${{ steps.build.outputs.v }}\n",
        "    if: steps.build.outputs.v\n",
        "    environment:\n      name: ${{ steps.build.outputs.v }}\n",
    ] {
        silent(keys, &base, &removing, &flow(keys, &[BUILD, ECHOES]));
    }
    let lint = BUILD.replace("build", "lint");
    silent(
        "missing in base",
        &flow("", &[&lint, ECHOES]),
        &flow("", &[COMPILE, ECHOES]),
        &flow("", &[&lint, ECHOES, USE]),
    );
    silent("both removed it", &base, &removing, &flow("", &[COMPILE, ECHOES, USE]));
    silent("one side", &base, &flow("", &[COMPILE, ECHOES, USE]), &base);
    silent("the other side elsewhere", &base, &removing, &adding.replace(USE, "      - run: x\n"));
}

#[test]
fn cut_off_text_never_panics() {
    let step = "      - if: steps.build.outputs.é == 'ü'\n        run: \"${{ steps.build.ö }} – é\"\n";
    let [base, removing, adding] = renamed(&format!("{USE}{step}"));
    let text = format!("{removing}{USE}{step}");
    let full = [&base, &removing, &adding, &text].map(|s| s.as_str());
    for v in 0..4 {
        for (i, _) in full[v].char_indices() {
            let mut cut = full;
            cut[v] = &full[v][..i];
            for side in SIDES {
                check_at(PATH, cut, side);
            }
        }
    }
}
