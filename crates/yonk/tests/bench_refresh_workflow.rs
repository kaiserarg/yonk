//! yonk-xpq.19: `.github/workflows/bench-refresh.yml` re-runs the public
//! benchmark once a month (and on demand), uploads `bench/results.json` as an
//! artifact and opens a PR that adds a dated section to `docs/BENCHMARK.md`.
//!
//! The workflow is parsed with a small YAML reader (block mappings, block
//! sequences, scalars and `|` block scalars: the subset GitHub workflows in
//! this repository use), then checked for the monthly schedule, the manual
//! trigger, the least-privilege permissions and the fork guard.

#[path = "../src/test_support.rs"]
mod test_support;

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
    fn keys(&self) -> Vec<&str> {
        match self {
            Yaml::Map(entries) => entries.iter().map(|(k, _)| k.as_str()).collect(),
            other => panic!("expected a mapping, got {other:?}"),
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

fn workflow_text() -> String {
    let path = test_support::manifest_dir().join("../../.github/workflows/bench-refresh.yml");
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

fn workflow() -> Yaml {
    parse(&workflow_text()).unwrap_or_else(|e| panic!("bench-refresh.yml: {e}"))
}

fn s(v: &str) -> Yaml {
    Yaml::Scalar(v.into())
}

#[test]
fn yaml_reader_handles_the_workflow_subset() {
    let src = "a: 1 # note\nb:\n  - x\n  - name: y\n    run: |\n      one\n\n      two\n  -\n    k: \"q # not a comment\"\nc:\n- z\nd:\n";
    let want = Yaml::Map(vec![
        ("a".into(), s("1")),
        (
            "b".into(),
            Yaml::Seq(vec![
                s("x"),
                Yaml::Map(vec![
                    ("name".into(), s("y")),
                    ("run".into(), s("one\n\ntwo")),
                ]),
                Yaml::Map(vec![("k".into(), s("q # not a comment"))]),
            ]),
        ),
        ("c".into(), Yaml::Seq(vec![s("z")])),
        ("d".into(), s("")),
    ]);
    assert_eq!(parse(src), Ok(want));
    for bad in [
        "a: 1\n  b: 2\n",
        "a: 1\na: 2\n",
        "a:\n\tb: 1\n",
        "just text\n",
    ] {
        assert!(parse(bad).is_err(), "{bad:?} should not parse");
    }
}

#[test]
fn bench_refresh_workflow_is_valid() {
    let wf = workflow();
    assert_eq!(wf.at(&["name"]).str(), "bench refresh");

    // Triggers: a monthly schedule and the manual trigger, nothing else (no
    // push or pull_request: a run clones 20 repos and opens a PR).
    let on = wf.at(&["on"]);
    assert_eq!(on.keys(), ["schedule", "workflow_dispatch"]);
    let schedule = on.at(&["schedule"]).seq();
    assert_eq!(schedule.len(), 1, "one schedule entry");
    let cron = schedule[0].at(&["cron"]).str();
    let fields: Vec<&str> = cron.split_whitespace().collect();
    assert_eq!(fields.len(), 5, "cron `{cron}` has 5 fields");
    let minute: u32 = fields[0].parse().expect("fixed minute");
    let hour: u32 = fields[1].parse().expect("fixed hour");
    let day: u32 = fields[2].parse().expect("fixed day of month");
    assert!(minute < 60 && hour < 24, "cron `{cron}`");
    assert!(
        (1..=28).contains(&day),
        "cron `{cron}`: day of month must exist in every month"
    );
    assert_eq!(&fields[3..], ["*", "*"], "cron `{cron}` runs monthly");

    // Manual runs can pick a subset and a merge window.
    let inputs = on.at(&["workflow_dispatch", "inputs"]);
    assert_eq!(inputs.keys(), ["only", "limit"]);
    assert_eq!(inputs.at(&["only", "required"]).str(), "false");
    assert_eq!(inputs.at(&["limit", "default"]).str(), "100");

    // Least privilege: exactly contents and pull-requests write, set once
    // for the workflow, and no job widens it.
    let perms = wf.at(&["permissions"]);
    assert_eq!(
        perms,
        &Yaml::Map(vec![
            ("contents".into(), s("write")),
            ("pull-requests".into(), s("write")),
        ])
    );
    let jobs = wf.at(&["jobs"]);
    assert_eq!(jobs.keys(), ["refresh"]);
    let job = jobs.at(&["refresh"]);
    assert!(job.get("permissions").is_none(), "no job-level permissions");
    assert!(!workflow_text().contains("write-all"));

    // Never runs on forks.
    assert_eq!(
        job.at(&["if"]).str(),
        "github.repository == 'kaiserarg/yonk'"
    );
    assert_eq!(job.at(&["runs-on"]).str(), "ubuntu-latest");
    let timeout: u32 = job.at(&["timeout-minutes"]).str().parse().unwrap();
    assert!((60..=360).contains(&timeout), "timeout {timeout}");
}

#[test]
fn bench_refresh_runs_the_bench_uploads_results_and_opens_a_pr() {
    let wf = workflow();
    let steps = wf.at(&["jobs", "refresh", "steps"]).seq();
    let pos = |pred: &dyn Fn(&Yaml) -> bool, what: &str| {
        steps
            .iter()
            .position(pred)
            .unwrap_or_else(|| panic!("no step that {what}"))
    };
    let runs = |needle: &'static str| {
        move |st: &Yaml| st.get("run").is_some_and(|r| r.str().contains(needle))
    };
    let uses = |action: &'static str| {
        move |st: &Yaml| st.get("uses").is_some_and(|u| u.str().starts_with(action))
    };

    let build = pos(
        &runs("cargo build --release --locked -p yonk"),
        "builds yonk",
    );
    let bench = pos(&runs("bash bench/run.sh"), "runs bench/run.sh");
    let upload = pos(&uses("actions/upload-artifact@"), "uploads the results");
    let docs = pos(&runs(">>docs/BENCHMARK.md"), "appends to BENCHMARK.md");
    let pr = pos(&runs("gh pr create"), "opens the PR");
    assert!(build < bench && bench < upload && upload < docs && docs < pr);

    let run = steps[bench].at(&["run"]).str();
    for flag in ["--prune", "--yonk target/release/yonk", "--only \"$ONLY\""] {
        assert!(run.contains(flag), "bench step lacks `{flag}`:\n{run}");
    }
    let paths = steps[upload].at(&["with", "path"]).str();
    assert!(paths.lines().any(|l| l == "bench/results.json"), "{paths}");
    assert_eq!(
        steps[upload].at(&["with", "if-no-files-found"]).str(),
        "error"
    );

    // The new section is dated.
    let docs_run = steps[docs].at(&["run"]).str();
    assert!(docs_run.contains("date -u +%F"), "{docs_run}");
    assert!(docs_run.contains("echo \"## $day: "), "{docs_run}");

    // The PR goes to main from a fresh branch; nothing pushes to main.
    let pr_run = steps[pr].at(&["run"]).str();
    assert!(pr_run.contains("--base main"), "{pr_run}");
    assert!(pr_run.contains("git switch -c \"$branch\""), "{pr_run}");
    assert!(!pr_run.contains("push origin main") && !pr_run.contains("HEAD:main"));
    assert!(pr_run.contains("if [ -z \"$ONLY\" ]; then git add bench/results.json"));

    // Workflow inputs reach shell scripts only through env, never inline
    // (`${{ inputs.only }}` inside `run:` would be a script injection).
    for st in steps {
        if let Some(r) = st.get("run") {
            assert!(
                !r.str().contains("${{ inputs."),
                "inline input in:\n{}",
                r.str()
            );
        }
    }
}

// Recognize literal flags in the workflow's Bash arrays and direct commands.
fn code_tokens(run: &str) -> Vec<&str> {
    run.lines()
        .filter(|line| !line.trim_start().starts_with('#'))
        .flat_map(|line| line.split(['(', ')', '"', '\'']))
        .flat_map(str::split_whitespace)
        .collect()
}

fn corpus_guard(run: &str) -> Result<(), String> {
    let tokens = code_tokens(run);
    if tokens.contains(&"--corpus")
        && (!tokens.contains(&"--prune")
            || !tokens
                .windows(2)
                .any(|pair| pair == ["--filter", "blob:none"]))
    {
        return Err("--corpus requires --prune --filter blob:none".into());
    }
    Ok(())
}

#[test]
fn corpus_guard_accepts_and_rejects() {
    for (run, valid) in [
        (
            "bash bench/run.sh --corpus --prune --filter blob:none",
            true,
        ),
        ("args+=(--corpus --prune --filter blob:none)", true),
        ("  # --corpus\nbash bench/run.sh", true),
        ("--corpus-foo --config corpus.toml", true),
        ("--corpus", false),
        ("--corpus --prune", false),
        ("--corpus --filter blob:none", false),
        ("--corpus --prune --filter=blob:none", false),
        ("--corpus --prune --filter tree:0", false),
        ("# --prune --filter blob:none\nargs+=('--corpus')", false),
    ] {
        assert_eq!(corpus_guard(run).is_ok(), valid, "{run}");
    }
}

#[test]
fn bench_refresh_corpus_runs_prune_and_filter_blobless() {
    let wf = workflow();
    for step in wf.at(&["jobs", "refresh", "steps"]).seq() {
        let Some(run) = step.get("run") else { continue };
        let run = run.str();
        corpus_guard(run)
            .unwrap_or_else(|err| panic!("{}: {err}", step.get("name").map_or(run, Yaml::str)));
        if run.contains("bash bench/run.sh") {
            assert!(
                run.lines().any(|line| line.trim_start().starts_with('#')
                    && line.contains("--corpus")
                    && line.contains("--prune --filter blob:none")),
                "keep the corpus guidance beside the bench arguments"
            );
            assert!(
                !code_tokens(run).contains(&"--corpus"),
                "refresh uses the pinned repos"
            );
        }
    }
}
