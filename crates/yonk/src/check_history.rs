//! `yonk check --history <N>`: replay the last N first-parent commits of
//! `HEAD` and list the changes the semantic check would have stopped. Bead
//! yonk-1lp83.56.
//!
//! Each change goes through [`check_refs`], as `yonk check --base --head`
//! runs it:
//! - A merge commit: its second parent onto its first.
//! - A squashed or rebased change (one parent): the head its pull request
//!   had, `refs/pull/N/head` for the `(#N)` that ends the title, onto its
//!   parent. Without that ref in the clone the change is skipped, and the
//!   `git fetch` line that gets the refs is printed.
//!
//! A change that can't be checked must never look like one without a break:
//! it is skipped or failed, with the reason, and both are always counted. So
//! are the cases where [`check_refs`] would come back empty without having
//! compared anything: a missing blob, a merge base cut off by a shallow
//! clone, a branch reused after its merge, a merge that conflicts everywhere.
//! And in a partial clone, an unchanged file the check may read (a `go.mod`, a
//! `package.json`) that was never fetched: to the check it would not exist.
//!
//! Everything is read from the object database: no working tree, index or ref
//! is touched, and git is kept off the network (a partial clone would fetch
//! missing objects by itself).
//!
//! Exit codes: 0 no change would have been stopped, 2 at least one, 1 on an
//! error that stops the whole run.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fmt::Write as _;
use std::io::Write as _;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::Path;
use std::process::{Command, ExitCode, Output, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};

use anyhow::{anyhow, bail, Context, Result};
use serde_json::{json, Value};

use crate::check_cmd::{check_refs, finding_json, one_line, render_rows, Report};
use crate::gitread::{diff_raw, git, Renames};

/// Exit code when a change would have been stopped (as `yonk check`).
const EXIT_FOUND: u8 = 2;
/// Exit code when the whole run failed (as `yonk check`).
const EXIT_ERROR: u8 = 1;
/// At most this many changes are checked at once.
const MAX_THREADS: usize = 8;

/// The extensions of the unchanged files the checks ask for (`repo.read` in
/// `yonk-core/src/checks/`). A file without one counts too: a `Pipfile`, or
/// what a `-r base` includes.
const MAY_READ: [&str; 22] = [
    "json", "toml", "lock", "mod", "work", "txt", "in", "cfg", "yml", "yaml", "py", "pyi", "rs",
    "go", "ts", "tsx", "mts", "cts", "js", "jsx", "mjs", "cjs",
];

const NOTE: &str = "A finding is what the check reports when the two sides are merged again. \
                    It is not proof that main broke.";

pub(crate) const NO_PARENT: &str = "root commit: nothing to compare it with";
pub(crate) const SHALLOW_PARENT: &str =
    "its parents are cut off by the shallow clone (get them with `git fetch --unshallow`)";
pub(crate) const SHALLOW_BASE: &str =
    "its merge base may be cut off by the shallow clone (get it with `git fetch --unshallow`)";
const OCTOPUS: &str = "a merge of more than two branches";
const NO_NUMBER: &str = "one parent and no `(#N)` at the end of the title: \
                         a direct commit, or its original head is unknown";
const NO_REF: &str = "squashed or rebased, and its pull request's head is not in this clone";
const IN_BASE: &str = "its pull request's head was already in the base";
const REUSED: &str = "its pull request's branch was used again after the merge";
const ALL_CONFLICTS: &str = "every changed file conflicts when merged again";
const NO_FILES: &str = "no text file changed";

pub fn run(n: u32, repo: Option<&Path>, strict: bool, as_json: bool) -> Result<ExitCode> {
    stay_offline();
    let history = match replay(n, repo.unwrap_or(Path::new("."))) {
        Ok(h) => h,
        Err(err) => {
            return Ok(crate::capabilities::report_error(
                "yonk check --history",
                &err,
                as_json,
                EXIT_ERROR,
            ))
        }
    };
    let text = if as_json {
        let doc = crate::json_out::stamp("check-history", history.json(strict)?);
        serde_json::to_string_pretty(&doc)? + "\n"
    } else {
        history.text(strict)?
    };
    let mut out = std::io::stdout().lock();
    out.write_all(text.as_bytes())?;
    out.flush()?;
    let stopped = history.count(|r| r.stopped(strict));
    Ok(ExitCode::from(if stopped > 0 { EXIT_FOUND } else { 0 }))
}

