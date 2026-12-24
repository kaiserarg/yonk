//! `yonk queue` as a swarm uses it: 30 pull requests in TypeScript, Python and
//! Go, generated from a fixed seed, enqueued by several processes at once and
//! landed by one `yonk queue run` on a real bare remote. Some pairs merge
//! cleanly and break each other, some overlap, some conflict, one PR is broken
//! alone and one has a flaky test. Then main is checked out at every commit
//! and its whole test suite is run. Needs `git`, `python3` and `sh`.
//!
//! The queue tests with `run.py --quick`, which skips `slow_*` files, and one
//! of the breaking pairs breaks in such a file. Only `--strict-check` can keep
//! that pair apart, and the last test shows that main breaks without it.
//!
//! See the summary with
//! `cargo test -p yonk --test suite queue_many_agents:: -- --nocapture`.
#![cfg(unix)]

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Barrier, OnceLock};
use std::time::Instant;

use serde_json::Value;

const YONK: &str = env!("CARGO_BIN_EXE_yonk");
const SEED: u64 = 20_260_713;
const PRS: usize = 30;
const AGENTS: usize = 6;

// ---- the generated project and its pull requests ----

/// SplitMix64: the same numbers on every machine.
struct Rng(u64);

impl Rng {
    fn below(&mut self, n: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        ((z ^ (z >> 31)) % n as u64) as usize
    }

    fn shuffle<T>(&mut self, items: &mut [T]) {
        for i in (1..items.len()).rev() {
            items.swap(i, self.below(i + 1));
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Lang {
    Ts,
    Py,
    Go,
}

const LANGS: [Lang; 3] = [Lang::Ts, Lang::Py, Lang::Go];

impl Lang {
    fn ext(self) -> &'static str {
        match self {
            Lang::Ts => "ts",
            Lang::Py => "py",
            Lang::Go => "go",
        }
    }

    /// `ts/lib.ts` for the stem `lib`.
    fn path(self, stem: &str) -> String {
        format!("{0}/{stem}.{0}", self.ext())
    }

    fn header(self) -> &'static str {
        match self {
            Lang::Go => "package shop\n",
            Lang::Ts | Lang::Py => "",
        }
    }

    /// A library function of two parameters. `k` are the numbers that PRs edit.
    fn function(self, name: &str, k: [usize; 2]) -> String {
        let [k0, k1] = k;
        match self {
            Lang::Ts => format!(
                "\nexport function {name}(a: number, b: number): number {{\n  const scaled = a * {k0};\n  const total = scaled + b;\n  const again = total + a;\n  const capped = again % {k1};\n  return capped;\n}}\n"
            ),
            Lang::Py => format!(
                "\n\ndef {name}(a, b):\n    scaled = a * {k0}\n    total = scaled + b\n    again = total + a\n    capped = again % {k1}\n    return capped\n"
            ),
            Lang::Go => format!(
                "\nfunc {name}(a int, b int) int {{\n\tscaled := a * {k0}\n\ttotal := scaled + b\n\tagain := total + a\n\tcapped := again % {k1}\n\treturn capped\n}}\n"
            ),
        }
    }

    /// `function` without its second parameter.
    fn drop_parameter(self, function: &str) -> String {
        let (from, to) = match self {
            Lang::Ts => ("(a: number, b: number)", "(a: number)"),
            Lang::Py => ("(a, b)", "(a)"),
            Lang::Go => ("(a int, b int)", "(a int)"),
        };
        swap(&swap(function, from, to), "scaled + b", "scaled + 1")
    }

    fn import(self, name: &str) -> String {
        match self {
            Lang::Ts => format!("import {{ {name} }} from \"./lib\";\n"),
            Lang::Py => format!("from lib import {name}\n"),
            Lang::Go => String::new(),
        }
    }

    /// A function that calls `callee`; in Python, `run.py` runs it as a test.
    fn caller(self, name: &str, callee: &str) -> String {
        match self {
            Lang::Ts => {
                format!("\nexport function {name}(): number {{\n  return {callee}(1, 2);\n}}\n")
            }
            Lang::Py => format!("\n\ndef check_{name}():\n    return {callee}(1, 2) >= 0\n"),
            Lang::Go => format!("\nfunc {name}() int {{\n\treturn {callee}(1, 2)\n}}\n"),
        }
    }
}

/// Replace `from`, which must be there: a PR that changes nothing tests nothing.
fn swap(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "no {from:?} in:\n{text}");
    text.replace(from, to)
}

