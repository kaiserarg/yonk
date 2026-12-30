//! `yonk ci init --workflow` on temp git repos (bead yonk-mub.6): the YAML it
//! writes, and what it refuses to write. No network.
//!
//! The YAML reader is a copy of the one in `bench_refresh_workflow.rs`.

#[path = "../src/test_support.rs"]
mod test_support;

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use test_support::TempDir;

const WORKFLOW: &str = ".github/workflows/yonk-ci.yml";
const CONFIG: &str = ".yonk/ci.toml";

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

/// An inline scalar: drops a trailing ` # comment` (unquoted only) and quotes.
fn unquote(raw: &str) -> String {
    let raw = raw.trim();
    for q in ['"', '\''] {
        if raw.len() >= 2 && raw.starts_with(q) && raw.ends_with(q) {
            return raw[1..raw.len() - 1].to_string();
        }
    }
    raw.find(" #")
        .map_or(raw, |i| raw[..i].trim_end())
        .to_string()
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
            } else if !rest.contains(": ") && !rest.ends_with(':') {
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
                Yaml::Scalar(unquote(&rest))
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
    let dir = TempDir::new("ci-init");
    git(&dir, &["init", "-q", "-b", "main"]);
    for (rel, text) in files {
        write(&dir, rel, text);
    }
    dir
}

fn init(dir: &Path, extra: &[&str]) -> Output {
    command(env!("CARGO_BIN_EXE_yonk"), dir)
        .args(["ci", "init", "--workflow"])
        .args(extra)
        .output()
        .unwrap()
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

fn steps(wf: &Yaml) -> &[Yaml] {
    wf.at(&["jobs", "yonk-ci", "steps"]).seq()
}

/// A step in one line: its action and inputs, or its directory and script.
fn describe(step: &Yaml) -> String {
    if let Some(action) = step.get("uses") {
        let mut s = action.str().to_string();
        if let Some(Yaml::Map(with)) = step.get("with") {
            for (k, v) in with {
                s.push_str(&format!(" {k}={}", v.str()));
            }
        }
        return s;
    }
    let dir = step
        .get("working-directory")
        .map_or(String::new(), |d| format!("[{}] ", d.str()));
    format!("{dir}{}", step.at(&["run"]).str())
}

const VITEST: &str = r#"{"name":"x","devDependencies":{"vitest":"1"}}"#;
const JEST: &str = r#"{"name":"x","devDependencies":{"jest":"29"}}"#;
const JS_TEST: &str = "test('a', () => {});\n";
const PY_TEST: &str = "def test_a():\n    assert True\n";
const GO_TEST: &str = "package a\n\nimport \"testing\"\n\nfunc TestA(t *testing.T) {}\n";
const NODE: &str = "actions/setup-node@v4 node-version=22";
const PYTHON: &str = "actions/setup-python@v5 python-version=3.x";

/// Name, repo files, expected toolchain steps.
type Case = (
    &'static str,
    &'static [(&'static str, &'static str)],
    &'static [&'static str],
);

const CASES: &[Case] = &[
    (
        "npm",
        &[
            ("package.json", JEST),
            ("package-lock.json", "{}"),
            ("a.test.js", JS_TEST),
        ],
        &[NODE, "npm ci"],
    ),
    (
        "npm without a lockfile",
        &[("web/package.json", JEST), ("web/a.test.js", JS_TEST)],
        &[NODE, "[web] npm install --no-package-lock"],
    ),
    (
        "pnpm workspace: one install, at its root",
        &[
            ("package.json", "{}"),
            ("pnpm-lock.yaml", ""),
            ("packages/a/package.json", VITEST),
            ("packages/a/a.test.ts", JS_TEST),
            ("packages/b/package.json", VITEST),
            ("packages/b/b.test.ts", JS_TEST),
        ],
        &[NODE, "corepack enable && pnpm install --frozen-lockfile"],
    ),
    (
        "pytest package",
        &[
            ("pyproject.toml", "[project]\nname = \"x\"\n"),
            ("requirements.txt", ""),
            ("tests/test_a.py", PY_TEST),
        ],
        &[PYTHON, "pip install pytest -r requirements.txt -e ."],
    ),
    (
        "pytest with tool settings only",
        &[
            ("pyproject.toml", "[tool.black]\n"),
            ("tests/test_a.py", PY_TEST),
        ],
        &[PYTHON, "pip install pytest"],
    ),
    (
        "go",
        &[
            ("svc/go.mod", "module x\n\ngo 1.22\n"),
            ("svc/a_test.go", GO_TEST),
        ],
        &["actions/setup-go@v5 go-version-file=svc/go.mod"],
    ),
    ("no tests", &[("README.md", "hi\n")], &[]),
];