/// Keep git off the network. Call it before any git call: it counts for every
/// git this process starts. Git before 2.45 doesn't know the first; the second
/// stops the fetch itself.
pub(crate) fn stay_offline() {
    std::env::set_var("GIT_NO_LAZY_FETCH", "1");
    std::env::set_var("GIT_ALLOW_PROTOCOL", "none");
}

/// One first-parent commit.
#[derive(Debug, PartialEq)]
pub(crate) struct Change {
    pub(crate) commit: String,
    pub(crate) parents: Vec<String>,
    pub(crate) title: String,
}

/// What became of one change.
enum Outcome {
    Checked(Report),
    /// The reason, and the report if the merge ran but compared nothing.
    Skipped(&'static str, Option<Report>),
    Failed(String),
}

struct Row {
    change: Change,
    pr: Option<u64>,
    /// The two commits to check, once known.
    pair: Option<(String, String)>,
    outcome: Outcome,
}

impl Row {
    fn checked(&self) -> Option<&Report> {
        match &self.outcome {
            Outcome::Checked(r) => Some(r),
            _ => None,
        }
    }

    fn stopped(&self, strict: bool) -> bool {
        self.checked().is_some_and(|r| r.breaks(strict))
    }
}

struct History {
    requested: u32,
    shallow: bool,
    /// The remote's name for the fetch line.
    remote: String,
    rows: Vec<Row>,
}

/// The facts about the clone every change needs.
struct Clone<'a> {
    repo: &'a Path,
    shallow: bool,
    /// Made with `--filter`: any object may be missing.
    partial: bool,
    /// `refs/pull/<N>/head`: N to object id.
    pulls: HashMap<u64, String>,
}

fn replay(n: u32, repo: &Path) -> Result<History> {
    git(repo, &["rev-parse", "--git-dir"])?;
    let shallow = is_shallow(repo)?;
    // No commit check here: a HEAD that names a missing commit is an error
    // below, not an empty history.
    let born = output(repo, &["rev-parse", "--verify", "--quiet", "HEAD"])?;
    let changes = if born.status.success() {
        list_changes(repo, "HEAD", n)?
    } else {
        Vec::new() // A branch without a commit.
    };
    let clone = Clone {
        repo,
        shallow,
        partial: is_partial(repo)?,
        pulls: pull_refs(repo)?,
    };
    Ok(History {
        requested: n,
        shallow,
        remote: remote(repo)?,
        rows: check_all(&clone, changes)?,
    })
}

pub(crate) fn is_shallow(repo: &Path) -> Result<bool> {
    Ok(git(repo, &["rev-parse", "--is-shallow-repository"])?.trim() == "true")
}

/// Run git and return its output, whatever its exit code.
pub(crate) fn output(repo: &Path, args: &[&str]) -> Result<Output> {
    Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .context("running git (is it installed?)")
}

pub(crate) fn failure(args: &[&str], out: &Output) -> anyhow::Error {
    anyhow!(
        "git {} failed: {}",
        args.first().unwrap_or(&""),
        String::from_utf8_lossy(&out.stderr).trim()
    )
}

/// Whether git expects objects to be missing from this clone.
fn is_partial(repo: &Path) -> Result<bool> {
    let keys = r"^(remote\..*\.(promisor|partialclonefilter)|extensions\.partialclone)$";
    let args = ["config", "--get-regexp", keys];
    let out = output(repo, &args)?;
    match out.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(failure(&args, &out)),
    }
}

/// The last `n` first-parent commits of `rev`, newest first.
pub(crate) fn list_changes(repo: &Path, rev: &str, n: u32) -> Result<Vec<Change>> {
    let n = n.to_string();
    let args = [
        "rev-list",
        "--first-parent",
        "-n",
        &n,
        "--encoding=UTF-8",
        "--format=%P%n%s",
        rev,
        "--",
    ];
    let out = output(repo, &args)?;
    if !out.status.success() {
        return Err(failure(&args, &out));
    }
    // A title may hold any bytes.
    parse_changes(&String::from_utf8_lossy(&out.stdout))
}

/// Parse three lines per commit: `commit <id>`, its parents, its title.
fn parse_changes(out: &str) -> Result<Vec<Change>> {
    let mut lines = out.split_terminator('\n');
    let mut changes = Vec::new();
    while let Some(line) = lines.next() {
        let (Some(id), Some(parents), Some(title)) =
            (line.strip_prefix("commit "), lines.next(), lines.next())
        else {
            bail!("unexpected `git rev-list` output: {line}");
        };
        changes.push(Change {
            commit: id.to_string(),
            parents: parents.split_whitespace().map(str::to_string).collect(),
            title: title.trim().to_string(),
        });
    }
    Ok(changes)
}

