//! `yonk queue init` on temp git repos (bead yonk-1lp83.55): the YAML it writes,
//! and what it refuses to write. No network.
//!
//! The helpers and the YAML reader are copies of the ones in `ci_init.rs`.

#[path = "../src/test_support.rs"]
mod test_support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use test_support::TempDir;

const WORKFLOW: &str = ".github/workflows/yonk-queue.yml";
const ACTION: &str = "kaiserarg/yonk/action/queue@main";

#[derive(Debug, Clone, PartialEq)]
enum Yaml {
    Scalar(String),
    Seq(Vec<Yaml>),
    Map(Vec<(String, Yaml)>),
}

impl Yaml {
    fn get(&self, key: &str) -> Option<&Yaml> {
        match self {
            Yaml::Map(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }
    fn at(&self, path: &[&str]) -> &Yaml {
        let mut cur = self;
        for (n, key) in path.iter().enumerate() {
            cur = cur
                .get(key)
                .unwrap_or_else(|| panic!("no `{}` in the workflow", path[..=n].join(".")));
        }
        cur
    }
    fn str(&self) -> &str {
        match self {
            Yaml::Scalar(s) => s,
            other => panic!("expected a scalar, got {other:?}"),
        }
    }
    fn seq(&self) -> &[Yaml] {
        match self {
            Yaml::Seq(items) => items,
            other => panic!("expected a sequence, got {other:?}"),
        }
    }
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

fn insignificant(line: &str) -> bool {
    let t = line.trim();
    t.is_empty() || t.starts_with('#')
}

fn is_item(line: &str) -> bool {
    let t = line.trim_start();
    t == "-" || t.starts_with("- ")
}

/// An inline scalar: decodes `"..."`, which must be one whole JSON string, and
/// drops a trailing ` # comment` from any other.
fn unquote(raw: &str) -> String {
    let raw = raw.trim();
    if raw.starts_with('"') {
        return serde_json::from_str(raw).unwrap_or_else(|e| panic!("{e}: {raw}"));
    }
    raw.find(" #")
        .map_or(raw, |i| raw[..i].trim_end())
        .to_string()
}

/// An inline value: a scalar, or a list of plain scalars like `[a, b]`.
fn inline(raw: &str) -> Yaml {
    let plain = raw.find(" #").map_or(raw, |i| raw[..i].trim_end());
    match plain.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
        Some(items) => Yaml::Seq(items.split(',').map(|i| Yaml::Scalar(unquote(i))).collect()),
        None => Yaml::Scalar(unquote(raw)),
    }
}

struct Parser {
    lines: Vec<String>,
    i: usize,
}

impl Parser {
    fn skip(&mut self) {
        while self.i < self.lines.len() && insignificant(&self.lines[self.i]) {
            self.i += 1;
        }
    }

    fn peek(&mut self) -> Option<&str> {
        self.skip();
        self.lines.get(self.i).map(String::as_str)
    }

    fn block(&mut self, indent: usize) -> Result<Yaml, String> {
        match self.peek() {
            Some(l) if is_item(l) => self.seq(indent),
            Some(_) => self.map(indent),
            None => Ok(Yaml::Scalar(String::new())),
        }
    }

    fn seq(&mut self, indent: usize) -> Result<Yaml, String> {
        let mut items = Vec::new();
        while let Some(line) = self.peek().map(str::to_string) {
            let line = line.as_str();
            if indent_of(line) != indent || !is_item(line) {
                break;
            }
            let rest = line.trim_start()[1..].trim_start().to_string();
            if rest.is_empty() {
                self.i += 1;
                let child = self.peek().map_or(0, indent_of);
                if child <= indent {
                    return Err(format!("line {}: empty sequence item", self.i));
                }
                items.push(self.block(child)?);
            } else if rest.starts_with('"') || (!rest.contains(": ") && !rest.ends_with(':')) {
                items.push(Yaml::Scalar(unquote(&rest)));
                self.i += 1;
            } else {
                // Re-read the item's content as a block two columns deeper.
                self.lines[self.i] = format!("{}{rest}", " ".repeat(indent + 2));
                items.push(self.block(indent + 2)?);
            }
        }
        Ok(Yaml::Seq(items))
    }

    fn map(&mut self, indent: usize) -> Result<Yaml, String> {
        let mut entries: Vec<(String, Yaml)> = Vec::new();
        while let Some(line) = self.peek().map(str::to_string) {
            let line = line.as_str();
            let here = indent_of(line);
            if here < indent || (is_item(line) && here == indent) {
                break;
            }
            if here > indent {
                return Err(format!("line {}: unexpected indent", self.i + 1));
            }
            let t = line.trim();
            let (key, rest) = match t.find(": ") {
                Some(at) => (&t[..at], t[at + 2..].trim()),
                None if t.ends_with(':') => (&t[..t.len() - 1], ""),
                None => return Err(format!("line {}: not `key: value`: {t}", self.i + 1)),
            };
            let (key, rest) = (unquote(key), rest.to_string());
            if entries.iter().any(|(k, _)| *k == key) {
                return Err(format!("line {}: duplicate key `{key}`", self.i + 1));
            }
            self.i += 1;
            let value = if rest.starts_with('|') || rest.starts_with('>') {
                let mut text = Vec::new();
                while let Some(l) = self.lines.get(self.i) {
                    if !l.trim().is_empty() && indent_of(l) <= indent {
                        break;
                    }
                    text.push(l.trim().to_string());
                    self.i += 1;
                }
                Yaml::Scalar(text.join("\n").trim_end().to_string())
            } else if rest.is_empty() || rest.starts_with('#') {
                match self.peek() {
                    Some(l) if indent_of(l) > indent => {
                        let child = indent_of(l);
                        self.block(child)?
                    }
                    Some(l) if indent_of(l) == indent && is_item(l) => self.seq(indent)?,
                    _ => Yaml::Scalar(String::new()),
                }
            } else {
                inline(&rest)
            };
            entries.push((key, value));
        }
        Ok(Yaml::Map(entries))
    }
}

fn parse(text: &str) -> Result<Yaml, String> {
    if text.contains('\t') {
        return Err("tabs are not valid YAML indentation".into());
    }
    let mut p = Parser {
        lines: text.lines().map(str::to_string).collect(),
        i: 0,
    };
    let doc = p.block(0)?;
    match p.peek().map(str::to_string) {
        None => Ok(doc),
        Some(l) => Err(format!("line {}: left over: {l}", p.i + 1)),
    }
}

fn command(program: &str, dir: &Path) -> Command {
    let mut c = Command::new(program);
    c.current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", dir.join("no-such-gitconfig"))
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com");
    c
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = command("git", dir).args(args).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {out:?}");
    String::from_utf8(out.stdout).unwrap().trim().to_string()
}

fn write(root: &Path, rel: &str, text: &str) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, text).unwrap();
}