/// What the queue must do with a PR.
#[derive(Clone, PartialEq, Eq, Debug)]
enum Expect {
    Land,
    /// Lands, but only after its tests failed once on their own.
    LandFlaky,
    /// Merges cleanly but breaks PR `with`, which is ahead of it, by using
    /// `name`. `blind`: the quick tests can't see it.
    Clash {
        with: u64,
        name: String,
        blind: bool,
    },
    /// Edits another line of the function that PR `with`, ahead of it, edits.
    /// That merges cleanly, but `--strict-check` wants a review of it.
    Review {
        with: u64,
        name: String,
    },
    Conflict,
    FailTests,
}

/// A file of main and what the PR replaces in it, or a new file.
enum Change {
    Edit(String, String, String),
    Append(String, String),
    Create(String, String),
}

struct Pr {
    id: u64,
    title: String,
    changes: Vec<Change>,
    /// Text that main holds if and only if the PR landed.
    marks: Vec<(String, String)>,
    expect: Expect,
}

struct Plan {
    /// The files of main before any PR.
    files: BTreeMap<String, String>,
    prs: Vec<Pr>,
    /// Which PRs each agent enqueues, in order. Related PRs share an agent, so
    /// which one is ahead doesn't depend on how the processes interleave.
    agents: Vec<Vec<u64>>,
    /// Pairs that overlap and merge cleanly: both land, never in one batch.
    overlaps: Vec<(u64, u64)>,
}

const WORDS: [&str; 8] = [
    "price", "stock", "tax", "ship", "refund", "cart", "score", "rank",
];

