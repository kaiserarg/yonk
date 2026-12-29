//! Bead yonk-1lp83.379: one side makes a secret of a reusable GitHub workflow
//! required, or renames one of its outputs; the other adds a call without the
//! secret, or a read of the output. The merge is clean and the calling
//! workflow is broken. Every case runs with the change on either side.

use std::path::Path;
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::{merge_files, MergeOptions};

const R: &str = ".github/workflows/r.yml";
const C: &str = ".github/workflows/c.yml";
const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

const JOB: &str = "jobs:\n  a:\n    runs-on: x\n    steps:\n      - run: echo\n";
const ENV: &str = "    inputs:\n      env:\n        type: string\n";
const TOK: &str = "    secrets:\n      tok:\n        required: true\n";
const VER: &str = "    outputs:\n      ver:\n        value: x\n";
const VERSION: &str = "    outputs:\n      version:\n        value: x\n";
const CALLER: &str =
    "on: push\njobs:\n  a:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo hi\n";
const CALL: &str = "  r:\n    uses: ./.github/workflows/r.yml\n";
const READ: &str = "      - run: echo ${{ needs.r.outputs.ver }}\n";

const ADDED: &str = "{S} added the required secret `tok` to `.github/workflows/r.yml`, but {A} added a call of it to `r` without `tok`";
const RENAMED: &str = "{S} renamed the output `ver` of `.github/workflows/r.yml` to `version`, but {A} added `needs.r.outputs.ver` to `t`, where `r` calls it";
const REMOVED: &str = "{S} removed the output `ver` of `.github/workflows/r.yml`, but {A} added `needs.r.outputs.ver` to `t`, where `r` calls it";

/// One file: its path, base, the side that changes the contract, and the side
/// that adds the use.
type File<'a> = (&'a str, &'a str, &'a str, &'a str);

/// A reusable workflow with these lines below `workflow_call:`.
fn called(contract: &str) -> String {
    format!("on:\n  workflow_call:\n{contract}{JOB}")
}

/// The caller with the job `r` that calls `r.yml`, and more lines.
fn calling(rest: &str) -> String {
    format!("{CALLER}{CALL}{rest}")
}

