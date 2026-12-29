//! Bead yonk-1lp83.115: one side renames or removes an output of a GitHub
//! Actions job, the other adds a `needs.<job>.outputs.<name>` to a job. The
//! merge is clean and the expression is silently empty. Every case runs with
//! the removal on either side.

use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::{merge_files, MergeOptions};

const PATH: &str = ".github/workflows/c.yml";
const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

const VER: &str = "    outputs:\n      ver: ${{ steps.s.outputs.v }}\n";
const VERSION: &str = "    outputs:\n      version: ${{ steps.s.outputs.v }}\n";
const M: &str =
    "  m:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo m\n      - run: echo n\n";
const USE: &str = "      - run: echo ${{ needs.a.outputs.ver }}\n";

const RENAMED: &str = "{R} renamed the output `ver` of the job `a` to `version`, but {A} added `needs.a.outputs.ver` to `z` (line 19)";
const REMOVED: &str =
    "{R} removed the output `ver` of the job `a`, but {A} added `needs.a.outputs.ver` to `z`";

/// The workflow of the bead: the job `a` with `keys` (whole lines) before its
/// `steps:`, the job `m`, then `rest`.
fn flow(keys: &str, rest: &str) -> String {
    format!(
        "on: push\njobs:\n  a:\n    runs-on: ubuntu-latest\n{keys}    steps:\n      - id: s\n        run: echo v=1 >> $GITHUB_OUTPUT\n{M}{rest}"
    )
}

/// The job `z` that needs `a`, with these steps.
fn z(steps: &str) -> String {
    format!("  z:\n    needs: a\n    runs-on: ubuntu-latest\n    steps:\n{steps}")
}

/// Base, renaming and adding side, where the adding side appends `rest`.
fn renamed(rest: &str) -> [String; 3] {
    [flow(VER, ""), flow(VERSION, ""), flow(VER, rest)]
}

