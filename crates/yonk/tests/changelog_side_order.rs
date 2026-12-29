//! The changelog side order learned from a repo's own past merges (bead
//! yonk-qb11), end to end: through `git merge` with `yonk merge` as the
//! driver, and through `yonk bench`, which replays each merge with only the
//! merges before it to learn from. Synthetic temp repos, no network.

#[path = "support/yonk_snapshot.rs"]
mod yonk_snapshot;
use yonk_snapshot::YonkSnapshot;

use std::path::PathBuf;
use std::process::{Command, Output};

use serde_json::Value;

const BASE: &str = "# Changelog\n\n## Unreleased\n\n- old entry\n";

/// `text` with `entry` added at the top of `Unreleased`.
fn add(text: &str, entry: &str) -> String {
    text.replace(
        "## Unreleased\n\n",
        &format!("## Unreleased\n\n- {entry}\n"),
    )
}

struct Sandbox {
    root: PathBuf,
    date: u64,
    yonk: YonkSnapshot,
    /// The changelog as last committed on main.
    current: String,
    merges: usize,
}

impl Sandbox {
    fn new(name: &str) -> Sandbox {
        let root =
            std::env::temp_dir().join(format!("yonk-cl-order-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        for d in ["home", "tmp", "repo"] {
            std::fs::create_dir_all(root.join(d)).unwrap();
        }
        let yonk = YonkSnapshot::new(&root.join("bin"));
        let mut sb = Sandbox {
            root,
            date: 1_700_000_000,
            yonk,
            current: BASE.to_string(),
            merges: 0,
        };
        sb.git(&["init", "-q", "-b", "main"]);
        sb.write(BASE);
        sb.commit("base");
        sb
    }

    fn repo(&self) -> PathBuf {
        self.root.join("repo")
    }

    fn env(&self, c: &mut Command) {
        let home = self.root.join("home");
        let date = format!("@{} +0000", self.date);
        c.current_dir(self.repo())
            .env("HOME", &home)
            .env("XDG_CONFIG_HOME", home.join(".config"))
            .env("GIT_CONFIG_GLOBAL", home.join(".gitconfig"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_AUTHOR_NAME", "Yonk Test")
            .env("GIT_AUTHOR_EMAIL", "test@example.com")
            .env("GIT_COMMITTER_NAME", "Yonk Test")
            .env("GIT_COMMITTER_EMAIL", "test@example.com")
            .env("GIT_AUTHOR_DATE", &date)
            .env("GIT_COMMITTER_DATE", &date)
            .env("TMPDIR", self.root.join("tmp"))
            .env("YONK_STATS", "0")
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE");
    }

    fn git_out(&self, args: &[&str]) -> Output {
        let mut c = Command::new("git");
        c.args(args);
        self.env(&mut c);
        c.output().expect("run git")
    }

    fn git(&self, args: &[&str]) -> String {
        let out = self.git_out(args);
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).trim().to_owned()
    }

    fn write(&self, text: &str) {
        std::fs::write(self.repo().join("CHANGELOG.md"), text).unwrap();
    }

    fn read(&self) -> String {
        std::fs::read_to_string(self.repo().join("CHANGELOG.md")).unwrap()
    }

    fn commit(&mut self, msg: &str) {
        self.date += 60;
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
    }

    /// Branch `side<i>` adds `theirs <i>`, main adds `ours <i>`, both at the
    /// top of `Unreleased`; returns the branch, checked out on main.
    fn diverge(&mut self) -> String {
        let i = self.merges;
        self.merges += 1;
        let branch = format!("side{i}");
        self.git(&["checkout", "-q", "-b", &branch]);
        self.write(&add(&self.current, &format!("theirs {i}")));
        self.commit("theirs");
        self.git(&["checkout", "-q", "main"]);
        self.write(&add(&self.current, &format!("ours {i}")));
        self.commit("ours");
        branch
    }

    /// A past merge the person resolved by hand, theirs' entry first or not.
    fn past_merge(&mut self, theirs_first: bool) {
        let i = self.merges;
        let branch = self.diverge();
        self.date += 60;
        let out = self.git_out(&["merge", "-q", "--no-ff", "--no-edit", &branch]);
        assert!(!out.status.success(), "plain git must conflict");
        let (o, t) = (format!("ours {i}"), format!("theirs {i}"));
        let (first, second) = if theirs_first { (t, o) } else { (o, t) };
        self.current = add(&add(&self.current, &second), &first);
        self.write(&self.current.clone());
        self.commit("merge");
    }

    /// Merge a new branch with `yonk merge` as the driver; returns the
    /// merged changelog (Yonk unions the two entries cleanly).
    fn yonk_merge(&mut self) -> String {
        let driver = format!(
            "{} merge --marker-size %L %O %A %B %P",
            self.yonk.path().display()
        );
        self.git(&["config", "merge.yonk.driver", &driver]);
        std::fs::write(
            self.repo().join(".git/info/attributes"),
            "CHANGELOG.md merge=yonk\n",
        )
        .unwrap();
        let branch = self.diverge();
        self.git(&["merge", "-q", "--no-ff", "--no-commit", &branch]);
        let merged = self.read();
        self.git(&["merge", "--abort"]);
        merged
    }

    fn bench_json(&self) -> Value {
        let mut c = self.yonk.command();
        c.args(["bench", "--json"]);
        self.env(&mut c);
        let out = c.output().expect("run yonk bench");
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        serde_json::from_slice(&out.stdout).expect("bench --json prints JSON")
    }
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

/// Where `ours <i>` and `theirs <i>` sit in `text`: true if theirs first.
fn theirs_first(text: &str, i: usize) -> bool {
    let at = |e: String| text.find(&e).unwrap_or_else(|| panic!("{e} in {text}"));
    at(format!("- theirs {i}\n")) < at(format!("- ours {i}\n"))
}

#[test]
fn driver_follows_the_repos_past_merges() {
    // (past merges written theirs first?, want theirs first)
    let cases: &[(&[bool], bool)] = &[
        (&[], false),
        (&[true, true], true),
        (&[false, false], false),
        (&[false, true, true], true),
        (&[true, false], false), // a tie keeps the default
    ];
    for (n, (past, want)) in cases.iter().enumerate() {
        let mut sb = Sandbox::new(&format!("driver{n}"));
        for &t in *past {
            sb.past_merge(t);
        }
        let i = past.len();
        let merged = sb.yonk_merge();
        assert_eq!(theirs_first(&merged, i), *want, "{past:?}: {merged}");
    }
}

#[test]
fn config_fixes_the_order() {
    // Past merges say theirs first; the config wins either way.
    for (value, want) in [("ours", false), ("theirs", true), ("learn", true)] {
        let mut sb = Sandbox::new(&format!("config-{value}"));
        sb.past_merge(true);
        sb.past_merge(true);
        sb.git(&["config", "merge.yonk.changelogOrder", value]);
        let merged = sb.yonk_merge();
        assert_eq!(theirs_first(&merged, 2), want, "{value}: {merged}");
    }
}

#[test]
fn bench_learns_only_from_earlier_merges() {
    let mut sb = Sandbox::new("bench");
    for _ in 0..3 {
        sb.past_merge(true);
    }
    let v = sb.bench_json();
    let human = &v["human"];
    assert_eq!(human["files_compared"], 3, "{v:#}");
    // The first merge has no earlier merge to learn from: ours first, so it
    // differs from the person's file in order only. The next two learn
    // theirs first from the merges before them.
    assert_eq!(human["matches_human"], 2, "{v:#}");
    assert_eq!(human["differs_from_human"], 1, "{v:#}");
    assert_eq!(human["differences"]["order_only"], 1, "{v:#}");
}
