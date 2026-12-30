//! `yonk check --base --head` on a file Yonk leaves in conflict and git merges
//! cleanly: it is named apart, and `--strict` fails on it.
//! Real temp git repos, the built binary, local git only.

use std::path::PathBuf;
use std::process::{Command, Output};

use serde_json::{json, Value};

struct Repo(PathBuf);

impl Drop for Repo {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// One file at the merge base, on `main` and on `pr`; `None` = absent.
type File<'a> = (&'a str, [Option<&'a [u8]>; 3]);

impl Repo {
    /// A repo whose `main` and `pr` hold `files` as they say.
    fn new(name: &str, files: &[File]) -> Self {
        let dir =
            std::env::temp_dir().join(format!("yonk-git-clean-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let r = Repo(dir);
        r.git(&["init", "-q", "-b", "main"]);
        r.commit("base", files, 0);
        r.git(&["checkout", "-q", "-b", "pr"]);
        r.commit("theirs", files, 2);
        r.git(&["checkout", "-q", "main"]);
        r.commit("ours", files, 1);
        r
    }

    fn commit(&self, msg: &str, files: &[File], version: usize) {
        for (path, versions) in files {
            let full = self.0.join(path);
            match versions[version] {
                Some(bytes) => std::fs::write(full, bytes).unwrap(),
                None => {
                    let _ = std::fs::remove_file(full);
                }
            }
        }
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "--allow-empty", "-m", msg]);
    }

    fn run(&self, program: &str, args: &[&str]) -> Output {
        Command::new(program)
            .args(args)
            .current_dir(&self.0)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .env("YONK_AGENT", "0")
            .output()
            .expect("the program runs")
    }

    fn git(&self, args: &[&str]) {
        let out = self.run("git", args);
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    /// `yonk check` of `pr` onto `main`: its exit code and output.
    fn check(&self, extra: &[&str]) -> (i32, String) {
        let mut args = vec!["check", "--base", "main", "--head", "pr"];
        args.extend(extra);
        let out = self.run(env!("CARGO_BIN_EXE_yonk"), &args);
        let stdout = String::from_utf8(out.stdout).unwrap();
        (out.status.code().unwrap(), stdout)
    }

    fn json(&self, extra: &[&str]) -> (i32, Value) {
        let (code, out) = self.check(&[&["--json"], extra].concat());
        (code, serde_json::from_str(&out).expect(&out))
    }

    /// Whether `git merge` itself merges `pr` into `main` without a conflict.
    fn git_merges(&self) -> bool {
        let args = ["merge", "-q", "--no-commit", "--no-ff", "pr"];
        let clean = self.run("git", &args).status.success();
        self.git(&["merge", "--abort"]);
        clean
    }
}

const BASE: &str = "export function code(c: string): number {\n  switch (c) {\n    case 'a':\n      return 1;\n    case 'b':\n      return 2;\n    case 'c':\n      return 3;\n    case 'd':\n      return 4;\n    default:\n      return 0;\n  }\n}\n";

/// [`BASE`] with `case 'x'` returning `value`, before `case` `before`.
fn with_case(before: &str, value: u32) -> String {
    let at = format!("    case '{before}':\n");
    BASE.replace(&at, &format!("    case 'x':\n      return {value};\n{at}"))
}

#[test]
fn a_conflict_git_merges_cleanly_is_named_and_fails_with_strict() {
    // Both add `case 'x'`, with different values, at different places.
    let (ours, theirs) = (with_case("b", 7), with_case("d", 8));
    let versions = [BASE, &ours, &theirs].map(|text| Some(text.as_bytes()));
    let r = Repo::new("clean", &[("code.ts", versions)]);
    assert!(r.git_merges(), "git merges it cleanly");

    for (strict, exit) in [(&[][..], 0), (&["--strict"][..], 2)] {
        let (code, doc) = r.json(strict);
        assert_eq!(code, exit, "{doc:#}");
        assert_eq!(doc["conflicts"], json!(["code.ts"]), "{doc:#}");
        assert_eq!(doc["git_clean_conflicts"], json!(["code.ts"]), "{doc:#}");
        assert_eq!(doc["clear"], json!(exit == 0), "{doc:#}");

        let (code, text) = r.check(strict);
        assert_eq!(code, exit, "{text}");
        assert!(
            text.contains("code.ts: conflict: ") && text.contains("git would merge it without"),
            "{text}"
        );

        let (code, github) = r.check(&[&["--format", "github"], strict].concat());
        assert_eq!(code, exit, "{github}");
        assert!(
            github.contains("::notice file=code.ts,")
                && github.contains("git would merge without asking"),
            "{github}"
        );
    }
}

#[test]
fn a_conflict_in_git_too_is_an_ordinary_one() {
    let ours = BASE.replace("return 2;", "return 20;");
    let theirs = BASE.replace("return 2;", "return 200;");
    let versions = [BASE, &ours, &theirs].map(|text| Some(text.as_bytes()));
    let r = Repo::new("both", &[("code.ts", versions)]);
    assert!(!r.git_merges());

    for strict in [&[][..], &["--strict"][..]] {
        let (code, doc) = r.json(strict);
        assert_eq!(code, 0, "{doc:#}");
        assert_eq!(doc["conflicts"], json!(["code.ts"]));
        assert_eq!(doc["git_clean_conflicts"], json!([]));
        assert_eq!(doc["clear"], json!(true));

        let (code, text) = r.check(strict);
        assert_eq!(code, 0, "{text}");
        assert_eq!(
            text,
            "code.ts: conflict: the merge leaves conflicts here; not checked\n\
             yonk check: 0 findings in 1 changed file, 1 conflicted\n"
        );

        let (code, github) = r.check(&[&["--format", "github"], strict].concat());
        assert_eq!(code, 0, "{github}");
        assert_eq!(
            github,
            "::notice file=code.ts,title=yonk%3A merge conflict::merging this PR onto its base \
             leaves conflicts in this file\n\
             yonk check: 0 findings, 1 conflicted file\n"
        );
    }
}

#[test]
fn add_add_delete_modify_and_binary_conflicts_are_not_clean_in_git() {
    let r = Repo::new(
        "kinds",
        &[
            ("added.txt", [None, Some(b"ours\n"), Some(b"theirs\n")]),
            ("deleted.txt", [Some(b"a\n"), None, Some(b"b\n")]),
            // Edits apart, but binary to git.
            (
                "blob.bin",
                [
                    Some(b"\0\xff\n1\n2\n3\nend\n"),
                    Some(b"\0\xfe\n1\n2\n3\nend\n"),
                    Some(b"\0\xff\n1\n2\n3\nfin\n"),
                ],
            ),
        ],
    );
    let (code, doc) = r.json(&["--strict"]);
    assert_eq!(code, 0, "{doc:#}");
    assert_eq!(
        doc["conflicts"],
        json!(["added.txt", "blob.bin", "deleted.txt"])
    );
    assert_eq!(doc["git_clean_conflicts"], json!([]));
}

#[test]
fn text_that_is_not_utf8_but_clean_in_git_is_named() {
    let versions: [Option<&[u8]>; 3] = [
        Some(b"caf\xe9\n1\n2\n3\n4\nend\n"),
        Some(b"caf\xe9s\n1\n2\n3\n4\nend\n"),
        Some(b"caf\xe9\n1\n2\n3\n4\nfin\n"),
    ];
    let r = Repo::new("latin1", &[("menu.txt", versions)]);
    assert!(r.git_merges());
    let (code, doc) = r.json(&["--strict"]);
    assert_eq!(code, 2, "{doc:#}");
    assert_eq!(doc["git_clean_conflicts"], json!(["menu.txt"]));
}

#[test]
fn a_merge_without_conflicts_only_gains_an_empty_field() {
    let ours = BASE.replace("return 1;", "return 10;");
    let versions = [BASE, &ours, BASE].map(|text| Some(text.as_bytes()));
    let r = Repo::new("none", &[("code.ts", versions)]);
    for strict in [&[][..], &["--strict"][..]] {
        let (code, out) = r.check(&[&["--json"], strict].concat());
        assert_eq!(code, 0, "{out}");
        assert_eq!(
            out,
            "{\n  \"schema\": \"yonk/check\",\n  \"schema_version\": 1,\n  \"findings\": [],\n  \
             \"conflicts\": [],\n  \"git_clean_conflicts\": [],\n  \"files\": 1,\n  \
             \"clear\": true\n}\n"
        );
    }
}
