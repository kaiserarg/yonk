//! `yonk undo [N|--list]`: put the repository back the way it was before the
//! last Yonk command that changed it (bead yonk-5ns.8).
//!
//! `sync`, `land`, `save`, `resolve` and `setup` record an op first
//! ([`record_before`], called from `main`): HEAD, the branch, the index and
//! a snapshot of the dirty tree, the conflict packets and the merge's
//! cross-file record (`.git/yonk/merge-run`) under `refs/yonk/oplog/` (see
//! [`yonk_core::oplog`]). `yonk undo` prints what it will change, then
//! restores the state before the last op; `yonk undo 3` the state before the
//! third most recent one. The undo is recorded too, so a second `yonk undo`
//! redoes. `--dry-run` prints the plan and changes nothing; `--list` shows
//! the log (the last 50 ops). Pushes, git config and stashes are not undone.
//! `--json` prints one `yonk/undo` document instead (bead yonk-p0g8; schema
//! in `schemas/undo.schema.json`).

use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::Args;
use serde_json::{json, Value};
use yonk_core::oplog::{self, HeadState, Op, OplogError, Plan};

use crate::Cmd;

#[derive(Args, Debug)]
pub struct UndoArgs {
    /// How many ops to undo: restore the state before the Nth most recent one.
    #[arg(default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=50))]
    pub n: u32,
    /// List the op log (newest first) instead of undoing.
    #[arg(long)]
    pub list: bool,
    /// Print one `yonk/undo` JSON document (the log, or the plan and whether it was applied) instead of text.
    #[arg(long)]
    pub json: bool,
    /// Set by the global `--dry-run`: print what would change, change nothing.
    #[arg(skip)]
    pub(crate) dry_run: bool,
}

/// The op name to record before `cmd` runs, when it changes refs, the index
/// or files (a dry run, global or the command's own, records nothing).
pub fn op_name(cmd: &Cmd, dry_run: bool) -> Option<&'static str> {
    if dry_run {
        return None;
    }
    match cmd {
        Cmd::Sync(a) if !a.opts.dry_run => Some("sync"),
        Cmd::Land(a) if !a.opts.dry_run => Some("land"),
        Cmd::Save(a) if !a.dry_run => Some("save"),
        Cmd::Resolve(a) if !a.dry_run => Some("resolve"),
        Cmd::Setup(a) if !a.dry_run => Some("setup"),
        _ => None,
    }
}

/// Records an undo point before a command that changes the repository.
/// Outside a git worktree it does nothing; any other failure is a warning,
/// never a reason to stop the command.
pub fn record_before(cmd: &Cmd, dry_run: bool) -> Option<Op> {
    record(op_name(cmd, dry_run)?)
}

/// [`record_before`] for the command `name`.
pub fn record(name: &str) -> Option<Op> {
    let cwd = std::env::current_dir().ok()?;
    match oplog::record(&cwd, name) {
        Ok(op) => op,
        Err(OplogError::NotARepo) => None,
        Err(e) => {
            eprintln!("yonk: warning: no undo point recorded for `{name}`: {e}");
            None
        }
    }
}

/// After the command: drop its op when it changed nothing (a refusal, or
/// nothing to do), so `yonk undo` always undoes something real.
pub fn after(op: Option<Op>) {
    let (Some(op), Ok(cwd)) = (op, std::env::current_dir()) else {
        return;
    };
    let _ = oplog::discard_if_unchanged(&cwd, &op);
}

pub fn run(args: UndoArgs) -> Result<ExitCode> {
    let cwd = std::env::current_dir().context("reading the current directory")?;
    let mut out = String::new();
    if args.list {
        let ops = oplog::list(&cwd)?;
        if args.json {
            crate::json_out::print(&document(true, args.dry_run, false, &ops, None));
            return Ok(ExitCode::SUCCESS);
        }
        list_text(&ops, now(), &mut out);
        print!("{out}");
        return Ok(ExitCode::SUCCESS);
    }
    let n = args.n as usize;
    if args.dry_run {
        let plan = oplog::plan(&cwd, n)?;
        if args.json {
            crate::json_out::print(&document(false, true, false, &plan.undone, Some(&plan)));
            return Ok(ExitCode::SUCCESS);
        }
        plan_text(&plan, &mut out);
        out.push_str("dry run: nothing changed\n");
        print!("{out}");
        return Ok(ExitCode::SUCCESS);
    }
    if args.json {
        // One document after the fact: the plan that was applied. A refused
        // undo is a `yonk/error` document (from `main`) and changes nothing.
        let done = oplog::undo(&cwd, n)?;
        crate::json_out::print(&document(false, false, true, &done.undone, Some(&done)));
        return Ok(ExitCode::SUCCESS);
    }
    // Print the plan before changing anything, as the agent contract asks.
    let plan = oplog::plan(&cwd, n)?;
    plan_text(&plan, &mut out);
    print!("{out}");
    let done = oplog::undo(&cwd, n)?;
    println!(
        "restored the state before op {} `{}`; `yonk undo` again redoes it",
        done.target.seq, done.target.command
    );
    Ok(ExitCode::SUCCESS)
}

/// The `yonk/undo` document. Every key is always present: with `--list`,
/// `ops` is the log (newest first) and `target` and `plan` are null;
/// otherwise `ops` are the ops undone (newest first), `target` the op whose
/// recorded state is restored and `plan` what changes. `undone` is true only
/// once the undo has changed the repository.
fn document(list: bool, dry_run: bool, undone: bool, ops: &[Op], plan: Option<&Plan>) -> Value {
    let ops: Vec<Value> = ops
        .iter()
        .enumerate()
        .map(|(i, op)| op_json(i + 1, op))
        .collect();
    crate::json_out::stamp(
        "undo",
        json!({
            "list": list,
            "dry_run": dry_run,
            "undone": undone,
            "ops": ops,
            "target": plan.map(|p| op_json(p.undone.len(), &p.target)),
            "plan": plan.map(plan_json),
        }),
    )
}

