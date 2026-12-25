//! YAML keys, named list items and workflow steps edited side by side: git's
//! line merge conflicts, and the two edits have one result both authors would
//! accept. Everything else stays git's conflict.

use proptest::prelude::*;
use std::collections::BTreeMap;
use std::path::Path;
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::merge_files_report;
use yonk_core::{MergeOptions, MergeOutcome};

const PLAIN: &str = "conf/app.yml";
const WORKFLOW: &str = ".github/workflows/x.yml";
const COMPOSE: &str = "compose.yaml";

fn run(path: &str, b: &str, o: &str, t: &str) -> MergeOutcome {
    merge_files_report(Path::new(path), b, o, t, &MergeOptions::default())
        .expect("merges")
        .outcome
}

fn git_conflicts(b: &str, o: &str, t: &str) -> bool {
    !merge_lines(b, o, t, &Labels::default()).is_clean()
}

/// Git conflicts and Yonk is clean, with these exact results for ours first
/// and theirs first.
#[track_caller]
fn clean(path: &str, [b, o, t]: [&str; 3], ours_first: &str, theirs_first: &str) {
    for (x, y, want) in [(o, t, ours_first), (t, o, theirs_first)] {
        assert!(git_conflicts(b, x, y), "git is clean:\n{x}\n{y}");
        assert_eq!(run(path, b, x, y), MergeOutcome::Clean(want.into()));
    }
}

/// Git conflicts, and so does Yonk, in both side orders.
#[track_caller]
fn conflict(path: &str, [b, o, t]: [&str; 3]) {
    for (x, y) in [(o, t), (t, o)] {
        assert!(git_conflicts(b, x, y), "git is clean:\n{x}\n{y}");
        let r = run(path, b, x, y);
        assert!(r.conflicts() > 0, "{path}: clean:\n{}", r.text());
    }
}

/// A workflow with one job of these steps.
fn wf(steps: &str) -> String {
    format!("on: push\njobs:\n  build:\n    runs-on: ubuntu-latest\n    steps:\n{steps}")
}

#[track_caller]
fn steps_conflict([b, o, t]: [&str; 3]) {
    let [b, o, t] = [wf(b), wf(o), wf(t)];
    conflict(WORKFLOW, [&b, &o, &t]);
    conflict(PLAIN, [&b, &o, &t]);
}

// ---- clean

#[test]
fn a_key_added_next_to_a_changed_key() {
    clean(
        PLAIN,
        [
            "db:\n  host: a\n  port: 1\nlog: x\n",
            "db:\n  host: a\n  port: 2\nlog: x\n",
            "db:\n  host: a\n  port: 1\n  # seconds\n  timeout: 9\nlog: x\n",
        ],
        "db:\n  host: a\n  port: 2\n  # seconds\n  timeout: 9\nlog: x\n",
        "db:\n  host: a\n  port: 2\n  # seconds\n  timeout: 9\nlog: x\n",
    );
}

#[test]
fn a_key_added_next_to_a_removed_key() {
    clean(
        PLAIN,
        [
            "db:\n  host: a\n  legacy: 1\nlog: x\n",
            "db:\n  host: a\nlog: x\n",
            "db:\n  host: a\n  legacy: 1\n  timeout: 9\nlog: x\n",
        ],
        "db:\n  host: a\n  timeout: 9\nlog: x\n",
        "db:\n  host: a\n  timeout: 9\nlog: x\n",
    );
}

/// One side removes the settings after a list, the other extends that list.
#[test]
fn list_items_added_next_to_removed_keys() {
    let b = "checks:\n  read:\n    cases:\n      - config: a.json\n        skip:\n          - name: \"one\"\n            why: \"no data\"\n        limit: 40\n        expect:\n          path: x.jsonl\n  full:\n    cases:\n      - config: a.json\n        limit: 40\n";
    let o = "checks:\n  read:\n    cases:\n      - config: a.json\n        skip:\n          - name: \"one\"\n            why: \"no data\"\n  full:\n    cases:\n      - config: a.json\n";
    let new = "          - name: \"two\"\n            why: \"too old\"\n";
    let t = b.replace("        limit: 40\n        expect", &format!("{new}        limit: 40\n        expect"));
    let want = o.replace("  full:\n", &format!("{new}  full:\n"));
    clean(PLAIN, [b, o, &t], &want, &want);
}