fn plan(seed: u64) -> Plan {
    let rng = &mut Rng(seed);
    let mut ids: Vec<u64> = (1..=PRS as u64).collect();
    rng.shuffle(&mut ids);
    let mut files = BTreeMap::new();
    for lang in LANGS {
        files.insert(lang.path("lib"), lang.header().to_string());
    }
    files.insert("run.py".into(), RUN_PY.into());

    let mut groups: Vec<Vec<Pr>> = Vec::new();
    // A new function in lib.*, on main, and its caller in a file of its own. In
    // one shared file the import lines of two PRs would overlap: the queue then
    // holds a rename back and lets the new use of the old name, which overlaps
    // nothing, go first. That is fine, but the other PR of the pair is sent
    // back, depending on which agent was faster.
    let on_main = |files: &mut BTreeMap<String, String>, rng: &mut Rng, lang: Lang, n: usize| {
        let name = format!("{}{n}", WORDS[rng.below(WORDS.len())]);
        let k = [2 + rng.below(50), 100 + rng.below(800)];
        let function = lang.function(&name, k);
        *files.get_mut(&lang.path("lib")).unwrap() += &function;
        let caller = lang.caller(&format!("use_{name}"), &name);
        let app = lang.header().to_string() + &lang.import(&name) + &caller;
        files.insert(lang.path(&format!("app{n}")), app);
        (name, k, function)
    };

    let blind = rng.below(6);
    let mut overlaps = Vec::new();
    let mut n = 0;
    for kind in ["rename", "parameter", "overlap", "same function"] {
        for lang in LANGS {
            let (name, k, function) = on_main(&mut files, rng, lang, n);
            let (first, second) = (ids.pop().unwrap(), ids.pop().unwrap());
            let (lib, app) = (lang.path("lib"), lang.path(&format!("app{n}")));
            let edit = |new: String| Change::Edit(lib.clone(), function.clone(), new);
            // The line of `function` with number `i`, changed to `to`.
            let number = |i: usize, to: usize| {
                let op = ["a *", "again %"][i];
                let line = format!("{op} {to}");
                (
                    swap(&function, &format!("{op} {}", k[i]), &line),
                    // No other function has the number `to`.
                    vec![(lib.clone(), line)],
                )
            };
            let pr = |id, title: String, changes, marks, expect| Pr {
                id,
                title: format!("{title} ({})", lang.ext()),
                changes,
                marks,
                expect,
            };
            // The PR that uses `name` in a file of its own.
            let user = |blind: bool| {
                let stem = format!("{}_{second}", if blind { "slow" } else { "feature" });
                let file = lang.path(&stem);
                let text = lang.header().to_string()
                    + &lang.import(&name)
                    + &lang.caller(&format!("report{second}"), &name);
                pr(
                    second,
                    format!("use {name}"),
                    vec![Change::Create(file.clone(), text)],
                    vec![(file, format!("{name}(1, 2)"))],
                    Expect::Clash {
                        with: first,
                        name: name.clone(),
                        blind,
                    },
                )
            };
            let caller = lang.caller(&format!("use_{name}"), &name);
            groups.push(match kind {
                "rename" => {
                    let new = format!("{name}Net");
                    let mut changes = vec![edit(swap(&function, &name, &new))];
                    let call = |n: &str| format!("{n}(1, 2)");
                    changes.push(Change::Edit(
                        app.clone(),
                        caller.clone(),
                        swap(&caller, &call(&name), &call(&new)),
                    ));
                    let import = lang.import(&name);
                    if !import.is_empty() {
                        changes.push(Change::Edit(app, import, lang.import(&new)));
                    }
                    let marks = vec![(lib.clone(), format!("{new}("))];
                    let title = format!("rename {name} to {new}");
                    vec![
                        pr(first, title, changes, marks, Expect::Land),
                        user(groups.len() == blind),
                    ]
                }
                "parameter" => {
                    let new = lang.drop_parameter(&function);
                    let signature = new.trim_start().lines().next().unwrap().to_string();
                    let changes = vec![
                        edit(new),
                        Change::Edit(app, caller.clone(), swap(&caller, "(1, 2)", "(1)")),
                    ];
                    let marks = vec![(lib.clone(), signature)];
                    let title = format!("remove a parameter of {name}");
                    vec![
                        pr(first, title, changes, marks, Expect::Land),
                        user(groups.len() == blind),
                    ]
                }
                // The first edits the head of a file, so it overlaps every
                // other PR to that file; the second edits a function in it.
                "overlap" => {
                    let file = lang.path(&format!("desk{n}"));
                    let k = [2 + rng.below(50), 100 + rng.below(800)];
                    let function = lang.function(&format!("desk{n}"), k);
                    let slash = if lang == Lang::Py { "#" } else { "//" };
                    let head = format!("{slash} Owner: nobody.\n");
                    let text = format!("{head}{}{function}", lang.header());
                    files.insert(file.clone(), text);
                    let owner = format!("Owner: agent {first}.");
                    let new_head = swap(&head, "Owner: nobody.", &owner);
                    let line = format!("again % {}", 1000 + second);
                    let new = swap(&function, &format!("again % {}", k[1]), &line);
                    let edit = |from, to| vec![Change::Edit(file.clone(), from, to)];
                    let title = format!("own desk{n}");
                    let marks = vec![(file.clone(), owner)];
                    let a = pr(first, title, edit(head, new_head), marks, Expect::Land);
                    let title = format!("tune desk{n}");
                    let marks = vec![(file.clone(), line)];
                    let b = pr(second, title, edit(function, new), marks, Expect::Land);
                    overlaps.push((first, second));
                    vec![a, b]
                }
                // Both edit one function: the same line, or in Python another.
                _ => {
                    let one = |id: u64, i: usize, expect| {
                        let (new, marks) = number(i, 1000 + id as usize);
                        pr(id, format!("tune {name}"), vec![edit(new)], marks, expect)
                    };
                    let review = Expect::Review {
                        with: first,
                        name: name.clone(),
                    };
                    let b = if lang == Lang::Py {
                        one(second, 1, review)
                    } else {
                        one(second, 0, Expect::Conflict)
                    };
                    vec![one(first, 0, Expect::Land), b]
                }
            });
            n += 1;
        }
    }

    // On their own: one broken PR, one with a flaky test, and new functions,
    // all added at the end of lib.*, where plain Git would conflict.
    let broken = ids.pop().unwrap();
    let flaky = ids.pop().unwrap();
    for (id, title, stem, body, expect) in [
        (
            broken,
            "add a check that fails",
            "broken",
            "def check_sum():\n    return 1 + 1 == 3\n".to_string(),
            Expect::FailTests,
        ),
        (
            flaky,
            "add a flaky check",
            "flaky",
            FLAKY_PY.to_string(),
            Expect::LandFlaky,
        ),
    ] {
        let file = Lang::Py.path(&format!("{stem}_{id}"));
        let mark = body.lines().last().unwrap().trim().to_string();
        groups.push(vec![Pr {
            id,
            title: format!("{title} (py)"),
            changes: vec![Change::Create(file.clone(), body)],
            marks: vec![(file, mark)],
            expect,
        }]);
    }
    while let Some(id) = ids.pop() {
        let lang = LANGS[id as usize % 3];
        let name = format!("extra{id}");
        let function = lang.function(&name, [2 + rng.below(50), 100 + rng.below(800)]);
        let lib = lang.path("lib");
        groups.push(vec![Pr {
            id,
            title: format!("add {name} ({})", lang.ext()),
            changes: vec![Change::Append(lib.clone(), function)],
            marks: vec![(lib, format!("{name}("))],
            expect: Expect::Land,
        }]);
    }

    // Deal the groups to the agents, and mix each agent's groups.
    rng.shuffle(&mut groups);
    let mut hands: Vec<Vec<Vec<u64>>> = vec![Vec::new(); AGENTS];
    for group in &groups {
        let hand = hands
            .iter_mut()
            .min_by_key(|h| h.iter().map(Vec::len).sum::<usize>());
        hand.unwrap().push(group.iter().map(|p| p.id).collect());
    }
    let mut agents = Vec::new();
    for hand in hands {
        let mut turns: Vec<usize> = Vec::new();
        for (i, group) in hand.iter().enumerate() {
            turns.extend(group.iter().map(|_| i));
        }
        rng.shuffle(&mut turns);
        let mut hand: Vec<_> = hand.into_iter().map(Vec::into_iter).collect();
        agents.push(turns.iter().filter_map(|&i| hand[i].next()).collect());
    }
    let mut prs: Vec<Pr> = groups.into_iter().flatten().collect();
    prs.sort_by_key(|p| p.id);
    assert_eq!(prs.len(), PRS);
    Plan {
        files,
        prs,
        agents,
        overlaps,
    }
}

