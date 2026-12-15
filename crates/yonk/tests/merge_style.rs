//! `yonk merge` conflict style and marker size: the `--conflict-style` and
//! `--marker-size` flags, git's `merge.conflictStyle`, and a real `git merge`
//! through the driver `yonk setup` registers (`%L` from the
//! `conflict-marker-size` attribute). No network: only local `git init`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BASE: &str = "a\nb\nc\n";
const OURS: &str = "a\nx\nc\n";
const THEIRS: &str = "a\ny\nc\n";

/// A temp dir, optionally a git repo, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let dir =
            std::env::temp_dir().join(format!("yonk-merge-style-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Dir(dir)
    }

    fn repo(name: &str) -> Self {
        let d = Self::new(name);
        d.git(&["init", "-q", "-b", "main"]);
        d.git(&["config", "user.email", "t@example.com"]);
        d.git(&["config", "user.name", "t"]);
        d.git(&["config", "commit.gpgsign", "false"]);
        d
    }

    fn path(&self) -> &Path {
        &self.0
    }

    fn write(&self, name: &str, text: &str) -> PathBuf {
        let p = self.0.join(name);
        std::fs::write(&p, text).unwrap();
        p
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.join(name)).unwrap()
    }

    fn git(&self, args: &[&str]) -> Output {
        let out = isolated(Command::new("git"), &self.0)
            .args(args)
            .output()
            .expect("git is installed");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        out
    }

    /// Run `yonk merge <flags> base ours theirs notes.txt` here; returns the
    /// exit code and the merged OURS file.
    fn merge(&self, flags: &[&str]) -> (Option<i32>, String) {
        let files = [
            self.write("base", BASE),
            self.write("ours", OURS),
            self.write("theirs", THEIRS),
        ];
        let st = isolated(Command::new(env!("CARGO_BIN_EXE_yonk")), &self.0)
            .arg("merge")
            .args(flags)
            .args(files)
            .arg("notes.txt")
            .status()
            .expect("run yonk");
        (st.code(), self.read("ours"))
    }
}

impl Drop for Dir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Run in `dir`, blind to the caller's repo and to user and system git config.
fn isolated(mut cmd: Command, dir: &Path) -> Command {
    cmd.current_dir(dir)
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env_remove("GIT_CONFIG_COUNT")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", dir.join("no-such-gitconfig"))
        .env("GIT_CEILING_DIRECTORIES", dir.parent().unwrap_or(dir));
    cmd
}

fn conflict(size: usize, base: bool) -> String {
    let m = |c: char| c.to_string().repeat(size);
    let base = if base {
        format!("{} base\nb\n", m('|'))
    } else {
        String::new()
    };
    format!(
        "a\n{} ours\nx\n{base}{}\ny\n{} theirs\nc\n",
        m('<'),
        m('='),
        m('>')
    )
}

#[test]
fn flags_choose_style_and_marker_size() {
    let dir = Dir::new("flags");
    let cases: &[(&[&str], String)] = &[
        (&[], conflict(7, false)),
        (&["--conflict-style", "diff3"], conflict(7, true)),
        (
            &["--conflict-style=zdiff3", "--marker-size", "10"],
            conflict(10, true),
        ),
        (&["--marker-size", "3"], conflict(3, false)),
        (&["--marker-size", "0"], conflict(7, false)),
        // Bad values never fail the driver: git would keep OURS as is.
        (&["--marker-size", "ten"], conflict(7, false)),
        (&["--marker-size", "-3"], conflict(7, false)),
        (&["--conflict-style", "diff4"], conflict(7, false)),
    ];
    for (flags, want) in cases {
        let (code, merged) = dir.merge(flags);
        assert_eq!(code, Some(1), "{flags:?}");
        assert_eq!(&merged, want, "{flags:?}");
    }
}

