//! Stress test for the claim board: eight agents share one repo's board at
//! once. Four drive the `yonk claim` / `yonk who` CLI, four hold a long-lived
//! `yonk mcp` session each. Every agent claims, lists and releases 50
//! entities. A lost write (one agent's read-modify-write clobbering another's)
//! shows up as a claim missing from `who` before its owner released it; a
//! lock timeout shows up as a failed command.
//!
//! The workload runs once per test binary (shared through a `OnceLock`), so
//! the two tests below never compete with each other for the CPU and the
//! timing check measures exactly one run of eight agents.

#[path = "../src/test_support.rs"]
mod test_support;

use std::collections::BTreeSet;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Output, Stdio};
use std::sync::{Arc, Barrier, OnceLock};
use std::time::{Duration, Instant};
use test_support::TempDir;

use serde_json::{json, Value};

const CLI_AGENTS: usize = 4;
const MCP_AGENTS: usize = 4;
const AGENTS: usize = CLI_AGENTS + MCP_AGENTS;
const ENTITIES: usize = 50;
/// CLI agents claim and release in batches: each `yonk` invocation is a fresh
/// process (plus its git lookups), so one call per entity would measure
/// process start-up, not the board. MCP agents go one entity per call.
const CLI_BATCH: usize = 5;
const MCP_BATCH: usize = 5;

/// The entities agent `a` works on. Even ones share one file with every other
/// agent (distinct symbols do not overlap), odd ones live in the agent's own
/// file, so the board holds a mix of paths.
fn entities(a: usize) -> Vec<String> {
    (0..ENTITIES)
        .map(|j| {
            if j % 2 == 0 {
                format!("src/shared.ts::agent{a}_f{j}")
            } else {
                format!("src/agent{a}.py::f{j}")
            }
        })
        .collect()
}

fn agent_name(a: usize) -> String {
    if a < CLI_AGENTS {
        format!("cli-{a}")
    } else {
        format!("mcp-{a}")
    }
}

/// A fresh git repo under the temp dir, removed on drop.
struct Repo(TempDir);

impl Repo {
    fn new(name: &str) -> Self {
        let dir = TempDir::new(&format!("claims-concurrency-{name}"));
        let st = git_cmd(&dir)
            .args(["init", "-q"])
            .status()
            .expect("git is installed");
        assert!(st.success(), "git init failed");
        Repo(dir)
    }
}

/// A command run inside `dir`, isolated from the caller's git and agent env.
fn isolated(program: &str, dir: &Path) -> Command {
    let mut c = Command::new(program);
    c.current_dir(dir)
        .env_remove("YONK_AGENT")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env("GIT_CEILING_DIRECTORIES", dir.parent().unwrap_or(dir));
    c
}

fn git_cmd(dir: &Path) -> Command {
    isolated("git", dir)
}

fn yonk(dir: &Path, args: &[&str]) -> Output {
    isolated(env!("CARGO_BIN_EXE_yonk"), dir)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("run yonk")
}

/// What one run of the workload produced.
struct Outcome {
    elapsed: Duration,
    /// Every command error or wrong result, tagged with the agent.
    failures: Vec<String>,
    /// Claims still on the board after every agent released everything.
    leftover: Vec<String>,
}

/// One agent's view of the board: the set of `(agent, target)` pairs.
type Live = BTreeSet<(String, String)>;

/// Check that `live` holds exactly `held` for `agent` (nothing it released,
/// nothing it never claimed, nothing missing).
fn check_view(agent: &str, step: &str, held: &BTreeSet<String>, live: &Live) -> Option<String> {
    let mine: BTreeSet<String> = live
        .iter()
        .filter(|(a, _)| a == agent)
        .map(|(_, t)| t.clone())
        .collect();
    if &mine == held {
        return None;
    }
    let missing: Vec<_> = held.difference(&mine).collect();
    let extra: Vec<_> = mine.difference(held).collect();
    Some(format!(
        "{agent} after {step}: missing {missing:?}, unexpected {extra:?}"
    ))
}

/// A client for one agent: either the CLI or an MCP session.
trait Client {
    fn claim(&mut self, targets: &[String]) -> Result<(), String>;
    fn release(&mut self, targets: &[String]) -> Result<usize, String>;
    fn who(&mut self) -> Result<Live, String>;
}

struct Cli {
    dir: PathBuf,
    agent: String,
}

fn ok_output(what: &str, o: &Output) -> Result<String, String> {
    let out = String::from_utf8_lossy(&o.stdout).into_owned();
    if o.status.success() {
        Ok(out)
    } else {
        Err(format!(
            "{what}: exit {:?}, stdout {out:?}, stderr {:?}",
            o.status.code(),
            String::from_utf8_lossy(&o.stderr)
        ))
    }
}