/// The project's test suite. Python runs for real. For TypeScript and Go, which
/// CI can't build without an install, it checks what a compiler would: every
/// called or imported function exists once and gets the right number of
/// arguments.
const RUN_PY: &str = r#"import importlib, pathlib, re, sys

sys.dont_write_bytecode = True
quick = "--quick" in sys.argv
root = pathlib.Path(__file__).resolve().parent
errors = []


def sources(lang):
    for path in sorted((root / lang).glob("*." + lang)):
        if not (quick and path.name.startswith("slow_")):
            yield path


def count(args):
    return len([a for a in args.split(",") if a.strip()])


sys.path.insert(0, str(root / "py"))
for path in sources("py"):
    try:
        module = importlib.import_module(path.stem)
        for name, check in sorted(vars(module).items()):
            if name.startswith("check_") and not check():
                errors.append(f"{path.name}: {name} failed")
    except Exception as e:
        errors.append(f"{path.name}: {type(e).__name__}: {e}")

for lang, keyword in [("ts", "function"), ("go", "func")]:
    texts = {p: p.read_text() for p in sources(lang)}
    header = re.compile(r"\b%s (\w+)\(([^)]*)\)" % keyword)
    arity = {}
    for path, text in texts.items():
        for name, params in header.findall(text):
            if name in arity:
                errors.append(f"{path.name}: {name} is defined twice")
            arity[name] = count(params)
    for path, text in texts.items():
        for name in re.findall(r"import \{ (\w+) \}", text):
            if name not in arity:
                errors.append(f"{path.name}: no export {name}")
        for name, args in re.findall(r"\b(\w+)\(([^()]*)\)", header.sub("", text)):
            if arity.get(name) != count(args):
                errors.append(f"{path.name}: bad call {name}({args})")

