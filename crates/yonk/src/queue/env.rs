//! Optional live smoke checks for the exact merge candidate.
// Remove when queue run exposes the environment commands (yonk-a80.5 follow-up).
#![cfg_attr(not(test), allow(dead_code))]

use anyhow::{ensure, Context, Result};
use std::{
    path::PathBuf,
    process::{Command, ExitStatus, Stdio},
    time::{Duration, SystemTime, UNIX_EPOCH},
};
use yonk_core::queue::{
    self,
    engine::{Backend, Build, Entry, Verdict, Waiting},
    git::Git,
    Error,
};

pub trait Environment {
    type Handle;
    /// Outer errors abort the step. Inner errors blame the candidate.
    /// Implementations clean up partial starts before returning either error.
    fn up(
        &mut self,
        tip: &str,
        candidate: &str,
        prs: &[u64],
    ) -> Result<Result<Self::Handle, String>>;
    fn smoke(&mut self, h: &Self::Handle) -> Result<Verdict>;
    fn down(&mut self, h: Self::Handle) -> Result<()>;
}

pub struct EnvChecked<B, E> {
    pub inner: B,
    pub env: E,
}

fn warn_cleanup(result: Result<()>) {
    if let Err(e) = result {
        eprintln!("warning: queue environment cleanup failed: {e:#}");
    }
}

// The parallel methods are left at their defaults on purpose: runs started by
// the inner backend would skip the environment's smoke check.
impl<B: Backend, E: Environment> Backend for EnvChecked<B, E> {
    fn tip(&mut self) -> queue::Result<String> {
        self.inner.tip()
    }
    fn build(&mut self, tip: &str, batch: &[&Entry]) -> queue::Result<Build> {
        self.inner.build(tip, batch)
    }
    fn build_prefix(&mut self, tip: &str, batch: &[&Entry]) -> queue::Result<(Build, usize)> {
        self.inner.build_prefix(tip, batch)
    }
    fn waiting(&self) -> Vec<Waiting> {
        self.inner.waiting()
    }
    fn land(&mut self, tip: &str, candidate: &str) -> queue::Result<bool> {
        self.inner.land(tip, candidate)
    }
    /// Main's tests only: a PR whose environment fails is still blamed for it.
    fn test_main(
        &mut self,
        tip: &str,
        timeout: Option<Duration>,
    ) -> queue::Result<Option<Verdict>> {
        self.inner.test_main(tip, timeout)
    }
    fn test(&mut self, tip: &str, candidate: &str, batch: &[&Entry]) -> queue::Result<Verdict> {
        self.test_within(tip, candidate, batch, None)
    }
    /// `timeout` limits the inner backend's tests, not the environment.
    fn test_within(
        &mut self,
        tip: &str,
        candidate: &str,
        batch: &[&Entry],
        timeout: Option<Duration>,
    ) -> queue::Result<Verdict> {
        let tested = self.inner.test_within(tip, candidate, batch, timeout)?;
        if let fail @ Verdict::Fail(_) = tested {
            return Ok(fail);
        }
        let prs: Vec<_> = batch.iter().map(|e| e.pr).collect();
        let handle = match self.env.up(tip, candidate, &prs).map_err(Error::other)? {
            Ok(h) => h,
            Err(m) => return Ok(Verdict::Fail(format!("environment did not come up: {m}"))),
        };
        let result = self.env.smoke(&handle);
        warn_cleanup(self.env.down(handle));
        result.map_err(Error::other).map(|v| match v {
            Verdict::Pass => Verdict::Pass,
            Verdict::Fail(m) => Verdict::Fail(format!("smoke check failed: {m}")),
        })
    }
}

/// Trusted shell commands, e.g. `yonk env up` and `yonk env down`.
pub struct CommandEnv<'a> {
    pub git: &'a Git,
    pub up_cmd: String,
    pub smoke_cmd: String,
    pub down_cmd: String,
}

pub struct Worktree {
    dir: PathBuf,
    base: String,
    candidate: String,
    prs: String,
}

fn temp_path() -> Result<PathBuf> {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
    Ok(std::env::temp_dir().join(format!("yonk-queue-env-{}-{nanos}", std::process::id())))
}

impl Worktree {
    fn run(&self, cmd: &str) -> Result<ExitStatus> {
        Command::new("sh")
            .arg("-c")
            .arg(cmd)
            .current_dir(&self.dir)
            .env("YONK_QUEUE_BASE", &self.base)
            .env("YONK_QUEUE_CANDIDATE", &self.candidate)
            .env("YONK_QUEUE_PRS", &self.prs)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .stdin(Stdio::null())
            .status()
            .context("running queue environment command")
    }
}