/// A git repository on `main` holding `files`, uncommitted.
fn repo(files: &[(&str, &str)]) -> TempDir {
    let dir = TempDir::new("queue-init");
    git(&dir, &["init", "-q", "-b", "main"]);
    for (rel, text) in files {
        write(&dir, rel, text);
    }
    dir
}

fn yonk(dir: &Path, args: &[&str]) -> Output {
    let mut c = command(env!("CARGO_BIN_EXE_yonk"), dir);
    c.args(args).output().unwrap()
}

fn init(dir: &Path, extra: &[&str]) -> Output {
    yonk(dir, &[&["queue", "init"], extra].concat())
}

fn text(out: &Output) -> String {
    format!(
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

fn read(root: &Path, rel: &str) -> String {
    fs::read_to_string(root.join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"))
}

/// Every file under `dir`, `.git` included.
fn tree(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(d).unwrap() {
            let p = e.unwrap().path();
            if p.is_dir() {
                stack.push(p.clone());
            }
            out.push(p);
        }
    }
    out.sort();
    out
}

/// Runs `queue init`, which must succeed, and reads what it wrote.
fn workflow(dir: &Path, extra: &[&str]) -> Yaml {
    let out = init(dir, extra);
    assert!(out.status.success(), "{}", text(&out));
    let yaml = read(dir, WORKFLOW);
    parse(&yaml).unwrap_or_else(|e| panic!("{e}\n{yaml}"))
}

fn steps<'a>(wf: &'a Yaml, job: &str) -> &'a [Yaml] {
    wf.at(&["jobs", job, "steps"]).seq()
}

/// The `with:` of every step that uses the queue action, in order.
fn queue_steps(wf: &Yaml) -> Vec<&Yaml> {
    let all = steps(wf, "entry").iter().chain(steps(wf, "run"));
    all.filter(|s| s.get("uses").is_some_and(|u| u.str() == ACTION))
        .map(|s| s.at(&["with"]))
        .collect()
}

fn test_command(wf: &Yaml) -> String {
    queue_steps(wf)[2].at(&["test-command"]).str().to_string()
}

/// The branch in the push filter, and the `main` each action step gets.
fn mains(wf: &Yaml) -> (String, Vec<String>) {
    let [filter] = wf.at(&["on", "push", "branches"]).seq() else {
        panic!("one branch");
    };
    let inputs = queue_steps(wf).into_iter();
    let inputs = inputs.map(|w| w.at(&["main"]).str().to_string());
    (filter.str().to_string(), inputs.collect())
}

const JEST: &str = r#"{"name":"x","devDependencies":{"jest":"29"}}"#;
const JS_TEST: &str = "test('a', () => {});\n";
const PY_TEST: &str = "def test_a():\n    assert True\n";
const GO_TEST: &str = "package a\n\nimport \"testing\"\n\nfunc TestA(t *testing.T) {}\n";
const VERIFY: &str = r#"yonk verify --base "$YONK_QUEUE_BASE""#;