/// One op; `n` is what `yonk undo N` takes to restore the state before it.
fn op_json(n: usize, op: &Op) -> Value {
    json!({
        "n": n,
        "seq": op.seq,
        "command": op.command,
        "time": op.time,
        "commit": op.commit,
    })
}

fn head_json(h: &HeadState) -> Value {
    json!({ "branch": h.branch, "head": h.head, "rebase": h.rebase })
}

fn plan_json(plan: &Plan) -> Value {
    let files: Vec<Value> = plan
        .files
        .iter()
        .map(|(status, path)| {
            let action = match status {
                'A' => "restore",
                'D' => "delete",
                _ => "revert",
            };
            json!({ "action": action, "path": path })
        })
        .collect();
    let packets: Vec<Value> = plan
        .packets
        .iter()
        .map(|(status, rel)| {
            let action = if *status == 'D' { "clear" } else { "restore" };
            let path = rel.strip_suffix(".json").unwrap_or(rel);
            json!({ "action": action, "path": path })
        })
        .collect();
    json!({
        "noop": plan.is_noop(),
        "head_from": head_json(&plan.from),
        "head_to": head_json(&plan.to),
        "quits_rebase": plan.quits_rebase,
        "index_changes": plan.index_changes,
        "state_removed": plan.state_removed,
        "state_restored": plan.state_restored,
        "files": files,
        "conflict_packets": packets,
        "kept": plan.kept,
    })
}

fn now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

fn age(now: u64, then: u64) -> String {
    let s = now.saturating_sub(then);
    match s {
        0..=59 => format!("{s}s ago"),
        60..=3599 => format!("{}m ago", s / 60),
        3600..=86_399 => format!("{}h ago", s / 3600),
        _ => format!("{}d ago", s / 86_400),
    }
}

/// `N  #seq  command  age`, newest first; N is what `yonk undo N` takes.
fn list_text(ops: &[Op], now: u64, out: &mut String) {
    if ops.is_empty() {
        out.push_str("the op log is empty: nothing to undo\n");
        return;
    }
    for (i, op) in ops.iter().enumerate() {
        out.push_str(&format!(
            "{:>2}  #{:<4} {:<8} {}\n",
            i + 1,
            op.seq,
            op.command,
            age(now, op.time)
        ));
    }
}

fn short(oid: &Option<String>) -> &str {
    oid.as_deref()
        .map_or("(unborn)", |o| o.get(..7).unwrap_or(o))
}

fn where_(h: &HeadState) -> String {
    let branch = h
        .branch
        .as_deref()
        .map_or("detached", |b| b.strip_prefix("refs/heads/").unwrap_or(b));
    format!("{branch} {}", short(&h.head))
}

fn plan_text(plan: &Plan, out: &mut String) {
    let undone: Vec<String> = plan
        .undone
        .iter()
        .map(|o| format!("#{} {}", o.seq, o.command))
        .collect();
    out.push_str(&format!(
        "undo {}: restore the state before op #{} `{}`\n",
        undone.join(", "),
        plan.target.seq,
        plan.target.command
    ));
    if plan.is_noop() {
        out.push_str("  nothing changes\n");
        return;
    }
    if plan.from != plan.to {
        out.push_str(&format!(
            "  HEAD: {} -> {}\n",
            where_(&plan.from),
            where_(&plan.to)
        ));
    }
    if plan.quits_rebase {
        out.push_str("  abandons the rebase in progress\n");
    }
    if !plan.state_removed.is_empty() {
        out.push_str(&format!("  clears {}\n", plan.state_removed.join(", ")));
    }
    if !plan.state_restored.is_empty() {
        out.push_str(&format!("  restores {}\n", plan.state_restored.join(", ")));
    }
    if plan.index_changes {
        out.push_str("  restores the index (staged changes and conflicts)\n");
    }
    if !plan.files.is_empty() {
        out.push_str(&format!("  {} file(s):\n", plan.files.len()));
        for (status, path) in &plan.files {
            let verb = match status {
                'A' => "restore",
                'D' => "delete",
                _ => "revert",
            };
            out.push_str(&format!("    {verb:<8}{path}\n"));
        }
    }
    packets_text(&plan.packets, out);
    if !plan.kept.is_empty() {
        out.push_str(&format!(
            "  left in place (nested repos or worktrees): {}\n",
            plan.kept.join(", ")
        ));
    }
    out.push_str("  not undone: pushes, git config, stashes, ignored files\n");
}

