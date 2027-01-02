//! `yonk explain <commit> [--json]`: what yonk merged in a merge commit and
//! why, per entity (kept ours, kept theirs, combined, line-preferred or
//! conflict). Read from the commit's git note under `refs/notes/yonk`.
//!
//! The note is written in two steps (see [`yonk_core::provenance`]): the
//! merge driver appends each file's provenance to a pending file
//! ([`record_merge`]), and the `post-merge` / `post-commit` hooks run
//! `yonk explain --record`, which turns the pending records into a note on
//! the new merge commit. `yonk explain --install-hooks` installs those hooks
//! and opts the repo in; until then the driver records nothing.
//!
//! Notes are not pushed by default: `git push origin refs/notes/yonk`.

use std::collections::HashSet;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use anyhow::{bail, Context, Result};
use clap::Args;
use yonk_core::merge::MergeReport;
use yonk_core::provenance::{self, Note, Trace, NOTES_REF};
use yonk_core::stats;

#[derive(Args, Debug)]
pub struct ExplainArgs {
    /// The merge commit to explain (default: HEAD).
    commit: Option<String>,
    /// Print the note as JSON.
    #[arg(long)]
    json: bool,
    /// Hook entry point: attach pending merge provenance to HEAD if it is a
    /// merge commit (run from post-merge and post-commit hooks).
    #[arg(long, hide = true, conflicts_with_all = ["commit", "json", "install_hooks"])]
    pub(crate) record: bool,
    /// Install the post-merge and post-commit hooks that write the notes,
    /// and turn on provenance recording in this repo.
    #[arg(long, conflicts_with_all = ["commit", "json"])]
    pub(crate) install_hooks: bool,
}

pub fn run(args: ExplainArgs) -> Result<ExitCode> {
    if args.record {
        return record();
    }
    if args.install_hooks {
        return install_hooks();
    }
    let commit = args.commit.as_deref().unwrap_or("HEAD");
    let oid = git(&[
        "rev-parse",
        "--verify",
        "--quiet",
        &format!("{commit}^{{commit}}"),
    ])
    .with_context(|| format!("unknown commit {commit:?}"))?;
    let Ok(text) = git(&["notes", &format!("--ref={NOTES_REF}"), "show", &oid]) else {
        eprintln!(
            "yonk explain: no yonk provenance for {commit} (not a merge yonk handled, \
             or hooks not installed: `yonk explain --install-hooks`)"
        );
        return Ok(ExitCode::from(1));
    };
    let note = Note::parse(&text).context("the yonk note is not valid provenance JSON")?;
    if args.json {
        // `Note::to_json` is the stored note; the printed document adds the
        // envelope (bead yonk-4x6b).
        let doc = serde_json::to_value(&note).context("serializing the provenance note")?;
        println!(
            "{}",
            serde_json::to_string_pretty(&crate::json_out::stamp("explain", doc))?
        );
    } else {
        print!("{}", provenance::render(&note));
    }
    Ok(ExitCode::SUCCESS)
}

/// Driver side: append this file's provenance to the pending file. Best
/// effort: every failure is ignored, so provenance never changes or fails a
/// merge, and nothing is written unless the repo opted in. Writes nothing
/// either when [`merged_commits`] is empty: no merge commit concludes the run.
/// The caller leaves out the merges that git keeps in memory. `kept_ours` says
/// whether the merge came to ours' version of the file.
pub fn record_merge(
    logical: &Path,
    report: &MergeReport,
    trace: Trace,
    ours_unchanged: bool,
    kept_ours: bool,
) {
    if !provenance::enabled(std::env::var(provenance::ENV_DISABLE).ok().as_deref()) {
        return;
    }
    let Ok(cwd) = std::env::current_dir() else {
        return;
    };
    let env = |k| std::env::var_os(k).map(PathBuf::from);
    let git_dir_env = env("GIT_DIR");
    let Some(common) = stats::find_git_common_dir(
        &cwd,
        env("GIT_COMMON_DIR").as_deref(),
        git_dir_env.as_deref(),
    ) else {
        return;
    };
    if !provenance::enabled_marker(&common).exists() {
        return;
    }
    let Some(git_dir) = provenance::find_git_dir(&cwd, git_dir_env.as_deref()) else {
        return;
    };
    let theirs = merged_commits(&git_dir);
    if theirs.is_empty() {
        return;
    }
    let path = logical.to_string_lossy().replace('\\', "/");
    let mut rec = provenance::file_provenance(&path, report, trace, ours_unchanged);
    rec.head = provenance::read_head(&git_dir, &common);
    rec.theirs = theirs;
    rec.kept_ours = kept_ours;
    rec.head_log = std::fs::metadata(provenance::head_log_path(&git_dir))
        .ok()
        .map(|log| log.len());
    let _ = provenance::append_pending(&provenance::pending_path(&git_dir), &rec);
}

