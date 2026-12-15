//! `yonk merge` diffs lines with histogram, as `git merge` does.
//!
//! Both sides rewrite a docstring identically and ours also adds a line far
//! above. `git merge` (merge-ort, which always uses histogram diff) merges
//! the file cleanly; `git merge-file` (Myers by default) conflicts, with the
//! same text on both sides. Yonk is a merge driver standing in for `git
//! merge`, so it must merge this cleanly too, and write what git writes.
//! No network: only local `git init`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BASE: &str =
    "a0\na1\n    \"\"\"Old one.\n    Old two.\n\n    Example::\n\n        code()\nz0\n";
const THEIRS: &str = "a0\na1\n    \"\"\"New one.\n\n    .. warning::\n\n        Careful.\n\n    \
                      In order.\n\n    .. code-block:: python\n\n        code()\nz0\n";

fn ours() -> String {
    format!("\n{THEIRS}")
}

/// A temp dir, removed on drop.
struct Dir(PathBuf);

impl Dir {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("yonk-diff-alg-{name}-{}", std::process::id()));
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
fn driver_merges_cleanly_where_git_merge_file_conflicts() {
    let dir = Dir::new("driver");
    let ours = ours();
    let files = [
        dir.write("base", BASE),
        dir.write("ours", &ours),
        dir.write("theirs", THEIRS),
    ];
    // `git merge-file` (Myers) conflicts on these three versions.
    let mf = dir.git(&["merge-file", "-p", "ours", "base", "theirs"]);
    assert_eq!(mf.status.code(), Some(1), "git merge-file should conflict");

    for style in ["merge", "diff3", "zdiff3"] {
        dir.write("ours", &ours);
        let st = isolated(Command::new(env!("CARGO_BIN_EXE_yonk")), &dir.0)
            .args(["merge", "--conflict-style", style])
            .args(&files)
            .arg("notes.txt")
            .status()
            .expect("run yonk");
        assert_eq!(st.code(), Some(0), "{style}");
        assert_eq!(dir.read("ours"), ours, "{style}");
    }
}

/// `git merge` of `file` from `base` to `ours` (main) and `theirs` (a
/// branch), without and with Yonk as the merge driver for it.
fn git_merge_both_ways(file: &str, base: &str, ours: &str, theirs: &str) -> Vec<String> {
    let mut results = Vec::new();
    for with_yonk in [false, true] {
        let tag = if with_yonk { "with" } else { "without" };
        let dir = Dir::new(&format!("{tag}-{}", file.replace('.', "-")));
        dir.ok(&["init", "-q", "-b", "main"]);
        if with_yonk {
            let bin = env!("CARGO_BIN_EXE_yonk").replace('\\', "/");
            dir.ok(&[
                "config",
                "merge.yonk.driver",
                &format!("\"{bin}\" merge %O %A %B %P"),
            ]);
            dir.write(".gitattributes", &format!("{file} merge=yonk\n"));
        }
        dir.write(file, base);
        dir.ok(&["add", "-A"]);
        dir.ok(&["commit", "-q", "-m", "base"]);
        dir.ok(&["checkout", "-q", "-b", "feature"]);
        dir.write(file, theirs);
        dir.ok(&["commit", "-q", "-am", "theirs"]);
        dir.ok(&["checkout", "-q", "main"]);
        dir.write(file, ours);
        dir.ok(&["commit", "-q", "-am", "ours"]);
        let out = dir.git(&["merge", "-q", "--no-edit", "feature"]);
        assert!(
            out.status.success(),
            "with_yonk={with_yonk}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        results.push(dir.read(file));
    }
    results
}

#[test]
fn git_merge_with_driver_matches_git_merge_without() {
    let results = git_merge_both_ways("notes.txt", BASE, &ours(), THEIRS);
    assert_eq!(results[0], ours());
    assert_eq!(results[1], results[0]);
}

/// The changelog union lines the versions up with histogram too. Here
/// Myers sees two insertions at one place (`Bump z` against `Add y`), which
/// a Myers-based union would merge as `.., Bump z, Add y, ..`; `git merge`
/// (histogram) merges the file cleanly the other way round, and Yonk must
/// write exactly that.
#[test]
fn changelog_merge_uses_git_merges_diff() {
    let base = "  * Fix x\n  * Add y\n  * Fix x\n";
    let ours = "  * Fix x\n  * Add y\n  * Bump z\n  * Fix x\n";
    let theirs = "  * Add y\n  * Fix x\n  * Add y\n  * Add y\n  * Fix x\n";
    let results = git_merge_both_ways("CHANGELOG.md", base, ours, theirs);
    assert_eq!(
        results[0],
        "  * Add y\n  * Fix x\n  * Add y\n  * Add y\n  * Bump z\n  * Fix x\n"
    );
    assert_eq!(results[1], results[0]);
}
