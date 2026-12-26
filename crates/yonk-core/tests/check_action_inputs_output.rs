//! Bead yonk-1lp83.380: one side renames or removes an output of a local
//! composite action, the other reads it as `steps.<id>.outputs.<name>`. The
//! merge is clean, and GitHub reads an empty string. Every case runs with the
//! change on either side.

use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::{merge_files, MergeOptions};

const X: &str = "act/action.yml";
const W: &str = ".github/workflows/c.yml";
const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

const OLD: &str =
    "name: a\noutputs:\n  ver:\n    value: x\nruns:\n  using: composite\n  steps: []\n";
const NEW: &str =
    "name: a\noutputs:\n  version:\n    value: x\nruns:\n  using: composite\n  steps: []\n";
const GONE: &str = "name: a\nruns:\n  using: composite\n  steps: []\n";
const CALLER: &str =
    "on: push\njobs:\n  a:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo hi\n";
const USES: &str = "      - id: q\n        uses: ./act\n";
const READ: &str = "      - run: echo ${{ steps.q.outputs.ver }}\n";

const RENAMED: &str = "{S} renamed the output `ver` of `act/action.yml` to `version`, but {A} made `a` read it as `steps.q.outputs.ver`";
const REMOVED: &str = "{S} removed the output `ver` of `act/action.yml`, but {A} made `a` read it as `steps.q.outputs.ver`";

/// One file: its path, base, the side that changes the action, and the side
/// that adds the read.
type File<'a> = (&'a str, &'a str, &'a str, &'a str);

/// The workflow with more steps in its job `a`.
fn steps(more: &str) -> String {
    format!("{CALLER}{more}")
}

/// The workflow with the action and, after it, more steps.
fn call(more: &str) -> String {
    steps(&format!("{USES}{more}"))
}

fn ordered<'a>(f: &File<'a>, changer: MergeSide) -> (&'a str, &'a str) {
    match changer {
        MergeSide::Ours => (f.2, f.3),
        MergeSide::Theirs => (f.3, f.2),
    }
}

