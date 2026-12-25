//! `yonk check` reports a Go `//go:embed` one side adds of a directory whose
//! files the other side all moves or deletes (bead yonk-1lp83.143), end to end
//! with real git merges and the built binary. Local git only, no network.

#[path = "../src/test_support.rs"]
mod test_support;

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
        let dir = format!("yonk-check-embed-{name}-{}", std::process::id());
        let dir = std::env::temp_dir().join(dir);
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

    /// Commit `change`: each path with its new text, `None` to delete it.
    fn commit(&self, change: Change) {
        for (path, text) in change {
            let path = self.0.join(path);
            match text {
                Some(text) => {
                    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                    std::fs::write(path, text).unwrap();
                }
                None => std::fs::remove_file(path).unwrap(),
            }
        }
        self.git(&["add", "-A"]);
        self.git(&["commit", "-q", "-m", "change"]);
    }

    fn check(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_yonk"))
            .arg("check")
            .args(args)
            .current_dir(&self.0)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()
            .expect("run yonk check")
    }
}

type Change<'a> = &'a [(&'a str, Option<&'a str>)];

const BASE: Change = &[
    ("go.mod", Some("module m\n\ngo 1.21\n")),
    ("web/x.txt", Some("x\n")),
    ("a.go", Some("package m\n")),
];

const EMBED_DIR: Change = &[(
    "a.go",
    Some("package m\n\nimport \"embed\"\n\n//go:embed web\nvar F embed.FS\n"),
)];

const EMBED_FILE: Change = &[(
    "a.go",
    Some("package m\n\nimport _ \"embed\"\n\n//go:embed web/x.txt\nvar X string\n"),
)];

/// Merge `theirs` into `ours`, and check that `yonk check` exits with `code`
/// while the merge is in progress and once it is committed. Returns the
/// output of the latter.
fn merged(name: &str, ours: Change, theirs: Change, code: i32) -> (Repo, String) {
    let r = Repo::new(name);
    r.commit(BASE);
    r.git(&["checkout", "-q", "-b", "theirs"]);
    r.commit(theirs);
    r.git(&["checkout", "-q", "-b", "ours", "main"]);
    r.commit(ours);
    r.git(&["merge", "-q", "--no-ff", "--no-commit", "theirs"]);
    let text = |out: &Output| {
        let (out, err) = (&out.stdout, &out.stderr);
        String::from_utf8_lossy(out).into_owned() + &String::from_utf8_lossy(err)
    };
    let out = r.check(&[]);
    assert_eq!(out.status.code(), Some(code), "{name}: {}", text(&out));
    r.git(&["commit", "-q", "-m", "merge"]);
    let out = r.check(&[]);
    assert_eq!(out.status.code(), Some(code), "{name}: {}", text(&out));
    let text = text(&out);
    (r, text)
}

#[test]
fn an_embed_of_an_emptied_directory_exits_2_in_both_side_orders() {
    let moved: Change = &[("web/x.txt", None), ("site/x.txt", Some("x\n"))];
    let deleted: Change = &[("web/x.txt", None)];
    for (name, removal, what) in [
        ("moved", moved, "moved every file of `web` to `site`"),
        (
            "deleted",
            deleted,
            "removed every file Go embeds from `web`",
        ),
    ] {
        for (order, ours, theirs, s, o) in [
            ("ours", removal, EMBED_DIR, "ours", "theirs"),
            ("theirs", EMBED_DIR, removal, "theirs", "ours"),
        ] {
            let (r, text) = merged(&format!("{name}-{order}"), ours, theirs, 2);
            let want = format!("{s} {what}, but {o} added a `//go:embed`");
            assert_eq!(text.matches(&want).count(), 1, "{name} {order}: {text}");
            // As for a pull request.
            let out = r.check(&["--base", "ours^1", "--head", "theirs"]);
            assert_eq!(out.status.code(), Some(2), "{name} {order}");
        }
    }
}

#[test]
fn a_file_left_in_the_directory_or_only_emptied_by_ours_exits_0() {
    let emptied: Change = &[("web/x.txt", Some(""))];
    merged("emptied-file", emptied, EMBED_FILE, 0);
    merged("emptied-dir", emptied, EMBED_DIR, 0);
    let replaced: Change = &[("web/x.txt", None), ("web/sub/y.txt", Some("other\n"))];
    merged("left-ours", replaced, EMBED_DIR, 0);
    merged("left-theirs", EMBED_DIR, replaced, 0);
}
