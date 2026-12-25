//! Bead yonk-1lp83.190: one side renames or removes a key of the
//! `strategy.matrix` of a GitHub Actions job, the other adds a `matrix.<key>`
//! to that job. The merge is clean and the expression is silently empty. Every
//! case runs with the removal on either side.

use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::{merge_files, MergeOptions};

const PATH: &str = ".github/workflows/w.yml";
const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

const OS: &str = "        os: [ubuntu-latest]\n";
const RUNNER: &str = "        runner: [ubuntu-latest]\n";
const NODE: &str = "        node: [20, 22]\n";
const ON_OS: &str = "    runs-on: ${{ matrix.os }}\n";
const ON_RUNNER: &str = "    runs-on: ${{ matrix.runner }}\n";
const ON_X: &str = "    runs-on: x\n";
const USE: &str = "      - run: echo ${{ matrix.os }}\n";

const RENAMED: &str =
    "{R} renamed the matrix key `os` of `a` to `runner`, but {A} added `matrix.os` (line 12)";

/// The message for a key that was removed, not renamed.
fn removed(line: usize) -> String {
    format!("{{R}} removed the matrix key `os` from `a`, but {{A}} added `matrix.os` (line {line})")
}

/// The job `a` with these lines in its matrix, then `keys`, then three steps
/// and `step`.
fn flow(matrix: &str, keys: &str, step: &str) -> String {
    format!(
        "on: push\njobs:\n  a:\n    strategy:\n      matrix:\n{matrix}{keys}    steps:\n      - run: echo one\n      - run: echo two\n      - run: echo three\n{step}"
    )
}

