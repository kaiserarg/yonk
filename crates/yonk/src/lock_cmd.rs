//! `yonk lock fix [<path>...]`: print the command that regenerates each
//! lockfile with its own package manager (bead yonk-g53y, a follow-up of the
//! lockfile merge driver, yonk-slg.4).
//!
//! Yonk merges lockfiles key by key, but when two branches resolved the same
//! package differently the result is a conflict that a person (or agent)
//! should not untangle by hand: the fix is to regenerate the lockfile from the
//! merged manifest. This command finds the lockfiles and prints, one per line,
//! `<path>  <command>`, where the command runs from the current directory
//! (`cd <dir> && ...` for a lockfile in a subdirectory). A lockfile that still
//! holds conflict markers gets `git checkout --ours -- <file> && ` first, so
//! the package manager reads a parseable file; the regenerate step then
//! brings in what the other side's manifest added.
//!
//! It only prints: nothing is run, and nothing touches the network.
//!
//! With `--json` (bead yonk-ahty) it prints one `yonk/lock-fix` document
//! instead (pinned by `schemas/lock-fix.schema.json`): `lockfiles`, one entry
//! per lockfile with its `path`, package `manager`, full `command` (the same
//! line as the text output) and whether it is `conflicted`. With no lockfile
//! the list is empty and the exit code is still 1.
//!
//! Files come from `git ls-files --cached --others --exclude-standard` under
//! the given paths (default: the current directory); outside a git
//! repository the directories are walked as `yonk find` does. Exit codes:
//! 0 at least one lockfile, 1 none found.

use std::fs::File;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{Context, Result};
use clap::{Args, Subcommand};
use serde_json::{json, Value};

use crate::find::{git_files, walk};
use crate::json_out::{self, SCHEMA_VERSION};

#[derive(Args, Debug)]
pub struct LockArgs {
    #[command(subcommand)]
    pub command: LockCmd,
}

#[derive(Subcommand, Debug)]
pub enum LockCmd {
    /// Print the command that regenerates each lockfile (`<path>  <command>`); runs nothing. Exits 1 if none found.
    Fix(FixArgs),
}

#[derive(Args, Debug)]
pub struct FixArgs {
    /// Lockfiles, or directories to search (default: the current directory).
    pub paths: Vec<String>,
    /// Print one `yonk/lock-fix` JSON document instead of text (see `schemas/lock-fix.schema.json`).
    #[arg(long)]
    pub json: bool,
}

pub fn run(args: LockArgs) -> Result<ExitCode> {
    match args.command {
        LockCmd::Fix(a) => fix(a),
    }
}

/// How to regenerate one kind of lockfile.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Recipe {
    /// The package manager, for messages and tests.
    manager: &'static str,
    /// The command, run in the lockfile's directory.
    command: &'static str,
}

/// The recipe for a lockfile's base name, or `None` if it is not one.
/// `head` is the start of the file, used to tell yarn berry from yarn v1.
///
/// Each command keeps the versions already locked where the tool allows it
/// and only adds or drops what the merged manifest asks for:
/// `--package-lock-only`/`--lockfile-only` skip installing, `cargo update
/// --workspace` only refreshes the workspace's own entries, and `uv lock`,
/// `bundle lock` and `go mod tidy` keep existing pins. `poetry lock` keeps
/// pins from Poetry 2 on (Poetry 1 needs `--no-update`).
fn recipe(name: &str, head: &[u8]) -> Option<Recipe> {
    let r = |manager, command| Some(Recipe { manager, command });
    match name {
        "package-lock.json" | "npm-shrinkwrap.json" => r("npm", "npm install --package-lock-only"),
        "pnpm-lock.yaml" => r("pnpm", "pnpm install --lockfile-only"),
        "yarn.lock" if is_yarn_berry(head) => r("yarn", "yarn install --mode=update-lockfile"),
        "yarn.lock" => r("yarn", "yarn install"),
        "Cargo.lock" => r("cargo", "cargo update --workspace"),
        "uv.lock" => r("uv", "uv lock"),
        "poetry.lock" => r("poetry", "poetry lock"),
        "go.sum" => r("go", "go mod tidy"),
        "Gemfile.lock" => r("bundler", "bundle lock"),
        "composer.lock" => r("composer", "composer update --lock"),
        _ => None,
    }
}

/// Whether a base name is a lockfile `yonk lock fix` knows how to
/// regenerate (for the merge driver's conflict hint, bead yonk-1wbu).
pub(crate) fn is_lockfile(name: &str) -> bool {
    recipe(name, b"").is_some()
}