/// Every `refs/pull/<N>/head` of the clone.
fn pull_refs(repo: &Path) -> Result<HashMap<u64, String>> {
    let format = "--format=%(refname) %(objectname)";
    let out = git(repo, &["for-each-ref", format, "refs/pull/"])?;
    Ok(out
        .lines()
        .filter_map(|line| {
            let (name, id) = line.rsplit_once(' ')?;
            let number = name.strip_prefix("refs/pull/")?.strip_suffix("/head")?;
            Some((digits(number)?, id.to_string()))
        })
        .collect())
}

fn digits(s: &str) -> Option<u64> {
    // `parse` alone would take a leading `+`.
    s.bytes()
        .all(|b| b.is_ascii_digit())
        .then(|| s.parse())?
        .ok()
}

/// The pull request a title names: the `(#N)` it ends with. One inside the
/// title belongs to another change (`Revert "x (#12)"`).
fn pr_number(title: &str) -> Option<u64> {
    let (_, number) = title.trim_end().strip_suffix(')')?.rsplit_once("(#")?;
    digits(number)
}

/// The remote to fetch pull request heads from: `origin`, else the first. A
/// name that is not safe to paste into a shell is left for the reader.
fn remote(repo: &Path) -> Result<String> {
    let out = output(repo, &["remote"])?;
    let names = String::from_utf8_lossy(&out.stdout);
    let name = names
        .lines()
        .find(|r| *r == "origin")
        .or_else(|| names.lines().next())
        .filter(|r| {
            !r.starts_with('-')
                && r.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._/-".contains(&b))
        });
    Ok(name.unwrap_or("<remote>").to_string())
}

/// Run `f` on every change, a few at a time, and keep their order.
pub(crate) fn each<T: Send>(changes: &[Change], f: impl Fn(&Change) -> T + Sync) -> Result<Vec<T>> {
    let threads = std::thread::available_parallelism()
        .map_or(1, |n| n.get())
        .min(MAX_THREADS)
        .min(changes.len());
    let next = AtomicUsize::new(0);
    let work = || {
        let mut done = Vec::new();
        while let Some(change) = changes.get(next.fetch_add(1, Ordering::Relaxed)) {
            done.push((change.commit.as_str(), f(change)));
        }
        done
    };
    let mut results = HashMap::with_capacity(changes.len());
    std::thread::scope(|s| -> Result<()> {
        let workers: Vec<_> = (0..threads).map(|_| s.spawn(work)).collect();
        for w in workers {
            results.extend(w.join().map_err(|_| anyhow!("a check panicked"))?);
        }
        Ok(())
    })?;
    changes
        .iter()
        .map(|c| results.remove(c.commit.as_str()).context("a lost result"))
        .collect()
}

/// Check every change.
fn check_all(clone: &Clone, changes: Vec<Change>) -> Result<Vec<Row>> {
    let parts = each(&changes, |change| guarded(|| check_change(clone, change)))?;
    Ok(changes
        .into_iter()
        .zip(parts)
        .map(|(change, (pair, outcome))| Row {
            pr: pr_number(&change.title),
            change,
            pair,
            outcome,
        })
        .collect())
}

type Pair = (String, String);

/// Run one check. A panic fails its change, not the whole run.
fn guarded(check: impl FnOnce() -> (Option<Pair>, Outcome)) -> (Option<Pair>, Outcome) {
    catch_unwind(AssertUnwindSafe(check)).unwrap_or_else(|_| {
        let why = "internal error: the check panicked";
        (None, Outcome::Failed(why.to_string()))
    })
}

fn check_change(clone: &Clone, change: &Change) -> (Option<Pair>, Outcome) {
    let skip = |reason| (None, Outcome::Skipped(reason, None));
    let (base, head, squashed) = match &change.parents[..] {
        [] if clone.shallow => return skip(SHALLOW_PARENT),
        [] => return skip(NO_PARENT),
        [base, head] => (base, head, false),
        [base] => match pr_number(&change.title) {
            None => return skip(NO_NUMBER),
            Some(n) => match clone.pulls.get(&n) {
                None => return skip(NO_REF),
                Some(head) => (base, head, true),
            },
        },
        _ => return skip(OCTOPUS),
    };
    let outcome = check_pair(clone, change, base, head, squashed)
        .unwrap_or_else(|err| Outcome::Failed(one_line(&format!("{err:#}"))));
    (Some((base.clone(), head.clone())), outcome)
}

