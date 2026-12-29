//! Runs the built `yonk` binary exactly the way jj would, using the
//! `merge-args` list parsed out of `JJ_SNIPPET` in `src/setup.rs`. jj itself is
//! not needed: the test substitutes `$base`, `$left`, `$right`, `$output`,
//! `$marker_length` and `$path` the way jj documents, then checks the output file and the exit code
//! against the snippet's `merge-conflict-exit-codes`.

use std::path::{Path, PathBuf};
use std::process::Command;

/// The source of `setup.rs`; `yonk` is a binary crate, so the constant is
/// read from its source rather than imported.
const SETUP_RS: &str = include_str!("../src/setup.rs");

/// The text of the `JJ_SNIPPET` raw string.
fn jj_snippet() -> &'static str {
    let start_marker = "pub const JJ_SNIPPET: &str = r#\"";
    let start = SETUP_RS
        .find(start_marker)
        .expect("setup.rs defines JJ_SNIPPET as a r#\"...\"# string")
        + start_marker.len();
    let len = SETUP_RS[start..]
        .find("\"#;")
        .expect("JJ_SNIPPET raw string is terminated");
    &SETUP_RS[start..start + len]
}

/// The value of `key = ...` in the `[merge-tools.yonk]` table.
fn snippet_value(key: &str) -> &'static str {
    let snippet = jj_snippet();
    assert!(
        snippet.starts_with("[merge-tools.yonk]"),
        "snippet configures the yonk merge tool: {snippet:?}"
    );
    snippet
        .lines()
        .find_map(|l| {
            let (k, v) = l.split_once('=')?;
            (k.trim() == key).then(|| v.trim())
        })
        .unwrap_or_else(|| panic!("JJ_SNIPPET has no `{key}`: {snippet:?}"))
}

/// A TOML array of plain strings or integers is also valid JSON.
fn snippet_array(key: &str) -> Vec<serde_json::Value> {
    serde_json::from_str(snippet_value(key))
        .unwrap_or_else(|e| panic!("`{key}` is not a simple array: {e}"))
}

fn merge_args() -> Vec<String> {
    snippet_array("merge-args")
        .into_iter()
        .map(|v| v.as_str().expect("merge-args are strings").to_owned())
        .collect()
}

fn conflict_exit_codes() -> Vec<i32> {
    snippet_array("merge-conflict-exit-codes")
        .into_iter()
        .map(|v| v.as_i64().expect("exit codes are integers") as i32)
        .collect()
}

/// Replace jj's `$var` placeholders the way jj does: whole-argument and
/// embedded occurrences alike.
fn substitute(args: &[String], vars: &[(&str, &str)]) -> Vec<String> {
    args.iter()
        .map(|a| {
            let mut s = a.clone();
            for (name, val) in vars {
                s = s.replace(&format!("${name}"), val);
            }
            assert!(!s.contains('$'), "unsubstituted variable in {a:?}");
            s
        })
        .collect()
}

fn tmpdir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("yonk-jj-snippet-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(dir: &Path, name: &str, text: &str) -> PathBuf {
    let p = dir.join(name);
    std::fs::write(&p, text).unwrap();
    p
}

struct Case {
    name: &'static str,
    /// The repo path jj passes as `$path`; its extension picks the language.
    path: &'static str,
    base: &'static str,
    left: &'static str,
    right: &'static str,
    conflict: bool,
    /// What jj passes as `$marker_length`: 7 unless the file already holds
    /// marker-like lines, then longer.
    marker_length: &'static str,
    /// Substrings the merged `$output` must contain.
    expect: &'static [&'static str],
}