print("\n".join(errors) or "ok")
sys.exit(1 if errors else 0)
"#;

/// Fails the first time the queue tests any one set of PRs that adds this file,
/// and passes from then on. So its PR fails in every batch until it is alone,
/// whatever the order, and there only a retry can land it. (Not the first time
/// for each candidate: commit dates are fixed here, so a half rebuilt after a
/// split can be the same commit as before.)
const FLAKY_PY: &str = r#"import os, pathlib, subprocess


def check_cache():
    base = os.environ.get("YONK_QUEUE_BASE")
    if base is None:
        return True
    here = "py/" + pathlib.Path(__file__).name
    on_main = subprocess.run(
        ["git", "cat-file", "-e", f"{base}:{here}"], stderr=subprocess.DEVNULL
    )
    if on_main.returncode == 0:
        return True
    seen = pathlib.Path(os.environ["FLAKY_DIR"], os.environ["YONK_QUEUE_PRS"].replace(" ", "-"))
    warm = seen.exists()
    seen.touch()
    return warm
"#;

// ---- running it ----

fn hermetic(cmd: &mut Command) -> &mut Command {
    cmd.env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        // The same commits get the same ids in every run.
        .env("GIT_AUTHOR_DATE", "2026-01-01T00:00:00Z")
        .env("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("YONK_QUEUE_BASE")
}

fn ok(out: Output) -> String {
    assert!(
        out.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8(out.stdout).unwrap()
}

fn git(dir: &Path, args: &[&str]) -> String {
    ok(hermetic(Command::new("git").arg("-C").arg(dir).args(args))
        .output()
        .expect("git runs"))
}

fn queue(dir: &Path, args: &[&str]) -> Output {
    hermetic(Command::new(YONK).args(["queue", "--remote", "origin", "-C"]))
        .arg(dir)
        .args(args)
        .env("HOME", dir) // keep `yonk merge` stats out of the real home
        .output()
        .expect("yonk runs")
}

fn write(dir: &Path, path: &str, text: &str) {
    let path = dir.join(path);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn clone(root: &Path, name: &str) -> PathBuf {
    git(root, &["clone", "-q", "remote.git", name]);
    root.join(name)
}

/// The bare remote with main, and the head of each PR at `refs/pull/N/head`.
fn publish(root: &Path, plan: &Plan) -> BTreeMap<u64, String> {
    git(root, &["init", "-q", "--bare", "-b", "main", "remote.git"]);
    let dir = root.join("author");
    git(root, &["init", "-q", "-b", "main", "author"]);
    for (path, text) in &plan.files {
        write(&dir, path, text);
    }
    git(&dir, &["add", "-A"]);
    git(&dir, &["commit", "-q", "-m", "the shop"]);
    let mut push = vec!["push", "-q", "../remote.git", "main"];
    let mut heads = BTreeMap::new();
    let mut specs = Vec::new();
    for pr in &plan.prs {
        git(&dir, &["checkout", "-q", "--detach", "main"]);
        for change in &pr.changes {
            let read = |path: &str| std::fs::read_to_string(dir.join(path)).unwrap();
            match change {
                Change::Edit(path, from, to) => write(&dir, path, &swap(&read(path), from, to)),
                Change::Append(path, text) => write(&dir, path, &(read(path) + text)),
                Change::Create(path, text) => write(&dir, path, text),
            }
        }
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", &pr.title]);
        let head = git(&dir, &["rev-parse", "HEAD"]).trim().to_string();
        specs.push(format!("{head}:refs/pull/{}/head", pr.id));
        heads.insert(pr.id, head);
    }
    push.extend(specs.iter().map(String::as_str));
    git(&dir, &push);
    heads
}

/// Every agent enqueues its PRs from a clone of its own, all at once. An
/// enqueue that lost too many races says so and is run again. Returns how many
/// were.
fn enqueue_at_once(root: &Path, plan: &Plan, heads: &BTreeMap<u64, String>) -> usize {
    let again = AtomicUsize::new(0);
    let start = Barrier::new(plan.agents.len());
    std::thread::scope(|scope| {
        for (i, prs) in plan.agents.iter().enumerate() {
            let (again, start) = (&again, &start);
            scope.spawn(move || {
                let dir = agent_clone(root, i);
                start.wait();
                for pr in prs {
                    let args = ["enqueue", "--pr", &pr.to_string(), "--head", &heads[pr]];
                    for attempt in 0.. {
                        let out = queue(&dir, &args);
                        if out.status.success() {
                            break;
                        }
                        let why = String::from_utf8_lossy(&out.stderr).into_owned();
                        assert!(why.contains("queue changed"), "enqueue #{pr}: {why}");
                        assert!(attempt < 50, "#{pr} never got into the queue: {why}");
                        again.fetch_add(1, Ordering::Relaxed);
                    }
                }
            });
        }
    });
    again.into_inner()
}

fn agent_clone(root: &Path, i: usize) -> PathBuf {
    let dir = clone(root, &format!("agent{i}"));
    git(&dir, &["fetch", "-q", "origin", "refs/pull/*:refs/pull/*"]);
    dir
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Fate {
    Landed { flaky: bool },
    SentBack(String),
}

struct Report {
    /// The PRs in the order they got into the queue.
    arrival: Vec<u64>,
    fates: BTreeMap<u64, Fate>,
    /// What `yonk queue run` printed, with the ids of the landed commits.
    output: String,
    /// The PRs of every test run, in order.
    tested: Vec<String>,
    /// Each commit of main on which the whole suite fails, and its output.
    broken: Vec<(String, String)>,
    summary: String,
}

/// Generate the PRs, queue them (all agents at once, or one by one in the
/// order of `replay`), run the queue, and test main at every commit.
fn swarm(name: &str, strict: bool, replay: Option<&[u64]>) -> Report {
    let started = Instant::now();
    let root = std::env::temp_dir().join(format!("yonk-queue-many-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("flaky")).unwrap();
    let root = root.canonicalize().unwrap();
    let plan = plan(SEED);
    let heads = publish(&root, &plan);
    let runner = clone(&root, "runner");
    let base = git(&runner, &["rev-parse", "HEAD"]).trim().to_string();

    let again = match replay {
        None => enqueue_at_once(&root, &plan, &heads),
        Some(order) => {
            let dir = agent_clone(&root, 0);
            for pr in order {
                let args = ["enqueue", "--pr", &pr.to_string(), "--head", &heads[pr]];
                ok(queue(&dir, &args));
            }
            0
        }
    };
    let status = |dir: &Path| -> Value {
        serde_json::from_str(&ok(queue(dir, &["status", "--json"]))).unwrap()
    };
    let queued = status(&runner);
    let entries = queued["entries"].as_array().unwrap();
    let arrival: Vec<u64> = entries.iter().map(|e| e["pr"].as_u64().unwrap()).collect();
    let mut sorted = arrival.clone();
    sorted.sort_unstable();
    let all: Vec<u64> = heads.keys().copied().collect();
    assert_eq!(sorted, all, "every enqueue is in the queue once");

    let log = root.join("tests.log");
    let test_cmd = format!(
        "echo \"$YONK_QUEUE_PRS\" >> '{}'; FLAKY_DIR='{}' python3 run.py --quick",
        log.display(),
        root.join("flaky").display()
    );
    let mut args = vec!["run", "--retries", "2", "--test-cmd", &test_cmd];
    if strict {
        args.push("--strict-check");
    }
    let output: String = ok(queue(&runner, &args))
        .lines()
        // Not what the test command prints.
        .filter(|l| {
            [
                "landed",
                "ejected",
                "batch failed",
                "queue empty",
                "main moved",
            ]
            .iter()
            .any(|p| l.starts_with(p))
        })
        .fold(String::new(), |all, l| all + l + "\n");
    let tested: Vec<String> = std::fs::read_to_string(&log)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect();

    // What became of each PR.
    let done = status(&runner);
    assert_eq!(done["entries"], serde_json::json!([]), "{output}");
    let mut fates = BTreeMap::new();
    let mut tips = Vec::new();
    for event in done["log"].as_array().unwrap() {
        if event["event"] == "landed" {
            let commit = event["commit"].as_str().unwrap();
            assert_eq!(event["base"], *tips.last().unwrap_or(&base), "{output}");
            tips.push(commit.to_string());
            let line = format!("as {}", &commit[..10]);
            let line = output.lines().find(|l| l.contains(&line)).unwrap();
            let flaky = line.contains("(flaky: ");
            for pr in event["prs"].as_array().unwrap() {
                let old = fates.insert(pr.as_u64().unwrap(), Fate::Landed { flaky });
                assert_eq!(old, None, "{output}");
            }
        } else {
            let reason = event["reason"].as_str().unwrap().to_string();
            let old = fates.insert(event["pr"].as_u64().unwrap(), Fate::SentBack(reason));
            assert_eq!(old, None, "{output}");
        }
    }

    // Main at every commit since the start: the landed ones and, in a batch,
    // the merge of each PR on the way there.
    let main = clone(&root, "main");
    let range = format!("{base}..origin/main");
    let commits = git(&main, &["rev-list", "--first-parent", "--reverse", &range]);
    let commits: Vec<&str> = commits.lines().collect();
    assert_eq!(commits.last().copied(), tips.last().map(String::as_str));
    assert!(tips.iter().all(|t| commits.contains(&t.as_str())));
    let mut broken = Vec::new();
    for commit in [base.as_str()].iter().chain(&commits) {
        git(&main, &["checkout", "-q", "--detach", commit]);
        let out = hermetic(Command::new("python3").arg("run.py").current_dir(&main))
            .output()
            .expect("python3 runs");
        if !out.status.success() {
            let text = [out.stdout, out.stderr].concat();
            broken.push((
                commit.to_string(),
                String::from_utf8_lossy(&text).into_owned(),
            ));
        }
    }
    // Main holds the work of every landed PR and of no other.
    for pr in &plan.prs {
        let landed = matches!(fates[&pr.id], Fate::Landed { .. });
        for (path, text) in &pr.marks {
            let file = std::fs::read_to_string(main.join(path)).unwrap_or_default();
            assert_eq!(file.contains(text), landed, "#{} {text:?}: {output}", pr.id);
        }
        let merged = git(&main, &["rev-list", "origin/main"]).contains(&heads[&pr.id]);
        assert_eq!(merged, landed, "#{}: {output}", pr.id);
    }

    let mut summary = format!(
        "yonk queue, seed {SEED}, strict check {}: {} PRs from {AGENTS} agents \
         ({again} enqueues run again)\n  {} landed in {} batches, {} test runs, \
         {} commits of main tested, {} broken, {:.1} s\n",
        if strict { "on" } else { "off" },
        plan.prs.len(),
        commits.len(),
        tips.len(),
        tested.len(),
        commits.len() + 1,
        broken.len(),
        started.elapsed().as_secs_f64(),
    );
    for pr in &plan.prs {
        if let Fate::SentBack(reason) = &fates[&pr.id] {
            let _ = writeln!(summary, "  sent back #{} {}: {reason}", pr.id, pr.title);
        }
    }
    println!("{summary}");
    std::fs::remove_dir_all(&root).unwrap();
    Report {
        arrival,
        fates,
        output,
        tested,
        broken,
        summary,
    }
}

/// The run with `--strict-check`, shared by the tests that look at it.
fn strict_run() -> &'static Report {
    static RUN: OnceLock<Report> = OnceLock::new();
    RUN.get_or_init(|| swarm("strict", true, None))
}

/// Each PR met the fate the generator meant for it.
fn assert_fates(report: &Report, strict: bool) {
    for pr in &plan(SEED).prs {
        let fate = &report.fates[&pr.id];
        let sent_back = |parts: &[&str]| match fate {
            Fate::SentBack(reason) => parts.iter().all(|p| reason.contains(p)),
            Fate::Landed { .. } => false,
        };
        let as_meant = match &pr.expect {
            Expect::Land => *fate == Fate::Landed { flaky: false },
            Expect::LandFlaky => *fate == Fate::Landed { flaky: true },
            Expect::Clash { with, name, .. } if strict => {
                sent_back(&["yonk check", name, &format!("clashes with PR #{with}")])
            }
            Expect::Review { with, name } if strict => sent_back(&[
                "yonk check: ",
                "both sides edited",
                name,
                &format!("clashes with PR #{with}"),
            ]),
            Expect::Clash { blind: true, .. } | Expect::Review { .. } => {
                *fate == Fate::Landed { flaky: false }
            }
            Expect::Clash { .. } | Expect::FailTests => sent_back(&["tests failed"]),
            Expect::Conflict => sent_back(&["conflicts with main"]),
        };
        assert!(
            as_meant,
            "#{} {}: meant {:?}, got {fate:?}\n{}\n{}",
            pr.id, pr.title, pr.expect, report.summary, report.output
        );
    }
}

#[test]
fn good_prs_land_bad_ones_are_sent_back_and_main_never_breaks() {
    let report = strict_run();
    assert!(report.broken.is_empty(), "{:?}", report.broken);
    assert_fates(report, true);
    let landed = |f: &&Fate| matches!(f, Fate::Landed { .. });
    assert_eq!(report.fates.values().filter(landed).count(), 20);
    // PRs that overlap were tested one after the other.
    for (a, b) in plan(SEED).overlaps {
        let (a, b) = (a.to_string(), b.to_string());
        let run = |pr: &String| {
            let has = |t: &String| t.split(' ').any(|p| p == pr);
            report.tested.iter().filter(|t| has(t)).collect::<Vec<_>>()
        };
        assert!(run(&a).iter().all(|t| !run(&b).contains(t)), "#{a} #{b}");
    }
    // They shared test runs: fewer batches than PRs that landed.
    let batches = report.output.lines().filter(|l| l.starts_with("landed"));
    assert!(batches.count() < 20, "{}", report.output);
}

/// The agents race, so a run is repeated in the order in which their PRs
/// arrived. Then every batch, test run, reason and commit id is the same.
#[test]
fn the_same_seed_gives_the_same_result_twice() {
    let first = strict_run();
    let second = swarm("replay", true, Some(&first.arrival));
    assert_eq!(second.arrival, first.arrival);
    assert_eq!(second.output, first.output);
    assert_eq!(second.tested, first.tested);
    assert_eq!(second.fates, first.fates);
}

/// The proof that the first test can fail: without `--strict-check`, the pair
/// that the quick tests can't see lands and breaks main. The tests still catch
/// the other pairs.
#[test]
fn without_the_strict_check_an_unseen_pair_breaks_main() {
    let report = swarm("lax", false, None);
    assert_fates(&report, false);
    let plan = plan(SEED);
    let unseen: Vec<&Pr> = plan
        .prs
        .iter()
        .filter(|p| matches!(p.expect, Expect::Clash { blind: true, .. }))
        .collect();
    let [unseen] = unseen[..] else {
        panic!("one pair is out of the tests' sight");
    };
    assert!(!report.broken.is_empty(), "{}", report.output);
    let file = unseen.marks[0].0.rsplit('/').next().unwrap();
    for (commit, errors) in &report.broken {
        // Nothing else is wrong with main.
        assert!(
            errors.lines().all(|l| l.starts_with(file)),
            "{commit}: {errors}"
        );
    }
}
