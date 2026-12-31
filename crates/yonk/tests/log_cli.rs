//! `yonk log` (bead yonk-5ns.3): run the built binary on a fixture repo
//! built here. Local git only.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use serde_json::Value;

/// A temp repo, removed on drop.
struct Repo(PathBuf);

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Repo {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("yonk-log-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let r = Repo(dir);
        r.git(&["init", "-q", "-b", "main"]);
        r
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn git_as(&self, author: &str, args: &[&str]) -> String {
        let out = Command::new("git")
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(self.path())
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env("GIT_AUTHOR_NAME", author)
            .env("GIT_AUTHOR_EMAIL", "a@example.com")
            .env("GIT_COMMITTER_NAME", "Ann")
            .env("GIT_COMMITTER_EMAIL", "a@example.com")
            .output()
            .expect("git is installed");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }

    fn git(&self, args: &[&str]) -> String {
        self.git_as("Ann", args)
    }

    fn write(&self, rel: &str, text: &str) {
        let p = self.path().join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    /// Commit everything as `author`; returns the short sha.
    fn commit_as(&self, author: &str, msg: &str) -> String {
        self.git(&["add", "-A"]);
        self.git_as(author, &["commit", "-q", "-m", msg]);
        self.git(&["rev-parse", "--short=7", "HEAD"])
    }

    fn commit(&self, msg: &str) -> String {
        self.commit_as("Ann", msg)
    }

    fn yonk(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_yonk"))
            .args(args)
            .current_dir(self.path())
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("YONK_AGENT")
            .output()
            .unwrap()
    }

    fn ok(&self, args: &[&str]) -> String {
        let out = self.yonk(args);
        assert!(
            out.status.success(),
            "yonk {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stdout).unwrap()
    }
}

/// `greet` (named `name`) with a body long enough for rename detection,
/// and `total`.
fn app(name: &str, hello: &str, add: &str) -> String {
    format!(
        "def {name}(who):\n    text = \"{hello} \" + who\n    text = text.strip()\n    \
         text = text + \"!\"\n    return text\n\n\ndef total(xs):\n    return sum(xs){add}\n"
    )
}

/// The fixture's commit ids, newest last.
struct Fixture {
    repo: Repo,
    base: String,
    feat: String,
    fix: String,
    merge: String,
    rename: String,
    moved: String,
    welcome: String,
    notes: String,
}

/// History on `main`:
///
/// 1. `base`: src/app.py with `greet` and `total`.
/// 2. `feat: greet` (on `feature`, Bead + Claude co-author trailer).
/// 3. `fix: total` (on main), then a `--no-ff` merge of `feature` (Bead).
/// 4. `refactor: rename greet` by `ci-bot`: `greet` -> `welcome`.
/// 5. `move app`: src/app.py -> src/core.py.
/// 6. `feat: welcome`: changes `welcome`'s body.
/// 7. `docs: notes`: a non-code file.
fn fixture(name: &str) -> Fixture {
    let r = Repo::new(name);
    r.write("src/app.py", &app("greet", "hi", ""));
    let base = r.commit("base");
    r.git(&["checkout", "-q", "-b", "feature"]);
    r.write("src/app.py", &app("greet", "hello", ""));
    let feat = r.commit(
        "feat: greet\n\nLonger why.\n\nBead: yonk-t.1\nCo-Authored-By: Claude <noreply@anthropic.com>",
    );
    r.git(&["checkout", "-q", "main"]);
    r.write("src/app.py", &app("greet", "hi", " + 0"));
    let fix = r.commit("fix: total");
    r.git(&[
        "merge",
        "-q",
        "--no-ff",
        "-m",
        "Merge feature\n\nBead: yonk-t.2",
        "feature",
    ]);
    let merge = r.git(&["rev-parse", "--short=7", "HEAD"]);
    r.write("src/app.py", &app("welcome", "hello", " + 0"));
    let rename = r.commit_as("ci-bot", "refactor: rename greet");
    r.git(&["mv", "src/app.py", "src/core.py"]);
    let moved = r.commit("move app");
    r.write("src/core.py", &app("welcome", "hey", " + 0"));
    let welcome = r.commit("feat: welcome");
    r.write("notes.txt", "notes\n");
    let notes = r.commit("docs: notes");
    Fixture {
        repo: r,
        base,
        feat,
        fix,
        merge,
        rename,
        moved,
        welcome,
        notes,
    }
}

fn line_for<'a>(out: &'a str, sha: &str) -> &'a str {
    out.lines()
        .find(|l| l.starts_with(sha))
        .unwrap_or_else(|| panic!("no line for {sha} in:\n{out}"))
}

#[test]
fn one_line_per_commit_with_subject_bead_and_author_kind() {
    let f = fixture("lines");
    let out = f.repo.ok(&["log"]);
    let shas: Vec<&str> = out.lines().map(|l| l.split(' ').next().unwrap()).collect();
    assert_eq!(
        shas,
        [&f.notes, &f.welcome, &f.moved, &f.rename, &f.merge, &f.fix, &f.feat, &f.base],
        "{out}"
    );
    assert_eq!(
        line_for(&out, &f.feat),
        format!("{} agent feat: greet (Bead: yonk-t.1)", f.feat),
        "the subject only, the Bead trailer, agent from the co-author trailer"
    );
    assert_eq!(
        line_for(&out, &f.rename),
        format!("{} agent refactor: rename greet", f.rename),
        "agent from the bot suffix"
    );
    assert_eq!(
        line_for(&out, &f.fix),
        format!("{} person fix: total", f.fix)
    );
    assert!(!out.contains("Longer why"), "no bodies:\n{out}");

    // -n limits; a range selects.
    let out = f.repo.ok(&["log", "-n", "2"]);
    assert_eq!(out.lines().count(), 2, "{out}");
    let out = f.repo.ok(&["log", &format!("{}..HEAD", f.moved)]);
    assert_eq!(out.lines().count(), 2, "{out}");
    assert!(out.contains("feat: welcome") && out.contains("docs: notes"));

    // A path limits to the commits that touched it.
    let out = f.repo.ok(&["log", "--", "notes.txt"]);
    assert_eq!(out.trim(), format!("{} person docs: notes", f.notes));
}

#[test]
fn merge_commits_are_marked_and_diffed_against_their_first_parent() {
    let f = fixture("merge");
    let out = f.repo.ok(&["log", "--entities"]);
    assert_eq!(
        line_for(&out, &f.merge),
        format!(
            "{} person Merge feature (Bead: yonk-t.2) [merge] | src/app.py: ~greet",
            f.merge
        ),
        "the merge brings `greet` from feature into main:\n{out}"
    );
    assert_eq!(
        line_for(&out, &f.fix),
        format!("{} person fix: total | src/app.py: ~total", f.fix)
    );
    assert_eq!(
        line_for(&out, &f.rename),
        format!(
            "{} agent refactor: rename greet | src/app.py: greet->welcome",
            f.rename
        )
    );
    assert_eq!(
        line_for(&out, &f.moved),
        format!("{} person move app | src/core.py<-src/app.py", f.moved)
    );
    assert_eq!(
        line_for(&out, &f.base),
        format!("{} person base | src/app.py (added)", f.base)
    );
    assert_eq!(
        line_for(&out, &f.notes),
        format!("{} person docs: notes | notes.txt (added)", f.notes)
    );

    // JSON: the merge flag, parents and the entity list.
    let v: Value = serde_json::from_str(&f.repo.ok(&["log", "--entities", "--json"])).unwrap();
    assert_eq!(v["schema"], "yonk/log");
    assert_eq!(v["schema_version"], 1);
    let commits = v["commits"].as_array().unwrap();
    let m = commits
        .iter()
        .find(|c| c["short"] == f.merge.as_str())
        .unwrap();
    assert_eq!(m["merge"], true);
    assert_eq!(m["parents"].as_array().unwrap().len(), 2);
    assert_eq!(m["bead"], "yonk-t.2");
    assert_eq!(m["author_kind"], "person");
    assert_eq!(m["files"][0]["entities"][0]["name"], "greet");
    assert_eq!(m["files"][0]["entities"][0]["kind"], "function");
    let b = commits
        .iter()
        .find(|c| c["short"] == f.base.as_str())
        .unwrap();
    let added: Vec<&str> = b["files"][0]["entities"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        added,
        ["greet", "total"],
        "JSON lists an added file's entities"
    );
}

#[test]
fn entity_history_follows_entity_and_file_renames() {
    let f = fixture("entity");
    let out = f.repo.ok(&["log", "--", "src/core.py::welcome"]);
    let lines: Vec<&str> = out.lines().collect();
    assert_eq!(
        lines,
        [
            format!("{} person feat: welcome | src/core.py: ~welcome", f.welcome),
            format!(
                "{} agent refactor: rename greet | src/app.py: renamed greet -> welcome",
                f.rename
            ),
            format!(
                "{} agent feat: greet (Bead: yonk-t.1) | src/app.py: ~greet",
                f.feat
            ),
            format!("{} person base | src/app.py: added greet", f.base),
        ],
        "{out}"
    );
    assert!(!out.contains("fix: total"), "only commits that touched it");

    // -n stops early; a range ends the walk at its tip.
    let out = f.repo.ok(&["log", "-n", "1", "--", "src/core.py::welcome"]);
    assert_eq!(out.lines().count(), 1, "{out}");
    let out = f.repo.ok(&[
        "log",
        &format!("{}..{}", f.merge, f.rename),
        "--",
        "src/app.py::welcome",
    ]);
    assert_eq!(out.lines().count(), 1, "{out}");
    assert!(out.starts_with(&f.rename), "{out}");

    let v: Value =
        serde_json::from_str(&f.repo.ok(&["log", "--json", "--", "src/core.py::welcome"])).unwrap();
    assert_eq!(v["entity"], "src/core.py::welcome");
    let c = &v["commits"][1];
    assert_eq!(c["entity"]["change"], "renamed");
    assert_eq!(c["entity"]["from"], "greet");
    assert_eq!(c["entity"]["name"], "welcome");
    assert_eq!(c["files"], Value::Null);

    // A missing entity is an error.
    let o = f.repo.yonk(&["log", "--", "src/core.py::nope"]);
    assert!(!o.status.success());
    assert!(String::from_utf8_lossy(&o.stderr).contains("nope"));
}

#[test]
fn bad_input_is_an_error_not_a_panic() {
    let f = fixture("bad");
    for args in [
        &["log", "--output=/tmp/x"][..],
        &["log", "no-such-rev"],
        &["log", "--", "src/core.py::welcome", "notes.txt"],
    ] {
        let o = f.repo.yonk(args);
        assert_eq!(o.status.code(), Some(2), "{args:?}");
    }
    assert_eq!(f.repo.ok(&["log", "-n", "0"]).trim(), "no commits");
}

/// `-- path::entity` takes a member as the source spells it.
#[test]
fn log_finds_a_quoted_member() {
    let r = Repo::new("quoted");
    r.write("a.ts", "class C {\n  'k'() { return 1; }\n}\n");
    let c1 = r.commit("add k");
    for name in ["C.k", "C.'k'", "C[\"k\"]"] {
        let out = r.ok(&["log", "--", &format!("a.ts::{name}")]);
        assert!(out.contains(&c1), "{name}: {out}");
    }
}
