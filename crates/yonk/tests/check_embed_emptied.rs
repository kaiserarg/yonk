//! `yonk check --base --head` tells a file that a side only emptied, which Go
//! still embeds, from a deleted one (bead yonk-psfdt), end to end. Local git
//! only.

use std::path::PathBuf;
use std::process::{Command, Output};

/// A temp git repo, removed on drop.
struct Repo(PathBuf);

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

impl Repo {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "yonk-check-embed-emptied-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let r = Repo(dir);
        r.git(&["init", "-q", "-b", "main"]);
        r
    }

    fn git(&self, args: &[&str]) {
        let out = Command::new("git")
            .args(args)
            .current_dir(&self.0)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output()
            .expect("git is installed");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn write(&self, rel: &str, text: &str) {
        let p = self.0.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn commit(&self, msg: &str) {
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", msg]);
    }

    fn check(&self, base: &str, head: &str) -> Output {
        Command::new(env!("CARGO_BIN_EXE_yonk"))
            .args(["check", "--base", base, "--head", head, "--json"])
            .current_dir(&self.0)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()
            .expect("run yonk check")
    }
}

const FILE: &str =
    "package a\n\nimport _ \"embed\"\n\n//go:embed page.txt\nvar Page string\n";
const DIRECTORY: &str = "package a\n\nimport \"embed\"\n\n//go:embed web\nvar Web embed.FS\n";

struct Case {
    name: &'static str,
    /// The Go file that the `embed` branch adds.
    embed: &'static str,
    /// What the `gone` branch does.
    emptied: &'static [&'static str],
    deleted: &'static [&'static str],
    /// The symbol of the one finding, if there is one.
    finding: Option<&'static str>,
}

#[test]
fn an_emptied_file_is_still_embedded_and_a_deleted_one_is_not() {
    let cases = [
        Case {
            name: "file-emptied",
            embed: FILE,
            emptied: &["a/page.txt"],
            deleted: &[],
            finding: None,
        },
        Case {
            name: "file-deleted",
            embed: FILE,
            emptied: &[],
            deleted: &["a/page.txt"],
            finding: Some("a/page.txt"),
        },
        Case {
            name: "directory-emptied",
            embed: DIRECTORY,
            emptied: &["a/web/x.txt", "a/web/y.txt"],
            deleted: &[],
            finding: None,
        },
        Case {
            name: "directory-emptied-and-deleted",
            embed: DIRECTORY,
            emptied: &["a/web/y.txt"],
            deleted: &["a/web/x.txt"],
            finding: None,
        },
        Case {
            name: "directory-deleted",
            embed: DIRECTORY,
            emptied: &[],
            deleted: &["a/web/x.txt", "a/web/y.txt"],
            finding: Some("a/web"),
        },
    ];
    for case in cases {
        let r = Repo::new(case.name);
        r.write("go.mod", "module example.com/m\n\ngo 1.22\n");
        r.write("a/a.go", "package a\n");
        r.write("a/page.txt", "page\n");
        r.write("a/web/x.txt", "x\n");
        r.write("a/web/y.txt", "y\n");
        r.commit("base");
        r.git(&["checkout", "-q", "-b", "embed"]);
        r.write("a/embed.go", case.embed);
        r.commit("embed");
        r.git(&["checkout", "-q", "-b", "gone", "main"]);
        for path in case.emptied {
            r.write(path, "");
        }
        for path in case.deleted {
            std::fs::remove_file(r.0.join(path)).unwrap();
        }
        r.commit("gone");

        for (base, head) in [("embed", "gone"), ("gone", "embed")] {
            let at = format!("{}, {head} onto {base}", case.name);
            let out = r.check(base, head);
            let doc: serde_json::Value = serde_json::from_slice(&out.stdout)
                .unwrap_or_else(|e| panic!("{at}: {e}: {out:?}"));
            let symbols: Vec<&str> = doc["findings"]
                .as_array()
                .expect("findings")
                .iter()
                .map(|f| f["symbol"].as_str().expect("symbol"))
                .collect();
            assert_eq!(symbols, Vec::from_iter(case.finding), "{at}: {doc:#}");
            let code = if case.finding.is_some() { 2 } else { 0 };
            assert_eq!(out.status.code(), Some(code), "{at}: {doc:#}");
            // Checked, not left out.
            assert_eq!(doc["conflicts"], serde_json::json!([]), "{at}");
        }
    }
}