/// The `*)` of a shell `case` is no alias, a script merges where its lines
/// do, and `Copy session`, added before `Save log`, stays before the step
/// that replaced `Save log`.
#[test]
fn workflow_steps_side_by_side() {
    let b = wf("      - uses: actions/checkout@v4\n      - name: Test\n        env:\n          MODE: fast\n          TEXT: |\n            Old words.\n        run: |\n          case \"$MODE\" in\n            *) echo ok ;;\n          esac\n          tool --a \\\n            --b \\\n            \"$TEXT\"\n      - name: Save log\n        run: save log\n      - name: Stop\n        run: stop\n");
    let o = wf("      - uses: actions/checkout@v4\n      - name: Test\n        env:\n          MODE: fast\n          FILE: in.txt\n        run: |\n          case \"$MODE\" in\n            *) echo ok ;;\n          esac\n          tool --a \\\n            --b \\\n            \"$FILE\"\n      - name: Stage report\n        run: stage\n      - name: Stop\n        run: stop\n");
    let t = wf("      - uses: actions/checkout@v4\n      - id: session\n        name: Make id\n        run: echo id\n      - name: Test\n        env:\n          MODE: fast\n          SESSION: 7\n          TEXT: |\n            Old words.\n        run: |\n          case \"$MODE\" in\n            *) echo ok ;;\n          esac\n          tool --session \"$SESSION\" \\\n            --a \\\n            --b \\\n            \"$TEXT\"\n      - name: Copy session\n        run: copy\n      - name: Save log\n        run: save log\n      - name: Stop\n        run: stop\n")
        .replace("tool --session \"$SESSION\" \\\n            --a \\\n", "tool --a \\\n            --session \"$SESSION\" \\\n");
    let merged = |env: &str, added: &str| {
        wf(&format!("      - uses: actions/checkout@v4\n      - id: session\n        name: Make id\n        run: echo id\n      - name: Test\n        env:\n          MODE: fast\n{env}        run: |\n          case \"$MODE\" in\n            *) echo ok ;;\n          esac\n          tool --a \\\n            --session \"$SESSION\" \\\n            --b \\\n            \"$FILE\"\n{added}      - name: Stop\n        run: stop\n"))
    };
    let (file, session) = ("          FILE: in.txt\n", "          SESSION: 7\n");
    let stage = "      - name: Stage report\n        run: stage\n";
    let copy = "      - name: Copy session\n        run: copy\n";
    clean(
        WORKFLOW,
        [&b, &o, &t],
        &merged(&format!("{file}{session}"), &format!("{copy}{stage}")),
        &merged(&format!("{session}{file}"), &format!("{copy}{stage}")),
    );
}

fn step(name: &str, run: &str) -> String {
    format!("      - name: {name}\n        run: {run}\n")
}

/// Both orders give `want`, as a workflow and as a plain list.
#[track_caller]
fn steps_clean([b, o, t]: [&[String]; 3], want: &[String]) {
    let [b, o, t, want] = [b, o, t, want].map(|s| wf(&s.concat()));
    for path in [WORKFLOW, PLAIN] {
        clean(path, [&b, &o, &t], &want, &want);
    }
}

