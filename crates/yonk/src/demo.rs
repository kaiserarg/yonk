//! `yonk demo`: a short terminal demo of parallel agents merging with git
//! versus Yonk, recordable as a launch GIF.
//!
//! It builds two identical throwaway repositories in a temp directory, one
//! plain and one with yonk registered as the merge driver (pointing at this
//! very binary), replays eight scripted agent branches in each, and merges
//! them one by one into `main`. Every merge is a real `git merge`; only the
//! pauses between steps are staged (`--speed`). A merge that stops with
//! conflicts is counted and aborted, the way an agent would hand it back.
//!
//! After each clean Yonk merge the semantic checks ([`yonk_core::checks`])
//! run over the files the merge touched, which catches the one break the
//! scenario hides: agent 7 renames `formatPrice` while agent 8 adds a new
//! file that still calls it. Git merges that silently.
//!
//! Offline and self-contained: no network, no API keys, no user git config
//! (global and system config are switched off for every git call). The temp
//! directory is removed when the demo ends, also on error.

use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Output, Stdio};
use std::time::Duration;

use crate::goose;
use anyhow::{bail, Context, Result};
use clap::Args;
use yonk_core::checks::{check_merge_in, FileVersions, Finding, RepoFiles};

#[derive(Args, Debug)]
pub struct DemoArgs {
    /// Playback speed: 2 is twice as fast, 0.5 half as fast. Only the pauses
    /// change; the merges are real either way.
    #[arg(long, default_value_t = 1.0, value_parser = parse_speed)]
    speed: f64,
    /// Plain output without colors (also when NO_COLOR is set, stdout is
    /// not a terminal, or in agent output mode).
    #[arg(long)]
    no_color: bool,
}

pub fn run(args: DemoArgs) -> Result<ExitCode> {
    let color = !args.no_color && crate::agent_out::color();
    let mut out = std::io::stdout().lock();
    let mut ui = Ui {
        out: &mut out,
        color,
        speed: args.speed,
    };
    let score = play(&mut ui)?;
    ui.summary(&score)?;
    Ok(ExitCode::SUCCESS)
}

fn parse_speed(s: &str) -> Result<f64, String> {
    match s.trim().parse::<f64>() {
        Ok(v) if v.is_finite() && v > 0.0 => Ok(v),
        _ => Err(format!("{s:?} is not a positive number")),
    }
}

// ---------------------------------------------------------------------------
// The scenario

/// One scripted change to a file of the base tree.
enum Edit {
    /// Append text to the end of the file.
    Append(&'static str, &'static str),
    /// Replace every occurrence of a string in the file.
    Replace(&'static str, &'static str, &'static str),
    /// Create a new file.
    Create(&'static str, &'static str),
}

struct Agent {
    /// The file the row shows.
    file: &'static str,
    /// What the agent did, in a few words.
    change: &'static str,
    edits: &'static [Edit],
}

const BASE: &[(&str, &str)] = &[
    (
        "src/format.ts",
        r#"export function formatPrice(cents: number): string {
  return `$${(cents / 100).toFixed(2)}`;
}

export function formatName(first: string, last: string): string {
  return `${first} ${last}`.trim();
}
"#,
    ),
    (
        "src/cart.ts",
        r#"import { formatPrice } from "./format";

export interface Item {
  name: string;
  cents: number;
  qty: number;
}

export function cartSummary(items: Item[]): string {
  return `${items.length} items, ${formatPrice(subtotal(items))}`;
}

export function subtotal(items: Item[]): number {
  return items.reduce((sum, i) => sum + i.cents * i.qty, 0);
}
"#,
    ),
    (
        "src/users.py",
        r#"def find_user(users, user_id):
    for user in users:
        if user["id"] == user_id:
            return user
    return None
"#,
    ),
];