#[test]
fn clean_merges_ignore_style_and_size() {
    let dir = Dir::repo("clean");
    dir.git(&["config", "merge.conflictStyle", "diff3"]);
    let files = [
        dir.write("base", BASE),
        dir.write("ours", "A\nb\nc\n"),
        dir.write("theirs", "a\nb\nC\n"),
    ];
    let st = isolated(Command::new(env!("CARGO_BIN_EXE_yonk")), dir.path())
        .args(["merge", "--marker-size", "10"])
        .args(files)
        .status()
        .unwrap();
    assert_eq!(st.code(), Some(0));
    assert_eq!(dir.read("ours"), "A\nb\nC\n");
}

#[test]
fn style_defaults_to_git_merge_conflict_style() {
    let dir = Dir::repo("gitconfig");
    // Unset: merge style.
    assert_eq!(dir.merge(&[]), (Some(1), conflict(7, false)));
    for (value, want) in [
        ("diff3", conflict(7, true)),
        ("zdiff3", conflict(7, true)),
        ("merge", conflict(7, false)),
        ("bogus", conflict(7, false)),
    ] {
        dir.git(&["config", "merge.conflictStyle", value]);
        assert_eq!(dir.merge(&[]), (Some(1), want), "{value}");
    }
    dir.git(&["config", "merge.conflictStyle", "diff3"]);
    // The flag wins over git config.
    let flag = ["--conflict-style", "merge"];
    assert_eq!(dir.merge(&flag), (Some(1), conflict(7, false)));
    // With --output (jj) git config is not consulted: the default is diff3,
    // the only git style jj's marker parser accepts.
    dir.git(&["config", "merge.conflictStyle", "merge"]);
    let out = dir.write("output", "");
    let files = [
        dir.write("base", BASE),
        dir.write("left", OURS),
        dir.write("right", THEIRS),
    ];
    let st = isolated(Command::new(env!("CARGO_BIN_EXE_yonk")), dir.path())
        .arg("merge")
        .arg("--output")
        .arg(&out)
        .arg("--")
        .args(files)
        .arg("notes.txt")
        .status()
        .unwrap();
    assert_eq!(st.code(), Some(1));
    assert_eq!(dir.read("output"), conflict(7, true));
}

#[test]
fn git_merge_passes_marker_size_and_style_to_the_driver() {
    let dir = Dir::repo("e2e");
    let bin = env!("CARGO_BIN_EXE_yonk");
    // What `yonk setup` writes, with the binary's full path.
    dir.git(&[
        "config",
        "merge.yonk.driver",
        &format!("'{bin}' merge --marker-size %L %O %A %B %P"),
    ]);
    dir.git(&["config", "merge.conflictStyle", "zdiff3"]);
    dir.write(
        ".gitattributes",
        "*.py merge=yonk conflict-marker-size=10\n",
    );
    let base = "def f():\n    return 1\n";
    dir.write("f.py", base);
    dir.git(&["add", "."]);
    dir.git(&["commit", "-qm", "base"]);
    dir.git(&["checkout", "-qb", "theirs"]);
    dir.write("f.py", "def f():\n    return 3\n");
    dir.git(&["commit", "-qam", "theirs"]);
    dir.git(&["checkout", "-q", "main"]);
    dir.write("f.py", "def f():\n    return 2\n");
    dir.git(&["commit", "-qam", "ours"]);
    let out = isolated(Command::new("git"), dir.path())
        .args(["merge", "-q", "theirs"])
        .output()
        .unwrap();
    assert!(!out.status.success(), "the merge conflicts");
    let m = |c: char| c.to_string().repeat(10);
    let want = format!(
        // The opening marker names the entity and its conflict packet
        // (bead yonk-dff.25).
        "def f():\n{} ours (yonk: f, .git/yonk/conflicts/f.py.json)\n    return 2\n{} base\n    return 1\n{}\n    return 3\n{} theirs\n",
        m('<'),
        m('|'),
        m('='),
        m('>')
    );
    assert_eq!(dir.read("f.py"), want);
}
