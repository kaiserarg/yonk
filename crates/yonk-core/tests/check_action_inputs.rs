//! Bead yonk-1lp83.223: one side changes the inputs of a local GitHub action,
//! the other adds a step that fits it as it was. The merge is clean, and the
//! action runs without the value. Every case runs with the change on either
//! side.

use std::cell::RefCell;
use std::path::Path;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::{merge_files, MergeOptions};

const X: &str = ".github/actions/x/action.yml";
const W: &str = ".github/workflows/w.yml";
const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

const VER: &str = "  ver:\n    required: true\n";
const VERSION: &str = "  version:\n    required: true\n";
const ENV: &str = "  env:\n    required: true\n";
const CALLER: &str =
    "on: push\njobs:\n  a:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo hi\n";
const USES: &str = "      - uses: ./.github/actions/x\n";
const PASS: &str = "        with:\n          ver: 1\n";

const LOST: FindingKind = FindingKind::BrokenReference;
const RENAMED: &str = "{S} renamed the input `ver` of `.github/actions/x/action.yml` to `version`, but {A} added `ver` to the `with:` of a step of `a`, which uses it";
const REMOVED: &str = "{S} removed the input `ver` of `.github/actions/x/action.yml`, but {A} added `ver` to the `with:` of a step of `a`, which uses it";
const ADDED: &str = "{S} added the required input `env` to `.github/actions/x/action.yml`, but {A} added a step that uses it to `a` without `env`";

/// One file: its path, base, the side that changes the action, and the side
/// that adds the step.
type File<'a> = (&'a str, &'a str, &'a str, &'a str);

/// An action with these inputs.
fn action(inputs: &str) -> String {
    let inputs = match inputs {
        "" => String::new(),
        _ => format!("inputs:\n{inputs}"),
    };
    format!("name: x\n{inputs}runs:\n  using: composite\n  steps:\n    - run: echo\n      shell: bash\n")
}

/// The workflow with more steps in its job `a`.
fn steps(more: &str) -> String {
    format!("{CALLER}{more}")
}

/// The workflow with a step that passes `ver`.
fn call() -> String {
    steps(&format!("{USES}{PASS}"))
}

fn ordered<'a>(f: &File<'a>, changer: MergeSide) -> (&'a str, &'a str) {
    match changer {
        MergeSide::Ours => (f.2, f.3),
        MergeSide::Theirs => (f.3, f.2),
    }
}

fn check(
    files: &[File],
    merged: &[String],
    changer: MergeSide,
    repo: Option<&dyn RepoFiles>,
) -> Vec<Finding> {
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
    match repo {
        Some(repo) => check_merge_in(&versions, repo),
        None => check_merge(&versions),
    }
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

fn want(kind: FindingKind, symbol: &str, changer: MergeSide, message: &str) -> Finding {
    let (s, a) = match changer {
        MergeSide::Ours => ("ours", "theirs"),
        MergeSide::Theirs => ("theirs", "ours"),
    };
    Finding {
        path: Some(W.to_string()),
        kind,
        symbol: symbol.to_string(),
        side: Some(changer),
        message: message.replace("{S}", s).replace("{A}", a),
    }
}

/// Exactly one finding in both side orders. `message` has `{S}` and `{A}` for
/// the side that changed the action and the one that added the step.
fn reports(name: &str, files: &[File], kind: FindingKind, symbol: &str, message: &str) {
    for side in SIDES {
        let got = check(files, &merge(name, files, side), side, None);
        let want = want(kind, symbol, side, message);
        assert_eq!(got, [want], "{name}, {side:?}");
    }
}

fn silent(name: &str, files: &[File]) {
    for side in SIDES {
        let got = check(files, &merge(name, files, side), side, None);
        assert_eq!(got, [], "{name}, {side:?}");
    }
}

/// `ver` renamed to `version`, and the workflow `from` made into `to`.
fn renamed<'a>(old: &'a str, new: &'a str, from: &'a str, to: &'a str) -> [File<'a>; 2] {
    [(X, old, new, old), (W, from, from, to)]
}