/// The conflict packets an undo restores or clears, by the repo path each
/// one belongs to (`a/b.py.json` is the packet of `a/b.py`).
fn packets_text(packets: &[(char, String)], out: &mut String) {
    if packets.is_empty() {
        return;
    }
    out.push_str(&format!(
        "  {} conflict packet(s) under .git/yonk/conflicts:\n",
        packets.len()
    ));
    for (status, rel) in packets {
        let verb = if *status == 'D' { "clear" } else { "restore" };
        let path = rel.strip_suffix(".json").unwrap_or(rel);
        out.push_str(&format!("    {verb:<8}{path}\n"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packet_lines_name_the_conflicted_path() {
        let mut out = String::new();
        packets_text(&[], &mut out);
        assert_eq!(out, "");
        packets_text(
            &[('D', "src/a.py.json".into()), ('A', "b.go.json".into())],
            &mut out,
        );
        assert_eq!(
            out,
            "  2 conflict packet(s) under .git/yonk/conflicts:\n    clear   src/a.py\n    restore b.go\n"
        );
    }

    #[test]
    fn ages() {
        assert_eq!(age(100, 70), "30s ago");
        assert_eq!(age(10_000, 10_000 - 120), "2m ago");
        assert_eq!(age(100_000, 100_000 - 7200), "2h ago");
        assert_eq!(age(1_000_000, 0), "11d ago");
    }

    #[test]
    fn list_numbers_newest_first() {
        let op = |seq, command: &str| Op {
            seq,
            refname: String::new(),
            commit: String::new(),
            command: command.into(),
            time: 0,
        };
        let mut out = String::new();
        list_text(&[op(2, "sync"), op(1, "save")], 60, &mut out);
        assert_eq!(
            out,
            " 1  #2    sync     1m ago\n 2  #1    save     1m ago\n"
        );
        let mut out = String::new();
        list_text(&[], 0, &mut out);
        assert!(out.contains("empty"));
    }
}

/// Property tests (bead yonk-1jw3t): `yonk undo` around real `save`,
/// `resolve` and `undo` commands on random repositories. The log itself is
/// covered by `yonk-core/tests/property_oplog.rs`.
///
/// No step switches branch or detaches HEAD after the first command: an
/// `undo` op records only the branch HEAD is on, so undoing across a switch
/// and then redoing leaves the other branch where the undo put it (`save` on
/// main, `git switch side`, `undo`, `undo`: main stays at its old commit).
/// That is for `yonk-core/src/oplog.rs` to fix, not this file.
#[cfg(test)]
mod proptests {
    use super::*;
    use crate::test_support::TempDir;
    use clap::Parser;
    use proptest::{
        prelude::*,
        sample::Index,
        test_runner::{Config, RngSeed, TestRunner},
    };
    use std::{
        collections::{BTreeMap, BTreeSet},
        fs,
        io::Write as _,
        path::{Path, PathBuf},
        process::{Command, Output, Stdio},
        sync::atomic::{AtomicU32, Ordering},
    };
    use yonk_core::packet;

    /// `cases`, unless `PROPTEST_CASES` is set.
    fn config(cases: u32) -> Config {
        let env = Config::default();
        Config {
            cases: match std::env::var_os("PROPTEST_CASES") {
                Some(_) => env.cases,
                None => cases,
            },
            rng_seed: match env.rng_seed {
                RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
                fixed => fixed,
            },
            failure_persistence: None,
            max_shrink_iters: 200,
            ..env
        }
    }

    /// Runs the property over `config.cases` cases (rounded up) in four
    /// threads, each with its own seed: nearly all the time goes to git.
    fn run_sharded<S: Strategy>(
        config: &Config,
        strategy: impl Fn() -> S + Sync,
        check: impl Fn(S::Value) + Sync,
    ) {
        const SHARDS: u32 = 4;
        std::thread::scope(|scope| {
            for i in 0..SHARDS {
                let (strategy, check) = (&strategy, &check);
                let config = Config {
                    cases: config.cases.div_ceil(SHARDS),
                    rng_seed: match config.rng_seed {
                        RngSeed::Fixed(seed) => RngSeed::Fixed(seed.wrapping_add(u64::from(i))),
                        random => random,
                    },
                    ..config.clone()
                };
                scope.spawn(move || {
                    TestRunner::new(config)
                        .run(&strategy(), |case| {
                            check(case);
                            Ok(())
                        })
                        .unwrap_or_else(|e| panic!("{e}"));
                });
            }
        });
    }

    // --- running real commands ------------------------------------------------

    /// The command line for [`child`], separated by commas.
    const ARGV: &str = "YONK_UNDO_ARGV";
    /// Printed before the command's own output, after libtest's.
    const MARKER: &str = "\n@@yonk-undo-child@@\n";

    /// Not a test of its own: with `YONK_UNDO_ARGV` set, this process is
    /// `yonk` with those arguments and does what `main` does. Commands act on
    /// the process's directory, which parallel tests share, and a unit test
    /// has no `CARGO_BIN_EXE_yonk`, so each command is this binary, spawned.
    #[test]
    fn child() {
        let Some(argv) = std::env::var_os(ARGV) else {
            return;
        };
        let argv = argv.into_string().unwrap();
        let args: Vec<&str> = std::iter::once("yonk").chain(argv.split(',')).collect();
        print!("{MARKER}");
        let code = match crate::Cli::try_parse_from(&args) {
            Err(e) => {
                eprintln!("{e}");
                ExitCode::from(2)
            }
            Ok(cli) => {
                let op = record_before(&cli.command, cli.dry_run);
                let result = crate::run(cli);
                after(op);
                result.unwrap_or_else(|e| {
                    let json = args.contains(&"--json");
                    crate::capabilities::report_error("yonk", &e, json, 2)
                })
            }
        };
        let _ = std::io::stdout().flush();
        let known = (0..=2u8).find(|c| code == ExitCode::from(*c));
        std::process::exit(known.unwrap_or(3).into());
    }

    /// What a finished command left: exit code, its stdout, its stderr.
    struct Done {
        code: i32,
        out: String,
        err: String,
    }

    const APP: &str = "\
def total(xs):
    return sum(xs) + 0


def area(w, h):
    return w * h + 0
";
    const B: &str = "def b():\n    return 1\n";

    fn app(total: u8, area: u8) -> String {
        APP.replace("sum(xs) + 0", &format!("sum(xs) + {total}"))
            .replace("w * h + 0", &format!("w * h + {area}"))
    }

    struct Repo {
        root: TempDir,
        dir: PathBuf,
    }

    impl Repo {
        fn cmd(&self, program: impl AsRef<std::ffi::OsStr>) -> Command {
            let mut c = Command::new(program);
            c.current_dir(&self.dir)
                .stdin(Stdio::null())
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .env_remove("GIT_INDEX_FILE")
                .env_remove("GIT_CONFIG_PARAMETERS")
                .env_remove("GIT_CONFIG_COUNT")
                .env_remove("YONK_AGENT")
                .env("GIT_CEILING_DIRECTORIES", self.root.path())
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", self.root.join(".no-global-config"))
                .env("HOME", self.root.path())
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@example.invalid");
            c
        }

        /// Runs a git that may fail; it never refreshes the index on its own.
        fn try_git(&self, args: &[&str]) -> Output {
            self.cmd("git")
                .env("GIT_OPTIONAL_LOCKS", "0")
                .args(args)
                .output()
                .unwrap()
        }

        fn git(&self, args: &[&str]) -> String {
            let o = self.try_git(args);
            let err = String::from_utf8_lossy(&o.stderr);
            assert!(o.status.success(), "git {args:?}: {err}");
            String::from_utf8(o.stdout).unwrap()
        }

        /// Runs a git that reads `input`; its trimmed stdout.
        fn git_in(&self, args: &[&str], input: &[u8]) -> String {
            let path = self.root.join("stdin");
            fs::write(&path, input).unwrap();
            let o = self
                .cmd("git")
                .args(args)
                .stdin(fs::File::open(&path).unwrap())
                .output()
                .unwrap();
            assert!(o.status.success(), "git {args:?}");
            String::from_utf8(o.stdout).unwrap().trim().to_owned()
        }

        fn yonk(&self, args: &[&str]) -> Done {
            assert!(args.iter().all(|a| !a.contains(',')), "{args:?}");
            let o = self
                .cmd(std::env::current_exe().unwrap())
                .args(["--exact", "undo::proptests::child", "--nocapture"])
                .env(ARGV, args.join(","))
                .output()
                .unwrap();
            let out = String::from_utf8(o.stdout).unwrap();
            let err = String::from_utf8_lossy(&o.stderr).into_owned();
            let code = o.status.code().unwrap_or(-1);
            assert!(
                (0..=2).contains(&code) && !err.contains("panicked at"),
                "yonk {args:?} ended with {:?}\n{out}\n{err}",
                o.status
            );
            let (_, out) = out.split_once(MARKER).expect("the child ran");
            Done {
                code,
                out: out.to_owned(),
                err,
            }
        }

        fn json(&self, args: &[&str]) -> Value {
            let d = self.yonk(args);
            assert_eq!(d.code, 0, "yonk {args:?}: {}", d.err);
            serde_json::from_str(&d.out).unwrap()
        }

        fn write(&self, name: &str, bytes: impl AsRef<[u8]>) {
            let path = self.dir.join(name);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, bytes).unwrap();
        }

        /// `main` and `side` both changed `total` and `area` since the base,
        /// so merging `side` leaves two conflicted functions in `app.py`.
        fn new(conflict: bool, detached: bool) -> Repo {
            let root = TempDir::new("prop-undo");
            let dir = root.join("work");
            fs::create_dir(&dir).unwrap();
            let r = Repo { root, dir };
            r.git(&["init", "-q", "-b", "main", "--template="]);
            let exe = std::env::current_exe().unwrap();
            let driver = format!(
                "{ARGV}=merge,--marker-size,%L,%O,%A,%B,%P '{}' \
                 --exact undo::proptests::child --nocapture",
                exe.display()
            );
            r.git(&["config", "merge.yonk.driver", &driver]);
            for (key, value) in [
                ("gc.auto", "0"),
                ("maintenance.auto", "false"),
                ("core.autocrlf", "false"),
                ("commit.gpgsign", "false"),
            ] {
                r.git(&["config", key, value]);
            }
            r.write(".gitattributes", "*.py merge=yonk\n");
            r.write("app.py", APP);
            r.write("b.py", B);
            r.write("d/c.txt", "one\n");
            r.git(&["add", "-A"]);
            r.git(&["commit", "-qm", "base"]);
            r.git(&["switch", "-qc", "side"]);
            r.write("app.py", app(2, 2));
            r.write("b.py", format!("{B}\n\ndef side():\n    return 2\n"));
            r.git(&["commit", "-qam", "theirs"]);
            r.git(&["switch", "-q", "main"]);
            r.write("app.py", app(1, 1));
            r.git(&["commit", "-qam", "ours"]);
            r.write(NOTE, "note 1\n");
            if detached {
                r.git(&["switch", "-q", "--detach"]);
            }
            if conflict {
                let o = r.try_git(&["merge", "side"]);
                assert_eq!(o.status.code(), Some(1), "{o:?}");
                assert!(
                    r.state().packets.contains_key("app.py.json"),
                    "the merge driver ran: {o:?}"
                );
            }
            r
        }

        fn state(&self) -> State {
            let git_dir = self.dir.join(".git");
            let mut files = BTreeMap::new();
            let mut dirs = vec![self.dir.clone()];
            while let Some(dir) = dirs.pop() {
                for e in fs::read_dir(dir).unwrap() {
                    let e = e.unwrap();
                    if e.path() == git_dir {
                    } else if e.file_type().unwrap().is_dir() {
                        dirs.push(e.path());
                    } else {
                        let rel = rel(&self.dir, &e.path());
                        files.insert(rel, fs::read(e.path()).unwrap());
                    }
                }
            }
            let packets = packet::packet_files(&git_dir)
                .into_iter()
                .map(|p| (rel(&git_dir.join(packet::DIR), &p), fs::read(p).unwrap()))
                .collect();
            let merge = oplog::STATE_FILES
                .iter()
                .chain([&oplog::MERGE_RUN])
                .filter_map(|n| Some(((*n).to_owned(), fs::read(git_dir.join(n)).ok()?)))
                .collect();
            let branch = self.try_git(&["symbolic-ref", "-q", "HEAD"]).stdout;
            let branch = String::from_utf8(branch).unwrap().trim().to_owned();
            State {
                branch: (!branch.is_empty()).then_some(branch),
                head: self.git(&["rev-parse", "HEAD"]).trim().to_owned(),
                heads: self.git(&["for-each-ref", "refs/heads"]),
                index: self.git(&["ls-files", "--stage", "-z"]),
                status: self.git(&["status", "--porcelain=v2", "-z", "-uall"]),
                files,
                merge,
                packets,
            }
        }

        /// What a command that changes nothing must leave alone besides
        /// [`State`]: the index's bytes and every ref.
        fn raw(&self) -> (Vec<u8>, String) {
            let index = fs::read(self.dir.join(".git/index")).unwrap();
            (index, self.git(&["for-each-ref"]))
        }

        /// (ref, commit) of each op, newest first.
        fn log(&self) -> Log {
            self.git(&[
                "for-each-ref",
                "--sort=-refname",
                "--format=%(refname) %(objectname)",
                oplog::REF_PREFIX,
            ])
            .lines()
            .map(|l| {
                let (name, commit) = l.split_once(' ').unwrap();
                (name.to_owned(), commit.to_owned())
            })
            .collect()
        }

        fn edit(&self, edit: &Edit) {
            let name = edit.0;
            let path = self.dir.join(name);
            let old = fs::read(&path).ok();
            match (&edit.1, old) {
                (Change::Write(n), _) => {
                    let text = match name {
                        "app.py" => app(*n, 1),
                        "b.py" => B.replace('1', &n.to_string()),
                        _ => format!("text {n}\n"),
                    };
                    self.write(name, text);
                }
                (Change::Garbage(bytes), _) => self.write(name, bytes),
                // Same size, other content: only a careful stat sees it.
                (Change::Flip(at), Some(mut old)) if !old.is_empty() => {
                    let i = at.index(old.len());
                    old[i] ^= 1;
                    self.write(name, old);
                }
                (Change::Truncate(at), Some(mut old)) => {
                    old.truncate(at.index(old.len() + 1));
                    self.write(name, old);
                }
                (Change::Delete, Some(_)) if name != NOTE => fs::remove_file(path).unwrap(),
                // Fails for a name git doesn't know; then nothing changes.
                (Change::Stage, _) if name != NOTE => {
                    self.try_git(&["add", "--", name]);
                }
                _ => {}
            }
        }

        /// Replaces the `refs` blob of the newest op's snapshot.
        fn damage(&self, bytes: &DamagedRefs) {
            let (refname, _) = self.log().swap_remove(0);
            let old = self.git(&["cat-file", "blob", &format!("{refname}:refs")]);
            let bytes = match bytes {
                DamagedRefs::Truncated(n) => old.as_bytes()[..*n].to_vec(),
                DamagedRefs::Garbage(bytes) => bytes.clone(),
            };
            let blob = self.git_in(&["hash-object", "-w", "--stdin"], &bytes);
            let tree: String = self
                .git(&["ls-tree", &refname])
                .lines()
                .map(|l| match l.split_once('\t') {
                    Some((_, "refs")) => format!("100644 blob {blob}\trefs\n"),
                    _ => format!("{l}\n"),
                })
                .collect();
            let tree = self.git_in(&["mktree"], tree.as_bytes());
            let commit = self.git(&["commit-tree", "-m", "yonk op: bad", &tree]);
            self.git(&["update-ref", &refname, commit.trim()]);
        }
    }

    fn rel(top: &Path, path: &Path) -> String {
        path.strip_prefix(top).unwrap().to_str().unwrap().to_owned()
    }

    type Log = Vec<(String, String)>;
    type Files = BTreeMap<String, Vec<u8>>;

    /// Everything an undo restores.
    #[derive(Clone, Debug, PartialEq)]
    struct State {
        branch: Option<String>,
        head: String,
        /// Every branch tip.
        heads: String,
        index: String,
        status: String,
        /// Every file on disk, ignored ones too.
        files: Files,
        /// The merge state files and the cross-file record.
        merge: Files,
        packets: Files,
    }

    impl State {
        /// Paths by what `git status` says: staged, unstaged, untracked.
        fn has(&self, kind: &str) -> bool {
            self.status.split('\0').any(|l| match kind {
                "staged" => l.starts_with("1 ") && !l.starts_with("1 ."),
                "unstaged" => l.starts_with("1 ") && l.as_bytes()[3] != b'.',
                "conflict" => l.starts_with("u "),
                _ => unreachable!("{kind}"),
            })
        }

        fn untracked(&self, path: &str) -> bool {
            self.status.split('\0').any(|l| l == format!("? {path}"))
        }
    }

    /// (action, path) for each entry that differs, as the plan names it.
    fn changes(from: &Files, to: &Files, gone: &str) -> BTreeSet<(String, String)> {
        let paths: BTreeSet<&String> = from.keys().chain(to.keys()).collect();
        paths
            .into_iter()
            .filter(|p| from.get(*p) != to.get(*p))
            .map(|p| {
                let action = match (from.get(p), to.get(p)) {
                    (None, _) => "restore",
                    (_, None) => gone,
                    _ => "revert",
                };
                (action.to_owned(), p.clone())
            })
            .collect()
    }

    // --- the generator --------------------------------------------------------

    /// An untracked file every snapshot holds: edited, never staged or deleted.
    const NOTE: &str = "note.txt";

    #[derive(Clone, Debug)]
    enum Change {
        Write(u8),
        Garbage(Vec<u8>),
        Flip(Index),
        Truncate(Index),
        Delete,
        Stage,
    }

    #[derive(Clone, Debug)]
    struct Edit(&'static str, Change);

    #[derive(Clone, Debug)]
    enum Step {
        /// `save`, or a refused, no-op or dry-run one; `resolve` likewise.
        Command(Vec<&'static str>),
        /// `undo N`, N taken modulo the log's length.
        Undo(Index),
    }

    #[derive(Clone, Debug)]
    enum DamagedRefs {
        /// Under 40 bytes, so no whole commit id is left.
        Truncated(usize),
        Garbage(Vec<u8>),
    }

    #[derive(Clone, Debug)]
    enum Ending {
        Plain,
        /// `note.txt` becomes ignored and changes: undo may not overwrite it.
        Ignored,
        Damaged(DamagedRefs),
    }

    #[derive(Clone, Debug)]
    struct Case {
        conflict: bool,
        detached: bool,
        dirty: Vec<Edit>,
        steps: Vec<(Vec<Edit>, Step)>,
        last: Index,
        ending: Ending,
    }

    fn edit() -> impl Strategy<Value = Edit> {
        let name = prop_oneof![
            1 => Just("app.py"),
            4 => Just("b.py"),
            3 => Just("d/c.txt"),
            2 => Just(NOTE),
            2 => Just("new.py"),
            2 => Just("d/é ü.txt"),
        ];
        let change = prop_oneof![
            5 => (2u8..9).prop_map(Change::Write),
            1 => prop::collection::vec(0x80u8..=0xff, 1..40).prop_map(Change::Garbage),
            2 => any::<Index>().prop_map(Change::Flip),
            1 => any::<Index>().prop_map(Change::Truncate),
            1 => Just(Change::Delete),
            4 => Just(Change::Stage),
        ];
        (name, change).prop_map(|(n, c)| Edit(n, c))
    }

    fn step(conflict: bool) -> impl Strategy<Value = Step> {
        // Without a conflict, only the refused `resolve`s below.
        let resolve = u32::from(conflict);
        let command = prop_oneof![
            6 => Just(vec!["save", "fix: it"]),
            2 => Just(vec!["save", "fix: staged", "--staged"]),
            1 => Just(vec!["--dry-run", "save", "fix: dry"]),
            4 * resolve => Just(vec!["resolve", "app.py::total", "--take", "ours"]),
            4 * resolve => Just(vec!["resolve", "app.py::area", "--take", "theirs"]),
            4 * resolve => Just(vec!["resolve", "app.py", "c1=ours"]),
            resolve => Just(vec!["--dry-run", "resolve", "app.py::total", "--take", "ours"]),
            1 => Just(vec!["resolve", "app.py::nope", "--take", "ours"]),
            1 => Just(vec!["resolve", "app.py", "c1=def ("]),
        ];
        prop_oneof![
            3 => command.prop_map(Step::Command),
            1 => any::<Index>().prop_map(Step::Undo),
        ]
    }

    fn case() -> impl Strategy<Value = Case> {
        let garbage = prop::collection::vec(any::<u8>(), 0..80)
            .prop_filter("no `branch` line", |b| !b.starts_with(b"branch "));
        let ending = prop_oneof![
            1 => Just(Ending::Plain),
            2 => Just(Ending::Ignored),
            1 => (0usize..40).prop_map(|n| Ending::Damaged(DamagedRefs::Truncated(n))),
            1 => garbage.prop_map(|b| Ending::Damaged(DamagedRefs::Garbage(b))),
        ];
        (any::<bool>(), prop::bool::weighted(0.25), ending).prop_flat_map(
            |(conflict, detached, ending)| {
                (
                    prop::collection::vec(edit(), 1..5),
                    prop::collection::vec(
                        (prop::collection::vec(edit(), 0..3), step(conflict)),
                        2..6,
                    ),
                    any::<Index>(),
                )
                    .prop_map(move |(dirty, steps, last)| Case {
                        conflict,
                        detached,
                        dirty,
                        steps,
                        last,
                        ending: ending.clone(),
                    })
            },
        )
    }

    // --- the model ------------------------------------------------------------

    const REACHED: [&str; 12] = [
        "save undone",
        "resolve undone",
        "redo",
        "N > 1",
        "edit after the command",
        "staged",
        "unstaged",
        "untracked",
        "conflict restored",
        "dry-run command",
        "ignored file refused",
        "damaged snapshot refused",
    ];

    struct Seen(BTreeMap<&'static str, AtomicU32>);

    impl Seen {
        fn count(&self, key: &str, hit: bool) {
            self.0[key].fetch_add(u32::from(hit), Ordering::Relaxed);
        }
    }

    /// A repository, and per op commit the state it was recorded in.
    struct Model<'a> {
        repo: Repo,
        states: BTreeMap<String, State>,
        /// The state the last command left.
        left: State,
        seen: &'a Seen,
    }

    impl Model<'_> {
        /// Runs `save` or `resolve`: it adds at most one op, and once it
        /// changed something the newest op holds the state before it.
        fn command(&mut self, args: &[&str]) {
            let (before, log) = (self.repo.state(), self.repo.log());
            self.repo.yonk(args);
            let (now, new_log) = (self.repo.state(), self.repo.log());
            if args[0] == "--dry-run" {
                assert_eq!(now, before, "{args:?}");
                assert_eq!(new_log, log, "{args:?}");
                self.seen.count("dry-run command", true);
            } else if new_log != log {
                assert_eq!(new_log[1..], log, "{args:?} adds one op");
                self.states.insert(new_log[0].1.clone(), before);
            } else if now != before {
                // Not recorded again: the newest op is that state already.
                let newest = log.first().expect("an undo point");
                assert_eq!(self.states[&newest.1], before, "{args:?}");
            }
            self.left = now;
        }

        /// Runs `undo n` (after its dry run and `--list`), which must restore
        /// the state recorded in the `n`th newest op and name what changes.
        fn undo(&mut self, n: usize) {
            let (before, raw, log) = (self.repo.state(), self.repo.raw(), self.repo.log());
            let to = self.states[&log[n - 1].1].clone();
            let n_arg = n.to_string();

            let list = self.repo.json(&["undo", "--list", "--json"]);
            let doc = self.repo.json(&["--dry-run", "undo", &n_arg, "--json"]);
            let text = self.repo.yonk(&["--dry-run", "undo", &n_arg]);
            assert_eq!(self.repo.raw(), raw, "a dry run or --list wrote");
            assert_eq!(self.repo.state(), before, "a dry run or --list wrote");
            let ops = list["ops"].as_array().unwrap();
            let commits: Vec<&str> = ops.iter().map(|o| o["commit"].as_str().unwrap()).collect();
            let want: Vec<&str> = log.iter().map(|(_, c)| c.as_str()).collect();
            assert_eq!(commits, want);
            self.check_plan(&doc["plan"], &before, &to);

            let done = self.repo.yonk(&["undo", &n_arg]);
            assert_eq!(done.code, 0, "{}", done.err);
            assert_eq!(self.repo.state(), to, "undo {n}\n{}", done.out);
            let new_log = self.repo.log();
            assert_eq!(new_log[1..], log[n..], "undo {n} drops {n} and adds one");
            let packets = changes(&before.packets, &to.packets, "clear")
                .into_iter()
                .map(|(a, p)| (a, p.trim_end_matches(".json").to_owned()));
            for (verb, path) in changes(&before.files, &to.files, "delete")
                .into_iter()
                .chain(packets)
            {
                // Packets have no `revert` verb: an old one is restored.
                let lines = [
                    format!("    {verb:<8}{path}"),
                    format!("    restore {path}"),
                ];
                let lines = &lines[..if verb == "revert" { 2 } else { 1 }];
                for out in [&text.out, &done.out] {
                    assert!(
                        out.lines().any(|l| lines.iter().any(|w| w == l)),
                        "{lines:?} not in\n{out}"
                    );
                }
            }

            let undone = |name: &str| ops[..n].iter().any(|o| o["command"] == name);
            let differ = before != to;
            let seen = self.seen;
            seen.count("save undone", differ && undone("save"));
            seen.count("resolve undone", differ && undone("resolve"));
            seen.count("redo", differ && ops[n - 1]["command"] == "undo");
            seen.count("N > 1", differ && n > 1);
            seen.count("edit after the command", before != self.left);
            let index = before.index != to.index;
            let files = before.files != to.files;
            seen.count("staged", index && to.has("staged"));
            seen.count("unstaged", (index || files) && to.has("unstaged"));
            let mut paths = before.files.keys().chain(to.files.keys());
            seen.count(
                "untracked",
                paths.any(|p| {
                    before.files.get(p) != to.files.get(p)
                        && (before.untracked(p) || to.untracked(p))
                }),
            );
            seen.count(
                "conflict restored",
                to.has("conflict") && !before.has("conflict"),
            );
            self.states.insert(new_log[0].1.clone(), before);
            self.left = to;
        }

        /// The dry run's plan is exactly the difference between two states.
        fn check_plan(&self, plan: &Value, from: &State, to: &State) {
            let named = |key: &str| -> BTreeSet<(String, String)> {
                let field = |v: &Value, k: &str| v[k].as_str().unwrap().to_owned();
                let all = plan[key].as_array().unwrap().iter();
                all.map(|v| (field(v, "action"), field(v, "path")))
                    .collect()
            };
            assert_eq!(named("files"), changes(&from.files, &to.files, "delete"));
            let packets: BTreeSet<_> = changes(&from.packets, &to.packets, "clear")
                .into_iter()
                .map(|(action, path)| {
                    let action = if action == "revert" {
                        "restore"
                    } else {
                        &action
                    };
                    let path = path.strip_suffix(".json").unwrap();
                    (action.to_owned(), path.to_owned())
                })
                .collect();
            assert_eq!(named("conflict_packets"), packets);
            let mut merge = BTreeSet::new();
            for (key, action) in [("state_removed", "remove"), ("state_restored", "restore")] {
                for name in plan[key].as_array().unwrap() {
                    merge.insert((action.to_owned(), name.as_str().unwrap().to_owned()));
                }
            }
            let want: BTreeSet<_> = changes(&from.merge, &to.merge, "remove")
                .into_iter()
                .map(|(a, p)| (if a == "revert" { "restore".into() } else { a }, p))
                .collect();
            assert_eq!(merge, want);
            for (key, state) in [("head_from", from), ("head_to", to)] {
                assert_eq!(plan[key]["branch"], json!(state.branch));
                assert_eq!(plan[key]["head"], json!(state.head));
            }
            if from.index != to.index {
                assert_eq!(plan["index_changes"], true);
            }
            assert_eq!(plan["noop"], from == to, "{plan}");
            assert_eq!(plan["kept"], json!([]));
        }

        /// `undo` (and its dry run) exits 2 with `why` and changes nothing.
        fn refused(&self, args: &[&str], why: &str) {
            let (before, raw) = (self.repo.state(), self.repo.raw());
            for dry in [true, false] {
                let mut all = if dry { vec!["--dry-run"] } else { vec![] };
                all.extend(args);
                let d = self.repo.yonk(&all);
                assert_eq!(d.code, 2, "{all:?}: {}", d.out);
                assert!(d.err.contains(why), "{all:?}: {}", d.err);
                assert_eq!(self.repo.state(), before, "{all:?}");
                assert_eq!(self.repo.raw(), raw, "{all:?}");
            }
        }

        fn undo_any(&mut self, at: &Index) {
            match self.repo.log().len() {
                0 => self.refused(&["undo"], "cannot undo 1"),
                len => self.undo(at.index(len) + 1),
            }
        }
    }

    fn check(case: &Case, seen: &Seen) {
        let repo = Repo::new(case.conflict, case.detached);
        case.dirty.iter().for_each(|e| repo.edit(e));
        let mut m = Model {
            left: repo.state(),
            repo,
            states: BTreeMap::new(),
            seen,
        };
        for (edits, step) in &case.steps {
            edits.iter().for_each(|e| m.repo.edit(e));
            match step {
                Step::Command(args) => m.command(args),
                Step::Undo(at) => m.undo_any(at),
            }
        }
        // Every case undoes something and redoes it, when anything was logged.
        m.undo_any(&case.last);
        let len = m.repo.log().len();
        if len == 0 {
            return;
        }
        m.undo(1);
        m.refused(&["undo", &(len + 1).to_string()], "cannot undo");
        match &case.ending {
            Ending::Plain => {}
            Ending::Ignored => {
                let exclude = m.repo.dir.join(".git/info/exclude");
                fs::create_dir_all(exclude.parent().unwrap()).unwrap();
                fs::write(&exclude, format!("{NOTE}\n")).unwrap();
                m.repo.write(NOTE, "precious\n");
                m.refused(&["undo"], "the ignored `note.txt`");
                fs::remove_file(&exclude).unwrap();
                m.undo(1);
                assert_ne!(m.repo.state().files[NOTE], b"precious\n");
                m.undo(1);
                assert_eq!(m.repo.state().files[NOTE], b"precious\n");
                seen.count("ignored file refused", true);
            }
            Ending::Damaged(bytes) => {
                m.repo.damage(bytes);
                m.refused(&["undo"], "op snapshot");
                seen.count("damaged snapshot refused", true);
            }
        }
    }

    /// 24 cases, not 256: each builds a repository and spawns hundreds of
    /// processes (this binary as `yonk`, and git). `PROPTEST_CASES` overrides.
    #[test]
    fn undo_restores_the_state_before_a_command_and_undo_again_redoes_it() {
        let config = config(24);
        let least = (config.cases / 12).max(1);
        let seen = Seen(REACHED.map(|k| (k, AtomicU32::new(0))).into());
        run_sharded(&config, case, |case| check(&case, &seen));
        println!("{:?}", seen.0);
        for (key, n) in &seen.0 {
            let n = n.load(Ordering::Relaxed);
            assert!(n >= least, "{key}: {n}, want at least {least}");
        }
    }

    // --- the pure parts -------------------------------------------------------

    fn text() -> impl Strategy<Value = String> {
        let chars = prop::collection::vec(any::<char>(), 0..12).prop_map(String::from_iter);
        let known = prop::sample::select(vec!["", "refs/heads/main", "refs/heads/", "é.json"]);
        prop_oneof![3 => chars, 1 => known.prop_map(str::to_owned)]
    }

    fn op() -> impl Strategy<Value = Op> {
        (any::<u64>(), text(), text(), text(), any::<u64>()).prop_map(
            |(seq, refname, commit, command, time)| Op {
                seq,
                refname,
                commit,
                command,
                time,
            },
        )
    }

    fn head() -> impl Strategy<Value = HeadState> {
        let field = || prop::option::of(text());
        (field(), field(), any::<bool>()).prop_map(|(branch, head, rebase)| HeadState {
            branch,
            head,
            rebase,
        })
    }

    fn any_plan() -> impl Strategy<Value = Plan> {
        let paths = || {
            let status = prop::sample::select(vec!['A', 'M', 'D', 'T']);
            prop::collection::vec((status, text()), 0..5)
        };
        let names = || prop::collection::vec(text(), 0..3);
        (
            (op(), prop::collection::vec(op(), 0..4), head(), head()),
            (paths(), paths(), names(), names(), names()),
            (any::<bool>(), any::<bool>()),
        )
            .prop_map(
                |(
                    (target, undone, from, to),
                    (files, packets, kept, state_removed, state_restored),
                    (index_changes, quits_rebase),
                )| Plan {
                    target,
                    undone,
                    from,
                    to,
                    files,
                    kept,
                    index_changes,
                    state_removed,
                    state_restored,
                    quits_rebase,
                    packets,
                },
            )
    }

    #[derive(Parser)]
    struct UndoCli {
        #[command(flatten)]
        args: UndoArgs,
    }

    /// Any plan and log print without a panic and name every path; `N` is
    /// 1 to 50 or a usage error.
    #[test]
    fn any_plan_prints_every_path_and_any_n_parses_or_is_refused() {
        let n = prop_oneof![
            (-5i64..60).prop_map(|n| n.to_string()),
            any::<i64>().prop_map(|n| n.to_string()),
            text(),
        ];
        let config = config(256);
        let least = (config.cases / 12).max(1);
        let (accepted, refused, listed) = (AtomicU32::new(0), AtomicU32::new(0), AtomicU32::new(0));
        run_sharded(
            &config,
            || (any_plan(), any::<u64>(), n.clone()),
            |(plan, now, n)| {
                let mut out = String::new();
                plan_text(&plan, &mut out);
                let doc = document(false, true, false, &plan.undone, Some(&plan));
                let doc: Value = serde_json::from_str(&doc.to_string()).unwrap();
                for (key, want) in [("files", &plan.files), ("conflict_packets", &plan.packets)] {
                    let got = doc["plan"][key].as_array().unwrap();
                    assert_eq!(got.len(), want.len());
                    for (got, (_, path)) in got.iter().zip(want) {
                        let path = match key {
                            "files" => path,
                            _ => path.strip_suffix(".json").unwrap_or(path),
                        };
                        let action = got["action"].as_str().unwrap();
                        assert_eq!(got["path"], path);
                        let line = format!("    {action:<8}{path}\n");
                        assert!(out.contains(&line), "{line:?} not in {out:?}");
                    }
                }
                listed.fetch_add(u32::from(!plan.files.is_empty()), Ordering::Relaxed);

                let mut out = String::new();
                list_text(&plan.undone, now, &mut out);
                assert!(plan.undone.iter().all(|op| out.contains(&op.command)));
                assert!(age(now, plan.target.time).ends_with(" ago"));
                let head = plan.to.head;
                assert!(head.is_none() || head.as_deref().unwrap().starts_with(short(&head)));

                let want = n.parse::<i64>().ok().filter(|n| (1..=50).contains(n));
                let got = UndoCli::try_parse_from(["undo", "--", &n]).ok();
                assert_eq!(got.map(|c| i64::from(c.args.n)), want, "{n:?}");
                let hit = if want.is_some() { &accepted } else { &refused };
                hit.fetch_add(1, Ordering::Relaxed);
            },
        );
        for (key, n) in [
            ("accepted", accepted),
            ("refused", refused),
            ("listed", listed),
        ] {
            let n = n.into_inner();
            assert!(n >= least, "{key}: {n}, want at least {least}");
        }
    }
}