/// Name, repo files, install part of the test command, toolchain action and
/// its input.
type Case = (
    &'static str,
    &'static [(&'static str, &'static str)],
    &'static str,
    (&'static str, &'static str, &'static str),
);

const CASES: &[Case] = &[
    (
        "npm",
        &[
            ("package.json", JEST),
            ("package-lock.json", "{}"),
            ("a.test.js", JS_TEST),
        ],
        "npm ci && ",
        ("actions/setup-node@v4", "node-version", "22"),
    ),
    (
        "npm in a subdirectory",
        &[
            ("bob's app/package.json", JEST),
            ("bob's app/a.test.js", JS_TEST),
        ],
        r"(cd './bob'\''s app' && npm install --no-package-lock) && ",
        ("actions/setup-node@v4", "node-version", "22"),
    ),
    (
        "python",
        &[
            ("pyproject.toml", "[project]\nname = \"x\"\n"),
            ("requirements.txt", ""),
            ("tests/test_a.py", PY_TEST),
        ],
        "pip install pytest -r requirements.txt -e . && ",
        ("actions/setup-python@v5", "python-version", "3.x"),
    ),
    (
        "go",
        &[
            ("svc/go.mod", "module x\n\ngo 1.22\n"),
            ("svc/a_test.go", GO_TEST),
        ],
        "",
        ("actions/setup-go@v5", "go-version-file", "svc/go.mod"),
    ),
];

#[test]
fn queue_init_fills_in_the_toolchain_and_the_test_command() {
    for (name, files, install, (action, input, value)) in CASES {
        let dir = repo(files);
        let wf = workflow(&dir, &[]);
        assert_eq!(test_command(&wf), format!("{install}{VERIFY}"), "{name}");
        let with = queue_steps(&wf)[2];
        assert_eq!(with.at(&["strict-check"]).str(), "true", "{name}");

        // Checkout, ignore, toolchain, queue: no install in the checkout.
        let run = steps(&wf, "run");
        assert_eq!(run.len(), 4, "{name}: {run:?}");
        assert_eq!(run[2].at(&["uses"]).str(), *action, "{name}");
        assert_eq!(run[2].at(&["with", input]).str(), *value, "{name}");
        assert_eq!(run[3].at(&["uses"]).str(), ACTION, "{name}");
        assert_eq!(mains(&wf), ("main".into(), vec!["main".into(); 3]));
    }
}

/// The example in the comment of `action/queue/action.yml`.
fn example() -> Yaml {
    let root = test_support::manifest_dir().join("../..");
    let example: String = read(&root, "action/queue/action.yml")
        .lines()
        .skip_while(|l| *l != "#   on:")
        .take_while(|l| l.starts_with("#   "))
        .map(|l| l[4..].to_string() + "\n")
        .collect();
    parse(&example).unwrap_or_else(|e| panic!("{e}\n{example}"))
}

#[test]
fn queue_init_matches_the_example_of_the_action() {
    let dir = repo(CASES[0].1);
    let (wf, example) = (workflow(&dir, &[]), example());
    for key in ["on", "permissions"] {
        assert_eq!(wf.at(&[key]), example.at(&[key]), "{key}");
    }
    assert!(wf.get("concurrency").is_none() && example.get("concurrency").is_none());
    for job in ["entry", "run"] {
        for key in ["concurrency", "if", "needs", "permissions", "runs-on"] {
            let of = |wf: &Yaml| wf.at(&["jobs", job]).get(key).cloned();
            assert_eq!(of(&wf), of(&example), "{job}.{key}");
        }
        assert!(wf.at(&["jobs", job]).get("concurrency").is_some(), "{job}");
    }
    // Each step runs for the same events.
    let conditions = |wf: &Yaml| -> Vec<Option<Yaml>> {
        let all = steps(wf, "entry").iter().chain(steps(wf, "run"));
        all.filter(|s| s.get("uses").is_some_and(|u| u.str() == ACTION))
            .map(|s| s.get("if").cloned())
            .collect()
    };
    assert_eq!(conditions(&wf), conditions(&example));
    assert_eq!(conditions(&wf).iter().flatten().count(), 2);
    // The action's steps are the example's, plus the name of main.
    let (ours, theirs) = (queue_steps(&wf), queue_steps(&example));
    assert_eq!((ours.len(), theirs.len()), (3, 3));
    for (ours, theirs) in ours.into_iter().zip(theirs) {
        let Yaml::Map(inputs) = ours else {
            panic!("{ours:?}");
        };
        let inputs = inputs.iter().filter(|(k, _)| k != "main").cloned();
        assert_eq!(&Yaml::Map(inputs.collect()), theirs);
    }
}

/// Parallel testing is in the workflow, commented out: taking out the `# ` gives
/// inputs that the Action has, on the `run` step.
#[test]
fn queue_init_offers_parallel_testing_commented_out() {
    let dir = repo(CASES[0].1);
    let out = init(&dir, &[]);
    assert!(out.status.success(), "{}", text(&out));
    let written = read(dir.path(), ".github/workflows/yonk-queue.yml");
    let action = read(&test_support::manifest_dir().join("../.."), "action/queue/action.yml");
    let mut on = written.clone();
    for (input, value) in [("parallel", "4"), ("adaptive-batch", "true")] {
        let commented = format!("\n          # {input}: {value}\n");
        assert!(written.contains(&commented), "{written}");
        assert!(action.contains(&format!("\n  {input}:\n")), "{input}");
        on = on.replace(&commented, &format!("\n          {input}: {value}\n"));
    }
    let off = parse(&written).unwrap();
    let on = parse(&on).unwrap();
    let run = |wf: &Yaml| (*queue_steps(wf).last().unwrap()).clone();
    assert!(run(&off).get("parallel").is_none() && run(&off).get("adaptive-batch").is_none());
    assert_eq!(run(&on).at(&["parallel"]).str(), "4");
    assert_eq!(run(&on).at(&["adaptive-batch"]).str(), "true");
}

/// `--watch-only` sets the input on the `run` step, with a release that has it.
/// Without it the line is there as a comment.
#[test]
fn queue_init_watch_only_writes_a_trial() {
    let dir = repo(CASES[0].1);
    let run = |wf: &Yaml| (*queue_steps(wf).last().unwrap()).clone();
    let lands = workflow(&dir, &[]);
    assert!(run(&lands).get("watch-only").is_none() && run(&lands).get("version").is_none());
    assert!(lands.at(&["jobs", "run"]).get("permissions").is_none());
    let written = read(dir.path(), WORKFLOW);
    assert!(written.contains("\n          # watch-only: true\n"), "{written}");
    assert!(written.contains("`version: 0.0.1-beta.2`"), "{written}");

    let trial = workflow(&dir, &["--watch-only", "--force"]);
    assert_eq!(run(&trial).at(&["watch-only"]).str(), "true");
    assert_eq!(run(&trial).at(&["version"]).str(), "0.0.1-beta.2");
    // Only the `run` step tries anything.
    for step in &queue_steps(&trial)[..2] {
        assert!(step.get("watch-only").is_none(), "{step:?}");
    }
    // The job that runs the pull requests' code can't push.
    let rights = [("contents", "read"), ("pull-requests", "write")]
        .map(|(k, v)| (k.to_string(), Yaml::Scalar(v.into())));
    assert_eq!(
        trial.at(&["jobs", "run", "permissions"]),
        &Yaml::Map(rights.to_vec())
    );
    // `entry` saves the queue, so it keeps the workflow's rights.
    assert_eq!(trial.at(&["permissions"]), lands.at(&["permissions"]));
    assert!(trial.at(&["jobs", "entry"]).get("permissions").is_none());
    assert!(!read(dir.path(), WORKFLOW).contains("# watch-only: true"));
}

/// With the repository's own workflow the queue pushes the branch it tests, so
/// the rights stay; the one change to land is the input.
#[test]
fn a_trial_with_a_test_workflow_keeps_the_rights_to_push_its_branch() {
    let dir = repo(&[(CI, READY)]);
    let flags = ["--test-workflow", "ci.yml"];
    let lands = workflow(&dir, &flags);
    let trial = workflow(&dir, &[&flags[..], &["--watch-only", "--force"]].concat());
    for key in [&["permissions"][..], &["jobs", "entry"]] {
        assert_eq!(trial.at(key), lands.at(key), "{key:?}");
    }
    assert!(trial.at(&["jobs", "run"]).get("permissions").is_none());
    let run = (*queue_steps(&trial).last().unwrap()).clone();
    assert_eq!(run.at(&["watch-only"]).str(), "true");
    let out = init(&dir, &["--test-workflow", "ci.yml", "--watch-only", "--force"]);
    let said = String::from_utf8(out.stderr).unwrap();
    assert!(said.contains("`watch-only: false` in the `run` job."), "{said}");
    assert!(!said.contains("contents: write"), "{said}");
}

#[test]
fn queue_init_says_what_to_do_next() {
    let dir = repo(CASES[0].1);
    for (extra, wants) in [
        (
            &[][..],
            &["Add the label `queue`", "landed", "Actions tab", "--watch-only and --force"][..],
        ),
        (
            &["--watch-only"][..],
            &[
                "Add the label `queue`",
                "Trial: this would have landed",
                "Actions tab",
                "`watch-only: true` to `watch-only: false`",
                "`contents: read` to `contents: write`",
                "0.0.1-beta.2",
                "Not needed for the trial",
            ][..],
        ),
    ] {
        let out = init(&dir, &[extra, &["--force"]].concat());
        assert!(out.status.success(), "{}", text(&out));
        let said = String::from_utf8(out.stderr).unwrap();
        for want in wants {
            assert!(said.contains(want), "{extra:?}: no {want:?} in {said}");
        }
    }
}

/// A trial lands nothing, so it has no use for an App that pushes, and it is not
/// written over a workflow without `--force`.
#[test]
fn a_trial_takes_no_app_and_replaces_nothing_unasked() {
    let dir = repo(&[(CI, READY)]);
    let flags = ["--test-workflow", "ci.yml", "--app-client-id", "Iv23liEXAMPLE"];
    let out = init(&dir, &[&flags[..], &["--watch-only"]].concat());
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
    assert!(text(&out).contains("--watch-only"), "{}", text(&out));
    assert!(!dir.path().join(WORKFLOW).exists());

    write(&dir, WORKFLOW, "name: mine\n");
    let out = init(&dir, &["--test-workflow", "ci.yml", "--watch-only"]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
    assert!(text(&out).contains("--force"), "{}", text(&out));
    assert_eq!(read(&dir, WORKFLOW), "name: mine\n");
}

const MERGIFY: &str = ".mergify.yml";
const MINIMAL: &str = include_str!("fixtures/mergify/minimal.yml");
const LARGE: &str = include_str!("fixtures/mergify/large.yml");
const AUTOMATION: &str = include_str!("fixtures/mergify/automation.yml");
const ANCHORS: &str = include_str!("fixtures/mergify/anchors.yml");
const BROKEN: &str = include_str!("fixtures/mergify/broken.yml");

/// `yonk queue init --from-mergify` on a repository with this file: the `run`
/// step, what was said, and the directory.
fn from_mergify(mergify: &str, extra: &[&str]) -> (Yaml, String, TempDir) {
    let files = [CASES[0].1, &[(MERGIFY, mergify)]].concat();
    let dir = repo(&files);
    let out = init(&dir, &[&["--from-mergify"], extra].concat());
    assert!(out.status.success(), "{}", text(&out));
    let wf = parse(&read(dir.path(), WORKFLOW)).unwrap();
    let run = (*queue_steps(&wf).last().unwrap()).clone();
    // The file is only read.
    assert_eq!(read(dir.path(), MERGIFY), mergify);
    (run, String::from_utf8(out.stderr).unwrap(), dir)
}

/// The part of the report under `title`.
fn group<'a>(said: &'a str, title: &str) -> &'a str {
    let from = said.split(&format!("\n{title} (")).nth(1).unwrap();
    from.split("\n\n").next().unwrap()
}

