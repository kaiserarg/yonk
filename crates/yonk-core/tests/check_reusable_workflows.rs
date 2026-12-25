//! Bead yonk-1lp83.108: one side changes the inputs or secrets of a reusable
//! GitHub workflow, the other adds a call that fits it as it was. The merge
//! is clean and GitHub rejects the caller. Every case runs with the change on
//! either side.

use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::{merge_files, MergeOptions};

const R: &str = ".github/workflows/r.yml";
const C: &str = ".github/workflows/c.yml";
const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

const VER: &str = "      ver:\n        type: string\n";
const ENV: &str = "      env:\n        type: string\n        required: true\n";
const TOK: &str = "      tok:\n        required: true\n";
const CALLER: &str =
    "on: push\njobs:\n  x:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo\n";

/// One file: its path, base, the side that changes the contract, and the side
/// that adds the call.
type File<'a> = (&'a str, &'a str, &'a str, &'a str);

/// A reusable workflow with these lines below `workflow_call:`.
fn called(contract: &str) -> String {
    format!(
        "on:\n  workflow_call:\n{contract}jobs:\n  a:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo\n"
    )
}

fn inputs(decls: &str) -> String {
    called(&format!("    inputs:\n{decls}"))
}

fn secrets(decls: &str) -> String {
    called(&format!("    secrets:\n{decls}"))
}

/// The caller with the job `y` that calls `r.yml`, and more lines of it.
fn calling(rest: &str) -> String {
    format!("{CALLER}  y:\n    uses: ./{R}\n{rest}")
}

