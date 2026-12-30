//! [`PolicyBackend`] as an embedder calls it: what it refuses at landing.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;

use yonk_core::policy::ActorKind;
use yonk_core::queue::engine::{Backend, Build, Entry};
use yonk_core::queue::git::{Git, GitBackend};
use yonk_core::queue::policy::{Actors, PolicyBackend};

const POLICY: &str = r#"{ "rules": [
  { "name": "people-only", "effect": "deny", "actors": ["agent"], "paths": ["payments/"] }
] }"#;

struct Repo(Git);

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0.repo);
    }
}

impl Repo {
    fn new(name: &str) -> Repo {
        let dir: PathBuf =
            std::env::temp_dir().join(format!("yonk-core-policy-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let repo = Repo(Git { repo: dir });
        repo.git(&["init", "-q", "-b", "main"]);
        repo.git(&["config", "user.email", "t@example.com"]);
        repo.git(&["config", "user.name", "t"]);
        repo.git(&["config", "commit.gpgsign", "false"]);
        repo.commit("README.md", "hi\n");
        repo
    }

    fn git(&self, args: &[&str]) -> String {
        let out = Command::new("git")
            .arg("-C")
            .arg(&self.0.repo)
            .args(args)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()
            .expect("git runs");
        assert!(out.status.success(), "git {args:?} failed: {out:?}");
        String::from_utf8(out.stdout).unwrap().trim().to_string()
    }

    fn commit(&self, path: &str, text: &str) -> String {
        let file = self.0.repo.join(path);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", path]);
        self.git(&["rev-parse", "HEAD"])
    }

    /// A PR off main that writes `path`.
    fn pr(&self, n: u64, path: &str) -> Entry {
        self.pr_writing(n, path, "x\n")
    }

    fn pr_writing(&self, n: u64, path: &str, text: &str) -> Entry {
        self.git(&["checkout", "-q", "-B", &format!("pr{n}"), "main"]);
        let head = self.commit(path, text);
        self.git(&["checkout", "-q", "main"]);
        Entry {
            pr: n,
            head,
            touches: Vec::new(),
        }
    }

    fn backend(&self, actors: &Actors) -> PolicyBackend<GitBackend<'_>> {
        let inner = GitBackend {
            git: &self.0,
            remote: None,
            main: "main".into(),
            test_cmd: "true".into(),
            yonk: "false".into(),
            strict_check: None,
            slots: Default::default(),
        };
        PolicyBackend::new(inner, actors.clone())
    }
}

fn merged(build: Build) -> String {
    match build {
        Build::Merged(commit) => commit,
        other => panic!("not merged: {other:?}"),
    }
}

#[test]
fn a_candidate_refused_at_landing_lands_nothing() {
    let repo = Repo::new("actor");
    repo.commit(".yonk/policy.json", POLICY);
    let entry = repo.pr(1, "payments/a.txt");
    let actors = Actors::default();
    actors.set(&BTreeMap::from([(1, ActorKind::Human)]));
    let mut backend = repo.backend(&actors);
    let tip = backend.tip().unwrap();
    let candidate = merged(backend.build(&tip, &[&entry]).unwrap());
    // The same candidate, no longer a person's: build it again.
    actors.set(&BTreeMap::new());
    assert!(!backend.land(&tip, &candidate).unwrap());
    assert_eq!(repo.git(&["rev-parse", "main"]), tip);
    // A candidate it did not build can't be judged.
    let error = backend
        .land(&tip, &entry.head).unwrap_err().to_string();
    assert!(error.contains("can't tell"), "{error}");
    assert_eq!(repo.git(&["rev-parse", "main"]), tip);
}

#[test]
fn a_stricter_policy_than_at_build_time_sends_the_candidate_back_to_be_built() {
    let repo = Repo::new("speculative");
    let base = repo.git(&["rev-parse", "main"]);
    let entry = repo.pr(1, "payments/a.txt");
    let actors = Actors::default();
    let mut backend = repo.backend(&actors);
    let candidate = merged(backend.build(&base, &[&entry]).unwrap());
    // Main moves to a commit with a policy, and the landing is tried on it.
    let tip = repo.commit(".yonk/policy.json", POLICY);
    assert!(!backend.land(&tip, &candidate).unwrap());
    assert_eq!(repo.git(&["rev-parse", "main"]), tip);
}

#[test]
fn a_policy_that_lands_ahead_in_a_train_sends_the_next_batch_back() {
    let repo = Repo::new("train");
    let first = repo.pr_writing(1, ".yonk/policy.json", POLICY);
    let second = repo.pr(2, "payments/a.txt");
    let mut backend = repo.backend(&Actors::default());
    let base = backend.tip().unwrap();
    let c1 = merged(backend.build(&base, &[&first]).unwrap());
    let c2 = merged(backend.build(&c1, &[&second]).unwrap());
    assert!(backend.land(&base, &c1).unwrap());
    assert!(!backend.land(&c1, &c2).unwrap());
    assert_eq!(repo.git(&["rev-parse", "main"]), c1);
    let tip = backend.tip().unwrap();
    match backend.build(&tip, &[&second]).unwrap() {
        Build::Reject { pr: 2, reason } => assert!(reason.starts_with("policy: "), "{reason}"),
        other => panic!("not rejected: {other:?}"),
    }
}