#[test]
fn from_mergify_writes_a_trial_and_says_what_became_of_each_rule() {
    let (run, said, _dir) = from_mergify(MINIMAL, &[]);
    for (input, value) in [("method", "squash"), ("max-batch", "5"), ("watch-only", "true")] {
        assert_eq!(run.at(&[input]).str(), value, "{input}");
    }
    assert!(run.at(&["test-command"]).str().ends_with(VERIFY));
    let carried = group(&said, "Carried over");
    assert!(carried.contains("merge_method: squash  ->  method: squash"), "{said}");
    assert!(carried.contains("batch_size: 5  ->  max-batch: 5"), "{said}");
    assert!(group(&said, "Done another way in Yonk").contains("check-success = myci"));
    assert!(said.contains("Not possible (0):"), "{said}");
    for want in ["only read", "both land on one branch", "watch-only: false"] {
        assert!(said.contains(want), "no {want:?} in {said}");
    }
}

#[test]
fn from_mergify_leaves_no_key_out() {
    let (run, said, dir) = from_mergify(LARGE, &[]);
    for (input, value) in [
        ("label", "ready to merge"),
        ("max-batch", "10"),
        ("adaptive-batch", "true"),
        ("retries", "2"),
        ("test-timeout", "3600"),
        ("parallel", "3"),
    ] {
        assert_eq!(run.at(&[input]).str(), value, "{input}");
    }
    assert!(run.get("method").is_none());
    let (carried, other, not) = (
        group(&said, "Carried over"),
        group(&said, "Done another way in Yonk"),
        group(&said, "Not possible"),
    );
    for (list, want) in [
        (carried, "conditions: base=main  ->  main: main"),
        (carried, "max_parallel_checks: 3  ->  parallel: 3"),
        (other, "#approved-reviews-by>=1"),
        (other, "-label=wip"),
        (other, "allow_inplace_checks: true"),
        (other, "check-success = lint"),
        (other, "commands_restrictions.queue"),
        (other, "scopes.source"),
        (not, "speculative_checks: 5"),
        (not, "merge_method: rebase"),
        (not, "-draft"),
        (not, "{or: ["),
        (not, "schedule="),
        (not, "queue_rules[urgent].merge_conditions"),
        (not, "priority_rules[high priority].priority"),
        (not, "merge_protections[two approvals].success_conditions"),
        (not, "scopes.capacities"),
        (not, "something_new: 1  ->  unknown"),
        (not, "unknown_section: {a: 1}  ->  unknown"),
    ] {
        assert!(list.contains(want), "no {want:?} in {list}\n{said}");
    }
    // The label is the one the whole workflow asks for, and the notes name.
    let written = read(dir.path(), WORKFLOW);
    assert!(!written.contains("'queue'") && !written.contains("== \"queue\""), "{written}");
    assert_eq!(written.matches("\n          label: \"ready to merge\"\n").count(), 3);
    assert!(said.contains("gh label create 'ready to merge'"), "{said}");
    // Set from the file, so not offered again.
    assert!(!written.contains("# parallel") && !written.contains("# adaptive-batch"));
}

#[test]
fn from_mergify_with_only_automation_rules_writes_the_usual_queue() {
    let (run, said, _dir) = from_mergify(AUTOMATION, &[]);
    for input in ["method", "max-batch", "label"] {
        assert!(run.get(input).is_none(), "{input}");
    }
    assert_eq!(run.at(&["watch-only"]).str(), "true");
    assert!(said.contains("Carried over (0):"), "{said}");
    let not = group(&said, "Not possible");
    for want in ["title ~= WIP", "author = jd", ".actions.label", ".actions.comment"] {
        assert!(not.contains(want), "no {want:?} in {said}");
    }
}

#[test]
fn from_mergify_reads_anchors_and_the_branch_and_label_of_conditions() {
    let (run, said, _dir) = from_mergify(ANCHORS, &[]);
    for (input, value) in [
        ("main", "develop"),
        ("label", "merge-me"),
        ("method", "squash"),
        ("max-batch", "4"),
    ] {
        assert_eq!(run.at(&[input]).str(), value, "{input}");
    }
    assert!(group(&said, "Done another way in Yonk").contains("shared:"), "{said}");
    // `--main` wins over the file.
    let (run, said, _dir) = from_mergify(ANCHORS, &["--main", "main"]);
    assert_eq!(run.at(&["main"]).str(), "main");
    assert!(group(&said, "Not possible").contains("base = develop"), "{said}");
}

#[test]
fn from_mergify_writes_nothing_from_a_broken_or_missing_file() {
    for (files, want) in [
        (&[(MERGIFY, BROKEN)][..], "line 5: expected"),
        (&[(MERGIFY, "- a\n")][..], "not a mapping"),
        (&[][..], "no Mergify file"),
    ] {
        let dir = repo(&[CASES[0].1, files].concat());
        let out = init(&dir, &["--from-mergify"]);
        assert_eq!(out.status.code(), Some(2), "{}", text(&out));
        assert!(text(&out).contains(want), "no {want:?}: {}", text(&out));
        assert!(!dir.path().join(WORKFLOW).exists());
    }
}

