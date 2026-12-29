//! `yonk sync` and `yonk land` against real git repositories with a local
//! bare remote (bead yonk-5ns.7). Offline: the only "network" is a
//! `file://`-less path remote, and `gh` is a fake script on `PATH`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

/// A temp dir holding `remote.git` (bare), `seed` (pushes main) and `work`
/// (the agent's clone, on `agent/yonk-abc.1`).
struct Fixture {
    root: PathBuf,
}

const APP: &str = "\
def greet(name):
    return \"hi \" + name


def total(xs):
    return sum(xs)
";

fn yonk_exe() -> &'static str {
    env!("CARGO_BIN_EXE_yonk")
}

impl Fixture {
    fn new(tag: &str) -> Fixture {
        let root =
            std::env::temp_dir().join(format!("yonk-sync-land-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let f = Fixture { root };
        f.git(".", &["init", "-q", "--bare", "remote.git"]);
        f.git("remote.git", &["symbolic-ref", "HEAD", "refs/heads/main"]);
        f.git(".", &["init", "-q", "seed"]);
        f.git("seed", &["symbolic-ref", "HEAD", "refs/heads/main"]);
        f.write("seed", "app.py", APP);
        f.write("seed", ".gitattributes", "*.py merge=yonk\n");
        f.commit("seed", "base");
        f.git("seed", &["remote", "add", "origin", "../remote.git"]);
        f.git("seed", &["push", "-q", "origin", "main"]);
        f.git(".", &["clone", "-q", "remote.git", "work"]);
        f.git("work", &["switch", "-q", "-c", "agent/yonk-abc.1"]);
        f
    }

    fn dir(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    fn cmd(&self, program: &str, rel: &str) -> Command {
        let mut c = Command::new(program);
        c.current_dir(self.dir(rel))
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("YONK_AGENT")
            .env("GIT_CEILING_DIRECTORIES", &self.root)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("HOME", &self.root)
            .env("GIT_AUTHOR_NAME", "Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com");
        c
    }

    fn git_out(&self, rel: &str, args: &[&str]) -> String {
        let o = self
            .cmd("git", rel)
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .output()
            .expect("git is installed");
        assert!(
            o.status.success(),
            "git {args:?} in {rel}: {}",
            String::from_utf8_lossy(&o.stderr)
        );
        String::from_utf8_lossy(&o.stdout).trim().to_string()
    }

    fn git(&self, rel: &str, args: &[&str]) {
        self.git_out(rel, args);
    }

    fn write(&self, rel: &str, name: &str, text: &str) {
        std::fs::write(self.dir(rel).join(name), text).unwrap();
    }

    fn read(&self, rel: &str, name: &str) -> String {
        std::fs::read_to_string(self.dir(rel).join(name)).unwrap()
    }

    fn commit(&self, rel: &str, msg: &str) {
        self.git(rel, &["add", "-A"]);
        self.git(
            rel,
            &["-c", "commit.gpgsign=false", "commit", "-q", "-m", msg],
        );
    }

    /// Register this build of yonk as `work`'s merge driver.
    fn install_driver(&self) {
        let driver = format!("{} merge --marker-size %L %O %A %B %P", yonk_exe());
        self.git("work", &["config", "merge.yonk.driver", &driver]);
    }

    /// `seed` commits `app` as app.py on main and pushes it.
    fn main_moves(&self, app: &str, msg: &str) {
        self.write("seed", "app.py", app);
        self.commit("seed", msg);
        self.git("seed", &["push", "-q", "origin", "main"]);
    }

    fn yonk(&self, args: &[&str]) -> Output {
        self.yonk_with_path(args, None)
    }

    fn yonk_with_path(&self, args: &[&str], path_prefix: Option<&Path>) -> Output {
        let mut c = self.cmd(yonk_exe(), "work");
        c.args(args);
        let path = std::env::var_os("PATH").unwrap_or_default();
        // Never reach a real gh: only the fake one, if any. A directory that
        // holds gh (on CI runners that is /usr/bin, next to git) is swapped
        // for a shim directory linking everything in it but gh.
        let mut dirs: Vec<PathBuf> = std::env::split_paths(&path)
            .enumerate()
            .map(|(i, d)| {
                if d.join("gh").exists() {
                    self.without_gh(&d, i)
                } else {
                    d
                }
            })
            .collect();
        if let Some(p) = path_prefix {
            dirs.insert(0, p.to_path_buf());
        }
        c.env("PATH", std::env::join_paths(dirs).unwrap());
        c.output().expect("run yonk")
    }

    /// A directory (made once per fixture) of symlinks to every entry of
    /// `dir` except `gh`.
    fn without_gh(&self, dir: &Path, index: usize) -> PathBuf {
        let shim = self.dir(&format!("path-no-gh-{index}"));
        if shim.exists() {
            return shim;
        }
        std::fs::create_dir_all(&shim).unwrap();
        for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
            let name = entry.file_name();
            if name == "gh" {
                continue;
            }
            let _ = std::os::unix::fs::symlink(entry.path(), shim.join(&name));
        }
        shim
    }

    /// Every ref and its target, in both the clone and the remote, plus the
    /// clone's status: what "changed nothing" compares.
    fn snapshot(&self) -> String {
        let refs =
            |rel: &str| self.git_out(rel, &["for-each-ref", "--format=%(refname) %(objectname)"]);
        format!(
            "{}\n--\n{}\n--\n{}\n--\n{}",
            refs("work"),
            refs("remote.git"),
            self.git_out("work", &["status", "--porcelain"]),
            self.git_out("work", &["rev-parse", "HEAD"]),
        )
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn json(o: &Output) -> Value {
    serde_json::from_slice(&o.stdout).unwrap_or_else(|e| {
        panic!(
            "not JSON ({e}): {}\nstderr: {}",
            String::from_utf8_lossy(&o.stdout),
            String::from_utf8_lossy(&o.stderr)
        )
    })
}

fn code(o: &Output) -> i32 {
    o.status.code().unwrap_or(-1)
}

fn step<'a>(doc: &'a Value, name: &str) -> &'a Value {
    doc["steps"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == name)
        .unwrap_or_else(|| panic!("no step {name}: {doc}"))
}

#[test]
fn sync_clean_merges_with_the_yonk_driver_and_checks() {
    let f = Fixture::new("clean");
    f.install_driver();
    // Both sides append a different function at the end of the file: git's
    // line merge conflicts there, the yonk driver merges both.
    f.write(
        "work",
        "app.py",
        &format!("{APP}\n\ndef mine():\n    return 1\n"),
    );
    f.commit("work", "add mine");
    f.main_moves(
        &format!("{APP}\n\ndef theirs():\n    return 2\n"),
        "add theirs",
    );

    let o = f.yonk(&["sync", "--json"]);
    let doc = json(&o);
    assert_eq!(code(&o), 0, "{doc}");
    assert_eq!(doc["schema"], "yonk/sync");
    assert_eq!(doc["outcome"], "clean");
    assert_eq!(doc["driver"], true);
    assert_eq!(doc["onto"], "main");
    assert_eq!(step(&doc, "fetch")["command"], "git fetch origin main");
    assert_eq!(
        step(&doc, "merge")["command"],
        "git merge --no-edit origin/main"
    );
    assert_eq!(step(&doc, "check")["status"], "ok", "{doc}");
    let app = f.read("work", "app.py");
    assert!(
        app.contains("def mine") && app.contains("def theirs"),
        "{app}"
    );
    let parents = f.git_out("work", &["rev-list", "--parents", "-n", "1", "HEAD"]);
    assert_eq!(parents.split_whitespace().count(), 3, "a merge commit");

    // Again: already up to date, nothing to check. Text mode.
    let o = f.yonk(&["sync"]);
    let text = String::from_utf8_lossy(&o.stdout);
    assert_eq!(code(&o), 0, "{text}");
    assert!(text.contains("already up to date"), "{text}");
    assert!(text.trim_end().ends_with("clean"), "{text}");
}

#[test]
fn sync_rebase_replays_the_branch() {
    let f = Fixture::new("rebase");
    f.install_driver();
    f.write("work", "notes.txt", "mine\n");
    f.commit("work", "notes");
    f.main_moves(&APP.replace("sum(xs)", "sum(xs) + 0"), "total");
    let o = f.yonk(&["sync", "--rebase", "--json"]);
    let doc = json(&o);
    assert_eq!(code(&o), 0, "{doc}");
    assert_eq!(step(&doc, "rebase")["command"], "git rebase origin/main");
    assert_eq!(doc["mode"], "rebase");
    assert!(f.read("work", "app.py").contains("sum(xs) + 0"));
    let parents = f.git_out("work", &["rev-list", "--parents", "-n", "1", "HEAD"]);
    assert_eq!(parents.split_whitespace().count(), 2, "linear history");
    assert_eq!(f.git_out("work", &["log", "-1", "--format=%s"]), "notes");
}

#[test]
fn sync_conflict_stops_with_the_files_and_next_step() {
    let f = Fixture::new("conflict");
    f.install_driver();
    f.write("work", "app.py", &APP.replace("sum(xs)", "sum(xs) + 1"));
    f.commit("work", "mine");
    f.main_moves(&APP.replace("sum(xs)", "sum(xs) + 2"), "theirs");

    let o = f.yonk(&["sync", "--json"]);
    let doc = json(&o);
    assert_eq!(code(&o), 1, "{doc}");
    assert_eq!(doc["outcome"], "conflict");
    assert_eq!(doc["conflicts"], serde_json::json!(["app.py"]));
    assert_eq!(step(&doc, "merge")["status"], "failed");
    assert!(
        doc["steps"]
            .as_array()
            .unwrap()
            .iter()
            .all(|s| s["name"] != "check"),
        "stopped at the merge"
    );
    let next = doc["next_step"].as_str().unwrap();
    assert!(next.contains("git merge --abort"), "{next}");
    // The merge is left in progress for the agent to resolve.
    assert!(f.dir("work/.git/MERGE_HEAD").exists());

    // Text mode on a second clone state: refuses while the merge is open.
    let o = f.yonk(&["sync"]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert_eq!(code(&o), 2);
    assert!(err.contains("operation-in-progress"), "{err}");
}

#[test]
fn sync_refuses_a_dirty_tree_and_detached_head_without_changing_anything() {
    let f = Fixture::new("refuse");
    f.main_moves(&APP.replace("sum(xs)", "sum(xs) + 2"), "theirs");
    f.write("work", "app.py", &APP.replace("hi", "hey"));
    let before = f.snapshot();
    for args in [
        &["sync", "--json"][..],
        &["sync", "--json", "--dry-run"],
        &["land", "--json"],
    ] {
        let o = f.yonk(args);
        let doc = json(&o);
        assert_eq!(code(&o), 2, "{args:?}: {doc}");
        assert_eq!(doc["outcome"], "refused");
        assert_eq!(doc["error"]["code"], "dirty-tree");
        assert!(doc["error"]["next_step"]
            .as_str()
            .unwrap()
            .contains("--save"));
        assert_eq!(doc["steps"], serde_json::json!([]));
        assert_eq!(f.snapshot(), before, "{args:?} changed something");
    }

    f.git("work", &["checkout", "-q", "--", "app.py"]);
    f.git("work", &["checkout", "-q", "--detach"]);
    let before = f.snapshot();
    let o = f.yonk(&["sync", "--json"]);
    let doc = json(&o);
    assert_eq!(code(&o), 2);
    assert_eq!(doc["error"]["code"], "detached-head");
    assert!(doc["next_step"].as_str().unwrap().contains("git switch -c"));
    assert_eq!(f.snapshot(), before);

    // Text mode prints the code and the next step on stderr.
    let o = f.yonk(&["sync"]);
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("refused (detached-head)") && err.contains("next: "),
        "{err}"
    );

    // And a remote that does not exist.
    f.git("work", &["checkout", "-q", "agent/yonk-abc.1"]);
    let o = f.yonk(&["sync", "--json", "--remote", "nope"]);
    assert_eq!(json(&o)["error"]["code"], "no-remote");
}

#[test]
fn sync_save_stashes_and_restores_uncommitted_changes() {
    let f = Fixture::new("save");
    f.write("work", "notes.txt", "n\n");
    f.commit("work", "notes");
    f.main_moves(&APP.replace("sum(xs)", "sum(xs) + 2"), "theirs");
    f.write("work", "notes.txt", "n\nwip\n");
    let o = f.yonk(&["sync", "--save", "--json"]);
    let doc = json(&o);
    assert_eq!(code(&o), 0, "{doc}");
    assert_eq!(doc["saved"], true);
    assert_eq!(step(&doc, "save")["status"], "ok");
    assert_eq!(step(&doc, "restore")["status"], "ok");
    assert_eq!(f.read("work", "notes.txt"), "n\nwip\n");
    assert!(f.read("work", "app.py").contains("sum(xs) + 2"));
    assert_eq!(f.git_out("work", &["stash", "list"]), "");
}

#[test]
fn land_dry_run_prints_the_plan_and_changes_nothing() {
    let f = Fixture::new("land-plan");
    f.install_driver();
    f.write("work", "yonk.toml", "[land]\ncheck = \"test -f app.py\"\n");
    f.write("work", "app.py", &APP.replace("hi", "hey"));
    f.commit("work", "feat: hey");
    f.main_moves(&APP.replace("sum(xs)", "sum(xs) + 2"), "theirs");
    let bin = f.dir("bin");
    std::fs::create_dir_all(&bin).unwrap();
    write_fake_gh(&bin, &f.dir("gh.log"), false);
    let before = f.snapshot();

    let o = f.yonk_with_path(&["land", "--dry-run"], Some(&bin));
    let text = String::from_utf8_lossy(&o.stdout).into_owned();
    assert_eq!(code(&o), 0, "{text}{}", String::from_utf8_lossy(&o.stderr));
    let want = [
        "yonk land (dry run, nothing changed): agent/yonk-abc.1 <- origin/main (merge, yonk merge driver)",
        "  1. git fetch origin main",
        "  2. git merge --no-edit origin/main",
        "  3. yonk check HEAD",
        "  4. sh -c 'test -f app.py'",
        "  5. git push -u origin agent/yonk-abc.1",
        "  6. gh pr create --base main --head agent/yonk-abc.1 --title 'feat: hey' --body 'Bead: yonk-abc.1'",
    ];
    for line in want {
        assert!(text.contains(line), "missing {line:?} in:\n{text}");
    }
    assert!(text.trim_end().ends_with("planned"), "{text}");
    assert!(
        !text.contains("--force") && !text.contains("push -f") && !text.contains("+agent/"),
        "{text}"
    );
    assert_eq!(f.snapshot(), before, "dry run changed something");
    assert!(!f.dir("gh.log").exists(), "dry run ran gh");

    // The global flag, before the subcommand, plans too and changes nothing.
    for args in [["--dry-run", "land"], ["--dry-run", "sync"]] {
        let o = f.yonk_with_path(&args, Some(&bin));
        let text = String::from_utf8_lossy(&o.stdout).into_owned();
        assert_eq!(code(&o), 0, "{args:?}: {text}");
        assert!(text.contains("(dry run, nothing changed)"), "{text}");
        assert_eq!(f.snapshot(), before, "{args:?} changed something");
        assert!(!f.dir("gh.log").exists(), "{args:?} ran gh");
    }

    // JSON: the same plan, every step `planned`.
    let o = f.yonk_with_path(&["land", "--dry-run", "--json", "--save"], Some(&bin));
    let doc = json(&o);
    assert_eq!(code(&o), 0, "{doc}");
    assert_eq!(doc["outcome"], "planned");
    assert_eq!(doc["dry_run"], true);
    let names: Vec<&str> = doc["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["fetch", "merge", "check", "land-check", "push", "pr"]
    );
    assert!(doc["steps"]
        .as_array()
        .unwrap()
        .iter()
        .all(|s| s["status"] == "planned"));
    assert_eq!(f.snapshot(), before);

    // --rebase --no-pr changes the plan accordingly.
    let o = f.yonk(&["land", "--dry-run", "--json", "--rebase", "--no-pr"]);
    let doc = json(&o);
    assert_eq!(step(&doc, "rebase")["command"], "git rebase origin/main");
    assert!(step(&doc, "check")["command"]
        .as_str()
        .unwrap()
        .starts_with("yonk check --base origin/main --head "));
    assert!(doc["steps"]
        .as_array()
        .unwrap()
        .iter()
        .all(|s| s["name"] != "pr"));
}

/// A fake `gh` that logs its arguments; `pr view` fails unless `open`.
fn write_fake_gh(bin: &Path, log: &Path, open: bool) {
    let view = if open {
        "echo https://example.invalid/pr/7; exit 0"
    } else {
        "exit 1"
    };
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$*\" >> '{}'\ncase \"$2\" in\n  view) {view} ;;\n  create) echo https://example.invalid/pr/8 ;;\nesac\n",
        log.display()
    );
    let gh = bin.join("gh");
    std::fs::write(&gh, script).unwrap();
    let mut perm = std::fs::metadata(&gh).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut perm, 0o755);
    std::fs::set_permissions(&gh, perm).unwrap();
}