/// A new step stays on its side of the step that the other side replaced.
#[test]
fn a_step_added_after_or_before_a_replaced_step() {
    let [first, build, done] = [("Checkout", "get"), ("Build", "make"), ("Done", "end")]
        .map(|(n, r)| step(n, r));
    let [all, upload, prepare] = [
        ("Build all", "make all"),
        ("Upload", "upload dist"),
        ("Prepare", "prepare"),
    ]
    .map(|(n, r)| step(n, r));
    let list = |s: &[&String]| s.iter().map(|x| (*x).clone()).collect::<Vec<_>>();
    let b = list(&[&first, &build, &done]);
    let o = list(&[&first, &all, &done]);
    steps_clean(
        [&b, &o, &list(&[&first, &build, &upload, &done])],
        &list(&[&first, &all, &upload, &done]),
    );
    steps_clean(
        [&b, &o, &list(&[&first, &prepare, &build, &done])],
        &list(&[&first, &prepare, &all, &done]),
    );
    steps_clean(
        [&b, &o, &list(&[&first, &prepare, &build, &upload, &done])],
        &list(&[&first, &prepare, &all, &upload, &done]),
    );
    // The same at the ends of the list.
    steps_clean(
        [&b[1..2], &o[1..2], &list(&[&prepare, &build, &upload])],
        &list(&[&prepare, &all, &upload]),
    );
    // Each side replaces its own step.
    steps_clean(
        [&b, &o, &list(&[&first, &build, &upload])],
        &list(&[&first, &all, &upload]),
    );
}

/// Two steps became one: a step added between them has no place.
#[test]
fn a_step_added_between_two_replaced_steps() {
    let [a, b, c, new] = ["a", "b", "c", "new"].map(|x| step(x, x));
    steps_conflict([
        &format!("{a}{b}{c}"),
        &format!("{}{c}", step("ab", "a and b")),
        &format!("{a}{new}{b}{c}"),
    ]);
}

/// Renamed and moved: the step added after it may still need it first.
#[test]
fn a_step_added_after_a_step_renamed_and_moved() {
    let [a, b, c, new] = ["a", "b", "c", "new"].map(|x| step(x, x));
    steps_conflict([
        &format!("{a}{b}{c}"),
        &format!("{a}{c}{}", step("B", "b")),
        &format!("{a}{b}{new}{c}"),
    ]);
}

/// Both sides add a key after one trailing comment: it would come out twice.
#[test]
fn a_trailing_comment_both_sides_added_after() {
    let b = "a: 1\n# end\n";
    conflict(PLAIN, [b, &format!("{b}b: 2\n"), &format!("{b}c: 3\n")]);
}

#[test]
fn a_named_list_that_is_no_steps_list() {
    clean(
        PLAIN,
        [
            "users:\n- name: ann\n  role: dev\n- name: bob\n  role: dev\n",
            "users:\n- name: ann\n  role: dev\n- name: bob\n  role: admin\n",
            "users:\n- name: ann\n  role: dev\n- name: bob\n  role: dev\n- name: 'cy'\n  role: ops\n",
        ],
        "users:\n- name: ann\n  role: dev\n- name: bob\n  role: admin\n- name: 'cy'\n  role: ops\n",
        "users:\n- name: ann\n  role: dev\n- name: bob\n  role: admin\n- name: 'cy'\n  role: ops\n",
    );
}

#[test]
fn a_compose_file() {
    let b = "services:\n  web:\n    image: web:1\n    x-hooks:\n      - name: a\n        cmd: one\n";
    let o = b.replace("cmd: one", "cmd: two");
    let t = format!("{b}      - name: b\n        cmd: three\n");
    let want = t.replace("cmd: one", "cmd: two");
    clean(COMPOSE, [b, &o, &t], &want, &want);
}

/// CRLF files merge when all three versions use CRLF.
#[test]
fn crlf_everywhere() {
    let crlf = |s: &str| s.replace('\n', "\r\n");
    let [b, o, t] = ["a: 1\nb: 1\n", "a: 1\nb: 2\n", "a: 1\nb: 1\nc: 3\n"].map(crlf);
    let want = crlf("a: 1\nb: 2\nc: 3\n");
    clean(PLAIN, [&b, &o, &t], &want, &want);
}

// ---- conflicts: the same thing changed twice

#[test]
fn the_same_scalar_changed_twice() {
    conflict(
        PLAIN,
        [
            "data:\n  dockerImageTag: 1.0.0\n  icon: a.svg\n",
            "data:\n  dockerImageTag: 1.0.1\n  icon: a.svg\n",
            "data:\n  dockerImageTag: 1.1.0\n  icon: a.svg\n",
        ],
    );
}