/// A file by name, the order of Mergify's own names, `--force`, and the checks
/// that one workflow of the repository runs.
#[test]
fn from_mergify_finds_the_file_and_the_workflow_of_the_checks() {
    let files = [
        CASES[0].1,
        &[
            (".github/mergify.yml", "queue_rules: [{name: a, batch_size: 7}]\n"),
            ("other.yml", "queue_rules: [{name: b, batch_size: 9}]\n"),
        ],
    ]
    .concat();
    let dir = repo(&files);
    let run = |dir: &TempDir| {
        let wf = parse(&read(dir.path(), WORKFLOW)).unwrap();
        (*queue_steps(&wf).last().unwrap()).clone()
    };
    ok_init(&dir, &["--from-mergify"]);
    assert_eq!(run(&dir).at(&["max-batch"]).str(), "7");
    let out = init(&dir, &["--from-mergify", "other.yml"]);
    assert!(text(&out).contains("--force"), "{}", text(&out));
    ok_init(&dir, &["--from-mergify", "other.yml", "--force"]);
    assert_eq!(run(&dir).at(&["max-batch"]).str(), "9");
    write(&dir, MERGIFY, "queue_rules: [{name: c, merge_conditions: [check-success=test]}]\n");
    write(&dir, CI, READY);
    ok_init(&dir, &["--from-mergify", "--force"]);
    assert_eq!(run(&dir).at(&["test-workflow"]).str(), "ci.yml");
    assert!(run(&dir).get("test-command").is_none());
    // A command that was asked for stays.
    ok_init(&dir, &["--from-mergify", "--force", "--test-cmd", "make"]);
    assert_eq!(run(&dir).at(&["test-command"]).str(), "make");
}

fn ok_init(dir: &TempDir, args: &[&str]) {
    let out = init(dir, args);
    assert!(out.status.success(), "{}", text(&out));
}

#[test]
fn queue_init_never_checks_out_a_fork() {
    let dir = repo(CASES[0].1);
    let wf = workflow(&dir, &[]);
    let refuse = &steps(&wf, "entry")[0];
    assert_eq!(
        refuse.at(&["if"]).str(),
        "github.event.action == 'labeled' && \
         github.event.pull_request.head.repo.full_name != github.repository"
    );
    assert!(refuse.at(&["run"]).str().ends_with("\nexit 1"));
    assert_eq!(wf.at(&["jobs", "run", "needs"]).str(), "entry");

    let mut checkouts = 0;
    for step in steps(&wf, "entry").iter().chain(steps(&wf, "run")) {
        if let Some(run) = step.get("run") {
            assert!(!run.str().contains("${{"), "{run:?}");
        }
        assert!(step.get("continue-on-error").is_none());
        if step.get("uses").is_some_and(|u| u.str().starts_with("actions/checkout@")) {
            checkouts += 1;
            // No `ref` or `repository`: the base repository's own branch.
            let depth = ("fetch-depth".to_string(), Yaml::Scalar("0".into()));
            assert_eq!(step.at(&["with"]), &Yaml::Map(vec![depth]));
        }
    }
    assert_eq!(checkouts, 2);
}

#[test]
fn queue_init_says_what_only_a_person_can_do() {
    let dir = repo(CASES[0].1);
    for extra in [&["--dry-run"][..], &[]] {
        let out = init(&dir, extra);
        let said = String::from_utf8(out.stderr).unwrap();
        for want in ["gh label create queue", "protected", "`token`", "from a fork"] {
            assert!(said.contains(want), "{extra:?}: no {want:?} in {said}");
        }
    }
}

/// The `gh api ... <<'EOF'` command in `text`, through its `EOF`.
fn policy_command(text: &str) -> &str {
    let start = text.find("gh api --method POST").expect("no `gh api` command");
    let end = start + text[start..].find("\nEOF\n").expect("no end of the heredoc");
    &text[start..end]
}

#[test]
fn queue_init_allows_every_event_of_the_workflow_in_a_public_repository() {
    let dir = repo(CASES[0].1);
    let root = test_support::manifest_dir().join("../..");
    let guide = read(&root, "docs/guides/merge-queue.md").replace("\r\n", "\n");
    for extra in [&["--dry-run"][..], &[]] {
        let out = init(&dir, extra);
        assert!(out.status.success(), "{}", text(&out));
        let said = String::from_utf8(out.stderr).unwrap();
        assert!(said.contains("public repository"), "{said}");
        let command = policy_command(&said);
        assert_eq!(command, policy_command(&guide), "the guide's command");

        // A dry run prints only the workflow on stdout.
        let printed = String::from_utf8(out.stdout).unwrap();
        let yaml = match extra {
            [] => read(&dir, WORKFLOW),
            _ => {
                assert!(printed.starts_with('#'), "{printed}");
                assert!(!printed.contains("gh api"), "{printed}");
                printed
            }
        };

        // The heredoc: the lines from the first that is `{` alone.
        let json = &command[command.find("\n{\n").expect("no JSON")..];
        let policy: serde_json::Value = serde_json::from_str(json).unwrap();
        assert_eq!(policy["enforcement"], "active");
        let paths = &policy["conditions"]["workflow_path"];
        assert_eq!(paths["include"], serde_json::json!([WORKFLOW]));
        assert_eq!(paths["exclude"], serde_json::json!([]));
        let rules = policy["rules"].as_array().unwrap();
        assert_eq!(rules.len(), 1);
        assert_eq!(rules[0]["type"], "restrict_action_events");

        let wf = parse(&yaml).unwrap_or_else(|e| panic!("{e}\n{yaml}"));
        let Yaml::Map(on) = wf.at(&["on"]) else {
            panic!("`on:` is not a map");
        };
        let mut events: Vec<&str> = on.iter().map(|(event, _)| event.as_str()).collect();
        let allowed = rules[0]["parameters"]["allowed_events"].as_array().unwrap();
        let mut allowed: Vec<&str> = allowed.iter().map(|e| e.as_str().unwrap()).collect();
        events.sort_unstable();
        allowed.sort_unstable();
        assert_eq!(allowed, events);
    }
}