fn at_line(line: usize) -> String {
    RENAMED.replace("line 19", &format!("line {line}"))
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

/// Exactly these findings in both side orders. A message has `{R}` and `{A}`
/// for the removing and the adding side.
fn reports_all(name: &str, [base, removing, adding]: &[String; 3], messages: &[&str]) {
    for side in SIDES {
        let (r, a) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let text = merged(base, removing, adding, side);
        let want: Vec<Finding> = messages
            .iter()
            .map(|message| Finding {
                path: Some(PATH.to_string()),
                kind: FindingKind::BrokenReference,
                symbol: "ver".to_string(),
                side: Some(side),
                message: message.replace("{R}", r).replace("{A}", a),
            })
            .collect();
        let got = check_at(PATH, [base, removing, adding, &text], side);
        assert_eq!(got, want, "{name}, removed by {r}");
    }
}

fn reports(name: &str, versions: &[String; 3], message: &str) {
    reports_all(name, versions, &[message]);
}

fn silent(name: &str, versions: &[String; 3]) {
    reports_all(name, versions, &[]);
}

#[test]
fn a_renamed_output_is_reported() {
    let base = "on: push
jobs:
  a:
    runs-on: ubuntu-latest
    outputs:
      ver: ${{ steps.s.outputs.v }}
    steps:
      - id: s
        run: echo v=1 >> $GITHUB_OUTPUT
  m:
    runs-on: ubuntu-latest
    steps:
      - run: echo m
      - run: echo n
";
    let removing = base.replace("      ver:", "      version:");
    let adding = format!(
        "{base}  z:
    needs: a
    runs-on: ubuntu-latest
    steps:
      - run: echo ${{{{ needs.a.outputs.ver }}}}
"
    );
    let all = [base.to_string(), removing, adding];
    // The helpers build this very case.
    assert_eq!(all, renamed(&z(USE)));
    reports("bead", &all, RENAMED);

    // The same through the merge that `yonk merge` runs.
    let [base, removing, adding] = &all;
    for (ours, theirs, side) in [
        (removing, adding, MergeSide::Ours),
        (adding, removing, MergeSide::Theirs),
    ] {
        let opts = MergeOptions::default();
        let out = merge_files(Path::new(PATH), base, ours, theirs, &opts).unwrap();
        let got = check_at(PATH, [base, removing, adding, out.text()], side);
        assert_eq!(got.len(), 1, "{}", out.text());
        assert!(got[0].message.ends_with("(line 19)"), "{got:?}");
    }

    reports("CRLF", &all.map(|s| s.replace('\n', "\r\n")), RENAMED);
}

#[test]
fn a_removed_output_is_reported() {
    let other = "      other: x\n";
    let value = "${{ steps.s.outputs.v }}";
    let two = format!("    outputs:\n      v1: {value}\n      v2: {value}\n");
    let twin = format!("{VER}      twin: {value}\n");
    for (name, before, after, line) in [
        ("one of two", format!("{VER}{other}"), format!("    outputs:\n{other}"), 19),
        ("all of them", VER.to_string(), String::new(), 17),
        ("two candidates", VER.to_string(), two, 20),
        ("two lost with one value", twin, VERSION.to_string(), 19),
        ("another value", VER.to_string(), "    outputs:\n      version: x\n".to_string(), 19),
    ] {
        let all = [flow(&before, ""), flow(&after, ""), flow(&before, &z(USE))];
        reports(name, &all, &format!("{REMOVED} (line {line})"));
    }
}

#[test]
fn values_over_several_lines_are_compared() {
    let long = |name: &str| format!("    outputs:\n      {name}: >-\n        ${{{{ steps.s.outputs.v }}}}\n");
    let all = [
        flow(&long("ver"), ""),
        flow(&long("version"), ""),
        flow(&long("ver"), &z(USE)),
    ];
    reports("folded", &all, &at_line(20));
}

#[test]
fn every_place_that_can_read_an_output_is_checked() {
    let head = "  z:\n    needs: a\n";
    let end = "    runs-on: x\n    steps:\n      - run: x\n";
    for (job, line) in [
        (format!("{head}    if: needs.a.outputs.ver == '1'\n{end}"), 17),
        (format!("{head}    if: ${{{{ needs.a.outputs.ver }}}}\n{end}"), 17),
        (format!("{head}    env:\n      V: ${{{{ needs.a.outputs.ver }}}}\n{end}"), 18),
        (format!("{head}    uses: ./.github/workflows/r.yml\n    with:\n      v: ${{{{ needs.a.outputs.ver }}}}\n"), 19),
        (z("      - if: needs.a.outputs.ver == '1'\n        run: x\n"), 19),
        (z("      - run: x\n        if: always() && needs.a.outputs.ver\n"), 20),
        (z("      - run: |\n          echo a\n          echo ${{ needs.a.outputs.ver }}\n"), 21),
        (z("      - uses: a/b@v1\n        with:\n          v: \"${{ needs.a.outputs.ver }}\"\n"), 21),
        (z(USE).replace("needs: a\n", "needs: [a, m]\n"), 19),
        (z(USE).replace("needs: a\n", "needs:\n    - m\n    - a\n"), 21),
    ] {
        reports(&job, &renamed(&job), &at_line(line));
    }
    // As written: ids and outputs have no case.
    let upper = z(USE).replace("needs.a.outputs.ver", "needs.A.outputs.VER");
    let message = RENAMED.replace("needs.a.outputs.ver", "needs.A.outputs.VER");
    reports("case of the use", &renamed(&upper), &message);
}

#[test]
fn each_job_that_reads_the_output_gets_a_finding() {
    let both = format!("{}{}", z(USE), z(USE).replace("  z:", "  y:"));
    // Findings are sorted by message.
    let second = at_line(24).replace("`z`", "`y`");
    reports_all("two jobs", &renamed(&both), &[&second, RENAMED]);
}

#[test]
fn a_use_beside_one_the_removing_side_updated_is_reported() {
    let fixed = z(USE).replace("outputs.ver", "outputs.version");
    let echoes = "      - run: echo 1\n      - run: echo 2\n";
    let more = USE.replace("echo", "ship");
    let all = [
        flow(VER, &format!("{}{echoes}", z(USE))),
        flow(VERSION, &format!("{fixed}{echoes}")),
        flow(VER, &format!("{}{echoes}{more}", z(USE))),
    ];
    reports("updated", &all, &at_line(22));
}

#[test]
fn a_job_that_calls_a_workflow_is_silent() {
    let call = "    uses: ./.github/workflows/r.yml\n";
    let text = |keys: &str, rest: &str| format!("on: push\njobs:\n  a:\n{keys}{M}{rest}");
    silent(
        "in all versions",
        &[
            text(&format!("{call}{VER}"), ""),
            text(&format!("{call}{VERSION}"), ""),
            text(&format!("{call}{VER}"), &z(USE)),
        ],
    );
    silent(
        "on the removing side",
        &[flow(VER, ""), text(call, ""), flow(VER, &z(USE))],
    );
}

#[test]
fn outputs_that_cannot_be_read_are_silent() {
    for (name, before, after) in [
        ("inline map", "    outputs: {ver: x}\n", "    outputs: {version: x}\n"),
        ("inline map after", VER, "    outputs: {ver: x}\n"),
        ("expression", VER, "    outputs: ${{ fromJSON(x) }}\n"),
        ("templated name", VER, "    outputs:\n      ${{ x }}: v\n"),
        ("templated name beside it", VER, "    outputs:\n      b: v\n      ${{ x }}: v\n"),
        ("one name twice", VER, "    outputs:\n      b: v\n      B: v\n"),
        ("no entries", VER, "    outputs:\n"),
        ("a list", VER, "    outputs:\n    - ver\n"),
        ("space before the colon", VER, "    outputs : {ver: x}\n"),
    ] {
        let all = [flow(before, ""), flow(after, ""), flow(before, &z(USE))];
        silent(name, &all);
    }
}

#[test]
fn an_output_that_never_had_a_value_is_silent() {
    let lint = VER.replace("ver:", "lint:");
    silent(
        "never declared",
        &[flow(&lint, ""), flow(VERSION, ""), flow(&lint, &z(USE))],
    );
    for value in ["", " ''", " # later"] {
        let blank = format!("    outputs:\n      ver:{value}\n");
        let all = [flow(&blank, ""), flow(VERSION, ""), flow(&blank, &z(USE))];
        silent(value, &all);
    }
}

#[test]
fn a_change_on_one_side_or_a_use_that_was_broken_is_silent() {
    let [base, removing, adding] = renamed(&z(USE));
    let done = flow(VERSION, &z(USE));
    silent("one side", &[base.clone(), done.clone(), base.clone()]);
    silent("both removed it", &[base.clone(), removing.clone(), done]);
    silent("no use", &[base.clone(), removing, flow(VER, &z("      - run: x\n"))]);

    let more = USE.replace("echo", "ship");
    let echoes = "      - run: echo 1\n      - run: echo 2\n";
    let used = format!("{}{echoes}", z(USE));
    silent(
        "the removing side still has a use",
        &[flow(VER, &used), flow(VERSION, &used), flow(VER, &format!("{used}{more}"))],
    );
    for text in ["needs['a'].outputs.ver", "needs.a.outputs['ver']", "needs['a'].outputs['ver']"] {
        let used = used.replace("needs.a.outputs.ver", text);
        silent(
            text,
            &[flow(VER, &used), flow(VERSION, &used), flow(VER, &format!("{used}{more}"))],
        );
    }
    let no_needs = z(USE).replace("    needs: a\n", "");
    silent("no needs", &renamed(&no_needs));
    silent("needs another job", &renamed(&z(USE).replace("needs: a", "needs: m")));
    silent("needs unknown", &renamed(&z(USE).replace("needs: a", "needs: ${{ x }}")));

    // The resolution kept the output.
    let [_, removing, _] = renamed("");
    for side in SIDES {
        let got = check_at(PATH, [&base, &removing, &adding, &adding], side);
        assert_eq!(got, []);
    }
}

#[test]
fn an_output_that_is_still_there_is_silent() {
    let upper = VER.replace("ver:", "Ver:");
    silent("case", &[flow(VER, ""), flow(&upper, ""), flow(VER, &z(USE))]);
    let two = format!("{VER}      b: x\n");
    let swapped = VER.replace("outputs:\n", "outputs:\n      b: x\n");
    silent("order", &[flow(&two, ""), flow(&swapped, ""), flow(&two, &z(USE))]);
}

#[test]
fn a_comment_or_a_lookalike_is_silent() {
    for step in [
        "      # ${{ needs.a.outputs.ver }}\n      - run: x\n",
        "      - run: x # ${{ needs.a.outputs.ver }}\n",
        "      - run: |\n          # ${{ needs.a.outputs.ver }}\n          make\n",
        "      - uses: n/a@v3\n        with:\n          script: |\n            f() // ${{ needs.a.outputs.ver }}\n",
        "      - run: echo ${{ 'needs.a.outputs.ver' }}\n",
        "      - run: echo ${{ needs.a.outputs.ver-x }}\n",
        "      - run: echo ${{ needs.a.outputs.ver.x }}\n",
        "      - run: echo ${{ needs.a.outputs }}\n",
        "      - run: echo ${{ needs.a.result }}\n",
        "      - run: echo ${{ needs.m.outputs.ver }}\n",
        "      - run: echo ${{ my.needs.a.outputs.ver }}\n",
        "      - run: echo needs.a.outputs.ver\n",
        "      - uses: a/b@v1\n        with:\n          if: needs.a.outputs.ver\n",
    ] {
        silent(step, &renamed(&z(step)));
    }
}

#[test]
fn unreadable_files_and_other_paths_are_silent() {
    let all = renamed(&z(USE));
    for (name, from, to) in [
        ("anchor", "  m:\n    runs-on: ubuntu", "  m:\n    runs-on: &os ubuntu"),
        ("template", "  m:\n", "  # {% if x %}\n  m:\n"),
    ] {
        let changed = all.each_ref().map(|s| s.replace(from, to));
        assert_ne!(changed, all, "{name}");
        silent(name, &changed);
    }
    let [base, removing, adding] = &all;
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

/// An unreadable job doesn't hide a lost output of another one.
#[test]
fn an_unreadable_job_does_not_hide_another() {
    let inline = "  b:\n    runs-on: x\n    outputs: {v: x}\n    steps:\n      - run: b\n";
    let add = |s: &String| s.replace("  a:\n", &format!("{inline}  a:\n"));
    let [base, removing, adding] = renamed(&z(USE)).each_ref().map(add);
    let removing = removing.replace("{v: x}", "{w: x}");
    reports("beside", &[base, removing, adding], &at_line(24));
}

#[test]
fn cut_off_text_never_panics() {
    let extra = "      - if: needs.a.outputs.é == 'ü'\n        run: \"${{ needs.a.ö }} – é\"\n";
    let keys = |name: &str| format!("    outputs:\n      {name}: é\n      é: |\n        ü\n");
    let rest = z(&format!("{USE}{extra}"));
    let full = [
        flow(&keys("ver"), ""),
        flow(&keys("version"), ""),
        flow(&keys("ver"), &rest),
        flow(&keys("version"), &rest),
    ];
    let full = full.each_ref().map(|s| s.as_str());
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
