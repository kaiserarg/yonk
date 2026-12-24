//! Bead yonk-cd8h8: one side removes (or renames) a GitHub Actions job, the
//! other adds a `needs:` of it. The merge is clean and GitHub rejects the
//! workflow. Every case runs with the removal on either side.

use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::{merge_files, MergeOptions};

const PATH: &str = ".github/workflows/a.yml";
const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

const HEAD: &str = "on: push\njobs:\n";
const BUILD: &str = "  build:\n    runs-on: ubuntu-latest\n    steps:\n      - run: make\n";
const TEST: &str = "  test:\n    runs-on: ubuntu-latest\n    steps:\n      - run: make test\n";
const SHIP: &str = "  ship:\n    needs: build\n    runs-on: ubuntu-latest\n    steps:\n      - run: make ship\n";

/// A workflow with these jobs.
fn flow(jobs: &[&str]) -> String {
    format!("{HEAD}{}", jobs.concat())
}

/// A `ship` job with `needs` (whole lines) and one step (whole lines).
fn ship(needs: &str, step: &str) -> String {
    format!("  ship:\n{needs}    runs-on: ubuntu-latest\n    steps:\n{step}")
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

const REMOVED: &str = "{R} removed the job `build`, but {A} added `needs: build` to `ship`";

#[test]
fn a_need_of_a_removed_job_is_reported() {
    let (base, removing) = (flow(&[BUILD, TEST]), flow(&[TEST]));
    let adding = flow(&[BUILD, TEST, SHIP]);
    reports("bead", &base, &removing, &adding, REMOVED);

    // The same through the merge that `yonk merge` runs.
    for (ours, theirs, side) in [
        (&removing, &adding, MergeSide::Ours),
        (&adding, &removing, MergeSide::Theirs),
    ] {
        let opts = MergeOptions::default();
        let out = merge_files(Path::new(PATH), &base, ours, theirs, &opts).unwrap();
        let got = check_at(PATH, [&base, &removing, &adding, out.text()], side);
        assert_eq!(got.len(), 1, "{}", out.text());
    }

    let crlf = |s: &str| s.replace('\n', "\r\n");
    reports("CRLF", &crlf(&base), &crlf(&removing), &crlf(&adding), REMOVED);
}

#[test]
fn a_need_of_a_renamed_job_names_the_new_id() {
    let compile = BUILD.replace("build:", "compile:");
    let base = flow(&[BUILD, TEST]);
    let adding = flow(&[BUILD, TEST, SHIP]);
    let renamed = "{R} renamed the job `build` to `compile`, but {A} added `needs: build` to `ship`";
    reports("rename", &base, &flow(&[&compile, TEST]), &adding, renamed);

    // Two new jobs with that body: which one it became is unknown.
    let other = BUILD.replace("build:", "other:");
    let two = flow(&[&compile, &other, TEST]);
    reports("two candidates", &base, &two, &adding, REMOVED);
}

#[test]
fn every_form_of_needs_is_read() {
    for needs in [
        "    needs: [test, build]\n",
        "    needs: [test, \"build\"] # both\n",
        "    needs: [\n      test,\n      build,\n      ]\n",
        "    needs:\n      - test\n      - build\n",
        "    needs:\n    - test\n    - build # first\n",
        "    needs: 'build'\n",
        "    needs: \"build\"\n",
        "    needs: build # first\n",
    ] {
        let job = ship(needs, "      - run: make ship\n");
        let (base, removing) = (flow(&[BUILD, TEST]), flow(&[TEST]));
        reports(needs, &base, &removing, &flow(&[BUILD, TEST, &job]), REMOVED);
    }
}

#[test]
fn a_need_added_to_an_existing_job_is_reported() {
    let free = ship("", "      - run: make ship\n");
    let base = flow(&[BUILD, TEST, &free]);
    let adding = flow(&[BUILD, TEST, SHIP]);
    reports("existing job", &base, &flow(&[TEST, &free]), &adding, REMOVED);
}

/// Base, removing and adding side where the removing side drops `build` and
/// the need of it, and the other side adds `step` to the job.
fn dropped_need(step: &str) -> [String; 3] {
    let needs = "    needs: build\n";
    let old = "      - run: make ship\n";
    let new = format!("{old}{step}");
    [
        flow(&[BUILD, TEST, &ship(needs, old)]),
        flow(&[TEST, &ship("", old)]),
        flow(&[BUILD, TEST, &ship(needs, &new)]),
    ]
}

#[test]
fn an_expression_that_reads_a_removed_job_is_reported() {
    let message = "{R} removed the job `build`, but {A} added `needs.build.outputs` to `ship`";
    for step in [
        "      - run: echo ${{ needs.build.outputs.v }}\n",
        "      - run: |\n          # v\n\n          echo ${{ needs.build.outputs.v }}\n",
        "      - uses: a/b@v1\n        with:\n          v: '${{ needs.build.outputs.v }}'\n",
        "      - if: needs.build.outputs.v == 'x'\n        run: x\n",
        "      - if: 'needs.build.outputs.v == ''x'''\n        run: x\n",
        "      - if: |\n          always() &&\n          needs.build.outputs.v\n        run: x\n",
        "      - uses: a/b@v1\n        with:\n          body: |\n            # Release ${{ needs.build.outputs.v }}\n",
        "      - run: echo ${{ format('needs.build.x', needs.build.outputs.v) }}\n",
    ] {
        let [base, removing, adding] = dropped_need(step);
        reports(step, &base, &removing, &adding, message);
    }
}

#[test]
fn an_expression_that_does_not_read_the_job_is_silent() {
    for step in [
        "      - run: echo ${{ needs.build-linux.outputs.v }}\n",
        "      - run: echo ${{ needs[format('{0}', 'build')].outputs.v }}\n",
        "      - run: echo ${{ toJSON(needs.*.result) }}\n",
        "      - run: echo ${{ 'needs.build.outputs.v' }}\n",
        "      - run: echo ${{ my.needs.build.outputs.v }}\n",
        "      - run: echo needs.build.outputs.v\n",
        "      - run: echo ${{ github.sha }} needs.build.outputs.v\n",
        "      - run: x # ${{ needs.build.outputs.v }}\n",
        "      - run: |\n          # ${{ needs.build.outputs.v }}\n          make\n",
        "      # ${{ needs.build.outputs.v }}\n      - run: x\n",
    ] {
        let [base, removing, adding] = dropped_need(step);
        silent(step, &base, &removing, &adding);
    }
}

#[test]
fn an_expression_that_was_already_there_is_silent() {
    let used = "      - run: echo ${{ needs.build.outputs.v }}\n";
    let more = format!("{used}      - run: x\n      - run: echo ${{{{ needs.build.result }}}}\n");
    let needs = "    needs: build\n";
    silent(
        "the removing side left the expression",
        &flow(&[BUILD, TEST, &ship(needs, used)]),
        &flow(&[TEST, &ship("", used)]),
        &flow(&[BUILD, TEST, &ship(needs, &more)]),
    );
}

#[test]
fn templates_are_silent() {
    let run = "      - run: make ship\n";
    let base = [BUILD, TEST];
    for (name, extra) in [
        ("quoted id", "  \"{{ name }}\":\n    runs-on: x\n"),
        ("expression id", "  ${{ matrix.name }}:\n    runs-on: x\n"),
        ("block tag", "  # {% for job in jobs %}\n"),
    ] {
        silent(
            name,
            &flow(&[extra, base[0], base[1]]),
            &flow(&[extra, TEST]),
            &flow(&[extra, BUILD, TEST, SHIP]),
        );
    }
    for needs in [
        "    needs: ${{ matrix.job }}\n",
        "    needs: [build, \"${{ matrix.job }}\"]\n",
        "    needs:\n      - build\n      - ${{ matrix.job }}\n",
    ] {
        let adding = flow(&[BUILD, TEST, &ship(needs, run)]);
        silent(needs, &flow(&base), &flow(&[TEST]), &adding);
    }
}

#[test]
fn a_job_that_was_already_missing_is_silent() {
    let lint = "  lint:\n    runs-on: x\n";
    silent(
        "missing in base",
        &flow(&[lint, TEST]),
        &flow(&[TEST]),
        &flow(&[lint, TEST, SHIP]),
    );
    // Base already needs a job that is not there; the other side repeats it.
    let old = SHIP.replace("ship:", "old:");
    silent(
        "broken before",
        &flow(&[lint, &old, TEST]),
        &flow(&[&old, TEST]),
        &flow(&[lint, &old, TEST, SHIP]),
    );
    // The removing side broke `ship` itself: git shows it that already.
    let test = TEST.replace("make test", "make check");
    silent(
        "the removing side still needs it",
        &flow(&[BUILD, TEST, SHIP]),
        &flow(&[TEST, SHIP]),
        &flow(&[BUILD, &test, SHIP]).replace("on: push", "on: [push]"),
    );
}

#[test]
fn a_change_on_one_side_only_is_silent() {
    let base = flow(&[BUILD, TEST]);
    let broken = flow(&[TEST, SHIP]);
    silent("one side", &base, &broken, &base);
    silent("both sides the same", &base, &broken, &broken);
    let other = base.replace("on: push", "on: [push]");
    silent("the other side elsewhere", &base, &broken, &other);
    let removed = flow(&[TEST]);
    silent("both removed it", &base, &removed, &broken);
}

#[test]
fn lookalikes_are_silent() {
    let (base, removing) = (flow(&[BUILD, TEST]), flow(&[TEST]));
    let run = "      - run: make ship\n";
    for (name, job) in [
        ("comment", ship("    # needs: build\n", run)),
        ("trailing", ship("    needs: test # needs: build\n", run)),
        (
            "script",
            ship("", "      - run: |\n          needs: build\n"),
        ),
        (
            "input",
            ship("", "      - uses: a/b@v1\n        with:\n          needs: build\n"),
        ),
        ("longer id", ship("    needs: build-linux\n", run)),
    ] {
        silent(name, &base, &removing, &flow(&[BUILD, TEST, &job]));
    }
    // Job ids have no case, so this is no rename.
    let upper = BUILD.replace("build:", "Build:");
    let adding = flow(&[BUILD, TEST, SHIP]);
    silent("case", &base, &flow(&[&upper, TEST]), &adding);
    // The resolution put the job back.
    for side in SIDES {
        let got = check_at(PATH, [&base, &removing, &adding, &adding], side);
        assert_eq!(got, []);
    }
}

#[test]
fn unreadable_files_and_other_paths_are_silent() {
    let (base, removing) = (flow(&[BUILD, TEST]), flow(&[TEST]));
    let adding = flow(&[BUILD, TEST, SHIP]);
    let anchor = |s: &str| s.replace("runs-on: ubuntu-latest\n    steps:\n      - run: make test", "runs-on: &os ubuntu-latest\n    steps:\n      - run: make test");
    silent("anchor", &anchor(&base), &anchor(&removing), &anchor(&adding));

    for side in SIDES {
        let text = merged(&base, &removing, &adding, side);
        let marked = format!("{text}<<<<<<< ours\n=======\n>>>>>>> theirs\n");
        assert_eq!(check_at(PATH, [&base, &removing, &adding, &marked], side), []);
        let inline = text.replace("jobs:\n", "jobs: {}\n");
        assert_eq!(check_at(PATH, [&base, &removing, &adding, &inline], side), []);
        for path in [
            "docs/a.yml",
            "x/.github/workflows/a.yml",
            ".github/workflows/x/a.yml",
            ".github/workflows/a.txt",
        ] {
            let got = check_at(path, [&base, &removing, &adding, &text], side);
            assert_eq!(got, [], "{path}");
        }
        let yaml = ".github/workflows/a.yaml";
        let got = check_at(yaml, [&base, &removing, &adding, &text], side);
        assert_eq!(got.len(), 1);
    }
}

#[test]
fn cut_off_text_never_panics() {
    let step = "      - if: needs.build.outputs.é == 'ü'\n        run: \"${{ needs.build.ö }} – é\"\n";
    let [base, removing, adding] = dropped_need(step);
    let adding = format!("{adding}  é: \n    needs: [é, 'build\n");
    let text = format!("{removing}{step}");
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
