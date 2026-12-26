//! Bead yonk-1lp83.388: one side renames or removes a step id of a composite
//! action, the other adds a `steps.<id>.outputs` to that action. The merge is
//! clean and the expression is silently empty. Every case runs with the
//! removal on either side.

use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::{merge_files, MergeOptions};

const PATH: &str = ".github/actions/x/action.yml";
const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

const HEAD: &str = "name: x\ndescription: x\n";
const BUILD: &str =
    "    - id: build\n      run: echo \"v=1\" >> \"$GITHUB_OUTPUT\"\n      shell: bash\n";
const ECHOES: &str =
    "    - run: echo one\n      shell: bash\n    - run: echo two\n      shell: bash\n";
const USE: &str = "    - run: echo ${{ steps.build.outputs.v }}\n      shell: bash\n";

const RENAMED: &str = "{R} renamed the step id `build` to `compile` in `runs`, but {A} added `steps.build.outputs` (line 13)";

/// A composite action with `keys` (whole lines) before its `runs:`.
fn action(keys: &str, steps: &[&str]) -> String {
    let steps = steps.concat();
    format!("{HEAD}{keys}runs:\n  using: composite\n  steps:\n{steps}")
}

fn compile() -> String {
    BUILD.replace("build", "compile")
}

/// Base, renaming and adding side, where the adding side appends `step`.
fn renamed(step: &str) -> [String; 3] {
    [
        action("", &[BUILD, ECHOES]),
        action("", &[&compile(), ECHOES]),
        action("", &[BUILD, ECHOES, step]),
    ]
}

/// The versions of one file, with the removing side as `remover`.
fn versions<'a>(path: &'a str, v: [&'a str; 4], remover: MergeSide) -> FileVersions<'a> {
    let [base, removing, adding, merged] = v;
    let (ours, theirs) = match remover {
        MergeSide::Ours => (removing, adding),
        MergeSide::Theirs => (adding, removing),
    };
    FileVersions {
        path,
        base,
        ours,
        theirs,
        merged,
    }
}

fn check_at(path: &str, v: [&str; 4], remover: MergeSide) -> Vec<Finding> {
    check_merge(&[versions(path, v, remover)])
}

fn merged(base: &str, removing: &str, adding: &str, remover: MergeSide) -> String {
    let v = versions(PATH, [base, removing, adding, ""], remover);
    let merge = merge_lines(base, v.ours, v.theirs, &Labels::default());
    assert!(merge.is_clean(), "not a clean merge:\n{}", merge.text);
    merge.text
}

/// Exactly one finding in both side orders. `message` has `R` and `A` for
/// the removing and the adding side.
fn reports_at(path: &str, name: &str, v: [&str; 3], message: &str) {
    let [base, removing, adding] = v;
    for side in SIDES {
        let (r, a) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let text = merged(base, removing, adding, side);
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: "build".to_string(),
            side: Some(side),
            message: message.replace("{R}", r).replace("{A}", a),
        };
        let got = check_at(path, [base, removing, adding, &text], side);
        assert_eq!(got, [want], "{name}, removed by {r}");
    }
}

fn reports(name: &str, base: &str, removing: &str, adding: &str, message: &str) {
    reports_at(PATH, name, [base, removing, adding], message);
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
    let base = r#"name: x
description: x
runs:
  using: composite
  steps:
    - id: build
      run: echo "v=1" >> "$GITHUB_OUTPUT"
      shell: bash
    - run: echo one
      shell: bash
    - run: echo two
      shell: bash
"#;
    let removing = base.replace("id: build", "id: compile");
    let adding =
        format!("{base}    - run: echo ${{{{ steps.build.outputs.v }}}}\n      shell: bash\n");
    // The other tests start from the same texts.
    assert_eq!(renamed(USE), [base, &removing, &adding]);
    reports("bead", base, &removing, &adding, RENAMED);

    // The same through the merge that `yonk merge` runs.
    for (ours, theirs, side) in [
        (&removing, &adding, MergeSide::Ours),
        (&adding, &removing, MergeSide::Theirs),
    ] {
        let opts = MergeOptions::default();
        let out = merge_files(Path::new(PATH), base, ours, theirs, &opts).unwrap();
        let got = check_at(PATH, [base, &removing, &adding, out.text()], side);
        assert_eq!(got.len(), 1, "{}", out.text());
        assert!(got[0].message.ends_with("(line 13)"), "{got:?}");
    }

    for path in ["action.yml", "action.yaml", "a/b/action.yaml"] {
        reports_at(path, path, [base, &removing, &adding], RENAMED);
    }
}