fn check_pair(
    clone: &Clone,
    change: &Change,
    base: &str,
    head: &str,
    squashed: bool,
) -> Result<Outcome> {
    let repo = clone.repo;
    let skip = |reason| Ok(Outcome::Skipped(reason, None));
    if squashed {
        if is_ancestor(repo, head, base)? {
            return skip(IN_BASE);
        }
        if is_ancestor(repo, &change.commit, head)? {
            return skip(REUSED);
        }
    }
    if clone.shallow && fork_cut_off(repo, base, head)? {
        return skip(SHALLOW_BASE);
    }
    let ancestor =
        git(repo, &["merge-base", base, head]).context("the two sides have no common ancestor")?;
    need_blobs(repo, ancestor.trim(), &[base, head])?;
    if clone.partial {
        need_tree(repo, base)?;
    }
    let report = check_refs(repo, base, head)?;
    Ok(
        if report.findings.is_empty() && report.files == report.conflicts.len() {
            let reason = if report.files == 0 {
                NO_FILES
            } else {
                ALL_CONFLICTS
            };
            Outcome::Skipped(reason, Some(report))
        } else {
            Outcome::Checked(report)
        },
    )
}

/// Whether a shallow clone may lack the point where two commits forked.
pub(crate) fn fork_cut_off(repo: &Path, base: &str, head: &str) -> Result<bool> {
    // Commits on one side only. One without a parent is where the clone
    // was cut (or a root), so the real merge base may lie beyond it.
    let range = format!("{base}...{head}");
    let out = git(repo, &["rev-list", "--parents", &range, "--"])?;
    Ok(out.lines().any(|line| !line.contains(' ')))
}

fn is_ancestor(repo: &Path, a: &str, b: &str) -> Result<bool> {
    let args = ["merge-base", "--is-ancestor", a, b];
    let out = output(repo, &args)?;
    match out.status.code() {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(failure(&args, &out)),
    }
}

/// Fail if the clone lacks a blob the check reads: [`check_refs`] would leave
/// that file out. Asked of the object database itself, as `git diff` takes a
/// file from the working tree when it can.
pub(crate) fn need_blobs(repo: &Path, ancestor: &str, sides: &[&str]) -> Result<()> {
    let mut ids = BTreeSet::new();
    for side in sides {
        for entry in diff_raw(repo, ancestor, side, Renames::Off)? {
            ids.extend(entry.old);
            ids.extend(entry.new);
        }
    }
    if ids.is_empty() {
        return Ok(());
    }
    let args = ["cat-file", "--batch-check"];
    let mut child = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("running git cat-file")?;
    let mut stdin = child.stdin.take().context("git cat-file stdin")?;
    let input: String = ids.iter().map(|id| format!("{id}\n")).collect();
    // Write from a thread so a full stdout pipe can't deadlock us.
    let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    let out = child.wait_with_output()?;
    let _ = writer.join();
    if !out.status.success() {
        return Err(failure(&args, &out));
    }
    let found = String::from_utf8_lossy(&out.stdout);
    // `<id> blob <size>` for each one that is there.
    let there = found.lines().filter(|l| l.contains(" blob ")).count();
    if there != ids.len() {
        bail!(
            "{} of the {} file versions it reads are missing from this clone",
            ids.len() - there.min(ids.len()),
            ids.len()
        );
    }
    Ok(())
}

/// Fail if a partial clone lacks a file of `base` the check may read though
/// the change left it alone: it would read as absent, which can hide a break.
/// Others (images) may be missing.
fn need_tree(repo: &Path, base: &str) -> Result<()> {
    let args = [
        "rev-list",
        "--objects",
        "--no-walk",
        "--missing=print",
        base,
        "--",
    ];
    // Paths come with the ids, and may hold any bytes.
    let out = output(repo, &args)?;
    if !out.status.success() {
        return Err(failure(&args, &out));
    }
    let objects = String::from_utf8_lossy(&out.stdout);
    let missing: BTreeSet<&str> = objects
        .lines()
        .filter_map(|line| line.strip_prefix('?'))
        .collect();
    if missing.is_empty() {
        return Ok(());
    }
    let args = ["ls-tree", "-r", "-z", "--full-tree", base];
    let out = output(repo, &args)?;
    if !out.status.success() {
        return Err(failure(&args, &out));
    }
    // `<mode> blob <id>\t<path>` each.
    let tree = String::from_utf8_lossy(&out.stdout);
    let files = tree
        .split_terminator('\0')
        .filter_map(|entry| entry.split_once('\t'))
        .filter(|(meta, path)| {
            meta.rsplit(' ')
                .next()
                .is_some_and(|id| missing.contains(id))
                && may_read(path)
        })
        .count();
    if files > 0 {
        bail!(
            "{files} unchanged file{} the check may read {} missing from this partial clone",
            if files == 1 { "" } else { "s" },
            if files == 1 { "is" } else { "are" },
        );
    }
    Ok(())
}