#[test]
fn queue_init_replaces_a_workflow_only_with_force() {
    let dir = repo(CASES[0].1);
    write(&dir, WORKFLOW, "name: mine\n");
    let out = init(&dir, &[]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
    assert!(text(&out).contains("--force"), "{}", text(&out));
    assert_eq!(read(&dir, WORKFLOW), "name: mine\n");

    let wf = workflow(&dir, &["--force"]);
    assert_eq!(wf.at(&["name"]).str(), "Yonk queue");
}

#[cfg(unix)]
#[test]
fn queue_init_never_writes_through_a_symlink() {
    use std::os::unix::fs::symlink;
    // The link, and what it points to from its own directory.
    for (link, target) in [
        (WORKFLOW, "../../out/yonk-queue.yml"),
        (".github/workflows", "../out"),
        (".github", "out"),
    ] {
        let dir = repo(CASES[0].1);
        write(&dir, "out/yonk-queue.yml", "name: other\n");
        fs::create_dir_all(dir.join(link).parent().unwrap()).unwrap();
        symlink(target, dir.join(link)).unwrap();
        let before = tree(&dir);
        for extra in [&[][..], &["--force"]] {
            let out = init(&dir, extra);
            assert_eq!(out.status.code(), Some(2), "{link}: {}", text(&out));
            assert_eq!(read(&dir, "out/yonk-queue.yml"), "name: other\n", "{link}");
            assert_eq!(tree(&dir), before, "{link}");
        }
    }
}

// Windows allows no `"` in a file name, and a branch is one.
#[cfg(unix)]
#[test]
fn queue_init_quotes_a_main_with_an_odd_name() {
    let odd = r#"rel+1,#x"y"#;
    let want = (r#"rel\+1,#x"y"#.to_string(), vec![odd.to_string(); 3]);
    let dir = repo(CASES[0].1);
    git(&dir, &["checkout", "-q", "-b", odd]);
    assert_eq!(mains(&workflow(&dir, &[])), want, "the unborn branch");
    git(&dir, &["checkout", "-q", "-b", "other"]);
    assert_eq!(mains(&workflow(&dir, &["--force", "--main", odd])), want);

    for bad in ["", "-x", "a b", "a..b", "x${{y}}"] {
        let out = init(&dir, &["--force", &format!("--main={bad}")]);
        assert_eq!(out.status.code(), Some(2), "{bad:?}: {}", text(&out));
        assert_eq!(mains(&parse(&read(&dir, WORKFLOW)).unwrap()), want, "{bad:?}");
    }
}

#[test]
fn queue_init_finds_main() {
    let dir = repo(CASES[0].1);
    git(&dir, &["checkout", "-q", "-b", "topic"]);
    git(&dir, &["commit", "-q", "--allow-empty", "-m", "x"]);
    let out = init(&dir, &[]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
    assert!(text(&out).contains("--main"), "{}", text(&out));
    assert!(!dir.join(".github").exists());

    let found = |extra: &[&str]| mains(&workflow(&dir, &[&["--force"], extra].concat())).0;
    git(&dir, &["branch", "master"]);
    assert_eq!(found(&[]), "master");
    git(&dir, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
    assert_eq!(found(&[]), "main");
    let head = "refs/remotes/origin/HEAD";
    git(&dir, &["symbolic-ref", head, "refs/remotes/origin/trunk"]);
    assert_eq!(found(&[]), "main", "origin/trunk is gone");
    git(&dir, &["update-ref", "refs/remotes/origin/trunk", "HEAD"]);
    assert_eq!(found(&[]), "trunk");
    assert_eq!(found(&["--main", "main"]), "main");
}

#[test]
fn queue_init_never_writes_a_queue_that_tests_nothing() {
    let dir = repo(&[("README.md", "hi\n")]);
    let before = tree(&dir);
    for extra in [
        &[][..],
        &["--dry-run"],
        &["--test-cmd", ""],
        &["--test-cmd", " \n"],
    ] {
        let out = init(&dir, extra);
        assert_eq!(out.status.code(), Some(2), "{extra:?}: {}", text(&out));
        assert!(text(&out).contains("--test-cmd"), "{}", text(&out));
        assert!(out.stdout.is_empty(), "{extra:?}: {}", text(&out));
        assert_eq!(tree(&dir), before, "{extra:?}");
    }
    let cmd = "make deps # \"all\": 'x'\nmake test";
    assert_eq!(test_command(&workflow(&dir, &["--test-cmd", cmd])), cmd);

    // It also replaces the command found in the repository.
    let dir = repo(CASES[0].1);
    assert_eq!(test_command(&workflow(&dir, &["--test-cmd", cmd])), cmd);
}

#[test]
fn queue_init_dry_run_prints_what_a_real_run_writes() {
    let dir = repo(CASES[2].1);
    let before = tree(&dir);
    let out = init(&dir, &["--dry-run"]);
    assert!(out.status.success(), "{}", text(&out));
    let printed = String::from_utf8(out.stdout).unwrap();
    assert_eq!(tree(&dir), before);

    // From a subdirectory too: the file goes to the root of the repository.
    let out = init(&dir.join("tests"), &[]);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(read(&dir, WORKFLOW), printed);
}

/// The generated test command, run by `sh` as the queue does, with fake
/// installs: it must fail when the install fails.
#[cfg(unix)]
#[test]
fn queue_init_test_command_fails_when_an_install_fails() {
    use std::os::unix::fs::PermissionsExt;
    let dir = repo(CASES[1].1);
    let cmd = test_command(&workflow(&dir, &[]));
    let bin = dir.join("bin");
    for (npm, passes) in [("exit 1", false), ("exit 0", true)] {
        for (name, script) in [("npm", npm), ("yonk", "test \"$3\" = base")] {
            write(&bin, name, &format!("#!/bin/sh\n{script}\n"));
            fs::set_permissions(bin.join(name), fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path = format!("{}:{}", bin.display(), std::env::var("PATH").unwrap());
        let out = command("sh", &dir)
            .args(["-c", &cmd])
            .env("PATH", path)
            .env("YONK_QUEUE_BASE", "base")
            .output()
            .unwrap();
        assert_eq!(out.status.success(), passes, "{npm}: {}", text(&out));
    }
}

const CI: &str = ".github/workflows/ci.yml";
const READY: &str = "on:\n  pull_request:\n  push:\n    branches: [main]\n  workflow_dispatch:\njobs:\n  test:\n    runs-on: ubuntu-latest\n    steps:\n      - run: make test\n";

#[test]
fn test_workflow_writes_a_run_job_that_runs_no_pull_request_code() {
    // No tests that yonk can find: the workflow is what tests.
    let dir = repo(&[(CI, READY), ("package.json", JEST)]);
    let wf = workflow(&dir, &["--test-workflow", "ci.yml"]);
    assert_eq!(wf.at(&["permissions", "actions"]).str(), "write");
    assert_eq!(wf.at(&["permissions", "checks"]).str(), "read");
    assert_eq!(wf.at(&["permissions", "contents"]).str(), "write");
    assert_eq!(wf.at(&["permissions", "pull-requests"]).str(), "write");
    let run = steps(&wf, "run");
    let used: Vec<&str> = run.iter().map(|s| s.at(&["uses"]).str()).collect();
    assert_eq!(used, ["actions/checkout@v4", ACTION]);
    assert!(run.iter().all(|s| s.get("run").is_none()), "{run:?}");
    assert_eq!(run[0].at(&["with", "fetch-depth"]).str(), "0");
    let with = run[1].at(&["with"]);
    assert_eq!(with.at(&["test-workflow"]).str(), "ci.yml");
    assert_eq!(with.at(&["strict-check"]).str(), "true");
    assert_eq!(with.get("test-command"), None);
    assert_eq!(read(&dir, CI), READY, "the team's file is only read");

    // Everything else is the workflow of the plain form, which
    // `queue_init_matches_the_example_of_the_action` holds to the example.
    let plain = repo(&[(CI, READY)]);
    let other = workflow(&plain, &["--test-cmd", "true"]);
    for key in ["actions", "checks"] {
        assert_eq!(other.at(&["permissions"]).get(key), None, "{key}");
    }
    assert_eq!(wf.at(&["on"]), other.at(&["on"]));
    assert_eq!(wf.at(&["jobs", "entry"]), other.at(&["jobs", "entry"]));
    for key in ["needs", "if", "runs-on", "concurrency"] {
        assert_eq!(
            wf.at(&["jobs", "run", key]),
            other.at(&["jobs", "run", key]),
            "{key}"
        );
    }

    // The path form names the same file.
    let dir = repo(&[(CI, READY)]);
    let wf = workflow(&dir, &["--test-workflow", CI]);
    assert_eq!(queue_steps(&wf)[2].at(&["test-workflow"]).str(), "ci.yml");
}

#[test]
fn the_fork_note_names_where_pull_request_code_runs() {
    let dir = repo(&[(CI, READY)]);
    let token = "the `run` job executes its code with a write token.";
    let trial = "the `run` job executes its code.";
    let secrets = "no job of this workflow runs its code, but your own workflow does, with your secrets.";
    for (extra, why) in [
        (&["--test-cmd", "true"][..], token),
        (&["--test-cmd", "true", "--watch-only"], trial),
        (&["--test-workflow", "ci.yml"], secrets),
        (&["--test-workflow", "ci.yml", "--watch-only"], secrets),
        (APP, secrets),
    ] {
        let out = init(&dir, &[extra, &["--dry-run"]].concat());
        assert!(out.status.success(), "{extra:?}: {}", text(&out));
        let said = String::from_utf8(out.stderr).unwrap();
        let notes: Vec<&str> = said.lines().filter(|l| l.contains("from a fork")).collect();
        let want = format!("Never queue a pull request from a fork: {why}");
        assert_eq!(notes, [want], "{extra:?}");
    }
}

#[test]
fn test_workflow_dry_run_prints_what_a_real_run_writes() {
    let dir = repo(&[(CI, READY)]);
    let before = tree(&dir);
    let out = init(&dir, &["--test-workflow", "ci.yml", "--dry-run"]);
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(tree(&dir), before);
    let printed = String::from_utf8(out.stdout).unwrap();
    assert!(init(&dir, &["--test-workflow", "ci.yml"]).status.success());
    assert_eq!(read(&dir, WORKFLOW), printed);
}

#[test]
fn test_workflow_quotes_a_main_with_an_odd_name() {
    let dir = repo(&[(CI, READY)]);
    git(&dir, &["checkout", "-q", "-b", "rel+\"1\"#x"]);
    let wf = workflow(
        &dir,
        &["--main", "rel+\"1\"#x", "--test-workflow", "ci.yml"],
    );
    let (filter, inputs) = mains(&wf);
    assert_eq!(filter, "rel\\+\"1\"#x");
    assert_eq!(inputs, ["rel+\"1\"#x"; 3]);
}

/// A refusal writes nothing and says why.
fn refused(files: &[(&str, &str)], extra: &[&str]) -> String {
    let dir = repo(files);
    let mut said = String::new();
    for dry in [&["--dry-run"][..], &[]] {
        let before = tree(&dir);
        let out = init(&dir, &[extra, dry].concat());
        assert!(!out.status.success(), "{extra:?}: {}", text(&out));
        assert!(out.stdout.is_empty(), "{}", text(&out));
        assert_eq!(tree(&dir), before, "{extra:?}");
        said = text(&out);
    }
    said
}

#[test]
fn test_workflow_refuses_what_the_queue_could_not_start() {
    let ci: &[(&str, &str)] = &[(CI, READY), ("ci.yml", READY), ("a b.yml", READY)];
    for (extra, why) in [
        (&["--test-workflow", "no.yml"][..], "there is no .github/workflows/no.yml"),
        (&["--test-workflow", "./ci.yml"], "is not in .github/workflows/"),
        (&["--test-workflow", "../ci.yml"], "is not in .github/workflows/"),
        (&["--test-workflow", "a b.yml"], "is not a name the queue takes"),
        (&["--test-workflow", "ci.txt"], "is not a name the queue takes"),
        (&["--test-workflow", "yonk-queue.yml"], "the queue's own workflow"),
        (&["--test-workflow", "ci.yml", "--test-cmd", "true"], "cannot be used with"),
    ] {
        let said = refused(ci, extra);
        assert!(said.contains(why), "{extra:?}: {said}");
    }
}

#[test]
fn test_workflow_prints_the_trigger_to_add_for_each_form_of_on() {
    for (on, add) in [
        ("on: push\n", "Replace `on: push` with:\n\non:\n  push:\n  workflow_dispatch:"),
        ("on: [push, pull_request]\n", "on: [push, pull_request, workflow_dispatch]"),
        ("on:\n  - push\n", "Add under `on:`:\n\n  - workflow_dispatch"),
        ("on: {push: {}}\n", "Add `workflow_dispatch: {}` inside the braces"),
        ("on:\n  push:\n    branches: [main]\n", "Add under `on:`:\n\n  workflow_dispatch:"),
        ("name: x\n", "Add:\n\non:\n  workflow_dispatch:"),
    ] {
        let said = refused(&[(CI, on)], &["--test-workflow", "ci.yml"]);
        assert!(said.contains("has no `workflow_dispatch` trigger"), "{said}");
        assert!(said.contains(add), "{on:?}: {said}");
    }
}

#[test]
fn test_workflow_takes_each_form_of_on() {
    for on in [
        "on: workflow_dispatch\n",
        "on: [push, workflow_dispatch]\n",
        "on:\n  - workflow_dispatch\n",
        "on: {workflow_dispatch: {}}\n",
        "\"on\":\n  workflow_dispatch:\n",
    ] {
        let dir = repo(&[(CI, on)]);
        let out = init(&dir, &["--test-workflow", "ci.yml"]);
        assert!(out.status.success(), "{on:?}: {}", text(&out));
    }
}

#[test]
fn test_workflow_warns_about_skipped_jobs_and_an_open_push() {
    let ci = "on: [push, pull_request, workflow_dispatch]\njobs:\n  lint:\n    if: github.event_name == 'pull_request'\n  test:\n    runs-on: ubuntu-latest\n";
    let dir = repo(&[(CI, ci)]);
    let said = text(&init(&dir, &["--test-workflow", "ci.yml"]));
    assert!(said.contains("warning: job `lint`"), "{said}");
    assert!(!said.contains("job `test`"), "{said}");
    assert!(said.contains("isn't limited to branches"), "{said}");

    let dir = repo(&[(CI, READY)]);
    let out = init(&dir, &["--test-workflow", "ci.yml"]);
    assert!(!text(&out).contains("warning:"), "{}", text(&out));
}

const APP: &[&str] = &["--test-workflow", "ci.yml", "--app-client-id", "Iv23liAbC.1"];

#[test]
fn app_client_id_lands_as_the_app_with_no_stored_key() {
    let dir = repo(&[(CI, READY)]);
    let wf = workflow(&dir, APP);
    let run = steps(&wf, "run");
    let used: Vec<&str> = run.iter().map(|s| s.at(&["uses"]).str()).collect();
    let [token, "actions/checkout@v4", ACTION] = used[..] else {
        panic!("{used:?}");
    };
    // Pinned to a commit, not to a tag that can move.
    let commit = token.strip_prefix("actions/create-github-app-token@").expect(token);
    assert!(commit.len() == 40 && commit.bytes().all(|b| b.is_ascii_hexdigit()), "{token}");
    assert!(run.iter().all(|s| s.get("run").is_none()), "{run:?}");

    // The client ID and one permission, nothing else.
    let scalar = |s: &str| Yaml::Scalar(s.into());
    assert_eq!(
        run[0].at(&["with"]),
        &Yaml::Map(vec![
            ("client-id".into(), scalar("Iv23liAbC.1")),
            ("permission-contents".into(), scalar("write")),
        ])
    );
    let id = run[0].at(&["id"]).str();
    let want = format!("${{{{ steps.{id}.outputs.token }}}}");
    assert_eq!(run[1].at(&["with", "token"]).str(), want);

    // The right to ask for the token is the `run` job's alone.
    let written = read(&dir, WORKFLOW);
    assert_eq!(written.matches("id-token").count(), 1, "{written}");
    assert_eq!(wf.at(&["jobs", "run", "permissions", "id-token"]).str(), "write");
    for (key, want) in [("contents", "read"), ("pull-requests", "write"), ("actions", "write")] {
        assert_eq!(wf.at(&["jobs", "run", "permissions", key]).str(), want, "{key}");
    }
    for word in ["secret", "private-key"] {
        assert!(!written.to_lowercase().contains(word), "{word}: {written}");
    }
}

/// The queue ends before the App's token does, and the workflow has what it
/// takes to start itself again. The guide says the same.
#[test]
fn app_client_id_stops_the_queue_in_time() {
    let dir = repo(&[(CI, READY)]);
    let wf = workflow(&dir, APP);
    let run = steps(&wf, "run");
    let with = run.last().unwrap().at(&["with"]);
    assert_eq!(with.at(&["stop-after"]).str(), "3000");
    assert!(wf.at(&["on"]).get("workflow_dispatch").is_some());
    assert_eq!(wf.at(&["jobs", "run", "permissions", "actions"]).str(), "write");

    let root = test_support::manifest_dir().join("../..");
    assert!(read(&root, "docs/guides/merge-queue.md").contains("`stop-after: 3000`"));
    assert!(read(&root, "action/queue/action.yml").contains("\n  stop-after:\n"));

    let plain = repo(&[(CI, READY)]);
    workflow(&plain, &["--test-workflow", "ci.yml"]);
    assert!(!read(&plain, WORKFLOW).contains("stop-after"));
}

/// Without the lines for the App, the file is the one that is written without
/// the flag, which has nothing of the App in it.
#[test]
fn app_client_id_only_adds_to_the_workflow() {
    let dir = repo(&[(CI, READY)]);
    let plain = init(&dir, &["--test-workflow", "ci.yml", "--dry-run"]).stdout;
    let plain = String::from_utf8(plain).unwrap();
    let app = String::from_utf8(init(&dir, &[APP, &["--dry-run"]].concat()).stdout).unwrap();
    for word in ["id-token", "app-token", "client-id"] {
        assert!(!plain.contains(word), "{word}: {plain}");
        assert!(app.contains(word), "{word}: {app}");
    }
    let mut left = app.lines();
    for line in plain.lines() {
        assert!(left.any(|l| l == line), "{line:?} is gone or moved:\n{app}");
    }
    assert!(init(&dir, APP).status.success());
    assert_eq!(read(&dir, WORKFLOW), app);
}

#[test]
fn app_client_id_is_refused_where_pull_request_code_could_get_the_token() {
    let files: &[(&str, &str)] = &[(CI, READY), ("package.json", JEST)];
    for (extra, why) in [
        (&["--app-client-id", "Iv23li"][..], "--app-client-id needs --test-workflow"),
        (&["--app-client-id", "Iv23li", "--test-cmd", "true"], "--app-client-id needs --test-workflow"),
        (&["--test-workflow", "ci.yml", "--app-client-id", "123456"], "numeric App ID"),
        (&["--test-workflow", "ci.yml", "--app-client-id", ""], "is not a Client ID"),
        (&["--test-workflow", "ci.yml", "--app-client-id", "${{ x }}"], "is not a Client ID"),
        (&["--test-workflow", "ci.yml", "--app-client-id", "Iv1\n  x: y"], "is not a Client ID"),
    ] {
        let said = refused(files, extra);
        assert!(said.contains(why), "{extra:?}: {said}");
    }
}

#[test]
fn app_client_id_says_what_to_do_in_github() {
    let dir = repo(&[(CI, READY)]);
    let out = init(&dir, APP);
    let said = String::from_utf8(out.stderr).unwrap();
    for want in [
        "Contents: Read and write",
        "Workflows: Read and write",
        "Install the App on this repository",
        "Workload federation",
        WORKFLOW,
        "default branch",
        "pull_request_target, push and workflow_dispatch",
        "bypass actor",
        "one hour",
        "from a fork",
    ] {
        assert!(said.contains(want), "no {want:?} in {said}");
    }
    assert!(!said.contains("as a secret"), "{said}");
    let plain = init(&dir, &["--test-workflow", "ci.yml", "--dry-run"]);
    assert!(!text(&plain).contains("Workload federation"));
}

#[test]
fn without_the_flag_a_pull_request_workflow_gets_one_line_about_it() {
    let dir = repo(&[(CI, READY)]);
    let out = init(&dir, &["--test-cmd", "true", "--dry-run"]);
    let stderr = String::from_utf8_lossy(&out.stderr);
    let lines: Vec<&str> = stderr
        .lines()
        .filter(|l| l.contains("--test-workflow"))
        .collect();
    assert!(
        matches!(lines[..], [line] if line.ends_with("--test-workflow ci.yml")),
        "{stderr}"
    );
    // The workflow itself is the same as without that file.
    let bare = repo(&[]);
    git(&bare, &["symbolic-ref", "HEAD", "refs/heads/main"]);
    let other = init(&bare, &["--test-cmd", "true", "--dry-run"]);
    assert_eq!(out.stdout, other.stdout);
    let stderr = String::from_utf8_lossy(&other.stderr);
    assert!(!stderr.contains("--test-workflow"), "{stderr}");
}