type Edit<'a> = &'a dyn Fn(&str) -> String;

#[test]
fn other_spellings_of_the_file_are_read() {
    let all = renamed(USE);
    let left = |s: &str| s.replace("\n    - ", "\n  - ").replace("\n      ", "\n    ");
    let edits: [(&str, Edit); 7] = [
        ("CRLF", &|s| s.replace('\n', "\r\n")),
        ("BOM", &|s| format!("\u{feff}{s}")),
        ("quoted", &|s| s.replace("composite", "'composite' # c")),
        ("steps at the column of their key", &left),
        ("a key after runs", &|s| format!("{s}author: x\n")),
        ("a comment at column 0", &|s| s.replace("description: x\n", "").replace("  steps:\n", "# c\n  steps:\n")),
        ("using after steps", &|s| {
            let s = s.replace("  using: composite\n", "");
            format!("{}  using: composite\n", s.replace("description: x\n", "description: x\n\n"))
        }),
    ];
    for (name, edit) in edits {
        let [b, r, a] = all.each_ref().map(|s| edit(s));
        reports(name, &b, &r, &a, RENAMED);
    }
}

#[test]
fn an_output_of_a_removed_step_is_reported() {
    let [base, _, adding] = renamed(USE);
    let message = |line: usize| {
        format!("{{R}} removed the step id `build` from `runs`, but {{A}} added `steps.build.outputs` (line {line})")
    };
    let gone = action("", &[ECHOES]);
    reports("step", &base, &gone, &adding, &message(10));
    let no_id = base.replace("- id: build\n      run", "- run");
    reports("id line", &base, &no_id, &adding, &message(12));
}

#[test]
fn a_use_in_a_condition_is_reported() {
    let step = "    - if: steps.build.outcome == 'success'\n      run: x\n      shell: bash\n";
    let [base, removing, adding] = renamed(step);
    let message = RENAMED.replace("build.outputs", "build.outcome");
    reports("if", &base, &removing, &adding, &message);
}

#[test]
fn a_use_beside_outputs_the_removing_side_updated_is_reported() {
    let outputs = |id: &str| {
        format!("outputs:\n  v:\n    description: v\n    value: ${{{{ steps.{id}.outputs.v }}}}\n")
    };
    let [old, new] = [outputs("build"), outputs("compile")];
    let base = action(&old, &[BUILD, ECHOES]);
    let adding = action(&old, &[BUILD, ECHOES, USE]);
    let message = RENAMED.replace("line 13", "line 17");
    let removing = action(&new, &[&compile(), ECHOES]);
    reports("updated", &base, &removing, &adding, &message);

    let forgot = action(&old, &[&compile(), ECHOES]);
    silent("still used in the outputs", &base, &forgot, &adding);
}

#[test]
fn an_action_that_is_not_composite_is_silent() {
    let all = renamed(USE);
    for (name, to) in [
        ("node", "  using: node20\n"),
        ("docker", "  using: docker\n"),
        ("no using", ""),
        ("an expression", "  using: ${{ x }}\n"),
    ] {
        let [b, r, a] = (all.each_ref()).map(|s| s.replace("  using: composite\n", to));
        silent(name, &b, &r, &a);
    }
    let [base, removing, adding] = &all;
    let node = |s: &str| s.replace("composite", "node20");
    silent("the removing side changed it", base, &node(removing), adding);
    silent("the adding side changed it", base, removing, &node(adding));
}

/// The action `x` loses `build`, while another file keeps its own `build` and
/// gets the use.
#[test]
fn the_same_id_in_another_file_is_silent() {
    let titled = |s: &str| s.replace("name: x", "name: y");
    let [base, removing, adding] = renamed(USE);
    let flow = |name: &str, step: &str| {
        let steps = [BUILD, ECHOES, step].concat();
        format!("name: {name}\non: push\njobs:\n  a:\n    runs-on: x\n    steps:\n{steps}")
    };
    for (path, b, titled_b, a) in [
        (
            ".github/actions/y/action.yml",
            base.clone(),
            titled(&base),
            adding.clone(),
        ),
        (
            ".github/workflows/c.yml",
            flow("x", ""),
            flow("y", ""),
            flow("x", USE),
        ),
    ] {
        for side in SIDES {
            let edited = titled(&base);
            let first = merged(&base, &removing, &edited, side);
            let second = merged(&b, &titled_b, &a, side);
            let files = [
                versions(PATH, [&base, &removing, &edited, &first], side),
                versions(path, [&b, &titled_b, &a, &second], side),
            ];
            assert_eq!(check_merge(&files), [], "{path}, {side:?}");
        }
    }
}

