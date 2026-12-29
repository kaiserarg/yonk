//! Read-only git plumbing: [`yonk_core::gitread`] for the CLI. Functions whose
//! errors the callers need as `anyhow` ones are wrapped, the rest re-exported.
//! Beads yonk-jv1i and yonk-2t9ra.2.

use std::collections::HashMap;
use std::path::Path;

use anyhow::Result;
use yonk_core::gitread::{self as core, GitError};

pub use yonk_core::gitread::{
    commit, diff_raw, diff_raw_and_submodules, diff_raw_with_submodules, files_in, files_under,
    parse_raw, RawEntry, Renames, TreeFiles,
};

/// Run `git -C <repo> <args>` and return its stdout. The error is an `anyhow`
/// one because callers print it with `{:#}`, which must show its cause.
pub fn git(repo: &Path, args: &[&str]) -> Result<String> {
    core::git(repo, args).map_err(to_anyhow)
}

/// [`yonk_core::gitread::cat_blobs`], with an I/O error that
/// `capabilities::classify` can see (see [`to_anyhow`]).
pub fn cat_blobs<'a>(repo: &Path, ids: &[&'a str]) -> Result<HashMap<&'a str, Option<String>>> {
    core::cat_blobs(repo, ids).map_err(to_anyhow)
}

/// List tracked manifests without consulting the working tree. `merge_cmd`
/// returns this result as it is, so the error is an `anyhow` one.
pub fn package_manifests(repo: &Path, rev: &str) -> Result<Vec<String>> {
    core::package_manifests(repo, rev).map_err(to_anyhow)
}

