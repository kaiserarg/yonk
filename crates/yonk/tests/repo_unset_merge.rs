//! A repo's own `-merge` (or `merge=binary`) stays the repo's after
//! `yonk setup` (bead yonk-9m6a), end to end through real `git merge` runs
//! with the built binary on `PATH`. Local git only, no network.
//!
//! nestjs/nest 8f2d169be5ff, in miniature: nest marks `package-lock.json
//! -diff -merge`. One side bumped vite in `package.json` and the lockfile;
//! the other merged a renovate bump of oxlint in `package.json` only (its
//! lockfile kept the old oxlint) and a dependabot bump of a nats package in
//! the lockfile. Yonk used to override `-merge` and merge the lockfile key by
//! key: a clean result whose `packages[""]` disagrees with the merged
//! `package.json`, which `npm ci` rejects. The repo asked git to always
//! conflict on that file, so now it does, as with plain git.

#[path = "../src/test_support.rs"]
mod test_support;

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// A temp git repo with an isolated config, removed on drop.
struct Repo {
    root: PathBuf,
    dir: PathBuf,
    path_env: OsString,
}

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn text(b: &[u8]) -> String {
    String::from_utf8_lossy(b).into_owned()
}

impl Repo {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("yonk-unset-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let dir = root.join("repo");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(root.join("gitconfig"), "").unwrap();
        // The merge driver runs `yonk` from PATH: the built binary.
        let bin = Path::new(env!("CARGO_BIN_EXE_yonk")).parent().unwrap();
        let mut paths = vec![bin.to_path_buf()];
        paths.extend(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ));
        let r = Repo {
            root,
            dir,
            path_env: std::env::join_paths(paths).unwrap(),
        };
        r.git(&["init", "-q", "-b", "main"]);
        r
    }

    fn cmd(&self, program: &str) -> Command {
        let mut c = Command::new(program);
        c.current_dir(&self.dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env("PATH", &self.path_env)
            .env("YONK_STATS", "0")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.root.join("gitconfig"))
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "t@example.com");
        c
    }

    fn git_out(&self, args: &[&str]) -> Output {
        self.cmd("git")
            .args(args)
            .output()
            .expect("git is installed")
    }

    fn git(&self, args: &[&str]) -> String {
        let out = self.git_out(args);
        assert!(
            out.status.success(),
            "git {args:?}: {}{}",
            text(&out.stdout),
            text(&out.stderr)
        );
        text(&out.stdout).trim().to_string()
    }

    fn setup(&self) -> String {
        let out = self
            .cmd(env!("CARGO_BIN_EXE_yonk"))
            .args(["setup", "--no-merge-check"])
            .output()
            .expect("run yonk");
        assert!(out.status.success(), "{}", text(&out.stderr));
        text(&out.stdout)
    }

    fn write(&self, rel: &str, body: &str) {
        std::fs::write(self.dir.join(rel), body).unwrap();
    }

    fn read(&self, rel: &str) -> String {
        std::fs::read_to_string(self.dir.join(rel)).unwrap()
    }

    fn commit(&self, msg: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--no-verify", "-m", msg]);
    }

    /// The unmerged paths after a stopped merge.
    fn conflicted(&self) -> Vec<String> {
        self.git(&["diff", "--name-only", "--diff-filter=U"])
            .lines()
            .map(str::to_owned)
            .collect()
    }
}

fn manifest(oxlint: &str, vite: &str) -> String {
    format!(
        "{{\n  \"name\": \"app\",\n  \"version\": \"1.0.0\",\n  \"devDependencies\": {{\n    \
         \"oxlint\": \"{oxlint}\",\n    \"vite\": \"{vite}\"\n  }}\n}}\n"
    )
}

fn package(name: &str, version: &str) -> String {
    format!(
        "    \"node_modules/{name}\": {{\n      \"version\": \"{version}\",\n      \
         \"resolved\": \"https://registry.npmjs.org/{name}/-/{name}-{version}.tgz\",\n      \
         \"dev\": true\n    }}"
    )
}

