//! Which pull requests change the files that say how they are tested.
//!
//! With `test-workflow`, the queue Action starts the candidate's own copy of a
//! GitHub workflow, so a pull request can weaken the tests that let it land.
//! [`CiChanges::SendBack`] lets no such change through: each pull request is
//! compared with its merge base before the batch is built, and what each one
//! did to the candidate after it. A candidate that passes holds main's exact CI
//! files. Whatever can't be compared is refused, never passed on.

use std::collections::BTreeSet;
use std::error::Error as _;
use std::process::Stdio;

use super::engine::{Build, Entry};
use super::error::{bail, Context, Result};
use super::git::{one_line, Git, GitBackend, Method};
use super::Error;

/// What a run does with a pull request that changes files under
/// `.github/workflows/` or `.github/actions/`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CiChanges {
    /// It is tested and lands like any other; [`GitBackend::ci_notes`] tells.
    #[default]
    Allow,
    /// It is rejected before any test.
    SendBack,
}

/// How the reason of a pull request sent back for its CI files starts, and
/// each note of [`GitBackend::ci_notes`].
pub const CI_FILES: &str = "CI files ";

const DIRS: [&str; 2] = [".github/workflows", ".github/actions"];

/// The way out, at the end of each reason.
const BY_HAND: &str = "A person lands this one by hand";

/// Files a reason or note names; it counts the rest.
const NAMED: usize = 10;