/// The commits that the merge commit in the making merges: those `git merge`
/// names, or the one in `MERGE_HEAD` while `git rebase --rebase-merges` redoes
/// a merge (it writes the file first and names nothing). Empty for a stash
/// applied or a pick, which no merge commit concludes. At any other time
/// `MERGE_HEAD` says nothing: a stash can be applied while a merge waits for
/// its commit, also one that a rebase stopped at.
fn merged_commits(git_dir: &Path) -> Vec<String> {
    let named: Vec<String> = crate::merge_cmd::git_heads().collect();
    if !named.is_empty() {
        return named;
    }
    if !rebase_is_merging(git_dir) {
        return Vec::new();
    }
    std::fs::read_to_string(git_dir.join("MERGE_HEAD"))
        .map(|heads| heads.lines().map(|l| l.trim().to_owned()).collect())
        .unwrap_or_default()
}

/// Whether a rebase is at a `merge` line of its todo list and still runs it.
/// When it stops there, git leaves `rebase-merge/message` (conflicts, or a
/// commit that failed) or `REBASE_HEAD` (a merge it will try again), and it
/// removes both before it runs the next line. A stop at a `break` or an `exec`
/// leaves neither, but then the last line of `done` is no merge.
fn rebase_is_merging(git_dir: &Path) -> bool {
    let state = git_dir.join("rebase-merge");
    let Ok(done) = std::fs::read(state.join("done")) else {
        return false;
    };
    let done = String::from_utf8_lossy(&done);
    let command = done
        .lines()
        .last()
        .and_then(|l| l.split_whitespace().next());
    matches!(command, Some("merge" | "m"))
        && !state.join("message").exists()
        && !git_dir.join("REBASE_HEAD").exists()
}

/// Hook side: write the pending records as a note on HEAD when HEAD is a
/// merge commit, then clear them. A merge still in progress (`--no-commit`,
/// or conflicts being resolved) keeps them for the commit that concludes it.
fn record() -> Result<ExitCode> {
    let ids = git(&["rev-list", "--parents", "-n", "1", "HEAD"])?;
    let ids: Vec<&str> = ids.split_whitespace().collect();
    // git still has MERGE_HEAD when post-merge runs after a merge commit; it
    // then names HEAD's second parent, or an annotated tag of it. Any other
    // MERGE_HEAD is a merge in progress.
    if let Ok(merge_head) = git(&["rev-parse", "--verify", "--quiet", "MERGE_HEAD^{commit}"]) {
        if ids.get(2) != Some(&merge_head.trim()) {
            return Ok(ExitCode::SUCCESS);
        }
    }
    // This worktree's own git dir: another worktree's merge may still wait
    // for its commit.
    let git_dir = PathBuf::from(git(&["rev-parse", "--absolute-git-dir"])?.trim());
    let pending = provenance::pending_path(&git_dir);
    let text = match std::fs::read_to_string(&pending) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(ExitCode::SUCCESS),
        Err(e) => return Err(e).with_context(|| format!("reading {}", pending.display())),
    };
    // A merge commit: its own id, then two or more parents.
    if let [head, first_parent, _, ..] = ids.as_slice() {
        // Without a reflog, every record of a merge of these parents counts.
        let log = std::fs::read(provenance::head_log_path(&git_dir)).unwrap_or_default();
        let note = Note::from_pending(&text, first_parent, &ids[2..], &log)
            .filter(|_| !provenance::kept_ours_whole(&log, head))
            .and_then(|note| leave_out_undone(note, first_parent, head));
        if let Some(note) = note {
            git_stdin(
                &[
                    "notes",
                    &format!("--ref={NOTES_REF}"),
                    "add",
                    "-f",
                    "-F",
                    "-",
                    head,
                ],
                &note.to_json(),
            )?;
        }
    }
    // Consumed, or stale (an aborted merge, a rebase or cherry-pick).
    std::fs::remove_file(&pending).with_context(|| format!("removing {}", pending.display()))?;
    Ok(ExitCode::SUCCESS)
}

