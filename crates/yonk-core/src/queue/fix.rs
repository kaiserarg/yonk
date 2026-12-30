//! The Git side of `yonk queue run --fix-command`: find the branch of a pull
//! request that was sent back, run a command on its head in a throwaway
//! worktree, and push what it committed. Yonk calls no AI model itself; the
//! command is the caller's.
//!
//! The command runs code of the pull request with the caller's rights, so it
//! only runs for a branch of the remote itself ([`pr_branch`]), and a push is
//! a fast-forward from the head that was sent back ([`push`]).

use std::fs::File;
use std::io::Write;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use super::error::Context;
use super::git::{temp_path, Git};
use super::Result;

/// Set for the command and inherited by what it starts, so that a process
/// that left the command's process group is still found (on Linux).
const MARKER: &str = "YONK_FIX_RUN";

/// The branch of `remote` that pull request `pr` at `head` is made from: the
/// only one whose tip is `head`, other than `main`. A pull request from a
/// fork has none. The inner error says why there is nothing to repair.
pub fn pr_branch(
    git: &Git,
    remote: &str,
    main: &str,
    pr: u64,
    head: &str,
) -> Result<std::result::Result<String, String>> {
    let pull = format!("refs/pull/{pr}/head");
    let listed = git.run(&["ls-remote", "--", remote, "refs/heads/*", &pull])?;
    let refs = listed.lines().filter_map(|line| line.split_once('\t'));
    let mut branches = Vec::new();
    for (id, name) in refs {
        if name == pull && id != head {
            return Ok(Err("the pull request is no longer at this commit".into()));
        }
        if let Some(branch) = name.strip_prefix("refs/heads/") {
            if id == head {
                branches.push(branch);
            }
        }
    }
    let target = main.strip_prefix("refs/heads/").unwrap_or(main);
    Ok(match branches[..] {
        [] => Err("no branch of this repository is at its head: \
                   it is from a fork, or its branch moved"
            .into()),
        _ if branches.contains(&target) => Err("its head is on the target branch".into()),
        [branch] => Ok(branch.to_string()),
        _ => Err("several branches are at its head, so it is not clear which is its own".into()),
    })
}

/// Run `cmd` with `sh -c` in a new worktree of `head`, with `input` on its
/// stdin and `env` set, for at most `limit`. Its output goes to stderr. When
/// it ends, or runs out of time, everything it started is killed. Returns the
/// commit it left checked out, which adds to `head`; the inner error says why
/// there is nothing to push.
pub fn repair(
    git: &Git,
    cmd: &str,
    limit: Duration,
    head: &str,
    input: &[u8],
    env: &[(&str, &str)],
) -> Result<std::result::Result<String, String>> {
    repair_until(git, cmd, limit, head, input, env, &AtomicBool::new(false))
}

/// [`repair`], but once `stop` is set the command and everything it started is
/// killed, its worktree removed and nothing it committed is returned.
#[allow(clippy::too_many_arguments)]
pub fn repair_until(
    git: &Git,
    cmd: &str,
    limit: Duration,
    head: &str,
    input: &[u8],
    env: &[(&str, &str)],
    stop: &AtomicBool,
) -> Result<std::result::Result<String, String>> {
    let dir = temp_path("fix");
    let dir_s = dir.to_string_lossy().to_string();
    let input_path = temp_path("fix-input");
    // As in the queue's test runs, clean up even if `worktree add` failed.
    let added = git.run(&["worktree", "add", "--quiet", "--detach", &dir_s, head]);
    let ran = added.and_then(|_| {
        let stdin = input_file(&input_path, input)?;
        let marker = input_path.to_string_lossy().to_string();
        let mut command = Command::new("sh");
        command
            .arg("-c")
            .arg(cmd)
            .current_dir(&dir)
            .envs(env.iter().copied())
            .env(MARKER, &marker)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .stdin(stdin)
            .stdout(std::io::stderr());
        let status = run_contained(&mut command, limit, &marker, stop)?;
        if stop.load(Ordering::SeqCst) {
            return Ok(Err("it was interrupted".into()));
        }
        Ok(match status {
            None => Err(format!(
                "the command ran past its limit of {} s and was stopped",
                limit.as_secs_f64()
            )),
            Some(status) if !status.success() => Err(format!("the command failed ({status})")),
            Some(_) => new_commits(git, &dir, head)?,
        })
    });
    let _ = std::fs::remove_file(&input_path);
    let _ = git.run(&["worktree", "remove", "--force", "--force", &dir_s]);
    let _ = std::fs::remove_dir_all(&dir);
    let _ = git.run(&["worktree", "prune"]);
    ran
}