/// Base, renaming and adding side, where the adding side appends `step`.
fn renamed(step: &str) -> [String; 3] {
    [
        flow(OS, ON_OS, ""),
        flow(RUNNER, ON_RUNNER, ""),
        flow(OS, ON_OS, step),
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
            symbol: "os".to_string(),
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
fn a_use_of_a_renamed_key_is_reported() {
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
        assert!(got[0].message.ends_with("(line 12)"), "{got:?}");
    }

    let crlf = |s: &str| s.replace('\n', "\r\n");
    reports("CRLF", &crlf(&base), &crlf(&removing), &crlf(&adding), RENAMED);
}

#[test]
fn a_use_of_a_removed_key_is_reported() {
    let both = format!("{OS}{NODE}");
    reports(
        "beside another key",
        &flow(&both, ON_X, ""),
        &flow(NODE, ON_X, ""),
        &flow(&both, ON_X, USE),
        &removed(12),
    );
    let strategy = format!("    strategy:\n      matrix:\n{OS}");
    let base = flow(OS, ON_X, "");
    reports(
        "whole strategy",
        &base,
        &base.replace(&strategy, ""),
        &flow(OS, ON_X, USE),
        &removed(9),
    );
    // Two new keys like it: which one it became is unknown.
    let two = format!("{RUNNER}{}", RUNNER.replace("runner", "host"));
    reports(
        "two candidates",
        &base,
        &flow(&two, ON_X, ""),
        &flow(OS, ON_X, USE),
        &removed(13),
    );
}

#[test]
fn every_place_that_can_read_the_matrix_is_checked() {
    for (step, used, line) in [
        ("      - if: matrix.os == 'x'\n        run: x\n", "matrix.os", 12),
        ("      - run: x\n        env:\n          V: ${{ matrix.os }}\n", "matrix.os", 14),
        ("      - run: |\n          # v\n\n          echo ${{ matrix.os }}\n", "matrix.os", 15),
        ("      - run: echo ${{ matrix.os.name }}\n", "matrix.os.name", 12),
        ("      - uses: a/b@v1\n        with:\n          v: '${{ matrix.os }}'\n", "matrix.os", 14),
    ] {
        let [base, removing, adding] = renamed(step);
        let message = RENAMED
            .replace("`matrix.os`", &format!("`{used}`"))
            .replace("line 12", &format!("line {line}"));
        reports(step, &base, &removing, &adding, &message);
    }
    for (keys, line) in [
        ("    name: t ${{ matrix.os }}\n", 7),
        ("    runs-on:\n    - ${{ matrix.os }}\n", 8),
        ("    env:\n      V: ${{ matrix.os }}\n", 8),
    ] {
        // Lines between the edits, so that they merge cleanly.
        let base = flow(OS, "", "").replace("    strategy:\n", "    permissions: {}\n    strategy:\n");
        let removing = base.replace(OS, RUNNER);
        let adding = format!("{base}{keys}");
        let message = RENAMED.replace("line 12", &format!("line {}", line + 5));
        reports(keys, &base, &removing, &adding, &message);
    }
}

#[test]
fn a_key_with_an_expression_as_value_is_a_known_key() {
    let json = |key: &str| format!("        {key}: ${{{{ fromJSON(inputs.x) }}}}\n");
    reports(
        "expression value",
        &flow(&json("os"), ON_OS, ""),
        &flow(&json("runner"), ON_RUNNER, ""),
        &flow(&json("os"), ON_OS, USE),
        RENAMED,
    );
}

#[test]
fn a_matrix_built_by_an_expression_is_silent() {
    let json = |s: &str| s.replace("matrix:\n", "matrix: ${{ fromJSON(inputs.m) }}\n");
    silent(
        "in all versions",
        &json(&flow("", ON_OS, "")),
        &json(&flow("", ON_RUNNER, "")),
        &json(&flow("", ON_OS, USE)),
    );
    let [base, _, adding] = renamed(USE);
    silent("on the removing side", &base, &json(&flow("", ON_X, "")), &adding);
}

#[test]
fn a_key_that_an_include_still_sets_is_silent() {
    let [base, _, adding] = renamed(USE);
    for include in [
        "        include:\n          - os: x\n            node: 20\n",
        "        include:\n          - node: 20\n            os: x\n",
        "        include:\n        - node: 20\n          OS: x\n",
        "        include: ${{ fromJSON(inputs.m) }}\n",
        "        include: [{os: x}]\n",
        "        include:\n          - {os: x}\n",
        "        include:\n          -\n            os: x\n",
    ] {
        silent(include, &base, &flow(&format!("{RUNNER}{include}"), ON_RUNNER, ""), &adding);
    }
    // An `include` that doesn't set it changes nothing.
    let other = "        include:\n          - node: 20\n            tags:\n              - a\n";
    reports(
        "include of another key",
        &base,
        &flow(&format!("{RUNNER}{other}"), ON_RUNNER, ""),
        &adding,
        &RENAMED.replace("line 12", "line 16"),
    );
}

#[test]
fn a_use_in_another_job_is_silent() {
    for strategy in ["", "    strategy:\n      matrix:\n        os: [x]\n"] {
        let b = format!("  b:\n    runs-on: x\n{strategy}    steps:\n      - run: x\n");
        silent(
            "other job",
            &flow(OS, ON_OS, &b),
            &flow(RUNNER, ON_RUNNER, &b),
            &flow(OS, ON_OS, &format!("{b}{USE}")),
        );
    }
}

#[test]
fn a_use_that_was_already_broken_is_silent() {
    let [base, removing, adding] = renamed(USE);
    silent("the removing side still has a use", &base, &flow(RUNNER, ON_OS, ""), &adding);
    let comment = format!("    # was matrix.os\n{ON_RUNNER}");
    silent("in a comment", &base, &flow(RUNNER, &comment, ""), &adding);
    silent(
        "missing in base",
        &flow(NODE, ON_X, ""),
        &flow(RUNNER, ON_X, ""),
        &flow(NODE, ON_X, USE),
    );
    silent("both removed it", &base, &removing, &flow(RUNNER, ON_RUNNER, USE));
    silent("one side", &base, &flow(RUNNER, ON_RUNNER, USE), &base);
    let elsewhere = flow(OS, ON_OS, "      - run: x\n");
    silent("no new use", &base, &removing, &elsewhere);
    for empty in ["        os: []\n", "        os:\n"] {
        silent(
            empty,
            &flow(empty, ON_X, ""),
            &flow(RUNNER, ON_X, ""),
            &flow(empty, ON_X, USE),
        );
    }
}

/// GitHub refuses the matrix there, so the adding side was broken alone.
#[test]
fn a_place_that_cannot_read_the_matrix_is_silent() {
    let [base, removing, adding] = renamed("    if: matrix.os == 'x'\n");
    silent("job condition", &base, &removing, &adding);
    for step in [
        "      - uses: a/b@${{ matrix.os }}\n",
        "      - run: x\n        shell: ${{ matrix.os }}\n",
        "      - uses: a/b@v1\n        with:\n          if: matrix.os\n",
    ] {
        let [base, removing, adding] = renamed(step);
        silent(step, &base, &removing, &adding);
    }
}

#[test]
fn a_key_that_an_exclude_still_names_is_silent() {
    let [base, _, adding] = renamed(USE);
    let matrix = format!("{RUNNER}        exclude:\n          - os: x\n");
    silent("exclude", &base, &flow(&matrix, ON_RUNNER, ""), &adding);
}

#[test]
fn an_unclear_matrix_is_silent() {
    let all = renamed(USE);
    for (name, from, to) in [
        ("anchor", "[ubuntu-latest]", "&os [ubuntu-latest]"),
        ("duplicate key", "      matrix:\n", "      matrix:\n        x: [1]\n        x: [2]\n"),
        ("templated key", "      matrix:\n", "      matrix:\n        ${{ x }}: [1]\n"),
        ("template", "    strategy:", "    # {% if x %}\n    strategy:"),
        ("closing bracket", "[ubuntu-latest]", "[\n          ubuntu-latest\n        ]"),
    ] {
        let [b, r, a] = all.each_ref().map(|s| s.replace(from, to));
        assert_ne!(b, all[0], "{name}");
        silent(name, &b, &r, &a);
    }
    let inline = |s: &str| {
        s.replace("matrix:\n        os: [ubuntu-latest]\n", "matrix: {os: [x]}\n")
            .replace("matrix:\n        runner: [ubuntu-latest]\n", "matrix: {runner: [x]}\n")
    };
    let [b, r, a] = all.each_ref().map(|s| inline(s));
    assert_ne!(b, all[0]);
    silent("flow matrix", &b, &r, &a);
}

#[test]
fn a_comment_or_a_lookalike_is_silent() {
    for step in [
        "      # ${{ matrix.os }}\n      - run: x\n",
        "      - run: x # ${{ matrix.os }}\n",
        "      - run: |\n          # ${{ matrix.os }}\n          make\n",
        "      - run: |\n          make # ${{ matrix.os }}\n",
        "      - run: echo ${{ 'matrix.os' }}\n",
        "      - run: echo ${{ matrix.os-version }}\n",
        "      - run: echo ${{ my.matrix.os }}\n",
        "      - run: echo matrix.os\n",
    ] {
        let [base, removing, adding] = renamed(step);
        silent(step, &base, &removing, &adding);
    }
}

#[test]
fn a_key_that_is_still_there_and_other_paths_are_silent() {
    let [base, removing, adding] = renamed(USE);
    // Matrix keys have no case, so this is no rename.
    let upper = flow(&OS.replace("os", "Os"), ON_X, "");
    silent("case", &base, &upper, &adding);
    for side in SIDES {
        // The resolution kept the key.
        let got = check_at(PATH, [&base, &removing, &adding, &adding], side);
        assert_eq!(got, []);
        let text = merged(&base, &removing, &adding, side);
        for path in ["docs/w.yml", "action.yml", ".github/workflows/x/w.yml"] {
            let got = check_at(path, [&base, &removing, &adding, &text], side);
            assert_eq!(got, [], "{path}");
        }
    }
}

#[test]
fn cut_off_text_never_panics() {
    let include = "        include:\n          - é: ü\n            node: 'ö'\n          - node: 20\n";
    let step = "      - if: matrix.os == 'ü'\n        run: \"${{ matrix.ö }} – é\"\n";
    let base = flow(&format!("{OS}{include}"), ON_OS, "");
    let removing = flow(&format!("{RUNNER}{include}"), ON_RUNNER, "");
    let adding = flow(&format!("{OS}{include}"), ON_OS, &format!("{USE}{step}"));
    let text = flow(&format!("{RUNNER}{include}"), ON_RUNNER, &format!("{USE}{step}"));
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