/// Eight agents working in parallel from the same base. Pairs of them append
/// a function to the same file (a line-level conflict, an entity-level clean
/// merge); agents 7 and 8 together hide a semantic break.
const AGENTS: &[Agent] = &[
    Agent {
        file: "cart.ts",
        change: "+ applyCoupon()",
        edits: &[Edit::Append(
            "src/cart.ts",
            "
export function applyCoupon(cents: number, percentOff: number): number {
  return Math.round(cents * (1 - percentOff / 100));
}
",
        )],
    },
    Agent {
        file: "cart.ts",
        change: "+ removeItem()",
        edits: &[Edit::Append(
            "src/cart.ts",
            "
export function removeItem(items: Item[], name: string): Item[] {
  return items.filter((i) => i.name !== name);
}
",
        )],
    },
    Agent {
        file: "format.ts",
        change: "+ formatPercent()",
        edits: &[Edit::Append(
            "src/format.ts",
            "
export function formatPercent(ratio: number): string {
  return `${Math.round(ratio * 100)}%`;
}
",
        )],
    },
    Agent {
        file: "format.ts",
        change: "+ formatDate()",
        edits: &[Edit::Append(
            "src/format.ts",
            "
export function formatDate(d: Date): string {
  return d.toISOString().slice(0, 10);
}
",
        )],
    },
    Agent {
        file: "users.py",
        change: "+ deactivate_user()",
        edits: &[Edit::Append(
            "src/users.py",
            "

def deactivate_user(user):
    user[\"active\"] = False
    return user
",
        )],
    },
    Agent {
        file: "users.py",
        change: "+ rename_user()",
        edits: &[Edit::Append(
            "src/users.py",
            "

def rename_user(user, name):
    user[\"name\"] = name
    return user
",
        )],
    },
    Agent {
        file: "format.ts",
        change: "~ rename formatPrice -> formatMoney",
        edits: &[
            Edit::Replace("src/format.ts", "formatPrice", "formatMoney"),
            Edit::Replace("src/cart.ts", "formatPrice", "formatMoney"),
        ],
    },
    Agent {
        file: "receipt.ts",
        change: "+ receiptLine() (calls formatPrice)",
        edits: &[Edit::Create(
            "src/receipt.ts",
            r#"import { formatPrice } from "./format";
import { Item } from "./cart";

export function receiptLine(item: Item): string {
  return `${item.qty} x ${item.name}  ${formatPrice(item.cents * item.qty)}`;
}
"#,
        )],
    },
];

fn branch(i: usize) -> String {
    format!("agent-{}", i + 1)
}

// ---------------------------------------------------------------------------
// Running it

/// Final tallies.
#[derive(Debug, Default, PartialEq, Eq)]
struct Score {
    git_conflicts: usize,
    git_stopped: usize,
    yonk_conflicts: usize,
    yonk_stopped: usize,
    /// Findings Yonk's checks reported after its merges.
    yonk_flagged: usize,
    /// Of those, the ones whose branch git merged cleanly (silently).
    git_silent: usize,
}

/// How one merge ended.
enum Merged {
    Clean,
    /// Stopped with this many conflict hunks (the merge was aborted).
    Conflict(usize),
}

fn play(ui: &mut Ui) -> Result<Score> {
    let git_bin = git_version().context("yonk demo needs git on PATH")?;
    let exe = std::env::current_exe().context("locating the yonk binary")?;
    let tmp = TempDir::new()?;
    ui.intro(&git_bin)?;

    let plain = Repo::create(&tmp, "with-git", None)?;
    let yonk = Repo::create(&tmp, "with-yonk", Some(&exe))?;

    ui.header()?;
    let mut score = Score::default();
    for i in 0..AGENTS.len() {
        let name = branch(i);
        ui.row_start(i)?;

        ui.pause(350);
        let g = plain.merge(&name)?;
        if let Merged::Conflict(n) = g {
            score.git_conflicts += n;
            score.git_stopped += 1;
        }
        ui.cell(&g, 0, 14)?;

        ui.pause(350);
        let before = yonk.rev("HEAD")?;
        let y = yonk.merge(&name)?;
        let findings = match y {
            Merged::Clean => yonk.check(&before, &name)?,
            Merged::Conflict(n) => {
                score.yonk_conflicts += n;
                score.yonk_stopped += 1;
                Vec::new()
            }
        };
        score.yonk_flagged += findings.len();
        if matches!(g, Merged::Clean) {
            score.git_silent += findings.len();
        }
        ui.cell(&y, findings.len(), 20)?;
        ui.row_end(&score)?;
        for f in &findings {
            ui.finding(f)?;
        }
    }
    // `tmp` drops here: both repositories are removed.
    Ok(score)
}

fn git_version() -> Result<String> {
    let out = Command::new("git")
        .arg("--version")
        .stdin(Stdio::null())
        .output()?;
    if !out.status.success() {
        bail!("`git --version` failed");
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

/// A unique directory under the system temp dir, removed on drop.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> Result<Self> {
        let base = std::env::temp_dir();
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        for attempt in 0..100u32 {
            let p = base.join(format!(
                "yonk-demo-{}-{nanos}-{attempt}",
                std::process::id()
            ));
            match std::fs::create_dir(&p) {
                Ok(()) => return Ok(TempDir(p)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => {
                    return Err(e).with_context(|| format!("creating {}", p.display()));
                }
            }
        }
        bail!("could not create a temp directory in {}", base.display())
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// One demo repository, with git isolated from the user's configuration.
struct Repo {
    dir: PathBuf,
    /// An empty file used as the global git config.
    global: PathBuf,
}

impl Repo {
    /// Builds the base commit on `main` and one branch per agent. With
    /// `driver`, yonk at that path is the merge driver for every file.
    fn create(tmp: &TempDir, name: &str, driver: Option<&Path>) -> Result<Repo> {
        let dir = tmp.0.join(name);
        std::fs::create_dir(&dir).with_context(|| format!("creating {}", dir.display()))?;
        let global = tmp.0.join("gitconfig");
        std::fs::write(&global, "").context("writing the demo git config")?;
        let repo = Repo { dir, global };
        repo.ok(&["init", "-q", "-b", "main"])?;
        if let Some(exe) = driver {
            let cmd = format!("{} merge --marker-size %L %O %A %B %P", sh_quote(exe));
            repo.ok(&["config", "merge.yonk.name", "Yonk semantic merge"])?;
            repo.ok(&["config", "merge.yonk.driver", &cmd])?;
            // Outside the tree, so both repositories commit identical files.
            let info = repo.dir.join(".git/info");
            std::fs::create_dir_all(&info)?;
            std::fs::write(info.join("attributes"), "* merge=yonk\n")?;
        }
        for (path, text) in BASE {
            repo.write(path, text)?;
        }
        repo.commit("base: three files")?;
        for (i, agent) in AGENTS.iter().enumerate() {
            repo.ok(&["checkout", "-q", "-b", &branch(i), "main"])?;
            for edit in agent.edits {
                repo.apply(edit)?;
            }
            repo.commit(&format!("{}: {}", branch(i), agent.change))?;
        }
        repo.ok(&["checkout", "-q", "main"])?;
        Ok(repo)
    }

    fn git(&self, args: &[&str]) -> Result<Output> {
        Command::new("git")
            .current_dir(&self.dir)
            .args(args)
            .stdin(Stdio::null())
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", &self.global)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("GIT_OBJECT_DIRECTORY")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_CONFIG_PARAMETERS")
            .env_remove("GIT_CONFIG_COUNT")
            .env("GIT_AUTHOR_NAME", "yonk demo")
            .env("GIT_AUTHOR_EMAIL", "demo@yonk.invalid")
            .env("GIT_COMMITTER_NAME", "yonk demo")
            .env("GIT_COMMITTER_EMAIL", "demo@yonk.invalid")
            .env("GIT_AUTHOR_DATE", "2026-01-01T00:00:00Z")
            .env("GIT_COMMITTER_DATE", "2026-01-01T00:00:00Z")
            // The demo is not a real merge: keep it out of the user's stats.
            .env("YONK_STATS", "0")
            .output()
            .context("running git")
    }

    /// Runs git and returns stdout, or fails with git's stderr.
    fn ok(&self, args: &[&str]) -> Result<String> {
        let out = self.git(args)?;
        if !out.status.success() {
            bail!(
                "git {} failed: {}",
                args.join(" "),
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    fn write(&self, rel: &str, text: &str) -> Result<()> {
        let p = self.dir.join(rel);
        if let Some(parent) = p.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&p, text).with_context(|| format!("writing {}", p.display()))
    }

    fn read(&self, rel: &str) -> Result<String> {
        let p = self.dir.join(rel);
        std::fs::read_to_string(&p).with_context(|| format!("reading {}", p.display()))
    }

    fn apply(&self, edit: &Edit) -> Result<()> {
        match *edit {
            Edit::Append(path, text) => {
                let old = self.read(path)?;
                self.write(path, &format!("{old}{text}"))
            }
            Edit::Replace(path, from, to) => {
                let old = self.read(path)?;
                self.write(path, &old.replace(from, to))
            }
            Edit::Create(path, text) => self.write(path, text),
        }
    }

    fn commit(&self, msg: &str) -> Result<()> {
        self.ok(&["add", "-A"])?;
        self.ok(&["commit", "-q", "--no-verify", "-m", msg])?;
        Ok(())
    }

    fn rev(&self, name: &str) -> Result<String> {
        Ok(self
            .ok(&["rev-parse", "--verify", name])?
            .trim()
            .to_string())
    }

    /// Merges `branch` into the checked-out `main`. A conflicted merge is
    /// counted and aborted.
    fn merge(&self, branch: &str) -> Result<Merged> {
        let out = self.git(&["merge", "-q", "--no-ff", "--no-edit", branch])?;
        if out.status.success() {
            return Ok(Merged::Clean);
        }
        let unmerged = self.ok(&["diff", "--name-only", "--diff-filter=U"])?;
        let files: Vec<&str> = unmerged.lines().filter(|l| !l.is_empty()).collect();
        if files.is_empty() {
            bail!(
                "git merge {branch} failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            );
        }
        let mut hunks = 0;
        for f in &files {
            // A conflicted file without markers (e.g. modify/delete) still counts once.
            let text = std::fs::read_to_string(self.dir.join(f)).unwrap_or_default();
            hunks += count_conflicts(&text).max(1);
        }
        self.ok(&["merge", "--abort"])?;
        Ok(Merged::Conflict(hunks))
    }

    /// Semantic checks over the merge commit at HEAD, whose first parent is
    /// `ours` and whose second is `theirs`.
    fn check(&self, ours: &str, theirs: &str) -> Result<Vec<Finding>> {
        let base = self.ok(&["merge-base", ours, theirs])?.trim().to_string();
        let mut paths = BTreeSet::new();
        for side in [ours, theirs] {
            let names = self.ok(&["diff", "--name-only", &base, side])?;
            paths.extend(names.lines().filter(|l| !l.is_empty()).map(str::to_string));
        }
        let mut texts = Vec::with_capacity(paths.len());
        for p in &paths {
            let v = |rev: &str| self.show(rev, p);
            texts.push((p.as_str(), [v(&base), v(ours), v(theirs), v("HEAD")]));
        }
        let files: Vec<FileVersions> = texts
            .iter()
            .map(|(path, [b, o, t, m])| FileVersions {
                path,
                base: b,
                ours: o,
                theirs: t,
                merged: m,
            })
            .collect();
        // Files neither side changed (a `go.mod`, an imported decorator
        // module) come from ours' tree, as in `yonk check`.
        let repo = RepoTree {
            repo: self,
            rev: ours,
            merged: "HEAD",
            skip: &paths,
        };
        Ok(check_merge_in(&files, &repo))
    }

    /// A file at a revision; empty when it does not exist there.
    fn show(&self, rev: &str, path: &str) -> String {
        match self.git(&["show", &format!("{rev}:{path}")]) {
            Ok(out) if out.status.success() => String::from_utf8_lossy(&out.stdout).into_owned(),
            _ => String::new(),
        }
    }
}

/// One demo commit's tree as [`RepoFiles`], read with the demo's isolated
/// git: a path the merge changed (`skip`), a path git can't name, or any
/// git error reads as absent.
struct RepoTree<'a> {
    repo: &'a Repo,
    rev: &'a str,
    /// The merge commit, for which files the merge kept.
    merged: &'a str,
    skip: &'a BTreeSet<String>,
}

impl RepoTree<'_> {
    /// Git's output, `None` if it failed or is not UTF-8.
    fn ls(&self, args: &[&str]) -> Option<String> {
        let out = self.repo.git(args).ok()?;
        if !out.status.success() {
            return None;
        }
        String::from_utf8(out.stdout).ok()
    }
}

impl RepoFiles for RepoTree<'_> {
    fn files_named(&self, names: &[String]) -> Option<Vec<String>> {
        let args = [
            "ls-tree",
            "-r",
            "-z",
            "--full-tree",
            "--name-only",
            self.rev,
        ];
        let out = self.repo.git(&args).ok()?;
        if !out.status.success() {
            return None;
        }
        let tree = String::from_utf8(out.stdout).ok()?;
        let named = |p: &&str| names.iter().any(|n| p.rsplit('/').next() == Some(n));
        let paths = tree.split_terminator('\0').filter(named);
        Some(paths.map(str::to_owned).collect())
    }

    fn files_in(&self, dir: &str) -> Option<Vec<String>> {
        let skip = |p: &str| self.skip.contains(p);
        crate::gitread::files_in(dir, self.rev, &skip, |args| self.ls(args))
    }

    fn files_under(&self, dir: &str) -> Option<Vec<String>> {
        let skip = |p: &str| self.skip.contains(p);
        crate::gitread::files_under(dir, self.rev, &skip, |args| self.ls(args))
    }

    fn in_merged_tree(&self, paths: &[String]) -> Option<Vec<String>> {
        // The whole tree: asked for a path in a submodule, `ls-tree` says nothing.
        let tree = self.ls(&["ls-tree", "-r", "-z", "--full-tree", self.merged])?;
        let entries = tree
            .split_terminator('\0')
            .map(|entry| {
                // "<mode> <type> <id>\t<path>"
                let (meta, path) = entry.split_once('\t')?;
                Some((path, meta.split(' ').next()?))
            })
            .collect::<Option<Vec<_>>>()?;
        crate::bench::checked::files_among(paths, entries.into_iter())
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        paths
            .iter()
            .map(|p| {
                if p.is_empty() || p.contains(char::is_whitespace) || self.skip.contains(p) {
                    return None;
                }
                let spec = format!("{}:{p}", self.rev);
                let out = self.repo.git(&["cat-file", "blob", &spec]).ok()?;
                if !out.status.success() {
                    return None;
                }
                String::from_utf8(out.stdout).ok()
            })
            .collect()
    }
}

/// Conflict hunks in a merged text: lines that open a conflict.
fn count_conflicts(text: &str) -> usize {
    text.lines().filter(|l| l.starts_with("<<<<<<<")).count()
}

/// Quotes a path for the POSIX shell git runs merge drivers with.
fn sh_quote(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    format!("'{}'", s.replace('\'', r"'\''"))
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

// ---------------------------------------------------------------------------
// Output

struct Ui<'a> {
    out: &'a mut dyn Write,
    color: bool,
    speed: f64,
}

const GREEN: &str = "32";
const RED: &str = "31";
const YELLOW: &str = "33";
const BOLD: &str = "1";
const DIM: &str = "2";

impl Ui<'_> {
    fn paint(&self, code: &str, s: &str) -> String {
        if self.color {
            format!("\x1b[{code}m{s}\x1b[0m")
        } else {
            s.to_string()
        }
    }

    fn pause(&mut self, ms: u64) {
        let _ = self.out.flush();
        let secs = ms as f64 / 1000.0 / self.speed;
        if secs >= 0.001 {
            std::thread::sleep(Duration::from_secs_f64(secs.min(10.0)));
        }
    }

    fn intro(&mut self, git: &str) -> Result<()> {
        let title = self.paint(BOLD, "yonk demo");
        writeln!(
            self.out,
            "{title}: 8 agents edit the same 3 files in parallel, one branch each.\n\
             Every branch is merged into main twice: with plain git, and with Yonk\n\
             as the merge driver. Real merges ({git}), in a throwaway repo.\n"
        )?;
        self.pause(800);
        Ok(())
    }

    fn header(&mut self) -> Result<()> {
        let h = format!(
            "  {:<9}{:<12}{:<38}{:<14}{:<20}{}",
            "agent", "file", "change", "git", "yonk", "conflicts git/yonk"
        );
        let h = self.paint(DIM, &h);
        writeln!(self.out, "{h}")?;
        Ok(())
    }

    fn row_start(&mut self, i: usize) -> Result<()> {
        let a = &AGENTS[i];
        write!(self.out, "  {:<9}{:<12}{:<38}", branch(i), a.file, a.change)?;
        Ok(())
    }

    /// One result cell, padded to `width` before painting so escape codes
    /// do not skew the columns.
    fn cell(&mut self, m: &Merged, warnings: usize, width: usize) -> Result<()> {
        let (code, text) = match m {
            Merged::Conflict(n) => (RED, format!("x {}", plural(*n, "conflict", "conflicts"))),
            Merged::Clean if warnings > 0 => (
                YELLOW,
                format!("! clean, {}", plural(warnings, "warning", "warnings")),
            ),
            Merged::Clean => (GREEN, "ok clean".to_string()),
        };
        let padded = format!("{text:<width$}");
        let painted = self.paint(code, &padded);
        write!(self.out, "{painted}")?;
        Ok(())
    }

    fn row_end(&mut self, s: &Score) -> Result<()> {
        writeln!(self.out, "{} / {}", s.git_conflicts, s.yonk_conflicts)?;
        Ok(())
    }

    fn finding(&mut self, f: &Finding) -> Result<()> {
        let line = format!("           yonk flags {f}");
        let line = self.paint(YELLOW, &line);
        writeln!(self.out, "{line}")?;
        Ok(())
    }

    fn summary(&mut self, s: &Score) -> Result<()> {
        let n = AGENTS.len();
        let git = format!(
            "  git:  {} ({} of {n} merges stopped), {} merged silently",
            plural(s.git_conflicts, "conflict", "conflicts"),
            s.git_stopped,
            plural(s.git_silent, "semantic break", "semantic breaks"),
        );
        let yonk = format!(
            "  yonk: {} ({} of {n} merges stopped), {} flagged",
            plural(s.yonk_conflicts, "conflict", "conflicts"),
            s.yonk_stopped,
            plural(s.yonk_flagged, "semantic break", "semantic breaks"),
        );
        let git = self.paint(RED, &git);
        let yonk = self.paint(GREEN, &yonk);
        let title = self.paint(BOLD, "Result");
        let lines = [title, git, yonk];
        if self.color {
            // The result stands beside the logo, at about half its height.
            writeln!(self.out)?;
            for (i, goose) in goose::terminal().iter().enumerate() {
                let text = i.checked_sub(3).and_then(|i| lines.get(i));
                let text = text.map_or("", String::as_str);
                writeln!(self.out, "{}", format!("  {goose}  {text}").trim_end())?;
            }
        } else {
            writeln!(self.out, "\n{}", lines.join("\n"))?;
        }
        self.out.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_speed() {
        for (input, want) in [
            ("1", Some(1.0)),
            ("0.5", Some(0.5)),
            (" 4 ", Some(4.0)),
            ("0", None),
            ("-2", None),
            ("NaN", None),
            ("inf", None),
            ("fast", None),
            ("", None),
        ] {
            assert_eq!(parse_speed(input).ok(), want, "{input:?}");
        }
    }

    #[test]
    fn counts_conflict_hunks() {
        for (text, want) in [
            ("", 0),
            ("a\nb\n", 0),
            ("<<<<<<< ours\na\n=======\nb\n>>>>>>> theirs\n", 1),
            (
                "<<<<<<< a\n=======\n>>>>>>> b\nx\n<<<<<<< a\n=======\n>>>>>>> b\n",
                2,
            ),
            ("  <<<<<<< indented is not a marker\n", 0),
        ] {
            assert_eq!(count_conflicts(text), want, "{text:?}");
        }
    }

    #[test]
    fn the_result_has_the_goose_beside_it_only_in_color() {
        let score = Score {
            git_conflicts: 3,
            git_stopped: 3,
            git_silent: 1,
            yonk_flagged: 1,
            ..Score::default()
        };
        for color in [false, true] {
            let mut out = Vec::new();
            let mut ui = Ui {
                out: &mut out,
                color,
                speed: 1000.0,
            };
            ui.summary(&score).unwrap();
            let text = String::from_utf8(out).unwrap();
            assert_eq!(text.contains('█'), color, "{text}");
            assert_eq!(text.lines().count(), if color { 9 } else { 4 }, "{text}");
            for line in ["Result", "  git:  3 conflicts", "  yonk: 0 conflicts"] {
                assert!(text.contains(line), "{text}");
            }
        }
    }

    #[test]
    fn quotes_driver_paths_for_sh() {
        for (path, want) in [
            ("/usr/bin/yonk", "'/usr/bin/yonk'"),
            ("/a b/$HOME/yonk", "'/a b/$HOME/yonk'"),
            ("/it's/yonk", r"'/it'\''s/yonk'"),
        ] {
            assert_eq!(sh_quote(Path::new(path)), want);
        }
    }

    /// Bead yonk-4wex: the demo's check reads the repository's unchanged
    /// `go.mod`, so a Go import resolves exactly, as in `yonk check`: a
    /// call into the module's own `util` is flagged, one into another
    /// module's `util` is not (the suffix rule alone flagged both). Files
    /// the merge changed are never read from the tree.
    #[test]
    fn check_reads_unchanged_go_mod_from_the_repository() {
        for (imp, broken) in [
            ("example.com/m/util", true),
            ("github.com/other/util", false),
        ] {
            let tmp = TempDir::new().unwrap();
            let global = tmp.0.join("gitconfig");
            std::fs::write(&global, "").unwrap();
            let repo = Repo {
                dir: tmp.0.join("repo"),
                global,
            };
            std::fs::create_dir(&repo.dir).unwrap();
            repo.ok(&["init", "-q", "-b", "main"]).unwrap();
            let main = |body: &str| {
                format!(
                    "package main\n\nimport \"{imp}\"\n\nfunc Main() int {{\n\treturn {body}\n}}\n"
                )
            };
            repo.write("go.mod", "module example.com/m\n\ngo 1.22\n")
                .unwrap();
            repo.write(
                "util/util.go",
                "package util\n\nfunc F(a int) int {\n\treturn a\n}\n",
            )
            .unwrap();
            repo.write("cmd/main.go", &main("0")).unwrap();
            repo.commit("base").unwrap();
            repo.ok(&["checkout", "-q", "-b", "caller"]).unwrap();
            repo.write("cmd/main.go", &main("util.F(1)")).unwrap();
            repo.commit("caller").unwrap();
            repo.ok(&["checkout", "-q", "main"]).unwrap();
            repo.write(
                "util/util.go",
                "package util\n\nfunc F(a, b int) int {\n\treturn a + b\n}\n",
            )
            .unwrap();
            repo.commit("signature").unwrap();
            let before = repo.rev("HEAD").unwrap();
            assert!(matches!(repo.merge("caller").unwrap(), Merged::Clean));
            let findings = repo.check(&before, "caller").unwrap();
            let arity: Vec<&Finding> = findings
                .iter()
                .filter(|f| f.kind.label() == "arity-mismatch")
                .collect();
            assert_eq!(!arity.is_empty(), broken, "{imp}: {findings:#?}");
            if let Some(f) = arity.first() {
                assert_eq!(f.path.as_deref(), Some("cmd/main.go"));
            }

            // Changed paths and paths git can't name read as absent.
            let skip: BTreeSet<String> = ["util/util.go".to_string()].into();
            let tree = RepoTree {
                repo: &repo,
                rev: "HEAD",
                merged: "HEAD",
                skip: &skip,
            };
            let got = tree.read(&[
                "go.mod".into(),
                "util/util.go".into(),
                "missing.go".into(),
                "a b.go".into(),
                String::new(),
            ]);
            assert_eq!(
                got,
                vec![
                    Some("module example.com/m\n\ngo 1.22\n".to_string()),
                    None,
                    None,
                    None,
                    None
                ]
            );

            // A changed path is listed all the same: it is there, unread.
            let names = ["util.go", "go.mod", "til.go"].map(String::from);
            let listed = tree.files_named(&names).unwrap();
            assert_eq!(listed, ["go.mod", "util/util.go"]);
            assert_eq!(tree.files_named(&[]), Some(Vec::new()));
            // A directory's list leaves it out.
            for (dir, want) in [
                ("", vec!["go.mod".to_string()]),
                ("util", vec![]),
                ("cmd", vec!["cmd/main.go".to_string()]),
            ] {
                assert_eq!(tree.files_in(dir), Some(want), "{dir:?}");
            }
            for (dir, want) in [
                ("", &["cmd/main.go", "go.mod"][..]),
                ("util", &[]),
                ("cmd", &["cmd/main.go"]),
            ] {
                let mut files = tree.files_under(dir).unwrap();
                files.sort();
                assert_eq!(files, want, "{dir:?}");
            }
            let unknown = RepoTree {
                rev: "no-such-rev",
                ..tree
            };
            assert_eq!(unknown.files_named(&names), None);
            assert_eq!(unknown.files_in(""), None);
            assert_eq!(unknown.files_under(""), None);
        }
    }

    /// Theirs empties or deletes `a/page.txt` while ours embeds it. Only the
    /// merge commit's tree tells the two apart, and Go embeds an empty file.
    #[test]
    fn check_knows_which_files_the_merge_kept() {
        for delete in [false, true] {
            let tmp = TempDir::new().unwrap();
            let global = tmp.0.join("gitconfig");
            std::fs::write(&global, "").unwrap();
            let repo = Repo {
                dir: tmp.0.join("repo"),
                global,
            };
            std::fs::create_dir(&repo.dir).unwrap();
            repo.ok(&["init", "-q", "-b", "main"]).unwrap();
            repo.write("go.mod", "module example.com/m\n\ngo 1.22\n")
                .unwrap();
            repo.write("a/a.go", "package a\n").unwrap();
            repo.write("a/page.txt", "page\n").unwrap();
            repo.commit("base").unwrap();
            repo.ok(&["checkout", "-q", "-b", "empty"]).unwrap();
            if delete {
                std::fs::remove_file(repo.dir.join("a/page.txt")).unwrap();
            } else {
                repo.write("a/page.txt", "").unwrap();
            }
            repo.commit("empty").unwrap();
            repo.ok(&["checkout", "-q", "main"]).unwrap();
            let embed = "package a\n\nimport _ \"embed\"\n\n//go:embed page.txt\nvar Page string\n";
            repo.write("a/embed.go", embed).unwrap();
            repo.commit("embed").unwrap();
            let before = repo.rev("HEAD").unwrap();
            assert!(matches!(repo.merge("empty").unwrap(), Merged::Clean));
            let findings = repo.check(&before, "empty").unwrap();
            let found: Vec<&str> = findings.iter().map(|f| f.symbol.as_str()).collect();
            let want: &[&str] = if delete { &["a/page.txt"] } else { &[] };
            assert_eq!(found, want, "delete: {delete}: {findings:#?}");

            let tree = RepoTree {
                repo: &repo,
                rev: &before,
                merged: "no-such-rev",
                skip: &BTreeSet::new(),
            };
            assert_eq!(tree.in_merged_tree(&["go.mod".to_string()]), None);
        }
    }

    #[test]
    fn scenario_edits_apply_to_base_files() {
        // Every Append/Replace targets a base file and changes it; every
        // Create adds a new one. Keeps the script honest when it is edited.
        let base: BTreeSet<&str> = BASE.iter().map(|(p, _)| *p).collect();
        assert_eq!(AGENTS.len(), 8);
        for a in AGENTS {
            for e in a.edits {
                match *e {
                    Edit::Append(p, _) => assert!(base.contains(p), "{p}"),
                    Edit::Replace(p, from, _) => {
                        let text = BASE.iter().find(|(q, _)| *q == p).map(|(_, t)| *t);
                        assert!(text.is_some_and(|t| t.contains(from)), "{p}: {from}");
                    }
                    Edit::Create(p, _) => assert!(!base.contains(p), "{p}"),
                }
            }
        }
    }
}
