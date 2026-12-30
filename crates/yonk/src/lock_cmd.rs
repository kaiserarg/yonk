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
//! Every line is safe to paste into a POSIX shell, whatever the directory is
//! called (bead yonk-yiw9t): the command quotes it, and a path with a newline
//! or another control character is shown quoted too, so it stays on one line.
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
        "bun.lock" => r("bun", "bun install --lockfile-only"),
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
        let mut dir = path
            .parent()
            .map(|d| d.to_string_lossy().into_owned())
            .unwrap_or_default();
        if cfg!(windows) {
            // Elsewhere a backslash is part of the name.
            dir = dir.replace('\\', "/");
        }
        if dir.starts_with(['-', '+', '=']) {
            // `cd -x` is an option and `cd -` the previous directory, even
            // after `--`; zsh also expands a leading `+` or `=`.
            dir.insert_str(0, "./");
        }
        if dir.ends_with('\n') {
            // `shell_quote` keeps a final newline as it is.
            dir.push('/');
        }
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

    /// The line of the text output, `<path>  <command>`. The path is as it
    /// is, or quoted if it would not stay on one line.
    fn text_line(&self) -> String {
        let command = self.command_line();
        if has_control(&self.path) {
            format!("{}  {command}", shell_quote(&self.path))
        } else {
            format!("{}  {command}", self.path)
        }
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
        out.push_str(&f.text_line());
        out.push('\n');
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

fn has_control(s: &str) -> bool {
    s.contains(|c: char| c.is_ascii_control())
}

/// Quote `s` for a POSIX shell when it holds anything but safe characters.
///
/// A string with control characters becomes `"$(printf %b '...')"` with those
/// escaped, so that a newline in it can't start a second command line. The
/// exception is a string that ends in a newline: `$(...)` would drop it, so
/// it is only single-quoted and spans lines.
pub(crate) fn shell_quote(s: &str) -> String {
    let safe = |c: char| c.is_ascii_alphanumeric() || "_./-+@%:,=".contains(c);
    if !s.is_empty() && s.chars().all(safe) {
        return s.to_owned();
    }
    if !has_control(s) || s.ends_with('\n') {
        return format!("'{}'", s.replace('\'', "'\\''"));
    }
    let mut out = String::from("\"$(printf %b '");
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("'\\''"),
            // `!` too: the outer double quotes leave it to an interactive
            // shell's history expansion.
            c if c.is_ascii_control() || c == '!' => {
                out.push_str(&format!("\\0{:03o}", u32::from(c)));
            }
            c => out.push(c),
        }
    }
    out.push_str("')\"");
    out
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
            ("bun.lock", "", "bun", "bun install --lockfile-only"),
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
        let dir = crate::test_support::TempDir::new("lock-unit");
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
    }
}

/// Property tests: whatever the paths and the files' bytes, each line is safe
/// to paste (bead yonk-yiw9t). No package manager is ever run.
#[cfg(all(test, unix))]
mod fix_property {
    use super::*;
    use crate::test_support::TempDir;
    use proptest::{
        prelude::*,
        test_runner::{Config, RngSeed, TestRunner},
    };
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::process::{Command, Stdio};

    fn config() -> Config {
        let env = Config::default();
        Config {
            cases: env.cases.max(256),
            rng_seed: match env.rng_seed {
                RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
                fixed => fixed,
            },
            failure_persistence: None,
            ..env
        }
    }

    /// How often the generator reached each kind of input.
    #[derive(Default)]
    struct Counts(RefCell<BTreeMap<String, u32>>);

    impl Counts {
        fn add(&self, key: &str, hit: bool) {
            *self.0.borrow_mut().entry(key.to_owned()).or_default() += u32::from(hit);
        }