#[test]
fn the_same_key_added_twice() {
    conflict(PLAIN, ["a: 1\n", "a: 1\nb: 2\n", "a: 1\nb: 3\n"]);
    // Also where the two values could be joined key by key.
    conflict(
        PLAIN,
        ["a: 1\n", "a: 1\nb:\n  x: 1\n", "a: 1\nb:\n  y: 1\n"],
    );
}

#[test]
fn the_same_script_line_changed_twice() {
    let s = |cmd: &str| format!("      - name: A\n        run: |\n          {cmd}\n          end\n");
    steps_conflict([&s("one"), &s("two"), &s("three")]);
}

/// Lines of a folded text are one sentence.
#[test]
fn a_folded_text_changed_twice() {
    let s = |a: &str, k: &str, z: &str| format!("note: >\n  {a}\n  b\n  c\n  d\n  {z}\nk: {k}\n");
    let [b, o, t] = [s("a", "1", "z"), s("A", "2", "z"), s("a", "3", "Z")];
    conflict(PLAIN, [&b, &o, &t]);
    // The text is the only clash: the key next to it is new on one side.
    let o = s("A", "1", "z");
    let t = "new: 1\n".to_owned() + &s("a", "1", "Z");
    conflict(PLAIN, [&s("a", "1", "z"), &("add: 1\n".to_owned() + &o), &t]);
}

#[test]
fn a_plain_list_changed_twice() {
    conflict(
        PLAIN,
        ["l:\n  - a\n", "l:\n  - a\n  - b\n", "l:\n  - a\n  - c\n"],
    );
}

// ---- conflicts: items

#[test]
fn a_step_changed_and_removed() {
    steps_conflict([
        "      - name: A\n        run: a\n      - name: B\n        run: b\n",
        "      - name: A\n        run: a\n      - name: B\n        run: b2\n",
        "      - name: A\n        run: a\n",
    ]);
}

#[test]
fn a_step_renamed_two_ways() {
    let s = |n: &str, run: &str| format!("      - name: {n}\n        run: {run}\n");
    steps_conflict([&s("B", "b"), &s("Build", "b"), &s("Compile", "b")]);
    steps_conflict([&s("B", "b"), &s("Build", "b 1"), &s("Compile", "b 2")]);
}

#[test]
fn a_key_renamed_two_ways() {
    conflict(
        PLAIN,
        [
            "a: 1\nwait: 5\n",
            "a: 1\nwait_seconds: 5\n",
            "a: 1\ntimeout: 5\n",
        ],
    );
}

#[test]
fn steps_reordered() {
    let (a, b) = (
        "      - name: A\n        run: a\n",
        "      - name: B\n        run: b\n",
    );
    let c = "      - name: C\n        run: c\n";
    steps_conflict([
        &format!("{a}{b}"),
        &format!("{b}{a}"),
        &format!("{a}{c}{b}"),
    ]);
}

#[test]
fn an_unnamed_step_with_another_action() {
    let s = |uses: &str, more: &str| format!("      - uses: {uses}\n{more}");
    steps_conflict([
        &s("org/a@v1", ""),
        &s("org/b@v1", ""),
        &s("org/a@v1", "        with:\n          k: 1\n"),
    ]);
}

/// Without a name, a step whose first line changed is not recognised.
#[test]
fn an_unnamed_step_changed_next_to_a_new_step() {
    let new = "      - name: New\n        run: new\n";
    steps_conflict([
        "      - uses: org/a@v1\n",
        "      - uses: org/a@v2\n",
        &format!("      - uses: org/a@v1\n{new}"),
    ]);
}

/// The first key of an item carries its dash.
#[test]
fn another_key_moved_to_the_dash() {
    steps_conflict([
        "      - name: A\n        id: a\n",
        "      - id: a\n        name: A\n",
        "      - name: A\n        id: a\n        run: a\n",
    ]);
}

#[test]
fn a_list_indented_differently() {
    conflict(
        PLAIN,
        [
            "l:\n- name: a\n  k: 1\n",
            "l:\n  - name: a\n    k: 1\n",
            "l:\n- name: a\n  k: 1\n- name: b\n  k: 2\n",
        ],
    );
}