fn lockfile(oxlint: &str, nats: &str, vite: &str) -> String {
    format!(
        "{{\n  \"name\": \"app\",\n  \"version\": \"1.0.0\",\n  \"lockfileVersion\": 3,\n  \
         \"requires\": true,\n  \"packages\": {{\n    \"\": {{\n      \"name\": \"app\",\n      \
         \"version\": \"1.0.0\",\n      \"devDependencies\": {{\n        \
         \"oxlint\": \"{oxlint}\",\n        \"vite\": \"{vite}\"\n      }}\n    }},\n{},\n{},\n{}\n  }}\n}}\n",
        package("nats", nats),
        package("oxlint", oxlint),
        package("vite", vite),
    )
}

/// Builds the nest merge under `attrs` (the repo's root `.gitattributes`),
/// runs `yonk setup` and `git merge`, and returns the repo, whether the
/// merge stopped, and setup's output.
fn nest_merge(name: &str, attrs: &str) -> (Repo, bool, String) {
    let r = Repo::new(name);
    r.write(".gitattributes", attrs);
    r.write("package.json", &manifest("1.77.0", "8.0.16"));
    r.write("package-lock.json", &lockfile("1.77.0", "3.3.1", "8.0.16"));
    r.commit("base");
    let setup = r.setup();
    // Both branches carry setup's block, as in a repo that committed it.
    r.commit("yonk setup");
    r.git(&["checkout", "-q", "-b", "deps"]);
    // renovate: package.json only; dependabot: the lockfile only.
    r.write("package.json", &manifest("1.78.0", "8.0.16"));
    r.write("package-lock.json", &lockfile("1.77.0", "3.4.0", "8.0.16"));
    r.commit("bump oxlint and nats");
    r.git(&["checkout", "-q", "main"]);
    r.write("package.json", &manifest("1.77.0", "8.2.1"));
    r.write("package-lock.json", &lockfile("1.77.0", "3.3.1", "8.2.1"));
    r.commit("upgrade vite");
    let out = r.git_out(&["merge", "--no-edit", "--no-verify", "deps"]);
    (r, !out.status.success(), setup)
}

/// The repo's `-merge` on the lockfile keeps git's conflict after `yonk
/// setup`, and setup says it kept the line. `package.json`, which the repo
/// left to git's text merge, still goes to Yonk and merges both bumps.
#[test]
fn repo_unset_merge_lockfile_keeps_its_conflict() {
    let (r, stopped, setup) = nest_merge(
        "nest",
        "package-lock.json -diff -merge\npackage-lock.json linguist-generated=true\n",
    );
    assert!(
        setup.contains("keeping this repo's own merge setting: package-lock.json -merge"),
        "{setup}"
    );
    assert!(stopped, "the merge must stop on the lockfile");
    assert_eq!(r.conflicted(), vec!["package-lock.json".to_owned()]);
    assert_eq!(r.read("package.json"), manifest("1.78.0", "8.2.1"));
    assert_eq!(
        r.git(&["check-attr", "merge", "--", "package-lock.json"]),
        "package-lock.json: merge: unset"
    );
}

/// `merge=binary`, and the `binary` macro, are the same request.
#[test]
fn repo_binary_lockfile_keeps_its_conflict() {
    for (name, attrs) in [
        ("mbinary", "package-lock.json merge=binary\n"),
        ("binary", "package-lock.json binary\n"),
    ] {
        let (r, stopped, _) = nest_merge(name, attrs);
        assert!(stopped, "{attrs}");
        assert_eq!(
            r.conflicted(),
            vec!["package-lock.json".to_owned()],
            "{attrs}"
        );
    }
}

/// The control: without the repo's `-merge`, Yonk merges the lockfile key by
/// key and the merge is clean. The result is what yonk-9m6a found: the
/// lockfile still locks oxlint 1.77.0 while the merged `package.json` asks
/// for 1.78.0 (the deps side never updated its lockfile), so `npm ci` would
/// reject it. Only the repo's `-merge` asks for the conflict that catches it.
#[test]
fn without_the_repo_attribute_yonk_merges_the_lockfile() {
    let (r, stopped, _) = nest_merge("control", "* text=auto\n");
    assert!(!stopped, "the merge is clean without -merge");
    assert_eq!(r.read("package.json"), manifest("1.78.0", "8.2.1"));
    assert_eq!(
        r.read("package-lock.json"),
        lockfile("1.77.0", "3.4.0", "8.2.1")
    );
}