const CASES: &[Case] = &[
    Case {
        name: "clean-text",
        path: "notes.txt",
        base: "a\nb\nc\n",
        left: "A\nb\nc\n",
        right: "a\nb\nC\n",
        conflict: false,
        marker_length: "7",
        expect: &["A\nb\nC\n"],
    },
    Case {
        name: "conflict-text",
        path: "notes.txt",
        base: "a\nb\nc\n",
        left: "x\nb\nc\n",
        right: "y\nb\nc\n",
        conflict: true,
        marker_length: "7",
        expect: &["<<<<<<< ", "x\n", "|||||||", "=======\n", "y\n", ">>>>>>> "],
    },
    // The file has a `=======` underline, so jj asks for longer markers and
    // would not see 7-character ones as a conflict.
    Case {
        name: "conflict-text-long-markers",
        path: "README.md",
        base: "Title\n=======\na\n",
        left: "Title\n=======\nx\n",
        right: "Title\n=======\ny\n",
        conflict: true,
        marker_length: "11",
        expect: &[
            "Title\n=======\n<<<<<<<<<<< ",
            "|||||||||||",
            "\n===========\n",
            ">>>>>>>>>>> ",
        ],
    },
    Case {
        name: "clean-python-entities",
        path: "src/app.py",
        base: "def a():\n    return 1\n",
        left: "def a():\n    return 1\n\n\ndef b():\n    return 2\n",
        right: "def a():\n    return 1\n\n\ndef c():\n    return 3\n",
        conflict: false,
        marker_length: "7",
        expect: &["def a():", "def b():", "def c():"],
    },
];

#[test]
fn snippet_runs_yonk_with_output_flag() {
    assert_eq!(snippet_value("program"), "\"yonk\"");
    let args = merge_args();
    assert_eq!(args.first().map(String::as_str), Some("merge"));
    for var in ["$base", "$left", "$right", "$output", "$marker_length"] {
        assert!(args.iter().any(|a| a == var), "merge-args lacks {var}");
    }
    // jj's marker length must reach yonk as `--marker-size`, before `--`.
    let sep = args
        .iter()
        .position(|a| a == "--")
        .expect("merge-args has --");
    let size = args
        .iter()
        .position(|a| a == "--marker-size")
        .expect("merge-args passes --marker-size");
    assert!(size < sep, "--marker-size must come before --: {args:?}");
    assert_eq!(args[size + 1], "$marker_length", "{args:?}");
}

#[test]
fn snippet_merge_args_run_against_the_binary() {
    let args = merge_args();
    let conflict_codes = conflict_exit_codes();
    assert!(
        !conflict_codes.is_empty(),
        "snippet lists conflict exit codes"
    );
    for c in CASES {
        let dir = tmpdir(c.name);
        let base = write(&dir, "base", c.base);
        let left = write(&dir, "left", c.left);
        let right = write(&dir, "right", c.right);
        // jj hands the tool an empty `$output` file to fill in.
        let output = write(&dir, "output", "");
        let argv = substitute(
            &args,
            &[
                ("base", &base.to_string_lossy()),
                ("left", &left.to_string_lossy()),
                ("right", &right.to_string_lossy()),
                ("output", &output.to_string_lossy()),
                ("marker_length", c.marker_length),
                ("path", c.path),
            ],
        );
        let st = Command::new(env!("CARGO_BIN_EXE_yonk"))
            .args(&argv)
            .current_dir(&dir)
            .output()
            .expect("run yonk");
        let code = st.status.code().expect("yonk exited normally");
        if c.conflict {
            assert!(
                conflict_codes.contains(&code),
                "{}: exit {code} is not a conflict code {conflict_codes:?}; stderr: {}",
                c.name,
                String::from_utf8_lossy(&st.stderr)
            );
        } else {
            assert_eq!(
                code,
                0,
                "{}: clean merge must exit 0; stderr: {}",
                c.name,
                String::from_utf8_lossy(&st.stderr)
            );
        }
        let merged = std::fs::read_to_string(&output).unwrap();
        for e in c.expect {
            assert!(merged.contains(e), "{}: {merged:?} lacks {e:?}", c.name);
        }
        if !c.conflict {
            assert!(!merged.contains("<<<<<<<"), "{}: {merged:?}", c.name);
        }
        // jj reads only `$output`; `$left` must be left as jj wrote it.
        assert_eq!(
            std::fs::read_to_string(&left).unwrap(),
            c.left,
            "{}",
            c.name
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