        /// Print the counts and check each against its minimum per 256 cases.
        fn check(&self, mins: &[(&str, u32)]) {
            let counts = self.0.borrow();
            println!("{counts:?}");
            assert_eq!(counts.len(), mins.len(), "a minimum for every count");
            for (key, min) in mins {
                let min = min * config().cases / 256;
                assert!(counts[*key] >= min, "{key}: {} < {min}", counts[*key]);
            }
        }
    }

    /// `(base name, command)`; the second `yarn.lock` is yarn berry's.
    const KINDS: [(&str, &str); 11] = [
        ("package-lock.json", "npm install --package-lock-only"),
        ("npm-shrinkwrap.json", "npm install --package-lock-only"),
        ("pnpm-lock.yaml", "pnpm install --lockfile-only"),
        ("yarn.lock", "yarn install"),
        ("yarn.lock", "yarn install --mode=update-lockfile"),
        ("Cargo.lock", "cargo update --workspace"),
        ("uv.lock", "uv lock"),
        ("poetry.lock", "poetry lock"),
        ("go.sum", "go mod tidy"),
        ("Gemfile.lock", "bundle lock"),
        ("composer.lock", "composer update --lock"),
    ];
    const YARN: usize = 3;
    const BERRY: usize = 4;

    /// Pieces of a directory name. Lowercase, so that no two names differ
    /// only by case and none is a lockfile's.
    const PIECES: [&str; 32] = [
        "a", "b", "-", "+", "=", "~", ".", "$", "`", "'", "\"", "\\", ";", "&", "|", "*", "(", ")",
        "#", "%", "!", "<", ">", "?", " ", "\n", "\r", "\t", "\u{1b}", "é", "日", "$(x)",
    ];

    /// One directory name.
    fn component() -> impl Strategy<Value = String> {
        let name = (
            prop::bool::weighted(0.2),
            prop::collection::vec(prop::sample::select(&PIECES[..]), 1..=8),
            prop::bool::weighted(0.15),
        )
            .prop_map(|(dash, pieces, newline)| {
                let dash = if dash { "-" } else { "" };
                let newline = if newline { "\n" } else { "" };
                format!("{dash}{}{newline}", pieces.concat())
            })
            .prop_filter("not a directory entry", |s| s != "." && s != "..");
        prop_oneof![1 => Just("-".to_owned()), 12 => name]
    }

    fn any_text() -> impl Strategy<Value = String> {
        prop_oneof![any::<String>(), component()]
    }

    #[derive(Debug, Clone)]
    enum Damage {
        None,
        Truncate(prop::sample::Index),
        Garbage(Vec<u8>),
    }

    /// A lockfile's relative path, its bytes and whether they were damaged.
    fn lockfile() -> impl Strategy<Value = (String, (Vec<u8>, bool))> {
        let damage = prop_oneof![
            4 => Just(Damage::None),
            1 => any::<prop::sample::Index>().prop_map(Damage::Truncate),
            1 => prop::collection::vec(any::<u8>(), 0..200).prop_map(Damage::Garbage),
        ];
        (
            prop::collection::vec(component(), 0..=3),
            0..KINDS.len(),
            prop::bool::weighted(0.3),
            prop::bool::weighted(0.2),
            any::<bool>(),
            damage,
        )
            .prop_map(|(mut path, kind, decoy, long, conflict, damage)| {
                path.push(KINDS[kind].0.to_owned());
                let mut text = String::from("# generated\n\n");
                if kind == BERRY {
                    text.push_str("__metadata:\n  version: 8\n");
                }
                if decoy {
                    text.push_str("a = \"<<<<<<< no marker, __metadata: no berry\"\n");
                }
                if long {
                    // Past the head and the reader's 8 KB buffer.
                    text.push_str(&"filler = 1\n".repeat(900));
                }
                if conflict {
                    text.push_str("<<<<<<< ours\nb = 1\n=======\nb = 2\n>>>>>>> theirs\n");
                }
                text.push_str("c = 1\n");
                let mut bytes = text.into_bytes();
                let damaged = !matches!(damage, Damage::None);
                match damage {
                    Damage::None => {}
                    Damage::Truncate(at) => bytes.truncate(at.index(bytes.len())),
                    Damage::Garbage(garbage) => bytes = garbage,
                }
                (path.join("/"), (bytes, damaged))
            })
    }

