//! `yonk merge --output`: the result goes to OUTPUT and OURS is left untouched,
//! so jj's merge tool config needs no `sh` wrapper.

use std::path::{Path, PathBuf};
use std::process::Command;

fn tmpdir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("yonk-merge-output-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, text).unwrap();
    p
}

fn yonk() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_yonk"));
    // Don't record merge stats into the git dir of the checkout running the tests.
    cmd.env("YONK_STATS", "0");
    cmd
}

struct Case {
    name: &'static str,
    base: &'static str,
    ours: &'static str,
    theirs: &'static str,
    exit: i32,
    /// Substrings the merged result must contain.
    expect: &'static [&'static str],
}

const CASES: &[Case] = &[
    Case {
        name: "clean",
        base: "a\nb\nc\n",
        ours: "A\nb\nc\n",
        theirs: "a\nb\nC\n",
        exit: 0,
        expect: &["A\nb\nC\n"],
    },
    Case {
        name: "conflict",
        base: "a\nb\nc\n",
        ours: "x\nb\nc\n",
        theirs: "y\nb\nc\n",
        exit: 1,
        expect: &["<<<<<<<", "x\n", "y\n", ">>>>>>>"],
    },
];

#[test]
fn output_flag_writes_result_and_leaves_ours_alone() {
    for c in CASES {
        for flag in ["--output", "-o"] {
            let dir = tmpdir(&format!("{}{flag}", c.name));
            let base = write(&dir, "base", c.base);
            let ours = write(&dir, "left", c.ours);
            let theirs = write(&dir, "right", c.theirs);
            let out = write(&dir, "output", ""); // jj hands over an empty $output
            let status = yonk()
                .arg("merge")
                .arg(flag)
                .arg(&out)
                .arg("--")
                .args([&base, &ours, &theirs])
                .arg("notes.txt")
                .status()
                .unwrap();
            assert_eq!(status.code(), Some(c.exit), "{} {flag}: exit code", c.name);
            let merged = std::fs::read_to_string(&out).unwrap();
            for e in c.expect {
                assert!(
                    merged.contains(e),
                    "{} {flag}: {merged:?} lacks {e:?}",
                    c.name
                );
            }
            assert_eq!(
                std::fs::read_to_string(&ours).unwrap(),
                c.ours,
                "{} {flag}: OURS must be untouched",
                c.name
            );
            let _ = std::fs::remove_dir_all(&dir);
        }
    }
}

#[test]
fn without_output_flag_ours_is_overwritten_as_before() {
    let dir = tmpdir("git");
    let base = write(&dir, "base", "a\nb\nc\n");
    let ours = write(&dir, "ours", "A\nb\nc\n");
    let theirs = write(&dir, "theirs", "a\nb\nC\n");
    let status = yonk()
        .arg("merge")
        .args([&base, &ours, &theirs])
        .arg("notes.txt")
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(0));
    assert_eq!(std::fs::read_to_string(&ours).unwrap(), "A\nb\nC\n");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn output_flag_after_positionals_with_path_omitted() {
    // Flag after the positionals also works, and PATH is optional.
    let dir = tmpdir("after");
    let base = write(&dir, "base", "a\nb\nc\n");
    let ours = write(&dir, "ours", "A\nb\nc\n");
    let theirs = write(&dir, "theirs", "a\nb\nC\n");
    let out = dir.join("out");
    let status = yonk()
        .arg("merge")
        .args([&base, &ours, &theirs])
        .arg("-o")
        .arg(&out)
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(0));
    assert_eq!(std::fs::read_to_string(&out).unwrap(), "A\nb\nC\n");
    assert_eq!(std::fs::read_to_string(&ours).unwrap(), "A\nb\nc\n");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unwritable_output_is_an_error_not_a_panic() {
    let dir = tmpdir("bad");
    let base = write(&dir, "base", "a\n");
    let ours = write(&dir, "ours", "b\n");
    let theirs = write(&dir, "theirs", "a\n");
    let out = dir.join("missing-dir").join("out");
    let st = yonk()
        .arg("merge")
        .arg("--output")
        .arg(&out)
        .args([&base, &ours, &theirs])
        .status()
        .unwrap();
    assert_eq!(st.code(), Some(2));
    assert_eq!(std::fs::read_to_string(&ours).unwrap(), "b\n");
    let _ = std::fs::remove_dir_all(&dir);
}