impl Client for Cli {
    fn claim(&mut self, targets: &[String]) -> Result<(), String> {
        let mut args = vec!["claim", "--agent", &self.agent];
        args.extend(targets.iter().map(String::as_str));
        let out = ok_output("yonk claim", &yonk(&self.dir, &args))?;
        let claimed = out.lines().filter(|l| l.starts_with("claimed ")).count();
        if claimed != targets.len() {
            return Err(format!("yonk claim {targets:?}: unexpected output {out:?}"));
        }
        Ok(())
    }

    fn release(&mut self, targets: &[String]) -> Result<usize, String> {
        let mut args = vec!["claim", "--release", "--agent", &self.agent];
        args.extend(targets.iter().map(String::as_str));
        let out = ok_output("yonk claim --release", &yonk(&self.dir, &args))?;
        out.trim()
            .strip_prefix("released ")
            .and_then(|s| s.strip_suffix(" claim(s)"))
            .and_then(|n| n.parse().ok())
            .ok_or_else(|| format!("yonk claim --release: unexpected output {out:?}"))
    }

    fn who(&mut self) -> Result<Live, String> {
        let out = ok_output("yonk who --json", &yonk(&self.dir, &["who", "--json"]))?;
        let v: Value =
            serde_json::from_str(&out).map_err(|e| format!("yonk who --json: {e}: {out:?}"))?;
        // `yonk who --json` prints a `yonk/who` document; claims sit under `claims`.
        let arr = v["claims"]
            .as_array()
            .ok_or_else(|| format!("yonk who --json: no claims array: {out}"))?;
        arr.iter()
            .map(|c| {
                let agent = c["agent"].as_str().unwrap_or_default().to_string();
                let path = c["path"].as_str().unwrap_or_default();
                let target = match c["symbol"].as_str() {
                    Some(s) => format!("{path}::{s}"),
                    None => path.to_string(),
                };
                Ok((agent, target))
            })
            .collect()
    }
}

/// One long-lived `yonk mcp` session, driven request by request.
struct Mcp {
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    next_id: u64,
}

impl Mcp {
    fn start(dir: &Path, agent: &str) -> Self {
        let mut child = isolated(env!("CARGO_BIN_EXE_yonk"), dir)
            .arg("mcp")
            .env("YONK_AGENT", agent)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn yonk mcp");
        let stdin = child.stdin.take();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Mcp {
            child,
            stdin,
            stdout,
            next_id: 1,
        }
    }

    /// Call `name` and return the tool's JSON payload, or the error.
    fn call(&mut self, name: &str, arguments: Value) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id += 1;
        let req = json!({"jsonrpc":"2.0","id":id,"method":"tools/call",
                         "params":{"name":name,"arguments":arguments}});
        let stdin = self.stdin.as_mut().ok_or("mcp stdin closed")?;
        writeln!(stdin, "{req}")
            .and_then(|()| stdin.flush())
            .map_err(|e| format!("mcp write: {e}"))?;
        let mut line = String::new();
        self.stdout
            .read_line(&mut line)
            .map_err(|e| format!("mcp read: {e}"))?;
        let resp: Value =
            serde_json::from_str(&line).map_err(|e| format!("mcp response {line:?}: {e}"))?;
        if resp["id"] != id || resp["result"]["isError"] != false {
            return Err(format!("mcp {name}: {resp}"));
        }
        let text = resp["result"]["content"][0]["text"]
            .as_str()
            .ok_or_else(|| format!("mcp {name}: no text content: {resp}"))?;
        serde_json::from_str(text).map_err(|e| format!("mcp {name}: {e}: {text}"))
    }

    /// Close stdin and wait for a clean exit.
    fn finish(mut self) -> Result<(), String> {
        drop(self.stdin.take());
        let st = self.child.wait().map_err(|e| format!("mcp wait: {e}"))?;
        if st.success() {
            Ok(())
        } else {
            Err(format!("yonk mcp exited with {st}"))
        }
    }
}

impl Client for Mcp {
    fn claim(&mut self, targets: &[String]) -> Result<(), String> {
        let r = self.call("claim", json!({ "targets": targets }))?;
        if r["claimed"] != true || r["conflicts"] != json!([]) {
            return Err(format!("mcp claim {targets:?}: {r}"));
        }
        Ok(())
    }

    fn release(&mut self, targets: &[String]) -> Result<usize, String> {
        let r = self.call("claim", json!({ "targets": targets, "release": true }))?;
        r["released"]
            .as_u64()
            .map(|n| n as usize)
            .ok_or_else(|| format!("mcp release {targets:?}: {r}"))
    }

    fn who(&mut self) -> Result<Live, String> {
        let r = self.call("who", json!({}))?;
        let arr = r.as_array().ok_or_else(|| format!("mcp who: {r}"))?;
        Ok(arr
            .iter()
            .map(|c| {
                (
                    c["agent"].as_str().unwrap_or_default().to_string(),
                    c["target"].as_str().unwrap_or_default().to_string(),
                )
            })
            .collect())
    }
}