/// One side's inputs must not go to the other side's action.
#[test]
fn a_named_step_with_another_action() {
    let s = |uses: &str, more: &str| format!("      - name: A\n        uses: {uses}\n{more}");
    steps_conflict([
        &s("org/a@v1", ""),
        &s("org/b@v1", ""),
        &s("org/a@v1", "        with:\n          k: 1\n"),
    ]);
}

/// Two steps under different names that do the same thing.
#[test]
fn the_same_work_added_twice() {
    let first = "      - name: A\n        run: a\n";
    for (x, y) in [
        ("run: make lint", "run: \"make lint\" # all"),
        ("uses: org/lint@v1", "uses: org/lint@v2"),
        ("image: lint", "image: lint"),
        ("id: lint\n        run: x", "id: lint\n        run: y"),
    ] {
        let s = |n: &str, w: &str| format!("{first}      - name: {n}\n        {w}\n");
        steps_conflict([first, &s("Lint", x), &s("Check", y)]);
    }
}

/// The same `id` on a new step and on an old one.
#[test]
fn an_id_twice_in_one_job() {
    let a = "      - name: A\n        run: a\n";
    steps_conflict([
        a,
        "      - name: A\n        run: a\n        id: x\n",
        &format!("{a}      - name: B\n        id: x\n"),
    ]);
}

// ---- conflicts: what the text can't say

#[test]
fn an_anchor() {
    conflict(
        PLAIN,
        ["a: &x 1\nb: 1\n", "a: &x 1\nb: 2\n", "a: &x 1\nb: 1\nc: 3\n"],
    );
}

#[test]
fn an_alias() {
    conflict(
        PLAIN,
        ["a: 1\nb: 1\n", "a: 1\nb: 2\n", "a: 1\nb: 1\n\"c: d\": *x\n"],
    );
}

#[test]
fn a_tag_or_a_template() {
    for extra in ["c: !Ref x\n", "\"c\": !Ref x\n", "{{ if x }}\nc: 1\n"] {
        let t = format!("a: 1\nb: 1\n{extra}");
        conflict(PLAIN, ["a: 1\nb: 1\n", "a: 1\nb: 2\n", &t]);
    }
}

#[test]
fn repeated_names() {
    let twice = "      - name: A\n        run: a\n      - name: A\n        run: b\n";
    steps_conflict([
        twice,
        &twice.replace("run: b", "run: c"),
        &format!("{twice}      - name: B\n        run: d\n"),
    ]);
}

#[test]
fn two_documents() {
    conflict(
        PLAIN,
        [
            "a: 1\n---\nb: 1\n",
            "a: 1\n---\nb: 2\n",
            "a: 1\n---\nb: 1\nc: 3\n",
        ],
    );
}

#[test]
fn an_empty_base() {
    conflict(PLAIN, ["", "a: 1\n", "b: 1\n"]);
}

#[test]
fn mixed_line_endings() {
    conflict(
        PLAIN,
        ["a: 1\nb: 1\n", "a: 1\nb: 2\n", "a: 1\nb: 1\nc: 3\r\n"],
    );
}

// ---- conflicts: two edits that don't fit together

#[test]
fn a_script_and_an_action_input_in_one_step() {
    let s = |x: &str| format!("      - name: A\n        id: x\n{x}");
    steps_conflict([
        &s(""),
        &s("        run: a\n"),
        &s("        with:\n          k: 1\n"),
    ]);
}

#[test]
fn a_value_and_its_source() {
    let s = |x: &str| format!("vars:\n  - name: A\n    keep: 1\n{x}");
    conflict(
        PLAIN,
        [
            &s(""),
            &s("    value: 1\n"),
            &s("    valueFrom:\n      secret: s\n"),
        ],
    );
}

#[test]
fn a_removed_id_still_used() {
    let a = "      - name: A\n        id: a\n        run: a\n";
    let b = "      - name: B\n        run: b\n";
    let c = "      - name: C\n        run: echo ${{ steps.a.outputs.x }}\n";
    steps_conflict([&format!("{b}{a}"), b, &format!("{b}{a}{c}")]);
}