#[test]
fn a_use_that_was_already_broken_is_silent() {
    let more = USE.replace("echo", "ship");
    silent(
        "the removing side still has a use",
        &action("", &[BUILD, USE, ECHOES]),
        &action("", &[&compile(), USE, ECHOES]),
        &action("", &[BUILD, USE, ECHOES, &more]),
    );
    silent(
        "before the step",
        &action("", &[ECHOES, BUILD]),
        &action("", &[ECHOES, &compile()]),
        &action("", &[USE, ECHOES, BUILD]),
    );
    let [base, _, adding] = renamed(USE);
    let lint = |s: &str| s.replace("id: build", "id: lint");
    let compile = lint(&base).replace("id: lint", "id: compile");
    silent("missing in base", &lint(&base), &compile, &lint(&adding));
}

#[test]
fn the_change_on_one_side_only_is_silent() {
    let [base, removing, adding] = renamed(USE);
    let both = action("", &[&compile(), ECHOES, USE]);
    let described = base.replace("description: x", "description: y");
    silent("the other side is unchanged", &base, &both, &base);
    silent("the other side is elsewhere", &base, &both, &described);
    silent("only the rename", &base, &removing, &described);
    silent("only the use", &base, &described, &adding);
    silent("both sides renamed it", &base, &removing, &both);
    // The resolution kept the id.
    for side in SIDES {
        let got = check_at(PATH, [&base, &removing, &adding, &adding], side);
        assert_eq!(got, []);
    }
}

#[test]
fn anything_unclear_is_silent() {
    let all = renamed(USE);
    let [base, removing, adding] = &all;
    for (name, from, to) in [
        ("anchor", "description: x", "description: &d x"),
        ("template", "description: x", "# {% if x %}\ndescription: x"),
        ("inline step", "- run: echo two\n      shell: bash", "- {run: echo two, shell: bash}"),
        ("templated id", "- run: echo two", "- id: ${{ x }}\n      run: echo two"),
        ("inline build", "- id: build\n      run: echo", "- {id: build, run: x}\n    - run: echo"),
        ("inline runs", "runs:\n", "runs: {}\n"),
        ("two runs", "description: x\n", "runs:\n  using: composite\n"),
    ] {
        let [b, r, a] = all.each_ref().map(|s| s.replace(from, to));
        assert_ne!(&b, base, "{name}");
        silent(name, &b, &r, &a);
    }
    let flow = |id: &str, end: &str| {
        format!("{HEAD}runs: {{using: composite, steps: [{{id: {id}, run: x, shell: sh}}]}}\n# 1\n# 2\n# 3\n{end}")
    };
    let end = "# ${{ steps.build.outputs.v }}\n";
    silent("flow runs", &flow("build", ""), &flow("compile", ""), &flow("build", end));

    for step in [
        "    # ${{ steps.build.outputs.v }}\n",
        "    - run: x # ${{ steps.build.outputs.v }}\n      shell: bash\n",
        "    - run: |\n        # ${{ steps.build.outputs.v }}\n        x\n      shell: bash\n",
    ] {
        let [b, r, a] = renamed(step);
        silent(step, &b, &r, &a);
    }

    for side in SIDES {
        let text = merged(base, removing, adding, side);
        let marked = format!("{text}<<<<<<< ours\n=======\n>>>>>>> theirs\n");
        assert_eq!(check_at(PATH, [base, removing, adding, &marked], side), []);
        for path in [
            "docs/x.yml",
            "my-action.yml",
            "action.yml/x.yml",
            ".github/workflows/action.yml",
        ] {
            let got = check_at(path, [base, removing, adding, &text], side);
            assert_eq!(got, [], "{path}");
        }
    }
}

#[test]
fn cut_off_text_never_panics() {
    let step = "    - if: steps.build.outputs.é == 'ü'\n      run: \"${{ steps.build.ö }} – é\"\n";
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