#[test]
fn a_step_with_a_renamed_input_is_reported() {
    let (old, new, call) = (action(VER), action(VERSION), call());
    let files = renamed(&old, &new, CALLER, &call);
    reports("bead", &files, LOST, "ver", RENAMED);

    // The same through the merge that `yonk merge` runs.
    for side in SIDES {
        let merged = files.each_ref().map(|f| {
            let (ours, theirs) = ordered(f, side);
            let opts = MergeOptions::default();
            let out = merge_files(Path::new(f.0), f.1, ours, theirs, &opts).unwrap();
            out.text().to_string()
        });
        let got = check(&files, &merged, side, None);
        assert_eq!(got, [want(LOST, "ver", side, RENAMED)]);
    }

    let crlf = [&*old, &*new, CALLER, &*call].map(|s| s.replace('\n', "\r\n"));
    let files = renamed(&crlf[0], &crlf[1], &crlf[2], &crlf[3]);
    reports("CRLF", &files, LOST, "ver", RENAMED);
}

#[test]
fn every_way_to_add_the_input_is_reported() {
    let (old, new, call) = (action(VER), action(VERSION), call());
    let gone = action("");
    let files = renamed(&old, &gone, CALLER, &call);
    reports("removed", &files, LOST, "ver", REMOVED);

    // Declared in another way: maybe not the same input.
    let other = action("  version:\n    description: v\n");
    let files = renamed(&old, &other, CALLER, &call);
    reports("replaced", &files, LOST, "ver", REMOVED);

    // An input without fields, first left out by a step that is there.
    let (bare, bare_new) = (action("  ver:\n"), action("  version:\n"));
    let plain = steps(USES);
    let files = renamed(&bare, &bare_new, &plain, &call);
    reports("an existing step", &files, LOST, "ver", RENAMED);

    let files = renamed(&old, &new, "", &call);
    reports("new workflow", &files, LOST, "ver", RENAMED);

    // The changer moved the old step to the new name; the new step is stale.
    let base = steps(&format!("{USES}{PASS}      - run: a\n      - run: b\n"));
    let fixed = base.replace("ver:", "version:");
    let more = format!("{base}{USES}{PASS}");
    let files = [(X, &*old, &*new, &*old), (W, &*base, &*fixed, &*more)];
    reports("second step", &files, LOST, "ver", RENAMED);
}

#[test]
fn every_way_to_write_the_step_is_read() {
    let (old, new) = (action(VER), action(VERSION));
    for step in [
        "      - uses: './.github/actions/x' # local\n        with:\n          ver: 1\n",
        "      - uses: \"./.github/actions/x/\"\n        with:\n          \"ver\": 1\n",
        "      -   uses: ./.github/actions/x\n          with:\n            ver: 1\n",
        "      -\n        uses: ./.github/actions/x\n        with:\n          ver: 1\n",
        "      - name: run it\n        with:\n          VER: 1\n        uses: ./.github/actions/x\n",
        "      - uses: actions/checkout@v4\n        with:\n          fetch-depth: 0\n      - uses: ./.github/actions/x\n        with:\n          ver: 1\n",
    ] {
        let to = steps(step);
        reports(step, &renamed(&old, &new, CALLER, &to), LOST, "ver", RENAMED);
    }

    // The list in the column of its key.
    let flat = |text: &str| text.replace("\n      ", "\n    ");
    let (from, to) = (flat(CALLER), flat(&call()));
    reports("flat", &renamed(&old, &new, &from, &to), LOST, "ver", RENAMED);

    for (path, uses) in [
        ("action.yml", "./"),
        ("deploy/action.yml", "./deploy"),
        (".github/actions/x/action.yaml", "./.github/actions/x"),
    ] {
        let to = call().replace("./.github/actions/x", uses);
        let files = [(path, &*old, &*new, &*old), (W, CALLER, CALLER, &*to)];
        let message = RENAMED.replace(X, path);
        reports(path, &files, LOST, "ver", &message);
    }
}

#[test]
fn javascript_and_docker_actions_count() {
    for runs in [
        "runs:\n  using: node20\n  main: index.js\n",
        "runs:\n  using: docker\n  image: Dockerfile\n",
    ] {
        let old = format!("name: x\ninputs:\n{VER}{runs}");
        let new = old.replace("ver:", "version:");
        let to = call();
        reports(runs, &renamed(&old, &new, CALLER, &to), LOST, "ver", RENAMED);

        // A Docker action takes these without declaring them.
        let to = format!("{to}          args: a\n          entrypoint: b\n");
        reports(runs, &renamed(&old, &new, CALLER, &to), LOST, "ver", RENAMED);
        let new = old.replace("runs:", "  args:\n    required: true\nruns:");
        silent(runs, &renamed(&old, &new, CALLER, &to));
    }
}