/// `note` without the files of a merge that was undone before the merge commit
/// `head` was made, also where git logged no undo ([`Note::without_undone`]).
/// The index remembers which conflicts were resolved, also after the commit,
/// and forgets them when the merge is undone. The whole note when git can't
/// say.
fn leave_out_undone(note: Note, first_parent: &str, head: &str) -> Option<Note> {
    let changed = [
        "diff-tree",
        "-r",
        "-z",
        "--name-only",
        "--no-renames",
        first_parent,
        head,
    ];
    let resolved = ["ls-files", "-z", "--full-name", "--resolve-undo"];
    let (Ok(changed), Ok(resolved)) = (git(&changed), git(&resolved)) else {
        return note.without_undone(|_| false, &HashSet::new());
    };
    // Paths as `record_merge` writes them.
    let path = |name: &str| name.replace('\\', "/");
    let changed: HashSet<String> = changed.split('\0').map(path).collect();
    // `<mode> <id> <stage>`, a tab, the path.
    let resolved: HashSet<String> = resolved
        .split('\0')
        .filter_map(|entry| Some(path(entry.split_once('\t')?.1)))
        .collect();
    note.without_undone(|path| !changed.contains(path), &resolved)
}

/// Marks the hook line yonk owns, so a rerun does not add it twice.
const HOOK_MARK: &str = "# yonk: merge provenance";

fn install_hooks() -> Result<ExitCode> {
    let hooks = PathBuf::from(git(&["rev-parse", "--git-path", "hooks"])?.trim());
    std::fs::create_dir_all(&hooks).with_context(|| format!("creating {}", hooks.display()))?;
    let exe = std::env::current_exe()
        .ok()
        .map(|p| p.to_string_lossy().replace('\\', "/"))
        .unwrap_or_else(|| "yonk".to_owned());
    let line = format!("\"{exe}\" explain --record || true {HOOK_MARK}\n");
    for name in ["post-merge", "post-commit"] {
        let path = hooks.join(name);
        let old = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => "#!/bin/sh\n".to_owned(),
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        let text = add_hook_line(&old, &line);
        if text != old || !path.exists() {
            std::fs::write(&path, text).with_context(|| format!("writing {}", path.display()))?;
        }
        make_executable(&path)?;
        println!("hook: {}", path.display());
    }
    let marker = provenance::enabled_marker(&common_dir()?);
    if let Some(dir) = marker.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    std::fs::write(&marker, "").with_context(|| format!("writing {}", marker.display()))?;
    println!("provenance recording on; notes go to {NOTES_REF}");
    Ok(ExitCode::SUCCESS)
}

/// `hook` with yonk's line added at the end, or replaced if already there.
fn add_hook_line(hook: &str, line: &str) -> String {
    let mut out: String = hook
        .lines()
        .filter(|l| !l.ends_with(HOOK_MARK))
        .flat_map(|l| [l, "\n"])
        .collect();
    out.push_str(line);
    out
}

#[cfg(unix)]
fn make_executable(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mut perm = std::fs::metadata(path)?.permissions();
    perm.set_mode(perm.mode() | 0o755);
    std::fs::set_permissions(path, perm).with_context(|| format!("chmod {}", path.display()))
}

#[cfg(not(unix))]
fn make_executable(_: &Path) -> Result<()> {
    Ok(())
}

fn common_dir() -> Result<PathBuf> {
    Ok(PathBuf::from(
        git(&["rev-parse", "--path-format=absolute", "--git-common-dir"])?.trim(),
    ))
}

/// Run git in the current directory; its stdout on success.
fn git(args: &[&str]) -> Result<String> {
    git_stdin(args, "")
}

fn git_stdin(args: &[&str], input: &str) -> Result<String> {
    let mut child = Command::new("git")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .context("running git")?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin
            .write_all(input.as_bytes())
            .context("writing to git")?;
    }
    let out = child.wait_with_output().context("running git")?;
    if !out.status.success() {
        bail!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim_end().to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hook_line_is_added_once() {
        let line = format!("\"/bin/yonk\" explain --record || true {HOOK_MARK}\n");
        for (old, want) in [
            ("#!/bin/sh\n", format!("#!/bin/sh\n{line}")),
            ("#!/bin/sh\necho hi", format!("#!/bin/sh\necho hi\n{line}")),
            (
                "#!/bin/sh\n\"/old/yonk\" explain --record || true # yonk: merge provenance\necho hi\n",
                format!("#!/bin/sh\necho hi\n{line}"),
            ),
        ] {
            let got = add_hook_line(old, &line);
            assert_eq!(got, want, "{old:?}");
            assert_eq!(add_hook_line(&got, &line), got, "idempotent: {old:?}");
        }
    }
}