impl Environment for CommandEnv<'_> {
    type Handle = Worktree;
    fn up(&mut self, tip: &str, candidate: &str, prs: &[u64]) -> Result<Result<Worktree, String>> {
        let dir = temp_path()?;
        self.git.run(&[
            "worktree",
            "add",
            "--quiet",
            "--detach",
            &dir.to_string_lossy(),
            candidate,
        ])?;
        let h = Worktree {
            dir,
            base: tip.into(),
            candidate: candidate.into(),
            prs: prs.iter().map(u64::to_string).collect::<Vec<_>>().join(" "),
        };
        let status = h.run(&self.up_cmd);
        if matches!(&status,Ok(s) if s.success()) {
            return Ok(Ok(h));
        }
        warn_cleanup(self.down(h));
        let status = status?;
        ensure!(
            !matches!(status.code(), Some(126 | 127)),
            "cannot execute environment startup command ({status})"
        );
        Ok(Err(format!("startup failed ({status})")))
    }
    fn smoke(&mut self, h: &Worktree) -> Result<Verdict> {
        let status = h.run(&self.smoke_cmd)?;
        Ok(if status.success() {
            Verdict::Pass
        } else {
            Verdict::Fail(format!("smoke command exited ({status})"))
        })
    }
    fn down(&mut self, h: Worktree) -> Result<()> {
        let status = h.run(&self.down_cmd);
        let removed = self
            .git
            .run(&["worktree", "remove", "--force", &h.dir.to_string_lossy()]);
        if removed.is_err() {
            let _ = std::fs::remove_dir_all(&h.dir);
        }
        self.git.run(&["worktree", "prune"])?;
        removed?;
        let status = status?;
        ensure!(status.success(), "shutdown failed ({status})");
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use yonk_core::queue::engine::{step, State, Step, Touch};

    #[derive(Default)]
    struct Fake {
        main: String,
        fail: bool,
        timeout: Option<Duration>,
        /// Most PRs in one candidate.
        limit: Option<usize>,
    }
    impl Backend for Fake {
        fn tip(&mut self) -> queue::Result<String> {
            Ok(self.main.clone())
        }
        fn build(&mut self, tip: &str, batch: &[&Entry]) -> queue::Result<Build> {
            let mut candidate = tip.to_owned();
            for e in batch {
                candidate.push_str(&e.head);
            }
            Ok(Build::Merged(candidate))
        }
        fn build_prefix(&mut self, tip: &str, batch: &[&Entry]) -> queue::Result<(Build, usize)> {
            let n = self.limit.unwrap_or(batch.len()).min(batch.len());
            Ok((self.build(tip, &batch[..n])?, n))
        }
        fn test(&mut self, _: &str, _: &str, _: &[&Entry]) -> queue::Result<Verdict> {
            Ok(if self.fail {
                Verdict::Fail("tests".into())
            } else {
                Verdict::Pass
            })
        }
        fn test_within(
            &mut self,
            tip: &str,
            candidate: &str,
            batch: &[&Entry],
            timeout: Option<Duration>,
        ) -> queue::Result<Verdict> {
            self.timeout = timeout;
            self.test(tip, candidate, batch)
        }
        fn test_main(
            &mut self,
            tip: &str,
            timeout: Option<Duration>,
        ) -> queue::Result<Option<Verdict>> {
            self.timeout = timeout;
            self.test(tip, tip, &[]).map(Some)
        }
        fn land(&mut self, tip: &str, candidate: &str) -> queue::Result<bool> {
            assert_eq!(tip, self.main);
            assert!(!candidate.contains('2'));
            self.main = candidate.into();
            Ok(true)
        }
    }

    #[derive(Default)]
    struct FakeEnv {
        calls: Vec<&'static str>,
        fault: Option<&'static str>,
    }
    impl Environment for FakeEnv {
        type Handle = String;
        fn up(&mut self, _: &str, candidate: &str, _: &[u64]) -> Result<Result<String, String>> {
            self.calls.push("up");
            ensure!(self.fault != Some("infra"), "infra");
            Ok(if self.fault == Some("start") {
                Err("start".into())
            } else {
                Ok(candidate.into())
            })
        }
        fn smoke(&mut self, h: &String) -> Result<Verdict> {
            self.calls.push("smoke");
            ensure!(self.fault != Some("smoke"), "smoke");
            Ok(if h.contains('2') {
                Verdict::Fail("broken".into())
            } else {
                Verdict::Pass
            })
        }
        fn down(&mut self, _: String) -> Result<()> {
            self.calls.push("down");
            ensure!(self.fault != Some("down"), "down");
            Ok(())
        }
    }

    fn queue(n: u64) -> State {
        let mut state = State::default();
        for pr in 1..=n {
            state.enqueue(Entry {
                pr,
                head: pr.to_string(),
                touches: vec![Touch::file(pr.to_string())],
            });
        }
        state
    }

    #[test]
    fn smoke_failure_rejects_batch() -> Result<()> {
        let mut state = queue(3);
        let mut backend = EnvChecked {
            inner: Fake::default(),
            env: FakeEnv::default(),
        };
        assert!(
            matches!(step(&mut state,&mut backend,8)?,Step::Split{reason,..} if reason.starts_with("smoke check failed"))
        );
        let mut rejected = vec![];
        loop {
            match step(&mut state, &mut backend, 8)? {
                Step::Idle => break,
                Step::Ejected { pr, .. } => rejected.push(pr),
                _ => {}
            }
        }
        assert_eq!(rejected, [2]);
        assert_eq!(backend.inner.main, "13");
        assert_eq!(backend.env.calls, ["up", "smoke", "down"].repeat(5));
        Ok(())
    }

    #[test]
    fn timeout_reaches_the_inner_backend() -> Result<()> {
        let mut backend = EnvChecked {
            inner: Fake::default(),
            env: FakeEnv::default(),
        };
        let limit = Some(Duration::from_secs(7));
        assert_eq!(backend.test_within("", "1", &[], limit)?, Verdict::Pass);
        assert_eq!(backend.inner.timeout, limit);
        assert_eq!(backend.env.calls, ["up", "smoke", "down"]);
        assert_eq!(backend.test("", "1", &[])?, Verdict::Pass);
        assert_eq!(backend.inner.timeout, None);
        Ok(())
    }

    #[test]
    fn main_is_tested_by_the_inner_backend_without_an_environment() -> Result<()> {
        for (fail, expected) in [
            (false, Verdict::Pass),
            (true, Verdict::Fail("tests".into())),
        ] {
            let mut backend = EnvChecked {
                inner: Fake {
                    fail,
                    ..Default::default()
                },
                env: FakeEnv::default(),
            };
            let limit = Some(Duration::from_secs(7));
            assert_eq!(backend.test_main("", limit)?, Some(expected));
            assert_eq!(backend.inner.timeout, limit);
            assert!(backend.env.calls.is_empty());
        }
        Ok(())
    }

    #[test]
    fn a_short_batch_from_the_inner_backend_stays_short() -> Result<()> {
        let mut state = queue(3);
        let mut backend = EnvChecked {
            inner: Fake {
                limit: Some(1),
                ..Default::default()
            },
            env: FakeEnv::default(),
        };
        assert!(matches!(
            step(&mut state, &mut backend, 8)?,
            Step::Landed { prs, .. } if prs == [(1, "1".to_string())]
        ));
        assert_eq!(backend.inner.main, "1");
        assert_eq!(state.next_batch(8), [2, 3]);
        Ok(())
    }

    #[test]
    fn outcomes() {
        for (fault, candidate, expected, calls) in [
            ("tests", "1", Some("tests"), 0),
            ("start", "1", Some("environment did not come up: start"), 1),
            ("infra", "1", None, 1),
            ("smoke", "1", None, 3),
            ("ok", "2", Some("smoke check failed: broken"), 3),
            ("ok", "1", Some(""), 3),
            ("down", "1", Some(""), 3),
            ("down", "2", Some("smoke check failed: broken"), 3),
        ] {
            let mut backend = EnvChecked {
                inner: Fake {
                    fail: fault == "tests",
                    ..Default::default()
                },
                env: FakeEnv {
                    fault: Some(fault),
                    ..Default::default()
                },
            };
            if let Some(msg) = expected {
                let verdict = if msg.is_empty() {
                    Verdict::Pass
                } else {
                    Verdict::Fail(msg.into())
                };
                assert_eq!(backend.test("", candidate, &[]).unwrap(), verdict);
            } else {
                let mut state = queue(1);
                let before = state.clone();
                assert!(step(&mut state, &mut backend, 8).is_err());
                assert_eq!(state, before);
                assert!(backend.inner.main.is_empty());
            }
            assert_eq!(backend.env.calls, ["up", "smoke", "down"][..calls]);
        }
    }

    #[test]
    fn command_worktree() -> Result<()> {
        let git = Git { repo: temp_path()? };
        std::fs::create_dir(&git.repo)?;
        git.run(&["init", "-q"])?;
        git.run(&["commit", "--allow-empty", "-m", "base"])?;
        let base = git.run(&["rev-parse", "HEAD"])?;
        git.run(&["commit", "--allow-empty", "-m", "candidate"])?;
        let candidate = git.run(&["rev-parse", "HEAD"])?;
        git.run(&["checkout", "--detach", base.trim()])?;
        let before = git.run(&["worktree", "list"])?;
        for smoke in ["true", "false"] {
            let up = r#"
                set -e
                test "$(git rev-parse HEAD)" = "$YONK_QUEUE_CANDIDATE"
                test "$(git rev-parse HEAD^)" = "$YONK_QUEUE_BASE"
                test -z "$YONK_QUEUE_PRS"
                touch live
            "#;
            let mut backend = EnvChecked {
                inner: Fake::default(),
                env: CommandEnv {
                    git: &git,
                    up_cmd: up.into(),
                    smoke_cmd: format!("test -f live && {smoke}"),
                    down_cmd: "rm live".into(),
                },
            };
            let verdict = backend.test(base.trim(), candidate.trim(), &[])?;
            assert_eq!(verdict == Verdict::Pass, smoke == "true");
            assert_eq!(git.run(&["worktree", "list"])?, before);
        }
        std::fs::remove_dir_all(git.repo)?;
        Ok(())
    }
}