#[test]
fn land_syncs_checks_pushes_and_opens_the_pr() {
    let f = Fixture::new("land");
    f.install_driver();
    f.write("work", "yonk.toml", "[land]\ncheck = \"test -f app.py\"\n");
    f.write("work", "app.py", &APP.replace("hi", "hey"));
    f.commit("work", "feat: hey");
    f.main_moves(&APP.replace("sum(xs)", "sum(xs) + 2"), "theirs");
    let bin = f.dir("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let log = f.dir("gh.log");
    write_fake_gh(&bin, &log, false);

    let o = f.yonk_with_path(&["land", "--json"], Some(&bin));
    let doc = json(&o);
    assert_eq!(code(&o), 0, "{doc}");
    assert_eq!(doc["schema"], "yonk/land");
    assert_eq!(doc["outcome"], "landed");
    assert_eq!(doc["pr"], "https://example.invalid/pr/8");
    let head = f.git_out("work", &["rev-parse", "HEAD"]);
    assert_eq!(
        f.git_out("remote.git", &["rev-parse", "refs/heads/agent/yonk-abc.1"]),
        head
    );
    let calls = std::fs::read_to_string(&log).unwrap();
    assert!(calls.contains("pr view agent/yonk-abc.1"), "{calls}");
    assert!(calls.contains("pr create --base main --head agent/yonk-abc.1 --title feat: hey --body Bead: yonk-abc.1"), "{calls}");

    // Second land with the PR open: pushes, does not create another.
    f.write(
        "work",
        "app.py",
        &f.read("work", "app.py").replace("hey", "hello"),
    );
    f.commit("work", "feat: hello");
    std::fs::remove_file(&log).unwrap();
    write_fake_gh(&bin, &log, true);
    let o = f.yonk_with_path(&["land", "--json"], Some(&bin));
    let doc = json(&o);
    assert_eq!(code(&o), 0, "{doc}");
    assert_eq!(doc["pr"], "https://example.invalid/pr/7");
    assert!(!std::fs::read_to_string(&log).unwrap().contains("create"));
    let head = f.git_out("work", &["rev-parse", "HEAD"]);
    assert_eq!(
        f.git_out("remote.git", &["rev-parse", "refs/heads/agent/yonk-abc.1"]),
        head
    );
}

#[test]
fn land_stops_on_a_failing_check_and_never_force_pushes() {
    let f = Fixture::new("land-stop");
    f.write(
        "work",
        "yonk.toml",
        "[land]\ncheck = \"echo boom; exit 3\"\n",
    );
    f.write("work", "app.py", &APP.replace("hi", "hey"));
    f.commit("work", "feat: hey");
    let o = f.yonk(&["land", "--json", "--no-pr"]);
    let doc = json(&o);
    assert_eq!(code(&o), 1, "{doc}");
    assert_eq!(doc["outcome"], "check-failed");
    assert!(step(&doc, "land-check")["detail"]
        .as_str()
        .unwrap()
        .contains("boom"));
    assert!(doc["steps"]
        .as_array()
        .unwrap()
        .iter()
        .all(|s| s["name"] != "push"));
    assert!(
        f.git_out("remote.git", &["branch", "--list", "agent/*"])
            .is_empty(),
        "pushed anyway"
    );

    // Someone else pushed to the branch: the push is rejected, not forced.
    std::fs::remove_file(f.dir("work/yonk.toml")).unwrap();
    f.commit("work", "drop check");
    f.git("seed", &["fetch", "-q", "origin"]);
    f.git("seed", &["switch", "-q", "-c", "agent/yonk-abc.1"]);
    f.write("seed", "other.txt", "theirs\n");
    f.commit("seed", "someone else");
    f.git("seed", &["push", "-q", "origin", "agent/yonk-abc.1"]);
    let remote_before = f.git_out("remote.git", &["rev-parse", "refs/heads/agent/yonk-abc.1"]);
    let o = f.yonk(&["land", "--json", "--no-pr"]);
    let doc = json(&o);
    assert_eq!(code(&o), 2, "{doc}");
    assert_eq!(doc["outcome"], "failed");
    assert_eq!(step(&doc, "push")["status"], "failed");
    assert!(
        doc["next_step"]
            .as_str()
            .unwrap()
            .contains("never force-pushes"),
        "{doc}"
    );
    assert_eq!(
        f.git_out("remote.git", &["rev-parse", "refs/heads/agent/yonk-abc.1"]),
        remote_before
    );

    // Landing the base branch itself is refused.
    f.git("work", &["switch", "-q", "main"]);
    let o = f.yonk(&["land", "--json"]);
    assert_eq!(json(&o)["error"]["code"], "on-base-branch");
}

const HELPER: &str = "\n\ndef helper(xs):\n    debug = True\n    return xs\n";

/// A branch stacked on a parent that main squash-merged (bead yonk-367i):
/// `work`'s branch holds the parent's two commits (`helper` with a `debug`
/// line, a line `X` in notes.txt), then its own commit that deletes both and
/// appends `child_fn` (and, with `edit_greet`, edits `greet`). Main
/// squash-merges the parent, then edits `greet`. Returns the parent's tip.
fn stacked(f: &Fixture, edit_greet: bool) -> String {
    f.install_driver();
    f.write("seed", "notes.txt", "a\nb\nc\n");
    f.commit("seed", "notes");
    f.git("seed", &["push", "-q", "origin", "main"]);
    f.git("work", &["pull", "-q", "--no-rebase", "origin", "main"]);
    let parent_app = format!("{APP}{HELPER}");
    f.write("work", "app.py", &parent_app);
    f.commit("work", "parent: helper");
    f.write("work", "notes.txt", "a\nX\nb\nc\n");
    f.commit("work", "parent: notes");
    let tip = f.git_out("work", &["rev-parse", "HEAD"]);
    let mut own = format!(
        "{}\n\ndef child_fn():\n    return 1\n",
        parent_app.replace("    debug = True\n", "")
    );
    if edit_greet {
        own = own.replace("\"hi \"", "\"hey \"");
    }
    f.write("work", "app.py", &own);
    f.write("work", "notes.txt", "a\nb\nc\nZ\n");
    f.commit("work", "child: drop debug and X");
    f.write("seed", "notes.txt", "a\nX\nb\nc\n");
    f.main_moves(&parent_app, "parent (#1)");
    f.main_moves(&parent_app.replace("\"hi \"", "\"hello \""), "main: greet");
    tip
}

#[test]
fn land_merges_a_stacked_branch_over_the_squashed_parent_tip() {
    let f = Fixture::new("land-stacked");
    let tip = stacked(&f, false);
    let head = f.git_out("work", &["rev-parse", "HEAD"]);

    // The plan (after a fetch, so it sees the squash) names the tip.
    f.git("work", &["fetch", "-q", "origin"]);
    let before = f.snapshot();
    let o = f.yonk(&["land", "--dry-run", "--json", "--no-pr"]);
    let doc = json(&o);
    assert_eq!(code(&o), 0, "{doc}");
    let merge = step(&doc, "merge");
    assert_eq!(
        merge["command"],
        format!("git merge-tree --write-tree --merge-base={tip} HEAD origin/main").as_str(),
        "{doc}"
    );
    assert_eq!(merge["status"], "planned");
    assert_eq!(f.snapshot(), before, "dry run changed something");

    let o = f.yonk(&["land", "--json", "--no-pr"]);
    let doc = json(&o);
    assert_eq!(code(&o), 0, "{doc}");
    assert_eq!(doc["outcome"], "landed", "{doc}");
    let merge = step(&doc, "merge");
    assert!(
        merge["command"]
            .as_str()
            .unwrap()
            .starts_with("git merge --ff-only "),
        "{doc}"
    );
    let detail = merge["detail"].as_str().unwrap();
    assert!(
        detail.contains("squash") && detail.contains(&tip[..12]),
        "{detail}"
    );
    assert_eq!(step(&doc, "check")["status"], "ok", "{doc}");

    // A merge commit of the old head and origin/main, pushed.
    let now = f.git_out("work", &["rev-parse", "HEAD"]);
    let main = f.git_out("work", &["rev-parse", "origin/main"]);
    assert_eq!(
        f.git_out("work", &["rev-list", "--parents", "-n", "1", "HEAD"]),
        format!("{now} {head} {main}")
    );
    assert_eq!(
        f.git_out("remote.git", &["rev-parse", "refs/heads/agent/yonk-abc.1"]),
        now
    );
    // The branch's deletions from its parent stay deleted.
    assert_eq!(f.read("work", "notes.txt"), "a\nb\nc\nZ\n");
    let app = f.read("work", "app.py");
    assert!(!app.contains("debug"), "{app}");
    assert!(
        app.contains("\"hello \"") && app.contains("def child_fn"),
        "{app}"
    );
    assert_eq!(f.git_out("work", &["status", "--porcelain"]), "");
}

#[test]
fn land_stops_on_a_conflict_over_the_parent_tip_and_changes_nothing() {
    let f = Fixture::new("land-stacked-clash");
    let tip = stacked(&f, true);
    let head = f.git_out("work", &["rev-parse", "HEAD"]);

    let o = f.yonk(&["land", "--json", "--no-pr"]);
    let doc = json(&o);
    assert_eq!(code(&o), 1, "{doc}");
    assert_eq!(doc["outcome"], "conflict", "{doc}");
    assert_eq!(doc["conflicts"], serde_json::json!(["app.py"]), "{doc}");
    assert_eq!(step(&doc, "merge")["status"], "failed");
    let next = doc["next_step"].as_str().unwrap();
    assert!(
        next.contains(&format!("git rebase --onto origin/main {}", &tip[..12])),
        "{next}"
    );
    // Nothing changed: same HEAD, clean tree, no merge in progress, no push.
    assert_eq!(f.git_out("work", &["rev-parse", "HEAD"]), head);
    assert_eq!(f.git_out("work", &["status", "--porcelain"]), "");
    assert!(!f.dir("work/.git/MERGE_HEAD").exists());
    assert!(f
        .git_out("remote.git", &["branch", "--list", "agent/*"])
        .is_empty());
}
