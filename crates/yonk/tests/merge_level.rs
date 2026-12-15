//! `yonk merge` groups conflict hunks as `git merge` does.
//!
//! `git merge` (`ll_merge`) asks xdiff for `XDL_MERGE_ZEALOUS`, while
//! `git merge-file` uses `XDL_MERGE_ZEALOUS_ALNUM`, which also folds
//! conflicts separated by four or more lines with no letters or digits
//! (closing braces, blank lines) into one. Both sides conflict either way;
//! the driver stands in for `git merge`, so it must write the two conflicts
//! apart, as `git merge` does. No network: only local `git init`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BASE: &str = "a\n}\n\n}\n\nb\n";
const OURS: &str = "a1\n}\n\n}\n\nb1\n";
const THEIRS: &str = "a2\n}\n\n}\n\nb2\n";

/// A temp dir, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("yonk-level-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Dir(dir)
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
        isolated(Command::new("git"), &self.0)
            .args(args)
            .output()
            .expect("git is installed")
    }

    fn ok(&self, args: &[&str]) {
        let out = self.git(args);
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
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
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env_remove("GIT_CONFIG_COUNT")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", dir.join("no-such-gitconfig"))
        .env("GIT_CEILING_DIRECTORIES", dir.parent().unwrap_or(dir))
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid");
    cmd
}

#[test]
fn driver_keeps_conflicts_apart_where_git_merge_file_joins_them() {
    let dir = Dir::new("driver");
    let files = [
        dir.write("base", BASE),
        dir.write("ours", OURS),
        dir.write("theirs", THEIRS),
    ];
    // `git merge-file` (ZEALOUS_ALNUM) writes one conflict.
    let mf = dir.git(&["merge-file", "-p", "ours", "base", "theirs"]);
    assert_eq!(mf.status.code(), Some(1), "git merge-file should conflict");
    assert_eq!(
        String::from_utf8_lossy(&mf.stdout)
            .matches("<<<<<<<")
            .count(),
        1
    );

    let st = isolated(Command::new(env!("CARGO_BIN_EXE_yonk")), &dir.0)
        .args(["merge", "--conflict-style", "merge"])
        .args(&files)
        .arg("notes.txt")
        .status()
        .expect("run yonk");
    assert_eq!(st.code(), Some(1));
    assert_eq!(
        dir.read("ours"),
        "<<<<<<< ours\na1\n=======\na2\n>>>>>>> theirs\n}\n\n}\n\n\
         <<<<<<< ours\nb1\n=======\nb2\n>>>>>>> theirs\n"
    );
}

#[test]
fn git_merge_with_driver_matches_git_merge_without() {
    let mut results = Vec::new();
    for with_yonk in [false, true] {
        let dir = Dir::new(if with_yonk { "with" } else { "without" });
        dir.ok(&["init", "-q", "-b", "main"]);
        if with_yonk {
            let bin = env!("CARGO_BIN_EXE_yonk").replace('\\', "/");
            dir.ok(&[
                "config",
                "merge.yonk.driver",
                &format!("\"{bin}\" merge %O %A %B %P"),
            ]);
            dir.write(".gitattributes", "*.txt merge=yonk\n");
        }
        dir.write("notes.txt", BASE);
        dir.ok(&["add", "-A"]);
        dir.ok(&["commit", "-q", "-m", "base"]);
        dir.ok(&["checkout", "-q", "-b", "feature"]);
        dir.write("notes.txt", THEIRS);
        dir.ok(&["commit", "-q", "-am", "theirs"]);
        dir.ok(&["checkout", "-q", "main"]);
        dir.write("notes.txt", OURS);
        dir.ok(&["commit", "-q", "-am", "ours"]);
        let out = dir.git(&["merge", "-q", "--no-edit", "feature"]);
        assert!(
            !out.status.success(),
            "with_yonk={with_yonk}: should conflict"
        );
        // The driver labels its markers ours/theirs; git uses the refs.
        let text = dir
            .read("notes.txt")
            .replace("<<<<<<< HEAD", "<<<<<<< ours")
            .replace(">>>>>>> feature", ">>>>>>> theirs");
        results.push(text);
    }
    assert_eq!(results[0].matches("<<<<<<<").count(), 2, "{}", results[0]);
    assert_eq!(results[1], results[0]);
}