/// `capabilities::classify` looks for an [`std::io::Error`] in the chain. A
/// transparent [`GitError::Io`] would hide it, so unwrap that one.
fn to_anyhow(e: GitError) -> anyhow::Error {
    match e {
        GitError::Io(e) => e.into(),
        e => e.into(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A repository with these files in its one commit.
    fn repo_with(name: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("yonk-gitread-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (path, text) in files {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let user = ["-c", "user.name=T", "-c", "user.email=t@example.com"];
        let commit = [&user[..], &["commit", "-q", "-m", "files"]].concat();
        for args in [&["init", "-q"][..], &["add", "-A"], &commit] {
            git(&dir, args).unwrap();
        }
        dir
    }

    type Listed = Option<Vec<String>>;

    /// `tree`'s sorted listings of `dir`, by [`files_in`] and [`files_under`],
    /// after checking that the bench's copies give the same ones.
    fn listed(tree: &TreeFiles<'_>, dir: &str) -> (Listed, Listed) {
        use crate::bench::checked;
        use yonk_core::checks::RepoFiles;
        let ls = |args: &[&str]| git(tree.repo, args).ok();
        let sorted = |files: Listed, bench: Listed| {
            assert_eq!(bench, files, "the bench's copy, {dir:?}");
            files.map(|mut files| {
                files.sort();
                files
            })
        };
        (
            sorted(
                tree.files_in(dir),
                checked::files_in(dir, tree.rev, tree.skip, ls),
            ),
            sorted(
                tree.files_under(dir),
                checked::files_under(dir, tree.rev, tree.skip, ls),
            ),
        )
    }

    fn some(paths: &[&str]) -> Listed {
        Some(paths.iter().map(|p| p.to_string()).collect())
    }

    #[test]
    fn files_are_listed_by_directory() {
        let files = [
            "r.txt",
            "s.txt",
            "a/x.go",
            "a/skip.go",
            "a/n m.go",
            "a/né.go",
            "a/b/y.go",
            "a/b/skip.go",
            "a/b/c/w.go",
            "ab/z.go",
            "sp ace/é.txt",
        ];
        let dir = repo_with("in-dir", &files.map(|p| (p, "x\n")));
        let list = |rev, path: &str| {
            let tree = TreeFiles {
                repo: &dir,
                rev,
                skip: &|p| p.ends_with("/skip.go") || p == "s.txt",
            };
            listed(&tree, path)
        };
        let in_a = ["a/n m.go", "a/né.go", "a/x.go"];
        let under_a = ["a/b/c/w.go", "a/b/y.go", "a/n m.go", "a/né.go", "a/x.go"];
        let all = [&under_a[..], &["ab/z.go", "r.txt", "sp ace/é.txt"]].concat();
        for (path, files, below) in [
            ("", &["r.txt"][..], &all[..]),
            ("a", &in_a, &under_a),
            ("a/b", &["a/b/y.go"], &["a/b/c/w.go", "a/b/y.go"]),
            ("a/b/c", &["a/b/c/w.go"], &["a/b/c/w.go"]),
            ("sp ace", &["sp ace/é.txt"], &["sp ace/é.txt"]),
            ("nope", &[], &[]),
            ("a/nope", &[], &[]),
            ("r.txt", &[], &[]),
        ] {
            assert_eq!(list("HEAD", path), (some(files), some(below)), "{path:?}");
        }
        for path in ["a/", "../a", "a/./b", "/"] {
            assert_eq!(list("HEAD", path), (None, None), "{path:?}");
        }
        for path in ["", "a"] {
            assert_eq!(list("no-such-rev", path), (None, None), "{path:?}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A submodule's files are unknown, not absent, also for a directory in it.
    #[test]
    fn files_in_a_submodule_are_unknown() {
        let dir = repo_with("in-sub", &[("a/x.go", "x\n"), ("a/b/y.go", "y\n")]);
        let head = commit(&dir, "HEAD").unwrap();
        for path in ["sub", "a/sub"] {
            let info = format!("160000,{head},{path}");
            git(&dir, &["update-index", "--add", "--cacheinfo", &info]).unwrap();
        }
        let rev = git(&dir, &["write-tree"]).unwrap();
        let tree = TreeFiles {
            repo: &dir,
            rev: rev.trim(),
            skip: &|_| false,
        };
        assert_eq!(listed(&tree, ""), (some(&[]), None));
        assert_eq!(listed(&tree, "a"), (some(&["a/x.go"]), None));
        assert_eq!(listed(&tree, "subs"), (some(&[]), some(&[])));
        // `a/sub` is beside this one.
        let beside = some(&["a/b/y.go"]);
        assert_eq!(listed(&tree, "a/b"), (beside.clone(), beside));
        for path in ["sub", "sub/x", "a/sub", "a/sub/x/y"] {
            assert_eq!(listed(&tree, path), (None, None), "{path}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The CLI prints the same texts, and gives the same codes, as before the
    /// functions moved to yonk-core.
    #[test]
    fn errors_keep_their_text_and_code() {
        use crate::capabilities::{classify, ErrorCode};
        let dir = repo_with("errors", &[("a.txt", "a\n")]);
        let unknown = anyhow::Error::from(commit(&dir, "no-such-rev").unwrap_err());
        assert_eq!(
            format!("{unknown:#}"),
            "unknown revision `no-such-rev` (fetched? shallow clone?): \
             git rev-parse --verify --quiet no-such-rev^{commit} failed: "
        );
        assert_eq!(classify(&unknown), ErrorCode::NotFound);
        let _ = std::fs::remove_dir_all(&dir);

        let plain = std::env::temp_dir().join(format!("yonk-gitread-plain-{}", std::process::id()));
        std::fs::create_dir_all(&plain).unwrap();
        let no_repo = git(&plain, &["rev-parse", "--git-dir"]).unwrap_err();
        let text = format!("{no_repo:#}");
        let want = "git rev-parse --git-dir failed: fatal: not a git repository";
        assert!(text.starts_with(want), "{text}");
        assert_eq!(classify(&no_repo), ErrorCode::NotARepo);
        let _ = std::fs::remove_dir_all(&plain);

        let denied = std::io::Error::from(std::io::ErrorKind::PermissionDenied);
        let denied = to_anyhow(GitError::Io(denied));
        assert_eq!(classify(&denied), ErrorCode::PermissionDenied);
    }
}