/// `calling` with a job `t`: its `needs:` line or lines, then its steps.
fn reading(needs: &str, steps: &str) -> String {
    calling(&format!("  t:\n{needs}    runs-on: x\n    steps:\n{steps}"))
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

/// The findings for `ver` renamed to `version` beside `caller`.
fn renamed(name: &str, base: &str, caller: &str, reported: bool) {
    let (ver, version) = (called(VER), called(VERSION));
    let files = [(R, &*ver, &*version, &*ver), (C, base, base, caller)];
    match reported {
        true => reports(name, &files, FindingKind::BrokenReference, "ver", RENAMED),
        false => silent(name, &files),
    }
}

/// The same through the merge that `yonk merge` runs, and with CRLF.
fn reports_everywhere(files: &[File; 2], kind: FindingKind, symbol: &str, message: &str) {
    reports("bead", files, kind, symbol, message);
    for side in SIDES {
        let merged = files.each_ref().map(|f| {
            let (ours, theirs) = ordered(f, side);
            let opts = MergeOptions::default();
            let out = merge_files(Path::new(f.0), f.1, ours, theirs, &opts).unwrap();
            out.text().to_string()
        });
        let got = check(files, &merged, side);
        assert_eq!(got, [want(kind, symbol, side, message)]);
    }
    let crlf = files.map(|f| [f.1, f.2, f.3].map(|s| s.replace('\n', "\r\n")));
    let [r, c] = &crlf;
    let files = [(R, &*r[0], &*r[1], &*r[2]), (C, &*c[0], &*c[1], &*c[2])];
    reports("CRLF", &files, kind, symbol, message);
}

#[test]
fn a_call_without_a_new_required_secret_is_reported() {
    let kind = FindingKind::ArityMismatch;
    let (env, both) = (called(ENV), called(&format!("{ENV}{TOK}")));
    let call = calling("    with:\n      env: p\n");
    let files = [(R, &*env, &*both, &*env), (C, CALLER, CALLER, &*call)];
    reports_everywhere(&files, kind, "tok", ADDED);

    let optional = called(&TOK.replace("true", "false"));
    let required = called(TOK);
    let bare = calling("");
    let files = [
        (R, &*optional, &*required, &*optional),
        (C, CALLER, CALLER, &*bare),
    ];
    let message = "{S} made the secret `tok` of `.github/workflows/r.yml` required, but {A} added a call of it to `r` without `tok`";
    reports("made required", &files, kind, "tok", message);

    let none = called("");
    let files = [(R, &*none, &*required, &*none), (C, "", "", &*bare)];
    reports("new caller", &files, kind, "tok", ADDED);
}

#[test]
fn a_renamed_required_secret_is_one_finding() {
    let (tok, token) = (called(TOK), called(&TOK.replace("tok", "token")));
    let call = calling("    secrets:\n      tok: x\n");
    let files = [(R, &*tok, &*token, &*tok), (C, CALLER, CALLER, &*call)];
    let message = "{S} renamed the secret `tok` of `.github/workflows/r.yml` to `token`, but {A} added `tok` to the `secrets:` of `r`, which calls it";
    reports("renamed", &files, FindingKind::BrokenReference, "tok", message);
}

#[test]
fn a_call_that_fits_the_secrets_is_not_reported() {
    let (none, required) = (called(""), called(TOK));
    let bare = calling("");
    let optional = called(&TOK.replace("true", "false"));
    let two = called(&format!("{TOK}      old:\n        required: true\n"));
    let old = called("    secrets:\n      old:\n        required: true\n");
    let inherit = calling("    secrets: inherit\n");
    let more = bare.replace("echo hi", "make");
    for (name, r, c) in [
        ("inherit", [&none, &required, &none], [CALLER, CALLER, &inherit]),
        ("optional", [&none, &optional, &none], [CALLER, CALLER, &bare]),
        ("called in base", [&none, &required, &none], [&bare, &bare, &more]),
        ("broken by the adder", [&old, &two, &old], [CALLER, CALLER, &bare]),
        ("broken by the changer", [&none, &required, &none], [CALLER, &bare, &bare]),
        ("one side", [&none, &required, &none], [CALLER, &bare, CALLER]),
    ] {
        let files = [(R, &**r[0], &**r[1], &**r[2]), (C, c[0], c[1], c[2])];
        silent(name, &files);
    }
    // Passed already, as an optional secret.
    let pass = calling("    secrets:\n      tok: ${{ secrets.TOK }}\n");
    let files = [
        (R, &*optional, &*required, &*optional),
        (C, CALLER, CALLER, &*pass),
    ];
    silent("passed", &files);
}

#[test]
fn a_read_of_a_renamed_output_is_reported() {
    let kind = FindingKind::BrokenReference;
    let (ver, version) = (called(VER), called(VERSION));
    let base = calling("");
    let read = reading("    needs: r\n", READ);
    let files = [(R, &*ver, &*version, &*ver), (C, &*base, &*base, &*read)];
    reports_everywhere(&files, kind, "ver", RENAMED);

    for (name, gone) in [("removed", called("")), ("bare", called("").replace("on:\n  workflow_call:", "on: workflow_call"))] {
        let files = [(R, &*ver, &*gone, &*ver), (C, &*base, &*base, &*read)];
        reports(name, &files, kind, "ver", REMOVED);
    }

    let needs = "    needs: r\n";
    for (name, caller) in [
        ("a list", reading("    needs: [a, 'r'] # both\n", READ)),
        ("a block list", reading("    needs:\n      - a\n      - r\n", READ)),
        ("a list in the column", reading("    needs:\n    - r\n", READ)),
        ("another case", reading("    needs: R\n", &READ.replace("needs.r.outputs.ver", "Needs.R.Outputs.VER"))),
        ("a job's if", reading(&format!("{needs}    if: needs.r.outputs.ver == 'x'\n"), "      - run: echo\n")),
        ("a step's if", reading(needs, "      - run: |\n          make\n        if: needs.r.outputs.ver\n")),
        ("a step's first key", reading(needs, "      - if: needs.r.outputs.ver\n        run: make\n")),
        ("after a bare dash", reading(needs, "      -\n        if: needs.r.outputs.ver\n        run: make\n")),
        ("steps in the column", reading(needs, "    - run: make\n      if: needs.r.outputs.ver\n")),
        ("a block", reading(needs, "      - run: |\n          # x\n          echo ${{ needs.r.outputs.ver || '#' }} # x\n")),
        ("after a literal", reading(needs, "      - run: echo ${{ 'a' == needs.r.outputs.ver }}\n")),
        ("env", reading(&format!("{needs}    env:\n      V: \"${{{{ needs.r.outputs.ver }}}}\"\n"), "      - run: echo\n")),
    ] {
        renamed(name, &base, &caller, true);
    }
    renamed("a new call", CALLER, &read, true);
    renamed("a new caller", "", &read, true);
    let before = reading(needs, "      - run: echo\n");
    renamed("added to a job", &before, &format!("{before}{READ}"), true);

    // The changer already uses the new name elsewhere.
    let own = base.replace("jobs:\n", "jobs:\n  z:\n    needs: r\n    runs-on: ${{ needs.r.outputs.version }}\n");
    let files = [(R, &*ver, &*version, &*ver), (C, &*base, &*own, &*read)];
    reports("the new name", &files, kind, "ver", RENAMED);
}

#[test]
fn a_read_that_is_not_certain_is_not_reported() {
    let base = calling("");
    let echo = "      - run: echo\n";
    for needs in ["", "    needs: a\n", "    needs: [a, rr]\n", "    needs: ${{ x }}\n", "    needs: [a,\n      r]\n"] {
        renamed(needs, &base, &reading(needs, READ), false);
    }
    let needs = "    needs: r\n";
    for step in [
        "echo ${{ toJSON(needs) }}",
        "echo ${{ needs[matrix.x].outputs.ver }}",
        "echo ${{ needs.r.outputs[matrix.k] }}",
        "echo ${{ needs.r.outputs[env.ver] }}",
        "echo ${{ needs['r'].outputs.ver }}",
        "echo # ${{ needs.r.outputs.ver }}",
        "'# ${{ needs.r.outputs.ver }}'",
        "a // ${{ needs.r.outputs.ver }}",
        "echo ${{ 'needs.r.outputs.ver' }}",
        "'echo ${{ ''needs.r.outputs.ver'' }}'",
        "echo needs.r.outputs.ver",
        "echo ${{ x }} needs.r.outputs.ver ${{ x }}",
        "echo ${{ needs.r.outputs.ver-x }}",
        "echo ${{ needs.r.outputs.version }}",
        "echo ${{ needs.r.outputs.ver.x }}",
        "echo ${{ x.needs.r.outputs.ver }}",
        "echo ${{ needs.r.outputs.ver",
        "|\n          /* a\n          ${{ needs.r.outputs.ver }} */",
        "|\n          <!-- a\n          ${{ needs.r.outputs.ver }} -->",
        "|\n          if: needs.r.outputs.ver",
    ] {
        let caller = reading(needs, &format!("      - run: {step}\n"));
        renamed(step, &base, &caller, false);
    }
    let with = "      - uses: x/y@v1\n        with:\n          if: needs.r.outputs.ver\n";
    renamed("an input `if`", &base, &reading(needs, with), false);
    let literal = "      - run: echo\n        if: x == 'needs.r.outputs.ver'\n";
    renamed("a literal in `if`", &base, &reading(needs, literal), false);
    renamed("no read", &base, &reading(needs, echo), false);
    renamed("a comment", &base, &reading(needs, &format!("{echo}      # ${{{{ needs.r.outputs.ver }}}}\n")), false);
    let read = reading(needs, READ);
    renamed("read in base", &read, &format!("{read}{READ}"), false);
    let remote = read.replace("./.github", "o/r/.github").replace("r.yml", "r.yml@v1");
    renamed("another repository", CALLER, &remote, false);
    renamed("a template", &base, &format!("{read}# {{% if x %}}\n"), false);
    renamed("an anchor", &base, &read.replace("needs: r\n    runs-on: x", "needs: r\n    runs-on: &x x"), false);
}

#[test]
fn an_output_that_was_broken_or_is_kept_is_not_reported() {
    let (ver, version) = (called(VER), called(VERSION));
    let (none, upper) = (called(""), called(&VER.replace("ver", "VER")));
    let flow = called("    outputs: {ver: {value: x}}\n");
    let flow_entry = called("    outputs:\n      ver: {value: x}\n");
    let empty = called(&VER.replace("value: x", "description: x"));
    let base = calling("");
    let read = reading("    needs: r\n", READ);
    let ours = |text: &str| base.replace("jobs:\n", &format!("jobs:\n  z:\n    needs: r\n    runs-on: {text}\n"));
    let stale = ours("${{ needs.r.outputs.ver }}");
    let index = ours("${{ needs['r'].outputs['ver'] }}");
    let comment = ours("x # needs.r.outputs.ver");
    for (name, r, c) in [
        ("read by the changer", [&ver, &version, &ver], [&base, &stale, &read]),
        ("read by index", [&ver, &version, &ver], [&base, &index, &read]),
        ("in a comment", [&ver, &version, &ver], [&base, &comment, &read]),
        ("never declared", [&none, &version, &none], [&base, &base, &read]),
        ("no value", [&empty, &version, &empty], [&base, &base, &read]),
        ("lost by both", [&ver, &version, &version], [&base, &base, &read]),
        ("one side", [&ver, &version, &ver], [&base, &read, &base]),
        ("case", [&ver, &upper, &ver], [&base, &base, &read]),
        ("a flow map in base", [&flow, &version, &flow], [&base, &base, &read]),
        ("a flow map", [&ver, &flow, &ver], [&base, &base, &read]),
        ("a flow entry", [&ver, &flow_entry, &ver], [&base, &base, &read]),
    ] {
        let files = [(R, &**r[0], &**r[1], &**r[2]), (C, &**c[0], &**c[1], &**c[2])];
        silent(name, &files);
    }
    // The merge kept the output, or its outputs can't be read.
    let files = [(R, &*ver, &*version, &*ver), (C, &*base, &*base, &*read)];
    for side in SIDES {
        for r in [&ver, &flow] {
            assert_eq!(check(&files, &[r.clone(), read.clone()], side), []);
        }
    }
}

#[test]
fn unreadable_outputs_do_not_hide_a_lost_input() {
    let base = called(&format!("{ENV}    outputs:\n      ver: {{value: x}}\n"));
    let new = base.replace("env:", "stage:");
    let call = calling("    with:\n      env: p\n");
    let files = [(R, &*base, &*new, &*base), (C, CALLER, CALLER, &*call)];
    let message = "{S} renamed the input `env` of `.github/workflows/r.yml` to `stage`, but {A} added `env` to the `with:` of `r`, which calls it";
    reports("input", &files, FindingKind::BrokenReference, "env", message);
}

#[test]
fn cut_off_text_never_panics() {
    let r = called(&format!("{TOK}{}", VER.replace('x', "'é'")));
    let changed = r.replace("ver", "version").replace("tok", "tök");
    let call = "on: push\njobs:\n  r:\n    uses: ./.github/workflows/r.yml\n  t:\n    needs: [r, 'ü']\n    if: needs.r.outputs.ver == 'é'\n    steps:\n      - run: \"é ${{ needs.r.outputs.ver }} ü\" # ü\n";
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