    #[test]
    fn any_string_is_quoted_and_never_panics() {
        let head = prop::collection::vec(any::<u8>(), 0..64);
        let counts = Counts::default();
        TestRunner::new(config())
            .run(&(any_text(), head), |(s, head)| {
                prop_assert_eq!(recipe(&s, &head), None);
                prop_assert!(!is_lockfile(&s));
                let recipe = recipe("Cargo.lock", &head).unwrap();
                for conflicted in [false, true] {
                    let fix = Fix {
                        path: format!("{s}/Cargo.lock"),
                        recipe,
                        conflicted,
                    };
                    prop_assert!(!fix.command_line().contains('\n'));
                    prop_assert!(!fix.text_line().contains('\n'));
                }
                let quoted = shell_quote(&s);
                prop_assert_eq!(quoted.contains('\n'), s.ends_with('\n'));
                counts.add("bare", quoted == s);
                counts.add("single-quoted", quoted.starts_with('\''));
                counts.add("printf", quoted.starts_with("\"$("));
                Ok(())
            })
            .unwrap();
        counts.check(&[("bare", 7), ("single-quoted", 100), ("printf", 20)]);
    }

    /// Run `script` with an empty environment and nothing on `PATH`; it must
    /// succeed without a word on stderr. The NUL-terminated fields it prints.
    fn sh(dir: &Path, script: &str) -> Vec<String> {
        let out = Command::new("/bin/sh")
            .args(["-c", script])
            .current_dir(dir)
            .env_clear()
            .env("PATH", "/nonexistent")
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(
            out.status.success() && out.stderr.is_empty(),
            "{script:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let text = String::from_utf8(out.stdout).unwrap();
        let mut fields: Vec<String> = text.split('\0').map(str::to_owned).collect();
        assert_eq!(fields.pop().as_deref(), Some(""), "{script:?}");
        fields
    }

    #[test]
    fn sh_gives_the_path_back() {
        // No process can be given a NUL in a path.
        let text = any_text().prop_map(|s| s.replace('\0', ""));
        let dir = TempDir::new("lock-quote");
        let counts = Counts::default();
        TestRunner::new(config())
            .run(&prop::collection::vec(text, 1..6), |texts| {
                let quoted: Vec<String> = texts.iter().map(|s| shell_quote(s)).collect();
                let back = sh(&dir, &format!("printf '%s\\0' {}", quoted.join(" ")));
                prop_assert_eq!(&back, &texts);
                for s in &texts {
                    counts.add("control", has_control(s) && !s.ends_with('\n'));
                    counts.add("final newline", s.ends_with('\n'));
                }
                Ok(())
            })
            .unwrap();
        counts.check(&[("control", 66), ("final newline", 32)]);
    }

    const CHILD: &str = "YONK_LOCK_FIX_PROPERTY";

    /// Run `body` in a child process without `GIT*` variables or outside git
    /// config, as `find_fixes` hands its environment to git. `name` is the
    /// calling test's; its output is passed on.
    fn isolated(name: &str, body: impl FnOnce()) {
        if std::env::var_os(CHILD).is_some() {
            return body();
        }
        let dir = TempDir::new("lock-property-env");
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("GIT") {
                cmd.env_remove(&key);
            }
        }
        let out = cmd
            .args(["--exact", &format!("lock_cmd::fix_property::{name}")])
            .arg("--nocapture")
            .stdin(Stdio::null())
            // No such files: no config, no global ignore file.
            .env("GIT_CONFIG_GLOBAL", dir.join("config"))
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("XDG_CONFIG_HOME", dir.path())
            .env(CHILD, "1")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && stdout.contains("1 passed"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        );
        print!("{stdout}");
    }