/// Whether the check may read the unchanged file at `path`.
fn may_read(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.rsplit_once('.').map_or(true, |(_, ext)| {
        MAY_READ.iter().any(|e| ext.eq_ignore_ascii_case(e))
    })
}

impl History {
    fn count(&self, f: impl Fn(&Row) -> bool) -> usize {
        self.rows.iter().filter(|r| f(r)).count()
    }

    fn checked(&self) -> usize {
        self.count(|r| r.checked().is_some())
    }

    fn failed(&self) -> usize {
        self.count(|r| matches!(r.outcome, Outcome::Failed(_)))
    }

    /// The command that gets the pull request heads, if one was missing.
    fn fetch(&self) -> Option<String> {
        self.rows
            .iter()
            .any(|r| matches!(r.outcome, Outcome::Skipped(NO_REF, _)))
            .then(|| {
                format!(
                    "git fetch {} \"+refs/pull/*/head:refs/pull/*/head\"",
                    self.remote
                )
            })
    }

    fn text(&self, strict: bool) -> Result<String> {
        let mut out = String::new();
        for row in self.rows.iter().filter(|r| r.stopped(strict)) {
            writeln!(
                out,
                "{} {}",
                short(&row.change.commit),
                one_line(&row.change.title)
            )?;
            if let Some((base, head)) = &row.pair {
                writeln!(out, "  base {} head {}", short(base), short(head))?;
            }
            if let Some(report) = row.checked() {
                let mut lines = Vec::new();
                render_rows(report, &mut lines)?;
                for line in String::from_utf8_lossy(&lines).lines() {
                    writeln!(out, "  {line}")?;
                }
            }
            out.push('\n');
        }

        let (found, checked, failed) = (self.rows.len(), self.checked(), self.failed());
        let stopped = self.count(|r| r.stopped(strict));
        if checked == 0 {
            writeln!(out, "Nothing was checked")?;
        } else if stopped == 0 {
            writeln!(out, "No breaks found in the {} checked", changes(checked))?;
        } else {
            writeln!(
                out,
                "The check would have stopped {stopped} of the {} checked",
                changes(checked)
            )?;
        }
        writeln!(
            out,
            "{} looked at: {checked} checked, {} skipped, {failed} failed to run",
            changes(found),
            found - checked - failed,
        )?;

        let mut reasons: BTreeMap<&str, usize> = BTreeMap::new();
        for row in &self.rows {
            if let Outcome::Skipped(reason, _) = &row.outcome {
                *reasons.entry(reason).or_default() += 1;
            }
        }
        for (reason, n) in reasons {
            writeln!(out, "  skipped {n}: {reason}")?;
        }
        for row in &self.rows {
            if let Outcome::Failed(err) = &row.outcome {
                let (id, title) = (short(&row.change.commit), one_line(&row.change.title));
                writeln!(out, "  failed {id} {title}: {err}")?;
            }
        }
        let reports = || self.rows.iter().filter_map(Row::checked);
        let partial = reports().filter(|r| !r.conflicts.is_empty()).count();
        if partial > 0 {
            let files: usize = reports().map(|r| r.conflicts.len()).sum();
            writeln!(
                out,
                "Not checked in {} above: {files} conflicted file{}",
                changes(partial),
                if files == 1 { "" } else { "s" },
            )?;
        }
        let both = reports()
            .filter(|r| !r.findings.is_empty() && !r.breaks(false))
            .count();
        if both > 0 && !strict {
            writeln!(
                out,
                "{} checked only had functions both sides edited (`--strict` lists them)",
                changes(both)
            )?;
        }
        if self.shallow && found < self.requested as usize {
            writeln!(
                out,
                "This clone is shallow: `git fetch --unshallow` gets the older changes"
            )?;
        }
        if let Some(fetch) = self.fetch() {
            writeln!(
                out,
                "To check squashed changes too, get their heads:\n  {fetch}"
            )?;
        }
        writeln!(out, "{NOTE}")?;
        Ok(out)
    }