/// Yarn 2+ (berry) lockfiles carry a `__metadata:` block near the top;
/// v1 lockfiles never do.
fn is_yarn_berry(head: &[u8]) -> bool {
    head.split(|&b| b == b'\n')
        .any(|line| line.starts_with(b"__metadata:"))
}

/// How many bytes of a lockfile [`recipe`] looks at.
const HEAD_BYTES: u64 = 4096;

/// One lockfile found, with what to run.
#[derive(Debug, PartialEq, Eq)]
struct Fix {
    path: String,
    recipe: Recipe,
    conflicted: bool,
}

impl Fix {
    /// The full command line, run from the current directory.
    fn command_line(&self) -> String {
        let path = Path::new(&self.path);
        let file = path
            .file_name()
            .map(|f| f.to_string_lossy().into_owned())
            .unwrap_or_default();
        let dir = path
            .parent()
            .map(|d| d.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        let mut out = String::new();
        if !dir.is_empty() && dir != "." {
            out.push_str(&format!("cd {} && ", shell_quote(&dir)));
        }
        if self.conflicted {
            out.push_str(&format!(
                "git checkout --ours -- {} && ",
                shell_quote(&file)
            ));
        }
        out.push_str(self.recipe.command);
        out
    }
}

fn fix(args: FixArgs) -> Result<ExitCode> {
    let cwd = std::env::current_dir().context("reading the current directory")?;
    let fixes = find_fixes(&cwd, &args.paths);
    if args.json {
        json_out::print(&doc(&fixes));
        return Ok(if fixes.is_empty() {
            ExitCode::from(1)
        } else {
            ExitCode::SUCCESS
        });
    }
    if fixes.is_empty() {
        eprintln!("yonk lock fix: no lockfile found");
        return Ok(ExitCode::from(1));
    }
    let mut out = String::new();
    for f in &fixes {
        out.push_str(&format!("{}  {}\n", f.path, f.command_line()));
    }
    print!("{out}");
    Ok(ExitCode::SUCCESS)
}

/// The `yonk/lock-fix` document for `fixes`. Keys are sorted at every level,
/// like every other `yonk/*` envelope.
fn doc(fixes: &[Fix]) -> Value {
    let lockfiles: Vec<Value> = fixes
        .iter()
        .map(|f| {
            json!({
                "path": f.path,
                "manager": f.recipe.manager,
                "command": f.command_line(),
                "conflicted": f.conflicted,
            })
        })
        .collect();
    let mut v = json!({
        "schema": "yonk/lock-fix",
        "schema_version": SCHEMA_VERSION,
        "lockfiles": lockfiles,
    });
    v.sort_all_objects();
    v
}

/// The lockfiles under `paths` (relative to `cwd`), sorted by path.
fn find_fixes(cwd: &Path, paths: &[String]) -> Vec<Fix> {
    let mut files = git_files(cwd, paths).unwrap_or_else(|| {
        let mut out = Vec::new();
        let roots: Vec<PathBuf> = if paths.is_empty() {
            vec![PathBuf::from(".")]
        } else {
            paths.iter().map(PathBuf::from).collect()
        };
        for root in roots {
            walk(cwd, &root, &mut out);
        }
        out
    });
    files.sort();
    files.dedup();
    files
        .into_iter()
        .filter_map(|path| {
            let name = Path::new(&path).file_name()?.to_str()?;
            // Cheap name check first, so only lockfiles are opened.
            recipe(name, b"")?;
            let full = cwd.join(&path);
            let head = read_head(&full);
            let recipe = recipe(name, &head)?;
            let conflicted = has_conflict_markers(&full);
            Some(Fix {
                path,
                recipe,
                conflicted,
            })
        })
        .collect()
}

/// The first [`HEAD_BYTES`] of a file; empty if it can't be read.
fn read_head(path: &Path) -> Vec<u8> {
    let mut head = Vec::new();
    if let Ok(f) = File::open(path) {
        let _ = f.take(HEAD_BYTES).read_to_end(&mut head);
    }
    head
}

/// Whether any line starts a conflict (`<<<<<<< `). Streams the file, so a
/// large lockfile is never held whole; unreadable means no.
fn has_conflict_markers(path: &Path) -> bool {
    let Ok(f) = File::open(path) else {
        return false;
    };
    let mut reader = BufReader::new(f);
    let mut line = Vec::new();
    loop {
        line.clear();
        match reader.read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => return false,
            Ok(_) if line.starts_with(b"<<<<<<<") => return true,
            Ok(_) => {}
        }
    }
}