    /// Shell functions in place of git and every package manager: each prints
    /// its word count, its directory and its words.
    fn stand_ins() -> String {
        let mut out = String::from("rec() { printf '%s\\0' \"$#\" \"$PWD\" \"$@\"; }\n");
        for tool in [
            "git", "npm", "pnpm", "yarn", "cargo", "uv", "poetry", "go", "bundle", "composer",
        ] {
            out.push_str(&format!("{tool}() {{ rec {tool} \"$@\"; }}\n"));
        }
        out
    }

    /// What a stand-in prints for `words` run in `dir`.
    fn record(dir: &Path, words: &[&str]) -> Vec<String> {
        let count = words.len().to_string();
        [count.as_str(), dir.to_str().unwrap()]
            .iter()
            .chain(words)
            .map(|s| (*s).to_owned())
            .collect()
    }

    fn any_line_starts(bytes: &[u8], prefix: &[u8]) -> bool {
        bytes.split(|&b| b == b'\n').any(|l| l.starts_with(prefix))
    }

    #[test]
    fn each_lockfile_gets_one_safe_line() {
        isolated("each_lockfile_gets_one_safe_line", || {
            let repo = TempDir::new("lock-property");
            let init = Command::new("git")
                .args(["init", "-q"])
                .current_dir(&repo)
                .status();
            assert!(init.unwrap().success(), "git init");
            // Canonical, to compare with the shell's `$PWD`.
            let sub = repo.canonicalize().unwrap().join("case");
            let stand_ins = stand_ins();
            let counts = Counts::default();
            let files = prop::collection::vec(lockfile(), 1..=4)
                .prop_map(|v| v.into_iter().collect::<BTreeMap<_, _>>());
            TestRunner::new(config())
                .run(&files, |files| {
                    if sub.exists() {
                        // Left by a failing case while shrinking.
                        std::fs::remove_dir_all(&sub).unwrap();
                    }
                    for (path, (bytes, _)) in &files {
                        let full = sub.join(path);
                        let dir = full.parent().unwrap();
                        std::fs::create_dir_all(dir).unwrap();
                        std::fs::write(&full, bytes).unwrap();
                        for decoy in ["package.json", "yarn.lock.bak"] {
                            std::fs::write(dir.join(decoy), "<<<<<<< \n").unwrap();
                        }
                    }
                    let fixes = find_fixes(&sub, &[]);
                    prop_assert!(fixes.iter().map(|f| &f.path).eq(files.keys()));
                    for (fix, (path, (bytes, damaged))) in fixes.iter().zip(&files) {
                        check_fix(&sub, &stand_ins, fix, bytes, &counts);
                        counts.add("damaged", *damaged);
                        let dir = path.rsplit_once('/').map_or("", |(dir, _)| dir);
                        for (key, hit) in [
                            ("leading -", dir.starts_with('-')),
                            ("newline", dir.contains('\n')),
                            ("final newline", dir.ends_with('\n')),
                            ("quote", dir.contains(['\'', '"'])),
                            ("backslash", dir.contains('\\')),
                            ("$ or `", dir.contains(['$', '`'])),
                            ("non-ASCII", !dir.is_ascii()),
                            ("no directory", dir.is_empty()),
                        ] {
                            counts.add(key, hit);
                        }
                    }
                    std::fs::remove_dir_all(&sub).unwrap();
                    Ok(())
                })
                .unwrap();
            counts.check(MINIMUMS);
        });
    }