#[test]
fn a_removed_variable_still_used() {
    let s = |env: &str, x: &str| {
        format!("      - name: A\n        env:\n          K: 1\n{env}{x}        shell: sh\n")
    };
    steps_conflict([
        &s("          GONE: 1\n", ""),
        &s("", ""),
        &s("          GONE: 1\n", "        run: echo $GONE\n"),
    ]);
}

#[test]
fn a_removed_job_still_needed() {
    let a = "jobs:\n  a:\n    runs-on: x\n";
    let b = "  b:\n    runs-on: x\n";
    let c = "  c:\n    needs: b\n";
    conflict(PLAIN, [&format!("{a}{b}"), a, &format!("{a}{b}{c}")]);
}

/// A Kubernetes volume that is removed while a new container mounts it.
#[test]
fn a_removed_item_still_named() {
    let vol = "volumes:\n  - name: tmp\n    size: 1\n";
    let data = "  - name: data\n    size: 1\n";
    let mount = "mounts:\n  - name: data\n    path: /d\n";
    conflict(
        PLAIN,
        [
            &format!("{vol}{data}"),
            vol,
            &format!("{vol}{data}{mount}"),
        ],
    );
}

// ---- never a panic

#[test]
fn odd_input_never_panics() {
    let odd = [
        "",
        "\n",
        "a",
        "a: 1",
        "-",
        "-\n",
        "- - a\n",
        "l:\n-\n",
        "l:\n  -\n    name: x\n",
        "l:\n  - - a\n  - name: x\n",
        "l:\n  - name:\n  - name: |\n      x\n",
        "l:\n  -   name: x\n      k: 1\n     bad: 2\n",
        "l:\n  - name: é ü\n    ключ: 値\n",
        "l:\n  - name: \"\n",
        "l:\n  - \u{a0}name: x\n",
        "a:\n\tb: 1\n",
        "l:\n  -\tname: x\n",
        "a: 1\r\nb: 2\r\n",
        "a: 1\rb: 2\n",
        "{{ x }}: 1\n",
        "a: |\n  x\n b\n",
        "a: |2\n    x\n",
        "\u{feff}a: 1\n",
        ": 1\n",
        "l:\n  - name: x\n    run: |\n      *) y\n  # end\n\n",
    ];
    for path in [PLAIN, WORKFLOW, COMPOSE] {
        for b in odd {
            for o in odd {
                for t in odd {
                    run(path, b, o, t);
                }
            }
        }
    }
}

// ---- random edits against a map