#[test]
fn ci_init_writes_valid_workflow() {
    for (name, files, toolchain) in CASES {
        let dir = repo(files);
        let out = init(&dir, &[]);
        assert!(out.status.success(), "{name}: {}", text(&out));
        let yaml = read(&dir, WORKFLOW);
        let wf = parse(&yaml).unwrap_or_else(|e| panic!("{name}: {e}\n{yaml}"));

        assert_eq!(wf.at(&["on"]).str(), "pull_request", "{name}");
        assert_eq!(
            wf.at(&["permissions"]),
            &Yaml::Map(vec![("contents".into(), Yaml::Scalar("read".into()))]),
            "{name}"
        );
        let job = wf.at(&["jobs", "yonk-ci"]);
        assert_eq!(job.at(&["runs-on"]).str(), "ubuntu-latest");
        assert!(job.get("permissions").is_none());

        // Checkout, prepare, toolchains, setup-yonk, run: in that order.
        let steps = steps(&wf);
        let shown: Vec<String> = steps.iter().map(describe).collect();
        let n = shown.len();
        assert_eq!(
            shown[0],
            "actions/checkout@v4 fetch-depth=0 ref=${{ github.event.pull_request.head.sha }}",
            "{name}"
        );
        assert!(shown[1].starts_with("git fetch "), "{name}: {shown:?}");
        assert_eq!(shown[2..n - 2], **toolchain, "{name}");
        assert_eq!(shown[n - 2], "kaiserarg/yonk/setup-action@main", "{name}");
        assert_eq!(shown[n - 1], "yonk ci run --branch=\"$HEAD_REF\"", "{name}");

        // PR fields reach a script only through env, and nothing hides a failure.
        assert_eq!(
            steps[1].at(&["env", "BASE_REF"]).str(),
            "${{ github.base_ref }}"
        );
        assert_eq!(steps[1].at(&["env", "YONK_MAIN"]).str(), "main");
        assert_eq!(
            steps[n - 1].at(&["env", "HEAD_REF"]).str(),
            "${{ github.head_ref }}"
        );
        for run in steps.iter().filter_map(|s| s.get("run")) {
            assert!(!run.str().contains("${{"), "{name}: {run:?}");
        }
        assert!(!yaml.contains("continue-on-error") && !yaml.contains("|| true"));

        // `yonk ci run` needs the pipeline.
        assert!(read(&dir, CONFIG).contains("kind = \"verify\""), "{name}");
        assert_eq!(
            text(&out).contains("no tests found"),
            toolchain.is_empty(),
            "{name}: {}",
            text(&out)
        );
    }
}

