//! `yonk setup` and `yonk init` refuse when git won't find `yonk` later: not
//! on `PATH` at all, or only in a folder a runner adds for one command (npx
//! and friends). Real git; the built binary is run by its full path.
#![cfg(unix)]

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const BIN: &str = env!("CARGO_BIN_EXE_yonk");

/// One folder per runner, as each lays it out.
const NPX: &str = ".npm/_npx/1a2b3c/node_modules/.bin";
const NPM_RUN: &str = "project/node_modules/.bin";
const PNPM_DLX: &str = ".cache/pnpm/dlx/0f9e8d/19a-1f/node_modules/.bin";
const YARN_DLX: &str = "tmp/xfs-1a2b3c4d";
const BUNX: &str = "tmp/bunx-1000-yonk-cli@latest/node_modules/.bin";
const UVX: &str = ".cache/uv/archive-v0/Xy-3_kQ/bin";
const PIPX_RUN: &str = ".local/share/pipx/.cache/0123456789abcde/bin";
const PIPX_RUN_OLD: &str = ".cache/pipx/0123456789abcde/bin";

struct Sandbox {
    root: PathBuf,
    repo: PathBuf,
}

impl Drop for Sandbox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

impl Sandbox {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("yonk-path-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let repo = root.join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::write(root.join("gitconfig"), "").unwrap();
        let s = Sandbox { root, repo };
        s.git(&["init", "-q", "-b", "main"]);
        s
    }

    /// Puts `yonk` in `folder`, as a symlink to the built binary.
    fn link(&self, folder: &str) -> PathBuf {
        let dir = self.root.join(folder);
        std::fs::create_dir_all(&dir).unwrap();
        std::os::unix::fs::symlink(BIN, dir.join("yonk")).unwrap();
        dir
    }

    fn cmd(&self, program: &str, folders: &[PathBuf]) -> Command {
        // The system's folders, minus any that has a `yonk` of its own.
        let system = std::env::var_os("PATH").unwrap_or_default();
        let system = std::env::split_paths(&system).filter(|d| !d.join("yonk").exists());
        let path: OsString = std::env::join_paths(folders.iter().cloned().chain(system)).unwrap();
        let mut c = Command::new(program);
        c.current_dir(&self.repo)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_INDEX_FILE")
            .env_remove("XDG_CONFIG_HOME")
            .env("PATH", path)
            .env("HOME", &self.root)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", self.root.join("gitconfig"))
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "t@example.com");
        c
    }

    fn git(&self, args: &[&str]) {
        let out = self.cmd("git", &[]).args(args).output().unwrap();
        assert!(out.status.success(), "git {args:?}: {}", text(&out));
    }

    fn yonk(&self, args: &[&str], folders: &[PathBuf]) -> Output {
        self.cmd(BIN, folders).args(args).output().unwrap()
    }

    /// Every file under the sandbox (git's config, hooks, `.gitattributes`,
    /// jj's and the agents' settings) with its content.
    fn snapshot(&self) -> Vec<(PathBuf, Vec<u8>)> {
        fn walk(dir: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                let meta = std::fs::symlink_metadata(&path).unwrap();
                // Loose objects stay behind `yonk undo`'s dropped op.
                if path.ends_with(".git/objects") {
                    continue;
                }
                if meta.is_dir() {
                    walk(&path, out);
                } else if meta.is_file() {
                    out.push((path.clone(), std::fs::read(&path).unwrap()));
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.root, &mut out);
        out.sort();
        out
    }

    fn assert_refuses(&self, args: &[&str], folders: &[PathBuf], why: &str) {
        let before = self.snapshot();
        let out = self.yonk(args, folders);
        let shown = text(&out);
        assert!(!out.status.success(), "{args:?} went through: {shown}");
        for part in [
            "git won't find `yonk` later",
            why,
            "npm install -g yonk-cli",
            "cargo install yonk",
            "run this command again",
        ] {
            assert!(shown.contains(part), "{args:?}: no {part:?} in {shown}");
        }
        let after = self.snapshot();
        let new: Vec<_> = after
            .iter()
            .filter(|f| !before.contains(f))
            .map(|f| &f.0)
            .collect();
        assert!(after == before, "{args:?} changed {new:?}");
    }
}

fn text(out: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    )
}

const INSTALLS: &[&[&str]] = &[
    &["setup"],
    &["setup", "--global"],
    &["setup", "--jj"],
    &["setup", "--jj", "--global"],
    &["init"],
    &["init", "--agent"],
    &["init", "--agent", "--harness", "claude-code"],
];