/// Claim every entity in batches, listing after each batch, then release them
/// in batches, listing after each. Every list must show exactly the claims
/// this agent holds at that moment. Returns the first failure, if any.
fn drive(client: &mut dyn Client, agent: &str, a: usize, batch: usize) -> Result<(), String> {
    let all = entities(a);
    let mut held = BTreeSet::new();
    for chunk in all.chunks(batch) {
        client.claim(chunk)?;
        held.extend(chunk.iter().cloned());
        let live = client.who()?;
        if let Some(e) = check_view(agent, &format!("claiming {chunk:?}"), &held, &live) {
            return Err(e);
        }
    }
    for chunk in all.chunks(batch) {
        let n = client.release(chunk)?;
        if n != chunk.len() {
            return Err(format!(
                "{agent} released {n} of {} claims in {chunk:?}: some were lost",
                chunk.len()
            ));
        }
        for t in chunk {
            held.remove(t);
        }
        let live = client.who()?;
        if let Some(e) = check_view(agent, &format!("releasing {chunk:?}"), &held, &live) {
            return Err(e);
        }
    }
    Ok(())
}

fn run_workload() -> Outcome {
    let repo = Repo::new("stress");
    let dir = repo.0.to_path_buf();
    // Start the MCP servers before the clock: their start-up is not the board.
    let mut sessions: Vec<Option<Mcp>> = (0..AGENTS)
        .map(|a| (a >= CLI_AGENTS).then(|| Mcp::start(&dir, &agent_name(a))))
        .collect();
    let barrier = Arc::new(Barrier::new(AGENTS + 1));
    let handles: Vec<_> = (0..AGENTS)
        .map(|a| {
            let barrier = Arc::clone(&barrier);
            let dir = dir.clone();
            let session = sessions[a].take();
            std::thread::spawn(move || {
                let agent = agent_name(a);
                barrier.wait();
                let res = match session {
                    Some(mut mcp) => {
                        let r = drive(&mut mcp, &agent, a, MCP_BATCH);
                        r.and(mcp.finish())
                    }
                    None => {
                        let mut cli = Cli {
                            dir,
                            agent: agent.clone(),
                        };
                        drive(&mut cli, &agent, a, CLI_BATCH)
                    }
                };
                res.map_err(|e| format!("{agent}: {e}"))
            })
        })
        .collect();
    barrier.wait();
    let start = Instant::now();
    let mut failures = Vec::new();
    for h in handles {
        match h.join() {
            Ok(Ok(())) => {}
            Ok(Err(e)) => failures.push(e),
            Err(_) => failures.push("agent thread panicked".to_string()),
        }
    }
    let elapsed = start.elapsed();

    let mut observer = Cli {
        dir: dir.clone(),
        agent: String::new(),
    };
    let leftover = match observer.who() {
        Ok(live) => live.into_iter().map(|(a, t)| format!("{a} {t}")).collect(),
        Err(e) => vec![format!("final who failed: {e}")],
    };
    let board = dir.join(".git").join("yonk");
    if board.join("claims.json.lock").exists() {
        failures.push("lock file left behind".to_string());
    }
    if let Ok(rd) = std::fs::read_dir(&board) {
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.contains(".tmp.") {
                failures.push(format!("temp file left behind: {name}"));
            }
        }
    }
    Outcome {
        elapsed,
        failures,
        leftover,
    }
}

fn outcome() -> &'static Outcome {
    static OUTCOME: OnceLock<Outcome> = OnceLock::new();
    OUTCOME.get_or_init(run_workload)
}

#[test]
fn claims_concurrent_no_lost_writes() {
    let o = outcome();
    assert!(
        o.failures.is_empty(),
        "{} agent(s) failed:\n{}",
        o.failures.len(),
        o.failures.join("\n")
    );
    assert!(
        o.leftover.is_empty(),
        "claims left after every agent released: {:?}",
        o.leftover
    );
}

/// The time budget for one run: two seconds locally. A local run often shares
/// the machine (other builds, other agents' test suites), so the budget grows
/// with the 1-minute load average per CPU. CI runs this binary inside
/// `cargo test --workspace` on a 2-4 core runner with slow disk, where the same
/// run measured 6.9 to 7.7 s (0.9 s on a dev box), so CI gets 20 s: still
/// enough to catch a lock convoy or a serialised board, without flaking main.
fn time_budget() -> Duration {
    let base = Duration::from_secs(2);
    if std::env::var_os("CI").is_some() {
        return Duration::from_secs(20);
    }
    let cpus = std::thread::available_parallelism().map_or(1, |n| n.get()) as f64;
    let load = std::fs::read_to_string("/proc/loadavg")
        .ok()
        .and_then(|s| s.split_whitespace().next()?.parse::<f64>().ok())
        .unwrap_or(0.0);
    base.mul_f64((load / cpus).max(1.0))
}

#[test]
fn claims_concurrent_under_two_seconds() {
    let o = outcome();
    let budget = time_budget();
    assert!(
        o.elapsed < budget,
        "8 agents x {ENTITIES} entities took {:?} (budget {budget:?})",
        o.elapsed
    );
}