    fn json(&self, strict: bool) -> Result<Value> {
        let rows = self
            .rows
            .iter()
            .map(|row| {
                let (status, reason, report) = match &row.outcome {
                    Outcome::Checked(r) => ("checked", None, Some(r)),
                    Outcome::Skipped(why, r) => ("skipped", Some(*why), r.as_ref()),
                    Outcome::Failed(err) => ("failed", Some(err.as_str()), None),
                };
                // `null`, not empty or false, for what was never looked at.
                let findings = report
                    .map(|r| {
                        r.findings
                            .iter()
                            .map(finding_json)
                            .collect::<Result<Vec<_>, _>>()
                    })
                    .transpose()?;
                Ok(json!({
                    "commit": row.change.commit,
                    "title": row.change.title,
                    "pr": row.pr,
                    "base": row.pair.as_ref().map(|p| &p.0),
                    "head": row.pair.as_ref().map(|p| &p.1),
                    "status": status,
                    "reason": reason,
                    "stopped": row.checked().map(|r| r.breaks(strict)),
                    "findings": findings,
                    "conflicts": report.map(|r| &r.conflicts),
                    "files": report.map(|r| r.files),
                }))
            })
            .collect::<Result<Vec<Value>>>()?;
        let (found, checked, failed) = (self.rows.len(), self.checked(), self.failed());
        let stopped = self.count(|r| r.stopped(strict));
        Ok(json!({
            "changes": rows,
            "summary": {
                "requested": self.requested,
                "found": found,
                "checked": checked,
                "skipped": found - checked - failed,
                "failed": failed,
                "stopped": stopped,
                "shallow": self.shallow,
            },
            "clear": (checked > 0).then_some(stopped == 0),
            "fetch": self.fetch(),
            "note": NOTE,
        }))
    }
}

pub(crate) fn changes(n: usize) -> String {
    format!("{n} change{}", if n == 1 { "" } else { "s" })
}

pub(crate) fn short(id: &str) -> &str {
    id.get(..12).unwrap_or(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_number_is_the_one_that_ends_the_title() {
        for (title, want) in [
            ("Add x (#12)", Some(12)),
            ("Add x (#12)  ", Some(12)),
            ("Revert \"x (#12)\"", None),
            ("Revert \"x (#12)\" (#15)", Some(15)),
            ("x (#12) again", None),
            ("x (#+12)", None),
            ("x (#)", None),
            ("x (12)", None),
            ("x (#99999999999999999999999)", None),
            ("é (#7)", Some(7)),
            ("", None),
        ] {
            assert_eq!(pr_number(title), want, "{title}");
        }
    }

    #[test]
    fn a_panic_fails_its_change_only() {
        let (pair, outcome) = guarded(|| panic!("x"));
        assert!(pair.is_none());
        assert!(matches!(outcome, Outcome::Failed(why) if why.contains("panicked")));
        let (_, outcome) = guarded(|| (None, Outcome::Skipped(NO_REF, None)));
        assert!(matches!(outcome, Outcome::Skipped(NO_REF, None)));
    }

    #[test]
    fn knows_the_files_the_check_may_read() {
        for path in [
            "go.mod",
            "a/go.work",
            "package.json",
            "a b/src/lib.rs",
            "Pipfile",
            "poetry.lock",
            "requirements.in",
            "environment.yml",
            "v1.2/base",
            "SETUP.CFG",
        ] {
            assert!(may_read(path), "{path}");
        }
        for path in ["logo.svg", "a.py/logo.png", "README.md"] {
            assert!(!may_read(path), "{path}");
        }
    }

    #[test]
    fn malformed_rev_list_output_is_an_error() {
        let good = parse_changes("commit a\nb c\nt\ncommit b\n\n\n").unwrap();
        assert_eq!(good.len(), 2);
        assert_eq!(good[0].parents, ["b", "c"]);
        assert_eq!((good[1].parents.len(), good[1].title.as_str()), (0, ""));
        assert!(parse_changes("").unwrap().is_empty());
        for bad in ["commit a\nb\n", "commit a\n", "a\nb\nc\n"] {
            assert!(parse_changes(bad).is_err(), "{bad:?}");
        }
    }
}