    /// Check one lockfile's line, and that a shell does what it says.
    fn check_fix(sub: &Path, stand_ins: &str, fix: &Fix, bytes: &[u8], counts: &Counts) {
        let full = sub.join(&fix.path);
        let dir = full.parent().unwrap();
        let name = full.file_name().unwrap().to_str().unwrap();
        let conflicted = any_line_starts(bytes, b"<<<<<<<");
        let head = &bytes[..bytes.len().min(4096)];
        let kind = match KINDS.iter().position(|(n, _)| *n == name).unwrap() {
            YARN if any_line_starts(head, b"__metadata:") => BERRY,
            kind => kind,
        };
        let command = KINDS[kind].1;

        let (line, run) = (fix.text_line(), fix.command_line());
        assert!(!line.contains('\n'), "{line:?}");
        assert!(line.ends_with(command), "{line:?}");
        assert_eq!(fix.conflicted, conflicted, "{line:?}");
        let checkout = format!("git checkout --ours -- {name} && ");
        assert_eq!(line.contains(&checkout), conflicted, "{line:?}");

        let shown = line.strip_suffix(&format!("  {run}")).unwrap();
        let mut script = stand_ins.to_owned();
        let mut want = Vec::new();
        if shown != fix.path {
            assert!(has_control(&fix.path), "quoted for nothing: {line:?}");
            script.push_str(&format!("printf '%s\\0' {shown}\n"));
            want.push(fix.path.clone());
        }
        script.push_str(&run);
        if conflicted {
            want.extend(record(dir, &["git", "checkout", "--ours", "--", name]));
        }
        want.extend(record(dir, &command.split(' ').collect::<Vec<_>>()));
        assert_eq!(sh(sub, &script), want, "{line:?}");

        for (i, (name, command)) in KINDS.iter().enumerate() {
            counts.add(&format!("{name}: {command}"), i == kind);
        }
        counts.add("conflicted", conflicted);
        counts.add("clean", !conflicted);
    }

    /// About half of what the fixed seed gives.
    const MINIMUMS: &[(&str, u32)] = &[
        ("$ or `", 118),
        ("Cargo.lock: cargo update --workspace", 30),
        ("Gemfile.lock: bundle lock", 26),
        ("backslash", 53),
        ("clean", 185),
        ("composer.lock: composer update --lock", 26),
        ("conflicted", 125),
        ("damaged", 95),
        ("final newline", 37),
        ("go.sum: go mod tidy", 28),
        ("leading -", 70),
        ("newline", 96),
        ("no directory", 77),
        ("non-ASCII", 91),
        ("npm-shrinkwrap.json: npm install --package-lock-only", 28),
        ("package-lock.json: npm install --package-lock-only", 27),
        ("pnpm-lock.yaml: pnpm install --lockfile-only", 27),
        ("poetry.lock: poetry lock", 20),
        ("quote", 100),
        ("uv.lock: uv lock", 25),
        ("yarn.lock: yarn install", 45),
        ("yarn.lock: yarn install --mode=update-lockfile", 26),
    ];

    /// The shapes the properties above found broken, shrunk.
    #[test]
    fn hostile_directories_regressions() {
        let fix = |dir: &str| Fix {
            path: format!("{dir}/go.sum"),
            recipe: recipe("go.sum", b"").unwrap(),
            conflicted: false,
        };
        for (dir, cd) in [
            ("-", "./-"),
            ("-x", "./-x"),
            ("+1", "./+1"),
            ("=ls", "./=ls"),
            ("a\\b", "'a\\b'"),
            ("a\nb", "\"$(printf %b 'a\\0012b')\""),
            ("a\n", "\"$(printf %b 'a\\0012/')\""),
            ("\t'\\!", "\"$(printf %b '\\0011'\\''\\\\\\0041')\""),
        ] {
            let want = format!("cd {cd} && go mod tidy");
            assert_eq!(fix(dir).command_line(), want, "{dir:?}");
        }
        assert_eq!(
            fix("x\nrm -rf y").text_line(),
            "\"$(printf %b 'x\\0012rm -rf y/go.sum')\"  \
             cd \"$(printf %b 'x\\0012rm -rf y')\" && go mod tidy"
        );
    }
}