#[test]
fn without_yonk_on_path_nothing_changes_and_the_merge_keeps_both_sides() {
    let s = Sandbox::new("merge");
    let file = s.repo.join("a.ts");
    let base = "export function a() {\n  return 1;\n}\n";
    std::fs::write(&file, base).unwrap();
    s.assert_refuses(&["setup"], &[], "it is not on your PATH");
    s.git(&["add", "-A"]);
    s.git(&["commit", "-qm", "base"]);
    let add = |name: &str| format!("{base}\nexport function {name}() {{\n  return 2;\n}}\n");
    s.git(&["checkout", "-qb", "other"]);
    std::fs::write(&file, add("c")).unwrap();
    s.git(&["commit", "-qam", "c"]);
    s.git(&["checkout", "-q", "main"]);
    std::fs::write(&file, add("b")).unwrap();
    s.git(&["commit", "-qam", "b"]);
    let out = s.cmd("git", &[]).args(["merge", "other"]).output().unwrap();
    assert!(!out.status.success(), "{}", text(&out));
    let merged = std::fs::read_to_string(&file).unwrap();
    for part in ["<<<<<<<", ">>>>>>>", "function b()", "function c()"] {
        assert!(merged.contains(part), "no {part:?} in {merged}");
    }
}

#[test]
fn every_install_refuses_without_yonk_on_path() {
    let s = Sandbox::new("none");
    for args in INSTALLS {
        s.assert_refuses(args, &[], "it is not on your PATH");
    }
}

#[test]
fn every_install_refuses_a_yonk_only_in_npxs_folder() {
    let s = Sandbox::new("npx");
    let folder = s.link(NPX);
    for args in INSTALLS {
        s.assert_refuses(args, std::slice::from_ref(&folder), "a runner such as npx");
    }
}

fn refuses_in(name: &str, folder: &str) {
    let s = Sandbox::new(name);
    let folder = s.link(folder);
    for args in [&["setup"][..], &["init"]] {
        s.assert_refuses(args, std::slice::from_ref(&folder), "a runner such as npx");
    }
}

#[test]
fn npm_run_and_npm_exec_folders_do_not_count() {
    refuses_in("npm-run", NPM_RUN);
}

#[test]
fn pnpm_dlx_folders_do_not_count() {
    refuses_in("pnpm", PNPM_DLX);
}

#[test]
fn yarn_dlx_folders_do_not_count() {
    refuses_in("yarn", YARN_DLX);
}

#[test]
fn bunx_folders_do_not_count() {
    refuses_in("bunx", BUNX);
}

#[test]
fn uvx_folders_do_not_count() {
    refuses_in("uvx", UVX);
}

#[test]
fn pipx_run_folders_do_not_count() {
    refuses_in("pipx", PIPX_RUN);
    refuses_in("pipx-old", PIPX_RUN_OLD);
}

#[test]
fn an_installed_yonk_counts_also_behind_a_runners_folder() {
    // npm -g, cargo, pipx and Homebrew all put `yonk` or a link to it in a
    // plain `bin` folder.
    for (i, folder) in [
        "prefix/bin",
        ".cargo/bin",
        ".local/bin",
        "homebrew/bin",
        ".local/share/pipx/venvs/yonk/bin",
        ".local/share/uv/tools/yonk/bin",
    ]
    .into_iter()
    .enumerate()
    {
        let s = Sandbox::new(&format!("installed-{i}"));
        let path = [s.link(NPX), s.link(folder)];
        for args in INSTALLS.iter().filter(|a| !a.contains(&"--jj")) {
            let out = s.yonk(args, &path);
            assert!(out.status.success(), "{folder} {args:?}: {}", text(&out));
        }
    }
}

#[test]
fn dry_run_says_the_real_run_would_refuse_and_uninstall_still_works() {
    let s = Sandbox::new("dry");
    let installed = [s.link(".local/bin")];
    assert!(s.yonk(&["setup"], &installed).status.success());
    assert!(s.yonk(&["init"], &installed).status.success());
    let npx = [s.link(NPX)];
    for args in [
        &["setup", "--dry-run"][..],
        &["setup", "--jj", "--global", "--dry-run"],
        &["init", "--dry-run"],
    ] {
        let before = s.snapshot();
        let out = s.yonk(args, &npx);
        let shown = text(&out);
        // jj itself may be missing: only the warning matters there.
        if !args.contains(&"--jj") {
            assert!(out.status.success(), "{args:?}: {shown}");
        }
        assert!(
            shown.contains("the real run would refuse"),
            "{args:?}: {shown}"
        );
        assert!(s.snapshot() == before, "{args:?} changed files");
    }
    let out = s.yonk(&["init", "--dry-run"], &installed);
    assert!(!text(&out).contains("would refuse"), "{}", text(&out));
    for args in [&["init", "--undo"][..], &["setup", "--uninstall"]] {
        let out = s.yonk(args, &[]);
        assert!(out.status.success(), "{args:?}: {}", text(&out));
    }
}

#[test]
fn doctor_fails_a_yonk_that_is_only_in_a_runners_folder() {
    let s = Sandbox::new("doctor");
    assert!(s.yonk(&["setup"], &[s.link(".local/bin")]).status.success());
    let npx = s.link(NPX);
    let out = s.yonk(&["doctor"], std::slice::from_ref(&npx));
    let shown = text(&out);
    assert!(!out.status.success(), "{shown}");
    assert!(shown.contains("git won't find it later"), "{shown}");
    // With the installed one behind it, doctor judges that one.
    let out = s.yonk(&["doctor"], &[npx, s.root.join(".local/bin")]);
    assert!(!text(&out).contains("git won't find"), "{}", text(&out));
}