#[test]
fn ci_init_refuses_overwrite() {
    let dir = repo(&[(WORKFLOW, "name: mine\n")]);
    let out = init(&dir, &[]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
    assert!(text(&out).contains("--force"), "{}", text(&out));
    assert_eq!(read(&dir, WORKFLOW), "name: mine\n");
    assert!(!dir.join(CONFIG).exists(), "nothing is written");

    // --force replaces the workflow, never the pipeline.
    let config = "main = \"trunk\"\nremote = \"up\"\n[[step]]\nkind = \"queue\"\n";
    write(&dir, CONFIG, config);
    let out = init(&dir, &["--force"]);
    assert!(out.status.success(), "{}", text(&out));
    let wf = parse(&read(&dir, WORKFLOW)).unwrap();
    assert_eq!(steps(&wf)[1].at(&["env", "YONK_MAIN"]).str(), "trunk");
    assert_eq!(read(&dir, CONFIG), config);
    let said = text(&out);
    assert!(
        said.contains("queue step") && said.contains("\"up\""),
        "{said}"
    );

    // An invalid pipeline is an error, and the workflow stays.
    let before = read(&dir, WORKFLOW);
    write(&dir, CONFIG, "nonsense\n");
    let out = init(&dir, &["--force"]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
    assert_eq!(read(&dir, WORKFLOW), before);
}

#[cfg(unix)]
#[test]
fn ci_init_never_writes_through_a_symlink() {
    let dir = repo(&[("elsewhere.yml", "name: other\n")]);
    fs::create_dir_all(dir.join(".github/workflows")).unwrap();
    std::os::unix::fs::symlink("../../elsewhere.yml", dir.join(WORKFLOW)).unwrap();
    for extra in [&[][..], &["--force"]] {
        let out = init(&dir, extra);
        assert_eq!(out.status.code(), Some(2), "{}", text(&out));
        assert_eq!(read(&dir, "elsewhere.yml"), "name: other\n");
        assert!(!dir.join(CONFIG).exists());
    }
}

#[test]
fn ci_init_dry_run_prints_and_writes_nothing() {
    let dir = repo(&[("tests/test_a.py", PY_TEST)]);
    let before = tree(&dir);
    let out = init(&dir, &["--dry-run"]);
    assert!(out.status.success(), "{}", text(&out));
    let printed = String::from_utf8(out.stdout).unwrap();
    parse(&printed).unwrap_or_else(|e| panic!("{e}\n{printed}"));
    assert_eq!(tree(&dir), before);

    // It prints what the real run writes, also when the file exists.
    assert!(init(&dir, &[]).status.success());
    assert_eq!(read(&dir, WORKFLOW), printed);
    write(&dir, WORKFLOW, "name: mine\n");
    let again = init(&dir, &["--dry-run"]);
    assert!(again.status.success(), "{}", text(&again));
    assert_eq!(String::from_utf8(again.stdout).unwrap(), printed);
    assert_eq!(read(&dir, WORKFLOW), "name: mine\n");
}

// Windows allows no `:` in a file name.
#[cfg(unix)]
#[test]
fn ci_init_quotes_hostile_names() {
    let pkg = "web #1: run";
    let dir = repo(&[]);
    write(&dir, &format!("{pkg}/package.json"), JEST);
    write(&dir, &format!("{pkg}/a.test.js"), JS_TEST);
    let out = init(&dir, &[]);
    assert!(out.status.success(), "{}", text(&out));
    let wf = parse(&read(&dir, WORKFLOW)).unwrap();
    let install = steps(&wf)
        .iter()
        .find(|s| s.get("working-directory").is_some())
        .expect("an install step");
    assert_eq!(install.at(&["working-directory"]).str(), pkg);
    assert_eq!(install.at(&["run"]).str(), "npm install --no-package-lock");

    let dir = repo(&[]);
    write(&dir, "${{ github.token }}/package.json", JEST);
    write(&dir, "${{ github.token }}/a.test.js", JS_TEST);
    let before = tree(&dir);
    let out = init(&dir, &[]);
    assert_eq!(out.status.code(), Some(2), "{}", text(&out));
    assert!(text(&out).contains("${{"), "{}", text(&out));
    assert_eq!(tree(&dir), before);
}

/// The prepare script, on a checkout like the one actions/checkout leaves:
/// detached at the PR's head, without a local main.
#[cfg(unix)]
#[test]
fn ci_init_prepare_step_makes_main_resolvable() {
    let dir = TempDir::new("ci-init-prepare");
    let at = |name: &str| dir.join(name);
    git(&dir, &["init", "-q", "--bare", "-b", "main", "origin.git"]);
    git(&dir, &["clone", "-q", "origin.git", "dev"]);
    let dev = at("dev");
    git(&dev, &["checkout", "-q", "-B", "main"]);
    write(&dev, "README.md", "hi\n");
    assert!(init(&dev, &[]).status.success());
    git(&dev, &["add", "-A"]);
    git(&dev, &["commit", "-q", "-m", "init"]);
    git(&dev, &["push", "-q", "origin", "main"]);
    git(&dev, &["checkout", "-q", "-b", "feature"]);
    write(&dev, "README.md", "hello\n");
    git(&dev, &["commit", "-q", "-a", "-m", "feature"]);
    git(&dev, &["push", "-q", "origin", "feature"]);

    git(&dir, &["clone", "-q", "origin.git", "ci"]);
    let ci = at("ci");
    git(&ci, &["checkout", "-q", "--detach", "origin/feature"]);
    git(&ci, &["branch", "-q", "-D", "main"]);

    let wf = parse(&read(&dev, WORKFLOW)).unwrap();
    let prepare = &steps(&wf)[1];
    let out = command("bash", &ci)
        .args(["-e", "-c", prepare.at(&["run"]).str()])
        .env("BASE_REF", "main")
        .env("YONK_MAIN", prepare.at(&["env", "YONK_MAIN"]).str())
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", text(&out));
    assert_eq!(
        git(&ci, &["rev-parse", "refs/heads/main"]),
        git(&at("origin.git"), &["rev-parse", "refs/heads/main"])
    );

    // Installed dependencies leave the checkout clean, and the pipeline runs.
    write(&ci, "node_modules/x/index.js", "");
    write(&ci, "x.egg-info/PKG-INFO", "");
    assert_eq!(git(&ci, &["status", "--porcelain"]), "");
    let run = command(env!("CARGO_BIN_EXE_yonk"), &ci)
        .args(["ci", "run", "--branch=feature"])
        .output()
        .unwrap();
    assert!(run.status.success(), "{}", text(&run));
}