#[test]
fn a_step_without_a_new_required_input_is_reported() {
    let kind = FindingKind::ArityMismatch;
    let (none, ver) = (action(""), action(VER));
    let (env, both) = (action(ENV), action(&format!("{VER}{ENV}")));
    let (bare, call) = (steps(USES), call());
    reports("first", &renamed(&none, &env, CALLER, &bare), kind, "env", ADDED);
    reports("second", &renamed(&ver, &both, CALLER, &call), kind, "env", ADDED);
    let quoted = action(&ENV.replace("true", "'true'"));
    reports("quoted", &renamed(&none, &quoted, CALLER, &bare), kind, "env", ADDED);
}

#[test]
fn a_step_that_still_fits_is_not_reported() {
    let (old, new, call) = (action(VER), action(VERSION), call());
    for uses in [
        "owner/repo/.github/actions/x@v1",
        "owner/x@v1",
        "docker://x/./.github/actions/x",
        "./.github/actions/xy",
    ] {
        let to = call.replace("./.github/actions/x", uses);
        silent(uses, &renamed(&old, &new, CALLER, &to));
    }

    let upper = action(&VER.replace("ver", "VER"));
    silent("case", &renamed(&old, &upper, CALLER, &call));

    for (name, more) in [
        ("a default", format!("{VER}{ENV}    default: dev\n")),
        ("optional", format!("{VER}{}", ENV.replace("true", "false"))),
        ("no fields", format!("{VER}  env:\n")),
    ] {
        let new = action(&more);
        silent(name, &renamed(&old, &new, CALLER, &call));
    }

    // A documented miss: the input was there, but optional.
    let optional = action(&ENV.replace("true", "false"));
    let (required, bare) = (action(ENV), steps(USES));
    silent("made required", &renamed(&optional, &required, CALLER, &bare));

    // A `uses:` of a job is a reusable workflow.
    let job = format!("{CALLER}  b:\n    uses: ./.github/actions/x\n    with:\n      ver: 1\n");
    silent("a job", &renamed(&old, &new, CALLER, &job));

    // Not a workflow, and not an action file.
    let files = [(X, &*old, &*new, &*old), ("docs/w.yml", CALLER, CALLER, &*call)];
    silent("no workflow", &files);
    let path = ".github/actions/x/inputs.yml";
    let files = [(path, &*old, &*new, &*old), (W, CALLER, CALLER, &*call)];
    silent("no action", &files);
}

#[test]
fn a_break_of_one_side_is_not_reported() {
    let (ver, version, call) = (action(VER), action(VERSION), call());
    let early = call.replace("ver:", "version:");
    let unknown = format!("{call}          nope: 1\n");
    let missing = steps(USES);
    let more = call.replace("echo hi", "make");
    let twice = format!("{call}{USES}{PASS}");

    for (name, x, w) in [
        ("one side only", [&ver, &version, &ver], [CALLER, &call, CALLER]),
        ("one side, no other", [&ver, &version, &ver], [CALLER, &call, &call]),
        ("base passes it", [&ver, &version, &ver], [&call, &call, &more]),
        ("a stale step beside it", [&ver, &version, &ver], [&call, &call, &twice]),
        ("never declared", [&ver, &version, &ver], [CALLER, CALLER, &unknown]),
        ("too early", [&ver, &version, &ver], [CALLER, CALLER, &early]),
        ("never passed", [&ver, &version, &ver], [CALLER, CALLER, &missing]),
        ("renamed with its step", [&ver, &ver, &version], [CALLER, CALLER, &early]),
        ("the action is unchanged", [&ver, &ver, &ver], [CALLER, CALLER, &call]),
    ] {
        let files = [(X, &**x[0], &**x[1], &**x[2]), (W, w[0], w[1], w[2])];
        silent(name, &files);
    }

    // The merge declares the name, or doesn't pass it, after all.
    let files = renamed(&ver, &version, CALLER, &call);
    for side in SIDES {
        let both = action(&format!("{VER}  version:\n"));
        for texts in [[both, call.clone()], [version.clone(), early.clone()]] {
            assert_eq!(check(&files, &texts, side, None), []);
        }
    }
}