/// Steps in order, each with its keys.
type Steps = Vec<(u8, BTreeMap<&'static str, u8>)>;

const KEYS: [&str; 4] = ["env", "if", "shell", "run"];

fn render(steps: &Steps) -> String {
    let mut out = String::from("steps:\n");
    for (name, keys) in steps {
        out.push_str(&format!("  - name: s{name}\n"));
        for (k, v) in keys {
            out.push_str(&format!("    {k}: v{v}\n"));
        }
    }
    out
}

fn read(text: &str) -> Steps {
    let mut steps = Steps::new();
    for l in text.lines().skip(1) {
        if let Some(n) = l.strip_prefix("  - name: s") {
            steps.push((n.parse().unwrap(), BTreeMap::new()));
        } else {
            let (k, v) = l.trim().split_once(": v").unwrap();
            let k = KEYS.into_iter().find(|x| *x == k).unwrap();
            let old = steps.last_mut().unwrap().1.insert(k, v.parse().unwrap());
            assert_eq!(old, None, "{k} twice:\n{text}");
        }
    }
    steps
}

/// One edit: (kind, step, key, value).
type Edit = (u8, usize, usize, u8);

/// The edited steps, and for each new step that took the place of a base step
/// the two names.
fn apply(base: &Steps, edits: &[Edit], first_new: u8) -> (Steps, Vec<(u8, u8)>) {
    let mut steps = base.clone();
    let mut replaced = Vec::new();
    for (n, &(kind, at, key, v)) in edits.iter().enumerate() {
        let i = at % steps.len();
        let name = first_new + n as u8;
        let new = (name, BTreeMap::from([("run", first_new + v)]));
        match kind {
            0 => steps.insert(i + 1, new),
            5 => steps.insert(i, new),
            6 | 7 => {
                let old = steps[i].0;
                let origin = replaced.iter().find(|r: &&(u8, u8)| r.0 == old);
                let origin = origin.map_or(old, |r| r.1);
                if usize::from(origin) < base.len() {
                    replaced.push((name, origin));
                }
                steps[i] = new;
            }
            1 if steps.len() > 1 => {
                steps.remove(i);
            }
            2 => {
                steps[i].1.remove(KEYS[key]);
            }
            _ => {
                steps[i].1.insert(KEYS[key], v);
            }
        }
    }
    (steps, replaced)
}

/// Whether `x` comes before `y`, where `s` holds both.
fn before(s: &Steps, x: u8, y: u8) -> Option<bool> {
    let at = |n| s.iter().position(|step| step.0 == n);
    Some(at(x)? < at(y)?)
}

fn edits() -> impl Strategy<Value = Vec<Edit>> {
    prop::collection::vec((0u8..8, 0usize..6, 0usize..4, 0u8..6), 1..4)
}

proptest! {
    /// Where git conflicts and Yonk is clean, every key of every step has the
    /// value a three-way merge by step and key gives it, and no step is lost
    /// or doubled. Two steps keep the order they have in any version that
    /// holds both, and a step that replaced another has its place among the
    /// steps of the other side. Swapping the sides never changes whether the
    /// merge is clean.
    #[test]
    fn a_clean_result_holds_both_edits(ours in edits(), theirs in edits()) {
        let base: Steps = (0..3).map(|n| (n, KEYS.into_iter().take(3).map(|k| (k, 9)).collect())).collect();
        let ((o, new_o), (t, new_t)) = (apply(&base, &ours, 10), apply(&base, &theirs, 20));
        let [bt, ot, tt] = [&base, &o, &t].map(render);
        prop_assume!(git_conflicts(&bt, &ot, &tt));
        let swapped = run(PLAIN, &bt, &tt, &ot);
        let MergeOutcome::Clean(text) = run(PLAIN, &bt, &ot, &tt) else {
            prop_assert!(swapped.conflicts() > 0, "clean only when swapped:\n{}", swapped.text());
            return Ok(());
        };
        prop_assert_eq!(swapped.conflicts(), 0);
        let merged = read(&text);
        for (text, m) in [(text.as_str(), &merged), (swapped.text(), &read(swapped.text()))] {
            for (x, _) in m {
                for (y, _) in m {
                    let now = before(m, *x, *y);
                    for side in [&base, &o, &t] {
                        let was = before(side, *x, *y);
                        prop_assert!(was.is_none() || was == now, "{} and {}:\n{}", x, y, text);
                    }
                }
            }
            for (replaced, other) in [(&new_o, &t), (&new_t, &o)] {
                for (new, old) in replaced {
                    for (x, _) in other.iter().filter(|x| x.0 != *old) {
                        let (was, now) = (before(other, *x, *old), before(m, *x, *new));
                        prop_assert!(
                            was.is_none() || now.is_none() || was == now,
                            "{} and {} for {}:\n{}", x, new, old, text
                        );
                    }
                }
            }
        }
        let step = |s: &Steps, n: u8| s.iter().find(|x| x.0 == n).map(|x| x.1.clone());
        for n in 0..40 {
            let [b, o, t, m] = [&base, &o, &t, &merged].map(|s| step(s, n));
            prop_assert!(merged.iter().filter(|x| x.0 == n).count() <= 1);
            if o == b || t == b || o == t {
                prop_assert_eq!(m, if o == b { t } else { o }, "step {}:\n{}", n, text);
                continue;
            }
            let (Some(b), Some(o), Some(t), Some(m)) = (b, o, t, m) else {
                return Err(TestCaseError::fail(format!("step {n} changed and removed:\n{text}")));
            };
            for k in KEYS {
                let [b, o, t, m] = [&b, &o, &t, &m].map(|s| s.get(k));
                prop_assert!(o == b || t == b || o == t, "{} changed twice:\n{}", k, text);
                prop_assert_eq!(m, if o == b { t } else { o }, "{}:\n{}", k, text);
            }
        }
    }
}