/// A file holding `input`, open for reading. Only this user can read it: the
/// report in it can hold text of the tests' log.
fn input_file(path: &std::path::Path, input: &[u8]) -> Result<File> {
    let mut options = File::options();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options
        .open(path)
        .and_then(|mut file| file.write_all(input))
        .context("writing the command's input")?;
    File::open(path).context("reading the command's input")
}

/// The commit checked out in `dir`, if it adds to `head` and keeps it.
fn new_commits(
    git: &Git,
    dir: &std::path::Path,
    head: &str,
) -> Result<std::result::Result<String, String>> {
    let worktree = Git {
        repo: dir.to_path_buf(),
    };
    let Ok(Some(new)) = worktree.rev_parse("HEAD") else {
        return Ok(Err("the command left no commit checked out".into()));
    };
    let added = git.run(&["rev-list", "--max-count=1", &new, "--not", head, "--"])?;
    if added.trim().is_empty() {
        return Ok(Err("the command made no new commit".into()));
    }
    // Without replace refs, which the command could have written.
    let kept = ["--no-replace-objects", "merge-base", "--is-ancestor"];
    if git.run(&[&kept[..], &[head, &new]].concat()).is_err() {
        return Ok(Err(
            "the command rewrote the branch's history, and a repair is never force-pushed".into(),
        ));
    }
    Ok(Ok(new))
}

/// Run `cmd` in its own process group for at most `limit`: `None` if it took
/// longer. Either way, nothing it started is left running.
fn run_contained(
    cmd: &mut Command,
    limit: Duration,
    marker: &str,
    stop: &AtomicBool,
) -> Result<Option<std::process::ExitStatus>> {
    #[cfg(unix)]
    std::os::unix::process::CommandExt::process_group(cmd, 0);
    let mut child = cmd.spawn().context("starting the command")?;
    let start = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(Some(status)),
            Ok(None) => {}
            Err(e) => break Err(e),
        }
        // Not `start + limit`: that panics on a huge limit.
        if start.elapsed() >= limit || stop.load(Ordering::SeqCst) {
            break Ok(None);
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    kill_all(&mut child, marker);
    status.context("waiting for the command")
}

/// Kill `child`, its process group and every process that has its marker.
fn kill_all(child: &mut Child, marker: &str) {
    // The group's id stays taken while any process is in it.
    #[cfg(unix)]
    kill(&[format!("-{}", child.id())]);
    let _ = child.kill();
    let _ = child.wait();
    // Again while something is found: it may have been starting another.
    #[cfg(target_os = "linux")]
    for _ in 0..5 {
        let found = marked(marker);
        if found.is_empty() {
            break;
        }
        kill(&found);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = marker;
}

#[cfg(unix)]
fn kill(targets: &[String]) {
    let _ = Command::new("sh")
        .args(["-c", r#"kill -s KILL -- "$@""#, "sh"])
        .args(targets)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
}

/// The ids of the processes whose environment has this run's marker.
#[cfg(target_os = "linux")]
fn marked(marker: &str) -> Vec<String> {
    let wanted = format!("{MARKER}={marker}");
    let Ok(processes) = std::fs::read_dir("/proc") else {
        return Vec::new();
    };
    processes
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|id| id.bytes().all(|b| b.is_ascii_digit()))
        .filter(|id| {
            std::fs::read(format!("/proc/{id}/environ"))
                .is_ok_and(|env| env.split(|&b| b == 0).any(|v| v == wanted.as_bytes()))
        })
        .collect()
}

/// Push `new`, which adds to `head`, to `branch` of `remote`, only if the
/// branch is still at `head`. The inner error says why nothing was pushed.
pub fn push(
    git: &Git,
    remote: &str,
    branch: &str,
    head: &str,
    new: &str,
) -> Result<std::result::Result<(), String>> {
    let name = format!("refs/heads/{branch}");
    // A lease, not a force: `new` adds to `head` (see `new_commits`), and a
    // branch that was moved back would accept a plain push.
    let lease = format!("--force-with-lease={name}:{head}");
    let spec = format!("{new}:{name}");
    let pushed = git.run(&[
        "push",
        "--quiet",
        "--no-follow-tags",
        "--no-recurse-submodules",
        &lease,
        "--",
        remote,
        &spec,
    ]);
    let Err(error) = pushed else {
        return Ok(Ok(()));
    };
    let listed = git.run(&["ls-remote", "--", remote, &name])?;
    let unmoved = listed
        .lines()
        .any(|line| line.split_once('\t') == Some((head, name.as_str())));
    Ok(Err(if unmoved {
        eprintln!("yonk: warning: {error}");
        "the push was refused".into()
    } else {
        "the branch moved meanwhile".into()
    }))
}
