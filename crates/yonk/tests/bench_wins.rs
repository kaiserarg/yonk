//! The benchmark wins (`tests/fixtures/bench-wins/`, bead yonk-slg.38): real
//! conflicts from express, nest and prometheus merge commits that git reports
//! and Yonk merges cleanly. Every case runs through the merge driver
//! (`yonk merge base ours theirs <path>`) and must merge clean with exactly
//! the bytes of `expected.<ext>`; `git merge-file` must still conflict on the
//! same files, so a case can't quietly stop being a win. See the README there
//! for where each case comes from.

use std::path::{Path, PathBuf};
use std::process::Command;

#[path = "../src/test_support.rs"]
mod test_support;

#[path = "support/yonk_snapshot.rs"]
mod yonk_snapshot;
use yonk_snapshot::{enospc, YonkSnapshot};

/// The bead's floor: at least this many cases, across TS/JS and Go.
const MIN_CASES: usize = 12;

fn corpus() -> PathBuf {
    test_support::manifest_dir().join("../../tests/fixtures/bench-wins")
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

/// Removes the scratch dir even when an assertion fails.
struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Case {
    name: String,
    dir: PathBuf,
    ext: String,
    /// The file's path in the upstream repo (git's `%P`).
    path: String,
}

fn cases() -> Vec<Case> {
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(corpus())
        .expect("tests/fixtures/bench-wins exists")
        .map(|e| e.unwrap().path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    dirs.into_iter()
        .map(|dir| {
            let name = dir.file_name().unwrap().to_string_lossy().into_owned();
            let ext = std::fs::read_dir(&dir)
                .unwrap()
                .filter_map(|e| {
                    let f = e.unwrap().file_name().to_string_lossy().into_owned();
                    f.strip_prefix("base.").map(str::to_owned)
                })
                .next()
                .unwrap_or_else(|| panic!("{name}: no base.<ext> file"));
            let path = read(&dir.join("path")).trim().to_owned();
            assert!(
                path.ends_with(&format!(".{ext}")),
                "{name}: path {path:?} does not end in .{ext}"
            );
            Case {
                name,
                dir,
                ext,
                path,
            }
        })
        .collect()
}

#[test]
fn bench_wins_merge_clean_with_the_expected_bytes() {
    let cases = cases();
    let scratch =
        Scratch(std::env::temp_dir().join(format!("yonk-bench-wins-{}", std::process::id())));
    let _ = std::fs::remove_dir_all(&scratch.0);
    enospc::io_ok(
        std::fs::create_dir_all(&scratch.0),
        "creating a scratch dir",
    );
    // A private snapshot of yonk, not cargo's binary (bead yonk-ofn4).
    let yonk = YonkSnapshot::new(&scratch.0.join("bin"));

    let mut failures = Vec::new();
    for c in &cases {
        let src = |stem: &str| c.dir.join(format!("{stem}.{}", c.ext));
        let work = scratch.0.join(&c.name);
        enospc::io_ok(std::fs::create_dir_all(&work), "creating a scratch dir");
        let file = |stem: &str| work.join(format!("{stem}.{}", c.ext));
        for stem in ["base", "ours", "theirs"] {
            enospc::io_ok(
                std::fs::copy(src(stem), file(stem)),
                "copying a fixture file",
            );
        }

        // Still a win: git's own line merge conflicts on these files.
        let git = enospc::output_ok(
            Command::new("git")
                .args(["merge-file", "-p", "-q"])
                .arg(src("ours"))
                .arg(src("base"))
                .arg(src("theirs"))
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", scratch.0.join("no-gitconfig"))
                .output(),
            "running git merge-file",
        );
        if !matches!(git.status.code(), Some(n) if n > 0) {
            failures.push(format!(
                "{}: git merge-file no longer conflicts ({:?}), not a win",
                c.name,
                git.status.code()
            ));
        }

        // The merge driver, as git calls it: the result goes to OURS.
        let out = enospc::output_ok(
            yonk.command()
                .args(["merge", "--marker-size", "7"])
                .arg(file("base"))
                .arg(file("ours"))
                .arg(file("theirs"))
                .arg(&c.path)
                .current_dir(&work)
                .env("YONK_STATS", "0")
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env("GIT_CONFIG_GLOBAL", scratch.0.join("no-gitconfig"))
                .output(),
            "running the merge driver",
        );
        let merged = std::fs::read(file("ours")).unwrap();
        let expected = std::fs::read(src("expected")).unwrap();
        if out.status.code() != Some(0) {
            failures.push(format!(
                "{}: the driver exited {:?}, not clean:\n{}{}",
                c.name,
                out.status.code(),
                String::from_utf8_lossy(&merged),
                String::from_utf8_lossy(&out.stderr)
            ));
        } else if merged != expected {
            failures.push(format!(
                "{}: clean, but not the expected bytes:\n--- expected\n{}\n--- got\n{}",
                c.name,
                String::from_utf8_lossy(&expected),
                String::from_utf8_lossy(&merged)
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}

#[test]
fn bench_wins_cover_ts_and_go() {
    let cases = cases();
    assert!(
        cases.len() >= MIN_CASES,
        "only {} bench-wins cases, want at least {MIN_CASES}",
        cases.len()
    );
    let count = |exts: &[&str]| {
        cases
            .iter()
            .filter(|c| exts.contains(&c.ext.as_str()))
            .count()
    };
    assert!(count(&["ts", "tsx"]) > 0, "no TypeScript case");
    assert!(count(&["js", "jsx"]) > 0, "no JavaScript case");
    assert!(count(&["go"]) > 0, "no Go case");
    // Every case is listed, with its repo and commit, in the README.
    let readme = read(&corpus().join("README.md"));
    for c in &cases {
        assert!(
            readme.contains(&format!("`{}`", c.name)),
            "{}: not in tests/fixtures/bench-wins/README.md",
            c.name
        );
        let commit = c.name.split('-').nth(1).unwrap_or_default();
        assert!(
            commit.len() == 12 && readme.contains(&format!("`{commit}`")),
            "{}: commit {commit:?} not in the README",
            c.name
        );
    }
}