/// Whether `path`, from the top of the repository, is a CI file, or stands in
/// the place of a folder of them (a link, a submodule).
fn is_ci_file(path: &str) -> bool {
    path == ".github"
        || DIRS.iter().any(|dir| {
            path.strip_prefix(dir)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
}

/// The CI files that differ between two commits, in content, mode or
/// existence. A rename is a deletion and an addition.
fn differing(git: &Git, old: &str, new: &str) -> Result<BTreeSet<String>> {
    // No pathspec: what one means depends on the current directory and on
    // variables such as GIT_LITERAL_PATHSPECS, and a wrong one finds nothing.
    let args = [
        "diff-tree",
        "-r",
        "-z",
        "--name-only",
        "--no-renames",
        "--no-relative",
        "--ignore-submodules=none",
        old,
        new,
        "--",
    ];
    let out = git
        .command(&args)
        .stdin(Stdio::null())
        .output()
        .context("running git (is it installed?)")?;
    if !out.status.success() {
        bail!(
            "git diff-tree failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    // Lossy: a name that isn't UTF-8 still counts.
    Ok(String::from_utf8_lossy(&out.stdout)
        .split('\0')
        .filter(|path| is_ci_file(path))
        .map(str::to_string)
        .collect())
}

/// `files` for a reason or a note, on one line. The names come from pull
/// requests: they can't end the code span or give the runner a command.
fn list(files: &BTreeSet<String>) -> String {
    let named: Vec<String> = files
        .iter()
        .take(NAMED)
        .map(|f| {
            let name = one_line(f).replace('`', "'").replace("##[", "## [");
            format!("`{name}`")
        })
        .collect();
    match files.len().saturating_sub(NAMED) {
        0 => named.join(", "),
        more => format!("{} and {more} more", named.join(", ")),
    }
}

fn changed(files: &BTreeSet<String>) -> String {
    format!(
        "{CI_FILES}changed: {}. A pull request can't choose how it is tested. {BY_HAND}",
        list(files)
    )
}

fn unknown(error: &Error) -> String {
    format!(
        "{CI_FILES}unknown: they can't be compared with main's ({}). {BY_HAND}",
        chain(error)
    )
}

/// `error` and what caused it, on one line.
fn chain(error: &Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(e) = source {
        text.push_str(&format!(": {e}"));
        source = e.source();
    }
    one_line(&text).replace("##[", "## [")
}

impl GitBackend<'_> {
    /// The CI files that `entry` itself changes, compared with its merge base
    /// with `tip`. Its head must be in the repository.
    fn ci_files_of(&self, tip: &str, entry: &Entry) -> Result<BTreeSet<String>> {
        let landed = match self.squashed_heads(tip, &entry.head)? {
            Ok(heads) => heads,
            Err(pr) => bail!("the head of PR #{pr}, a squash commit on main, can't be fetched"),
        };
        // What it got from a squashed pull request is not its own change.
        let main = self.with_heads(tip, &landed)?;
        let bases = self
            .git
            .run(&["merge-base", "--all", &main, &entry.head])
            .context("no common history with main")?;
        let mut files: Option<BTreeSet<String>> = None;
        for base in bases.lines() {
            let differ = differing(self.git, base, &entry.head)?;
            // With several bases, a file that is as in one of them came from
            // there. If the merge makes more of it, `ci_effects` sees that.
            files = Some(match files {
                Some(files) => &files & &differ,
                None => differ,
            });
        }
        files.context("no common history with main")
    }

    /// The CI files that each of the last `n` merges of `candidate` changed.
    /// It differs from what the pull request changed if, say, main has moved a
    /// file into one of the folders since.
    fn ci_effects(&self, candidate: &str, n: usize) -> Result<Vec<BTreeSet<String>>> {
        let count = format!("--max-count={n}");
        let args = ["rev-list", "--first-parent", &count, candidate, "--"];
        let commits = self.git.run(&args)?;
        let mut effects = Vec::with_capacity(n);
        for commit in commits.lines() {
            effects.push(differing(self.git, &format!("{commit}^1"), commit)?);
        }
        if effects.len() != n {
            bail!("the candidate holds {} merges, not {n}", effects.len());
        }
        effects.reverse();
        Ok(effects)
    }

    /// [`GitBackend::merge_batch`], but with [`CiChanges::SendBack`] a pull
    /// request that changes CI files, or may, is rejected.
    pub(super) fn guarded_batch(
        &self,
        ci: CiChanges,
        method: Method,
        tip: &str,
        batch: &[&Entry],
    ) -> Result<(Build, usize, Option<String>)> {
        let all = batch.len();
        let reject = |pr: u64, reason: String| Ok((Build::Reject { pr, reason }, all, None));
        if ci == CiChanges::Allow {
            return self.merge_batch(method, tip, batch);
        }
        for e in batch {
            if !self.have_head(e)? {
                // As `merge_batch` says it. Not left to that: it fetches again.
                return reject(e.pr, format!("head {} not found", e.head));
            }
            match self.ci_files_of(tip, e) {
                Ok(files) if files.is_empty() => {}
                Ok(files) => return reject(e.pr, changed(&files)),
                Err(error) => return reject(e.pr, unknown(&error)),
            }
        }
        let built = self.merge_batch(method, tip, batch)?;
        let (Build::Merged(candidate), n, _) = &built else {
            return Ok(built);
        };
        match self.ci_effects(candidate, *n) {
            Ok(effects) => {
                for (e, files) in batch.iter().zip(&effects) {
                    if !files.is_empty() {
                        return reject(e.pr, changed(files));
                    }
                }
                Ok(built)
            }
            Err(error) => match batch {
                [one] => reject(one.pr, unknown(&error)),
                // Split it: nobody is blamed for the others.
                _ => Ok((Build::Conflict(unknown(&error)), all, None)),
            },
        }
    }

    /// For people, about `prs` (number and head) that `candidate` holds, in
    /// this order, on top of `base`: one line for each that changed CI files,
    /// or may have.
    pub fn ci_notes(
        &self,
        base: &str,
        candidate: &str,
        prs: &[(u64, String)],
    ) -> Vec<(u64, String)> {
        let effects = self.ci_effects(candidate, prs.len());
        let mut notes = Vec::new();
        for (i, (pr, head)) in prs.iter().enumerate() {
            let entry = Entry {
                pr: *pr,
                head: head.clone(),
                touches: Vec::new(),
            };
            let files = self.ci_files_of(base, &entry);
            let effect = effects.as_ref().map(|effects| &effects[i]);
            let note = match (files, effect) {
                (Ok(files), Ok(effect)) => {
                    let files = &files | effect;
                    if files.is_empty() {
                        continue;
                    }
                    format!(
                        "{CI_FILES}changed: {}. The tests ran with the pull request's own \
                         version of them",
                        list(&files)
                    )
                }
                (Err(error), _) => maybe(&error),
                (_, Err(error)) => maybe(error),
            };
            notes.push((*pr, note));
        }
        notes
    }
}

fn maybe(error: &Error) -> String {
    format!(
        "{CI_FILES}unknown: they can't be compared with main's ({}). The tests may have run \
         with the pull request's own version of them",
        chain(error)
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_two_folders_count() {
        for (path, want) in [
            (".github/workflows/ci.yml", true),
            (".github/workflows/sub/x", true),
            (".github/actions/setup/action.yml", true),
            (".github/workflows", true),
            (".github", true),
            (".github/workflows-old/ci.yml", false),
            (".github/CODEOWNERS", false),
            ("app/.github/workflows/ci.yml", false),
            ("ci.yml", false),
            ("", false),
        ] {
            assert_eq!(is_ci_file(path), want, "{path}");
        }
    }

    #[test]
    fn names_stay_on_one_line_in_their_code_spans() {
        let set = |names: &[&str]| names.iter().map(|n| n.to_string()).collect();
        assert_eq!(list(&set(&["b", "a"])), "`a`, `b`");
        assert_eq!(
            list(&set(&["a`\n::error::x##[group]"])),
            "`a' ::error::x## [group]`"
        );
        let many: Vec<String> = (10..25).map(|n| n.to_string()).collect();
        let many = list(&many.into_iter().collect());
        assert!(many.ends_with("`19` and 5 more"), "{many}");
    }
}