/// Quote `s` for a POSIX shell when it holds anything but safe characters.
pub(crate) fn shell_quote(s: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "_./-+@%:,=".contains(c);
    if !s.is_empty() && s.chars().all(safe) {
        s.to_owned()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_lockfile_maps_to_its_package_manager() {
        let cases: &[(&str, &str, &str, &str)] = &[
            (
                "package-lock.json",
                "",
                "npm",
                "npm install --package-lock-only",
            ),
            (
                "npm-shrinkwrap.json",
                "",
                "npm",
                "npm install --package-lock-only",
            ),
            ("pnpm-lock.yaml", "", "pnpm", "pnpm install --lockfile-only"),
            (
                "yarn.lock",
                "# yarn lockfile v1\n\nfoo@^1:\n",
                "yarn",
                "yarn install",
            ),
            (
                "yarn.lock",
                "# This file is generated\n\n__metadata:\n  version: 8\n",
                "yarn",
                "yarn install --mode=update-lockfile",
            ),
            ("Cargo.lock", "", "cargo", "cargo update --workspace"),
            ("uv.lock", "", "uv", "uv lock"),
            ("poetry.lock", "", "poetry", "poetry lock"),
            ("go.sum", "", "go", "go mod tidy"),
            ("Gemfile.lock", "", "bundler", "bundle lock"),
            ("composer.lock", "", "composer", "composer update --lock"),
        ];
        for &(name, head, manager, command) in cases {
            assert_eq!(
                recipe(name, head.as_bytes()),
                Some(Recipe { manager, command }),
                "{name}"
            );
        }
        for name in [
            "package.json",
            "go.mod",
            "Cargo.toml",
            "lock",
            "yarn.lock.bak",
        ] {
            assert_eq!(recipe(name, b""), None, "{name}");
        }
    }

    #[test]
    fn command_line_cds_into_subdirectories_and_quotes() {
        let npm = recipe("package-lock.json", b"").unwrap();
        let fix = |path: &str, conflicted| Fix {
            path: path.into(),
            recipe: npm,
            conflicted,
        };
        let cases = [
            (
                fix("package-lock.json", false),
                "npm install --package-lock-only",
            ),
            (
                fix("web/ui/package-lock.json", false),
                "cd web/ui && npm install --package-lock-only",
            ),
            (
                fix("my app/package-lock.json", false),
                "cd 'my app' && npm install --package-lock-only",
            ),
            (
                fix("it's/package-lock.json", true),
                "cd 'it'\\''s' && git checkout --ours -- package-lock.json \
                 && npm install --package-lock-only",
            ),
        ];
        for (f, want) in cases {
            assert_eq!(f.command_line(), want, "{}", f.path);
        }
    }

    #[test]
    fn json_doc_lists_each_lockfile_with_its_command() {
        let fixes = [
            Fix {
                path: "Cargo.lock".into(),
                recipe: recipe("Cargo.lock", b"").unwrap(),
                conflicted: false,
            },
            Fix {
                path: "web/package-lock.json".into(),
                recipe: recipe("package-lock.json", b"").unwrap(),
                conflicted: true,
            },
        ];
        let v = doc(&fixes);
        assert_eq!(
            v,
            json!({
                "schema": "yonk/lock-fix",
                "schema_version": SCHEMA_VERSION,
                "lockfiles": [
                    {
                        "path": "Cargo.lock",
                        "manager": "cargo",
                        "command": "cargo update --workspace",
                        "conflicted": false,
                    },
                    {
                        "path": "web/package-lock.json",
                        "manager": "npm",
                        "command": "cd web && git checkout --ours -- package-lock.json \
                                    && npm install --package-lock-only",
                        "conflicted": true,
                    },
                ],
            })
        );
        let empty = doc(&[]);
        assert_eq!(empty["lockfiles"], json!([]));
        assert_eq!(empty["schema"], "yonk/lock-fix");
    }

    #[test]
    fn conflict_markers_are_detected_only_at_line_start() {
        let dir = std::env::temp_dir().join(format!("yonk-lock-unit-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let cases = [
            (
                "a",
                "x\n<<<<<<< ours\ny\n=======\nz\n>>>>>>> theirs\n",
                true,
            ),
            ("b", "<<<<<<<\n", true),
            ("c", "x = \"<<<<<<< not a marker\"\n", false),
            ("d", "", false),
        ];
        for (name, text, want) in cases {
            let p = dir.join(name);
            std::fs::write(&p, text).unwrap();
            assert_eq!(has_conflict_markers(&p), want, "{name}");
        }
        assert!(!has_conflict_markers(&dir.join("missing")));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