#[test]
fn what_cannot_be_read_is_not_reported() {
    let (old, new, call) = (action(VER), action(VERSION), call());
    let markers = "<<<<<<< ours\n=======\n>>>>>>> theirs\n";
    for (name, to) in [
        ("a flow map", steps(&format!("{USES}        with: {{ver: 1}}\n"))),
        ("a flow step", steps("      - {uses: ./.github/actions/x, with: {ver: 1}}\n")),
        ("an anchor", call.replace("ver: 1", "ver: &v 1")),
        ("a merge key", format!("{call}          <<: *v\n")),
        ("a template", format!("{call}# {{% if x %}}\n")),
        ("a repeated key", format!("{call}        uses: ./.github/actions/x\n")),
        ("markers", format!("{call}{markers}")),
    ] {
        silent(name, &renamed(&old, &new, CALLER, &to));
    }

    for (name, new) in [
        ("a flow map", action("  version: {required: true}\n")),
        ("an anchor", action(&VERSION.replace("true", "&t true"))),
        ("a template", format!("{new}# {{% if x %}}\n")),
        ("markers", format!("{new}{markers}")),
        ("no runs", format!("name: x\ninputs:\n{VERSION}")),
        ("a flow runs", format!("name: x\ninputs:\n{VERSION}runs: {{using: node20}}\n")),
        ("a repeated name", action(&format!("{VERSION}{}", VERSION.replace("v", "V")))),
        ("an expression", action(&VERSION.replace("true", "${{ true }}"))),
        ("odd required", action(&VERSION.replace("true", "yes"))),
    ] {
        silent(name, &renamed(&old, &new, CALLER, &call));
    }
}

#[test]
fn a_job_with_other_code_is_not_reported() {
    let (old, new) = (action(VER), action(VERSION));
    let checkout = "      - uses: actions/checkout@v4\n        with:";
    for with in [
        "\n          repository: owner/other\n",
        "\n          ref: v1\n",
        "\n          Path: src\n",
        " {path: src}\n",
    ] {
        let to = steps(&format!("{checkout}{with}{USES}{PASS}"));
        silent(with, &renamed(&old, &new, CALLER, &to));
    }
}

/// An unchanged file, and the paths asked for.
struct Repo {
    file: Option<&'static str>,
    reads: RefCell<Vec<String>>,
}

impl RepoFiles for Repo {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        self.reads.borrow_mut().extend_from_slice(paths);
        let text = |p: &String| (self.file == Some(p)).then(|| action(VER));
        paths.iter().map(text).collect()
    }
}

#[test]
fn an_action_yaml_beside_an_action_yml_is_ignored() {
    let (old, new, call) = (action(VER), action(VERSION), call());
    let yaml = ".github/actions/x/action.yaml";
    let files = [(yaml, &*old, &*new, &*old), (W, CALLER, CALLER, &*call)];

    let edited = old.replace("run: echo", "run: make");
    let beside = [files[0], files[1], (X, &*old, &*old, &*edited)];
    silent("in the merge", &beside);

    // What was asked for, and how many findings there were.
    let ask = |files: &[File], file: Option<&'static str>, side: MergeSide| {
        let reads = RefCell::default();
        let repo = Repo { file, reads };
        let got = check(files, &merge("repo", files, side), side, Some(&repo));
        let asked = repo.reads.borrow().iter().any(|p| p == X);
        (got.len(), asked)
    };
    for side in SIDES {
        assert_eq!(ask(&files, Some(X), side), (0, true));
        assert_eq!(ask(&files, None, side), (1, true));

        // Nothing is looked for without a changed input, or for `action.yml`.
        let quiet = [(yaml, &*old, &*edited, &*old), files[1]];
        assert_eq!(ask(&quiet, Some(X), side), (0, false));
        let yml = renamed(&old, &new, CALLER, &call);
        assert_eq!(ask(&yml, None, side), (1, false));
    }
}

#[test]
fn cut_off_text_never_panics() {
    let old = "inputs:\n  ver:\n    default: 'é'\nruns:\n  using: node20\n";
    let new = old.replace("ver", "version");
    let call = "jobs:\n  a:\n    steps:\n      -\n        uses: b/checkout\n        with:\n          x: 'ü'\n      - uses: \"./.github/actions/x\"\n        with:\n          ver: \"é\"\n";
    let full = [old, &*new, old, &*new, "", "", call, call];
    for v in 0..full.len() {
        for (i, _) in full[v].char_indices() {
            let mut cut = full;
            cut[v] = &full[v][..i];
            let files = [(X, cut[0], cut[1], cut[2]), (W, cut[4], cut[5], cut[6])];
            let merged = [cut[3].to_string(), cut[7].to_string()];
            for side in SIDES {
                check(&files, &merged, side, None);
            }
        }
    }
}