fn with(names: &str) -> String {
    calling(&format!("    with:\n{names}"))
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

fn merge(files: &[File], changer: MergeSide) -> Vec<String> {
    let merge_one = |f: &File| {
        let (ours, theirs) = ordered(f, changer);
        let merge = merge_lines(f.1, ours, theirs, &Labels::default());
        assert!(merge.is_clean(), "not a clean merge:\n{}", merge.text);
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
        path: Some(C.to_string()),
        kind,
        symbol: symbol.to_string(),
        side: Some(changer),
        message: message.replace("{S}", s).replace("{A}", a),
    }
}

/// Exactly one finding in both side orders. `message` has `{S}` and `{A}` for
/// the side that changed the contract and the one that added the call.
fn reports(name: &str, files: &[File], kind: FindingKind, symbol: &str, message: &str) {
    for side in SIDES {
        let got = check(files, &merge(files, side), side);
        assert_eq!(
            got,
            [want(kind, symbol, side, message)],
            "{name}, {side:?}"
        );
    }
}

fn silent(name: &str, files: &[File]) {
    for side in SIDES {
        let got = check(files, &merge(files, side), side);
        assert_eq!(got, [], "{name}, {side:?}");
    }
}

const RENAMED: &str = "{S} renamed the input `ver` of `.github/workflows/r.yml` to `version`, but {A} added `ver` to the `with:` of `y`, which calls it";
const REMOVED: &str = "{S} removed the input `ver` of `.github/workflows/r.yml`, but {A} added `ver` to the `with:` of `y`, which calls it";
const ADDED: &str = "{S} added the required input `env` to `.github/workflows/r.yml`, but {A} added a call of it to `y` without `env`";

/// The bead's example: `r.yml` in base and renamed, `c.yml` with the call.
fn bead() -> [String; 3] {
    let r = format!("{}{{{{ inputs.ver }}}}\n", inputs(VER).trim_end()).replace("echo", "echo $");
    let renamed = r.replace("ver", "version");
    [r, renamed, with("      ver: \"1\"\n")]
}

#[test]
fn a_call_with_a_renamed_input_is_reported() {
    let [r, renamed, call] = bead();
    assert!(r.contains("- run: echo ${{ inputs.ver }}\n"), "{r}");
    let files = [(R, &*r, &*renamed, &*r), (C, CALLER, CALLER, &*call)];
    reports("bead", &files, FindingKind::BrokenReference, "ver", RENAMED);

    // The same through the merge that `yonk merge` runs.
    for side in SIDES {
        let merged = files.each_ref().map(|f| {
            let (ours, theirs) = ordered(f, side);
            let opts = MergeOptions::default();
            let out = merge_files(Path::new(f.0), f.1, ours, theirs, &opts).unwrap();
            out.text().to_string()
        });
        let got = check(&files, &merged, side);
        let want = want(FindingKind::BrokenReference, "ver", side, RENAMED);
        assert_eq!(got, [want]);
    }

    let crlf = |s: &str| s.replace('\n', "\r\n");
    let [r, renamed, call, caller] = [&*r, &*renamed, &*call, CALLER].map(crlf);
    let files = [(R, &*r, &*renamed, &*r), (C, &*caller, &*caller, &*call)];
    reports("CRLF", &files, FindingKind::BrokenReference, "ver", RENAMED);
}

#[test]
fn every_lost_name_is_reported() {
    let ver = inputs(VER);
    let call = with("      ver: 1\n");
    let kind = FindingKind::BrokenReference;

    let gone = called("");
    let files = [(R, &*ver, &*gone, &*ver), (C, CALLER, CALLER, &*call)];
    reports("removed", &files, kind, "ver", REMOVED);

    // Another type: maybe not the same input.
    let other = inputs("      version:\n        type: number\n");
    let files = [(R, &*ver, &*other, &*ver), (C, CALLER, CALLER, &*call)];
    reports("replaced", &files, kind, "ver", REMOVED);

    let plain = calling("");
    let version = inputs(&VER.replace("ver", "version"));
    let files = [(R, &*ver, &*version, &*ver), (C, &*plain, &*plain, &*call)];
    reports("added to a call", &files, kind, "ver", RENAMED);

    // A caller that is a new file.
    let files = [(R, &*ver, &*version, &*ver), (C, "", "", &*call)];
    reports("new caller", &files, kind, "ver", RENAMED);

    let quoted = call.replace(&format!("./{R}"), &format!("'./{R}' # deploy"));
    let quoted = quoted.replace("  y:\n", "  # calls r\n  y: # job\n");
    let files = [(R, &*ver, &*version, &*ver), (C, CALLER, CALLER, &*quoted)];
    reports("quotes and comments", &files, kind, "ver", RENAMED);

    let tok = secrets(TOK);
    let token = secrets(&TOK.replace("tok", "token"));
    let pass = calling("    secrets:\n      tok: ${{ secrets.TOK }}\n");
    let files = [(R, &*tok, &*token, &*tok), (C, CALLER, CALLER, &*pass)];
    let message = "{S} renamed the secret `tok` of `.github/workflows/r.yml` to `token`, but {A} added `tok` to the `secrets:` of `y`, which calls it";
    reports("secret", &files, kind, "tok", message);
}

#[test]
fn a_call_without_a_new_required_input_is_reported() {
    let kind = FindingKind::ArityMismatch;
    let (ver, both) = (inputs(VER), inputs(&format!("{VER}{ENV}")));
    let call = with("      ver: 1\n");
    let files = [(R, &*ver, &*both, &*ver), (C, CALLER, CALLER, &*call)];
    reports("new", &files, kind, "env", ADDED);

    let optional = inputs(&ENV.replace("true", "false"));
    let required = inputs(ENV);
    let bare = calling("");
    let files = [
        (R, &*optional, &*required, &*optional),
        (C, CALLER, CALLER, &*bare),
    ];
    let message = "{S} made the input `env` of `.github/workflows/r.yml` required, but {A} added a call of it to `y` without `env`";
    reports("made required", &files, kind, "env", message);

    // Every way to write a trigger without inputs.
    for on in [
        "on: workflow_call\n",
        "on: \"workflow_call\" # called\n",
        "on: [push, workflow_call]\n",
        "on:\n  - push\n  - workflow_call\n",
        "on:\n- workflow_call\n",
        "\"on\":\n  push:\n  workflow_call: {}\n",
    ] {
        let base = called("").replace("on:\n  workflow_call:\n", on);
        assert!(base.starts_with(on));
        let files = [(R, &*base, &*required, &*base), (C, CALLER, CALLER, &*bare)];
        reports(on, &files, kind, "env", ADDED);
    }
}

#[test]
fn a_renamed_required_input_is_one_finding() {
    let old = inputs(&ENV.replace("env", "ver"));
    let new = inputs(&ENV.replace("env", "version"));
    let call = with("      ver: 1\n");
    let files = [(R, &*old, &*new, &*old), (C, CALLER, CALLER, &*call)];
    let kind = FindingKind::BrokenReference;
    reports("required", &files, kind, "ver", RENAMED);
}

#[test]
fn a_call_github_accepts_is_not_reported() {
    let ver = inputs(VER);
    let version = inputs(&VER.replace("ver", "version"));
    let call = with("      ver: 1\n");

    let remote = call.replace(&format!("./{R}"), &format!("owner/repo/{R}@v1"));
    let files = [(R, &*ver, &*version, &*ver), (C, CALLER, CALLER, &*remote)];
    silent("another repository", &files);

    let (tok, none) = (secrets(TOK), called(""));
    for inherit in ["inherit", "'inherit'", "inherit # all"] {
        let call = calling(&format!("    secrets: {inherit}\n"));
        let files = [(R, &*tok, &*none, &*tok), (C, CALLER, CALLER, &*call)];
        silent(inherit, &files);
    }

    let default = inputs(&format!("{VER}{ENV}        default: dev\n"));
    let files = [(R, &*ver, &*default, &*ver), (C, CALLER, CALLER, &*call)];
    silent("a default", &files);

    // GitHub only warns about an input a composite action doesn't have.
    let action = |name: &str| {
        format!("name: x\ninputs:\n  {name}:\n    description: v\nruns:\n  using: composite\n  steps:\n    - run: echo\n      shell: bash\n")
    };
    let (old, new) = (action("ver"), action("version"));
    let step = "      - uses: ./.github/actions/x\n        with:\n          ver: 1\n";
    let step = format!("{CALLER}{step}");
    let path = ".github/actions/x/action.yml";
    let files = [(path, &*old, &*new, &*old), (C, CALLER, CALLER, &*step)];
    silent("a step", &files);
    let step = step.replace("./.github/actions/x", &format!("./{R}"));
    let files = [(R, &*ver, &*version, &*ver), (C, CALLER, CALLER, &*step)];
    silent("a step with a workflow", &files);
}

#[test]
fn a_break_of_one_side_is_not_reported() {
    let ver = inputs(VER);
    let version = inputs(&VER.replace("ver", "version"));
    let call = with("      ver: 1\n");
    let early = with("      version: 1\n");
    let unknown = with("      ver: 1\n      nope: 1\n");
    let more = with("      ver: 1\n").replace("run: echo", "run: make");
    let both = format!("{}  z:\n    uses: ./{R}\n    with:\n      ver: 2\n", call);

    for (name, r, c) in [
        ("one side only", [&ver, &version, &ver], [CALLER, &call, CALLER]),
        ("one side, no other", [&ver, &version, &ver], [CALLER, &call, &call]),
        ("base passes it", [&ver, &version, &ver], [&call, &call, &more]),
        ("a stale call beside it", [&ver, &version, &ver], [&call, &call, &both]),
        ("never declared", [&ver, &version, &ver], [CALLER, CALLER, &unknown]),
        ("too early", [&ver, &version, &ver], [CALLER, CALLER, &early]),
        ("the contract is unchanged", [&ver, &ver, &ver], [CALLER, CALLER, &call]),
    ] {
        let files = [(R, &**r[0], &**r[1], &**r[2]), (C, c[0], c[1], c[2])];
        silent(name, &files);
    }

    // Both changes on the side that adds the call, which then fits.
    let files = [(R, &*ver, &*ver, &*version), (C, CALLER, CALLER, &*early)];
    silent("renamed with its call", &files);

    // The merge has the name after all.
    let files = [(R, &*ver, &*version, &*ver), (C, CALLER, CALLER, &*call)];
    for side in SIDES {
        let texts = [inputs(&format!("{VER}{ENV}")), call.clone()];
        assert_eq!(check(&files, &texts, side), []);
        let texts = [ver.clone(), call.clone()];
        assert_eq!(check(&files, &texts, side), []);
    }

    let upper = inputs(&VER.replace("ver", "VER"));
    let files = [(R, &*ver, &*upper, &*ver), (C, CALLER, CALLER, &*call)];
    silent("case", &files);
}

#[test]
fn what_cannot_be_read_is_not_reported() {
    let ver = inputs(VER);
    let version = inputs(&VER.replace("ver", "version"));
    let call = with("      ver: 1\n");
    let duplicate = format!("{call}    uses: ./{R}\n");
    for (name, caller) in [
        ("a flow map", calling("    with: {ver: 1}\n")),
        ("an anchor", with("      ver: &v 1\n")),
        ("a merge key", with("      ver: 1\n      <<: *v\n")),
        ("a template", format!("{call}# {{% if x %}}\n")),
        ("a repeated key", duplicate),
        ("markers", format!("{call}<<<<<<< ours\n=======\n>>>>>>> theirs\n")),
    ] {
        let files = [(R, &*ver, &*version, &*ver), (C, CALLER, CALLER, &*caller)];
        silent(name, &files);
    }

    let bare = calling("");
    for (name, new) in [
        ("an expression", ENV.replace("true", "${{ true }}")),
        ("no type", ENV.replace("        type: string\n", "")),
        ("a flow map", "      env: {type: string, required: true}\n".into()),
        ("an anchor", ENV.replace("string", "&s string")),
        ("a repeated name", format!("{ENV}{}", ENV.replace("env", "Env"))),
        ("a template", format!("{ENV}# {{% if x %}}\n")),
    ] {
        let new = inputs(&format!("{VER}{new}"));
        let files = [(R, &*ver, &*new, &*ver), (C, CALLER, CALLER, &*bare)];
        silent(name, &files);
    }
}

#[test]
fn only_files_directly_in_the_workflows_directory_count() {
    let ver = inputs(VER);
    let version = inputs(&VER.replace("ver", "version"));
    for (path, count) in [
        (".github/workflows/r.yaml", 1),
        (".github/workflows/x/r.yml", 0),
        ("docs/r.yml", 0),
        (".github/workflows/r.txt", 0),
    ] {
        let call = with("      ver: 1\n").replace(R, path);
        for side in SIDES {
            let files = [(path, &*ver, &*version, &*ver), (C, CALLER, CALLER, &*call)];
            let got = check(&files, &merge(&files, side), side);
            assert_eq!(got.len(), count, "{path}");
            let caller = "x/.github/workflows/c.yml";
            let files = [files[0], (caller, CALLER, CALLER, &*call)];
            assert_eq!(check(&files, &merge(&files, side), side), [], "{path}");
        }
    }
}

#[test]
fn cut_off_text_never_panics() {
    let r = called("    inputs:\n      ver:\n        type: 'é'\n    secrets:\n      tok:\n");
    let changed = r.replace("ver", "version");
    let call = "on: push\njobs:\n  y:\n    uses: \"./.github/workflows/r.yml\"\n    with:\n      ver: 'ü'\n    secrets:\n      tok: \"é\"\n";
    let full = [&*r, &*changed, &*r, &*changed, "", "", call, call];
    for v in 0..full.len() {
        for (i, _) in full[v].char_indices() {
            let mut cut = full;
            cut[v] = &full[v][..i];
            let files = [(R, cut[0], cut[1], cut[2]), (C, cut[4], cut[5], cut[6])];
            let merged = [cut[3].to_string(), cut[7].to_string()];
            for side in SIDES {
                check(&files, &merged, side);
            }
        }
    }
}