fn check(files: &[File], merged: &[String], changer: MergeSide) -> Vec<Finding> {
    let versions: Vec<FileVersions> = (files.iter().zip(merged))
        .map(|(f, merged)| {
            let (ours, theirs) = ordered(f, changer);
            FileVersions {
                path: f.0,
                base: f.1,
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    check_merge(&versions)
}

fn merge(name: &str, files: &[File], changer: MergeSide) -> Vec<String> {
    let merge_one = |f: &File| {
        let (ours, theirs) = ordered(f, changer);
        let merge = merge_lines(f.1, ours, theirs, &Labels::default());
        assert!(merge.is_clean(), "{name}: not clean:\n{}", merge.text);
        merge.text
    };
    files.iter().map(merge_one).collect()
}

fn want(symbol: &str, changer: MergeSide, message: &str) -> Finding {
    let (s, a) = match changer {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: Some(W.to_string()),
        kind: FindingKind::BrokenReference,
        symbol: symbol.to_string(),
        side: Some(changer),
        message: message.replace("{S}", s).replace("{A}", a),
    }
}

/// Exactly these findings, as symbol and message, in both side orders.
fn reports_all(name: &str, files: &[File], wanted: &[(&str, &str)]) {
    for side in SIDES {
        let got = check(files, &merge(name, files, side), side);
        let want: Vec<_> = wanted.iter().map(|(s, m)| want(s, side, m)).collect();
        assert_eq!(got, want, "{name}, {side:?}");
    }
}

/// Exactly one finding, for `ver`.
fn reports(name: &str, files: &[File], message: &str) {
    reports_all(name, files, &[("ver", message)]);
}

fn silent(name: &str, files: &[File]) {
    reports_all(name, files, &[]);
}

/// The action `old` made into `new` by one side, and the workflow with the
/// action added by the other.
fn pair<'a>(old: &'a str, new: &'a str, to: &'a str) -> [File<'a>; 2] {
    [(X, old, new, old), (W, CALLER, CALLER, to)]
}

#[test]
fn a_read_of_a_renamed_output_is_reported() {
    let to = call(READ);
    let files = pair(OLD, NEW, &to);
    reports("bead", &files, RENAMED);

    // The same through the merge that `yonk merge` runs.
    for side in SIDES {
        let merged = files.each_ref().map(|f| {
            let (ours, theirs) = ordered(f, side);
            let opts = MergeOptions::default();
            let out = merge_files(Path::new(f.0), f.1, ours, theirs, &opts).unwrap();
            out.text().to_string()
        });
        assert_eq!(check(&files, &merged, side), [want("ver", side, RENAMED)]);
    }

    let crlf = [OLD, NEW, CALLER, &*to].map(|s| s.replace('\n', "\r\n"));
    let [old, new, from, to] = crlf.each_ref().map(|s| &**s);
    let files = [(X, old, new, old), (W, from, from, to)];
    reports("CRLF", &files, RENAMED);
}

#[test]
fn every_way_to_start_reading_is_reported() {
    let to = call(READ);
    reports("removed", &pair(OLD, GONE, &to), REMOVED);
    let files = [(X, OLD, NEW, OLD), (W, "", "", &*to)];
    reports("new workflow", &files, RENAMED);

    // The step was there, but nothing read it.
    let bare = call("");
    let files = [(X, OLD, NEW, OLD), (W, &*bare, &*bare, &*to)];
    reports("an existing step", &files, RENAMED);

    // The changer moved the old read to the new name; the new one is stale.
    let base = call(&format!("{READ}      - run: a\n      - run: b\n"));
    let fixed = base.replace("outputs.ver ", "outputs.version ");
    let more = format!("{base}{READ}");
    let files = [(X, OLD, NEW, OLD), (W, &*base, &*fixed, &*more)];
    reports("second read", &files, RENAMED);

    // Two reads of one output are one finding, two outputs are two.
    let twice = call(&format!("{READ}{READ}"));
    reports("twice", &pair(OLD, NEW, &twice), RENAMED);
    let old = OLD.replace("runs:", "  sha:\n    value: y\nruns:");
    let both = call(&format!("{READ}{}", READ.replace("ver", "sha")));
    let sha = REMOVED.replace("ver`", "sha`");
    let wanted = [("sha", &*sha), ("ver", REMOVED)];
    reports_all("two outputs", &pair(&old, GONE, &both), &wanted);
}

#[test]
fn every_place_and_spelling_of_a_read_counts() {
    for more in [
        "      - if: steps.q.outputs.ver == '1'\n        run: a\n",
        "      - if: ${{ !steps.q.outputs.ver }}\n        run: a\n",
        "      - if: |\n          github.ref == 'x' &&\n          steps.q.outputs.ver\n        run: a\n",
        "      - run: |\n          # it's fine\n          a # a comment\n          echo ${{ steps.q.outputs.ver }}\n",
        "      - run: >-\n          echo é\n          ${{ steps.q.outputs.ver }}\n",
        "      - uses: b/c@v1\n        with:\n          v: ${{ steps.q.outputs.ver }} # why\n",
        "      - run: a\n        env:\n          V: v${{ github.sha }}-${{ steps.q.outputs.ver }}\n",
        "      - name: Use ${{ steps.q.outputs.ver }}\n        run: a\n",
        "      - run: \"a \\\"${{ steps.q.outputs.ver }}\\\"\"\n",
        "      - run: a ${{ steps['q'].outputs['ver'] }}\n",
        "      - run: 'a ${{ steps[''q''].outputs[ ''ver'' ] }}'\n",
        "      - run: a ${{ STEPS.Q.Outputs.VER }}\n",
        "      - run: a ${{ format('it''s {0}', steps.q.outputs.ver) }}\n",
        "      - run: curl https://x/*/${{ steps.q.outputs.ver }}\n",
    ] {
        reports(more, &pair(OLD, NEW, &call(more)), RENAMED);
    }

    for fields in [
        "    outputs:\n      v: ${{ steps.q.outputs.ver }}\n",
        "    environment:\n      name: prod\n      url: https://x/${{ steps.q.outputs.ver }}\n",
    ] {
        let to = call("").replace("    steps:\n", &format!("{fields}    steps:\n"));
        reports(fields, &pair(OLD, NEW, &to), RENAMED);
    }

    // The way the step and the action are written.
    for step in [
        "      - uses: './act/'\n        id: \"q\"\n",
        "      - name: x\n        uses: ./act # local\n        id: q\n",
    ] {
        reports(step, &pair(OLD, NEW, &steps(&format!("{step}{READ}"))), RENAMED);
    }
    for (from, to) in [
        ("using: composite", "using: 'Composite'"),
        ("value: x", "value: ${{ steps.b.outputs['x'] }}"),
        ("value: x", "description: v\n    value: >-\n      x"),
    ] {
        let [old, new] = [OLD, NEW].map(|t| t.replace(from, to));
        reports(to, &pair(&old, &new, &call(READ)), RENAMED);
    }
}

#[test]
fn a_javascript_or_docker_action_is_not_reported() {
    let to = call(READ);
    let runs = "  using: composite\n  steps: []\n";
    for other in [
        "  using: node20\n  main: index.js\n",
        "  using: docker\n  image: Dockerfile\n",
    ] {
        let [old, new] = [OLD, NEW].map(|t| t.replace(runs, other));
        silent(other, &pair(&old, &new, &to));
        silent("made into one", &pair(OLD, &new, &to));
        silent("was one", &pair(&old, NEW, &to));
    }
}

#[test]
fn a_repeated_step_id_is_not_reported() {
    for other in [
        USES,
        "      - id: q\n        run: echo ver=1 >> $GITHUB_OUTPUT\n",
        "      - id: Q\n        run: echo ver=1 >> $GITHUB_OUTPUT\n",
    ] {
        silent(other, &pair(OLD, NEW, &call(&format!("{other}{READ}"))));
        silent(other, &pair(OLD, NEW, &steps(&format!("{other}{USES}{READ}"))));
    }
}

#[test]
fn a_job_with_other_code_is_not_reported() {
    for with in ["repository: owner/other", "ref: v1", "path: src"] {
        let checkout = format!("      - uses: actions/checkout@v4\n        with:\n          {with}\n");
        let to = steps(&format!("{checkout}{USES}{READ}"));
        silent(with, &pair(OLD, NEW, &to));
    }
}

#[test]
fn a_break_of_one_side_is_not_reported() {
    let (bare, call_ver) = (call(""), call(READ));
    let twice = call(&format!("{READ}{READ}"));
    let unknown = call(&READ.replace("ver", "nope"));
    let early = call(&READ.replace("ver", "version"));
    let edited = call_ver.replace("echo hi", "make");
    let other_id = call_ver.replace("id: q", "id: r").replace("steps.q", "steps.r");
    let other_job = call_ver.replace("  a:\n", "  b:\n");
    for (name, x, w) in [
        ("one side only", [OLD, NEW, OLD], [CALLER, &*call_ver, CALLER]),
        ("both made it", [OLD, NEW, OLD], [CALLER, &call_ver, &call_ver]),
        ("base reads it", [OLD, NEW, OLD], [&call_ver, &call_ver, &edited]),
        ("a stale read beside it", [OLD, NEW, OLD], [&call_ver, &call_ver, &twice]),
        ("the step renamed", [OLD, NEW, OLD], [&call_ver, &call_ver, &other_id]),
        ("the job renamed", [OLD, NEW, OLD], [&call_ver, &call_ver, &other_job]),
        ("never declared", [OLD, NEW, OLD], [CALLER, CALLER, &unknown]),
        ("too early", [OLD, NEW, OLD], [CALLER, CALLER, &early]),
        ("not read", [OLD, NEW, OLD], [CALLER, CALLER, &bare]),
        ("renamed with its read", [OLD, OLD, NEW], [CALLER, CALLER, &early]),
        ("renamed by the reader", [OLD, OLD, NEW], [CALLER, CALLER, &call_ver]),
        ("the action is unchanged", [OLD, OLD, OLD], [CALLER, CALLER, &call_ver]),
    ] {
        silent(name, &[(X, x[0], x[1], x[2]), (W, w[0], w[1], w[2])]);
    }

    // The merge declares the name, or doesn't read it, after all.
    let files = pair(OLD, NEW, &call_ver);
    let both = NEW.replace("runs:", "  ver:\n    value: x\nruns:");
    for side in SIDES {
        for texts in [[both.clone(), call_ver.clone()], [NEW.into(), early.clone()]] {
            assert_eq!(check(&files, &texts, side), []);
        }
    }
}

/// GitHub expands an expression after a `#` too, and it may be no comment: a
/// read that base has there was broken by the changer alone, so the other
/// side's rewording of it is not reported.
#[test]
fn a_reworded_read_after_a_possible_comment_is_not_reported() {
    const V: &str = "${{ steps.q.outputs.ver }}";
    let body = |line: &str| {
        format!("      - uses: b/c@v1\n        with:\n          body: |\n            Hi\n            {line}\n")
    };
    let run = |text: &str| format!("      - run: {text}\n");
    for (from, into) in [
        (run(&format!("echo {V}")), run(&format!("echo v {V}"))),
        (body(&format!("# Release {V}")), body(&format!("Release {V}"))),
        (run(&format!("\"echo 'Build # {V}'\"")), run(&format!("\"echo 'Build {V}'\""))),
        (run(&format!("|\n          echo \"Build # {V}\"")), run(&format!("|\n          echo \"Build {V}\""))),
        (body(&format!("a // {V}")), body(&format!("a {V}"))),
        (body(&format!("/* a\n            {V} */")), body(&format!("a\n            {V}"))),
        (body(&format!("<!-- {V} -->")), body(V)),
        (body(&format!("<# {V} #>")), body(V)),
        (run(&format!(">\n          a # b\n          {V}")), run(&format!("a {V}"))),
        // Only `#` lines, and a header with a tag, a comment or its own line.
        (run(&format!("|\n          # {V}")), run(&format!("echo {V}"))),
        (run(&format!("|- # why\n          # {V}")), run(&format!("echo {V}"))),
        (run(&format!("!!str |\n          # {V}")), run(&format!("echo {V}"))),
        (run(&format!("\n          |\n          # {V}")), run(&format!("echo {V}"))),
    ] {
        let (base, reworded) = (call(&from), call(&into));
        let files = [(X, OLD, NEW, OLD), (W, &*base, &*base, &*reworded)];
        silent(&from, &files);

        // The changer alone has the doubtful read.
        let bare = call("");
        let both = [NEW.to_string(), reworded.clone()];
        for side in SIDES {
            let files = [(X, OLD, NEW, OLD), (W, &*bare, &*base, &*reworded)];
            assert_eq!(check(&files, &both, side), [], "{from}, {side:?}");
            // Or base alone has it.
            let files = [(X, OLD, NEW, OLD), (W, &*base, &*bare, &*reworded)];
            assert_eq!(check(&files, &both, side), [], "{from}, {side:?}");
        }
    }

    // Another output there, or a comment of the YAML itself, is no doubt.
    for more in [
        body("# Release ${{ steps.q.outputs.version }}"),
        format!("      # - run: echo {V}\n      - run: a # {V}\n"),
        format!("      - run: |\n          a\n      # {V}\n"),
    ] {
        let base = call(&more);
        let to = call(&format!("{READ}{more}"));
        let files = [(X, OLD, NEW, OLD), (W, &*base, &*base, &*to)];
        reports(&more, &files, RENAMED);
    }
}

#[test]
fn what_cannot_be_read_is_not_reported() {
    let to = call(READ);
    for (from, into) in [
        ("  version:\n    value: x\n", "  version: {value: x}\n"),
        ("value: x", "value: &v x"),
        ("value: x", "value: ''"),
        ("value: x", "value: ~"),
        ("value: x", "description: v"),
        ("  version:\n", "  ${{ x }}:\n"),
        ("runs:", "  Version:\n    value: x\nruns:"),
        ("steps: []\n", "steps: []\n# {% if x %}\n"),
    ] {
        silent(into, &pair(OLD, &NEW.replace(from, into), &to));
    }
    let blank = OLD.replace("value: x", "value: \"\"");
    silent("it had no value", &pair(&blank, NEW, &to));

    for (name, to) in [
        ("a templated id", call(&format!("      - id: ${{{{ x }}}}\n        run: a\n{READ}"))),
        ("a template", format!("{to}# {{% if x %}}\n")),
        ("an anchor", to.replace("uses: ./act", "uses: &a ./act")),
        ("a flow map", call("      - run: a\n        env: {V: \"${{ steps.q.outputs.ver }}\"}\n")),
        ("an escape", call("      - run: \"a\\n# ${{ steps.q.outputs.ver }}\"\n")),
        ("two lines", call("      - run: |\n          a ${{ github.sha ||\n          steps.q.outputs.ver }}\n")),
    ] {
        silent(name, &pair(OLD, NEW, &to));
    }

    // Base read it in a way that can't be counted: maybe nothing is new.
    let odd = call("      - run: a\n        env: {V: \"${{ steps.q.outputs.ver }}\"}\n");
    let files = [(X, OLD, NEW, OLD), (W, &*odd, &*odd, &*to)];
    silent("a rewritten read", &files);
}

#[test]
fn what_reads_no_lost_output_is_not_reported() {
    let to = call(READ);
    let upper = OLD.replace("ver:", "VER:");
    silent("case", &pair(OLD, &upper, &to));
    let more = OLD.replace("runs:", "  version:\n    value: x\nruns:");
    silent("still there", &pair(OLD, &more, &to));

    for (name, more) in [
        ("another name", "      - run: a ${{ steps.q.outputs.ver-x }}\n"),
        ("another context", "      - run: a ${{ my.steps.q.outputs.ver }} ${{ mysteps.q.outputs.ver }}\n"),
        ("another step", "      - id: r\n        uses: b/c@v1\n      - run: a ${{ steps.r.outputs.ver }}\n"),
        ("another property", "      - run: a ${{ steps.q.outcome }}\n"),
        ("a member", "      - run: a ${{ steps.q.outputs.ver.x }}\n"),
        ("a literal", "      - run: a ${{ format('steps.q.outputs.ver') }}\n"),
        ("a doubled quote", "      - run: a ${{ format('it''s steps.q.outputs.ver') }}\n"),
        ("no expression", "      - run: echo steps.q.outputs.ver\n"),
        ("a comment", "      - run: |\n          a # ${{ steps.q.outputs.ver }}\n"),
        ("a folded comment", "      - run: >\n          a # b\n          ${{ steps.q.outputs.ver }}\n"),
        ("a folded first line", "      - run: >\n          # note\n          echo ${{ steps.q.outputs.ver }}\n"),
        ("a `#` line", "      - run: |\n          # ${{ steps.q.outputs.ver }}\n"),
        ("a script comment", "      - uses: b/c@v1\n        with:\n          script: |\n            /* a\n            ${{ steps.q.outputs.ver }} */\n"),
        ("an input `if`", "      - uses: b/c@v1\n        with:\n          if: steps.q.outputs.ver\n"),
        ("text in an `if`", "      - if: ${{ always() }} && steps.q.outputs.ver\n        run: a\n"),
        ("the whole object", "      - run: a ${{ toJSON(steps.q.outputs) }} ${{ steps.q.outputs.* }}\n"),
        ("another job", "  b:\n    runs-on: x\n    steps:\n      - run: echo ${{ steps.q.outputs.ver }}\n"),
    ] {
        silent(name, &pair(OLD, NEW, &call(more)));
    }

    let before = steps(&format!("{READ}{USES}"));
    silent("before the step", &pair(OLD, NEW, &before));
    let own = call("        env:\n          V: ${{ steps.q.outputs.ver }}\n");
    silent("in the step", &pair(OLD, NEW, &own));
    let job = call("").replace("    steps:\n", "    if: steps.q.outputs.ver\n    steps:\n");
    silent("the job's condition", &pair(OLD, NEW, &job));
    let name = "    environment:\n      name: ${{ steps.q.outputs.ver }}\n    steps:\n";
    let job = call("").replace("    steps:\n", name);
    silent("the environment's name", &pair(OLD, NEW, &job));
}

/// Doubt about outputs doesn't hide a renamed input.
#[test]
fn unreadable_outputs_leave_the_inputs_checked() {
    let message = "{S} renamed the input `in` of `act/action.yml` to `into`, but {A} added `in` to the `with:` of a step of `a`, which uses it";
    let input = |text: &str, name: &str| text.replace("outputs:", &format!("inputs:\n  {name}:\noutputs:"));
    let to = call(&format!("        with:\n          in: 1\n{READ}"));
    let flow = NEW.replace("  version:\n    value: x\n", "  version: {value: x}\n");
    let (old, new) = (input(OLD, "in"), input(&flow, "into"));
    reports_all("flow", &pair(&old, &new, &to), &[("in", message)]);

    let new = input(NEW, "into");
    let wanted = [("in", message), ("ver", RENAMED)];
    reports_all("both", &pair(&old, &new, &to), &wanted);
    // An id in doubt hides the output only.
    let odd = to.replace("id: q", "id: ${{ x }}");
    reports_all("odd id", &pair(&old, &new, &odd), &[("in", message)]);
}

#[test]
fn cut_off_text_never_panics() {
    let old = "outputs:\n  ver:\n    value: 'é'\nruns:\n  using: \"composite\"\n";
    let new = old.replace("ver", "version");
    let call = "jobs:\n  a:\n    outputs:\n      é: \"ü${{ steps.q.outputs.ver }}\"\n    steps:\n      - id: q\n        uses: ./act\n      - if: steps['q'].outputs['ver'] == 'é'\n        run: |\n          ü ${{ steps.q.outputs.ver }}é # é\n        name: 'é ${{ steps[''q''] }}'\n";
    let full = [old, &*new, old, &*new, "", "", call, call];
    for v in 0..full.len() {
        for (i, _) in full[v].char_indices() {
            let mut cut = full;
            cut[v] = &full[v][..i];
            let files = [(X, cut[0], cut[1], cut[2]), (W, cut[4], cut[5], cut[6])];
            let merged = [cut[3].to_string(), cut[7].to_string()];
            for side in SIDES {
                check(&files, &merged, side);
            }
        }
    }
    // Cut in all versions at once, so that the merge is still checked.
    for (i, _) in call.char_indices() {
        let files = [(X, old, &*new, old), (W, "", "", &call[..i])];
        for side in SIDES {
            check(&files, &[new.clone(), call[..i].to_string()], side);
        }
    }
}
