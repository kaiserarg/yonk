//! Every command in `README.md` and `docs/QUICKSTART.md` is exercised here
//! (bead yonk-ifd.8), so the launch docs can't drift from the CLI.
//!
//! - `quickstart_transcript_matches_a_real_run`: the `console` transcript in
//!   the quickstart (`$ ` commands, `> ` heredoc continuation lines) runs in
//!   one shell in a temporary directory with the built `yonk` on `PATH`. Every
//!   output line the transcript shows must appear, in order, in the real
//!   output (output it leaves out, like `yonk init`'s receipt, is allowed).
//! - `fenced_yonk_commands_run`: every `yonk ...` line of a `bash` block runs
//!   as written (plus `--dry-run`, so nothing is changed) in a small fixture
//!   repository. It may fail at runtime (a ref that doesn't exist there), but
//!   it must parse: no usage error, no panic, no hang.
//! - `inline_yonk_commands_exist`: every inline `` `yonk ...` `` in the prose
//!   names a real subcommand, and each `--flag` it shows is one that
//!   subcommand takes (checked against `yonk capabilities --json`).
//! - `fenced_other_commands_are_covered`: every non-`yonk` command in a `bash`
//!   block is one this test knows how CI covers (the install script by
//!   `install_channels.rs`, the source build by the crate name, Nix by
//!   `flake.nix`); an unknown one fails, so a new command needs coverage.
//!
//! No network access.
#![cfg(unix)]

#[path = "../src/test_support.rs"]
mod test_support;

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

const DOCS: [&str; 2] = ["README.md", "docs/QUICKSTART.md"];

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(repo_root().join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"))
}

fn yonk_bin() -> &'static str {
    env!("CARGO_BIN_EXE_yonk")
}

fn tmpdir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("yonk-readme-cmds-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A command with a clean, reproducible environment: no outer git repo, a
/// private HOME, a fixed identity, human output and `yonk` on `PATH`.
fn command(program: &str, cwd: &Path, home: &Path) -> Command {
    let bin_dir = Path::new(yonk_bin()).parent().unwrap();
    let path = format!(
        "{}:{}",
        bin_dir.display(),
        std::env::var("PATH").unwrap_or_default()
    );
    let mut cmd = Command::new(program);
    cmd.current_dir(cwd)
        .env("PATH", path)
        .env("HOME", home)
        .env("YONK_AGENT", "0")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "you")
        .env("GIT_AUTHOR_EMAIL", "you@example.com")
        .env("GIT_COMMITTER_NAME", "you")
        .env("GIT_COMMITTER_EMAIL", "you@example.com")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_COMMON_DIR")
        .env_remove("GIT_INDEX_FILE")
        .stdin(Stdio::null());
    cmd
}

/// Runs to completion or fails the test after `limit`.
fn output_within(mut cmd: Command, limit: Duration, what: &str) -> std::process::Output {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let out_path = std::env::temp_dir().join(format!(
        "yonk-readme-cmds-out-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    let err_path = out_path.with_extension("err");
    cmd.stdout(std::fs::File::create(&out_path).unwrap())
        .stderr(std::fs::File::create(&err_path).unwrap());
    let mut child = cmd
        .spawn()
        .unwrap_or_else(|e| panic!("spawn `{what}`: {e}"));
    let start = Instant::now();
    let status = loop {
        if let Some(st) = child.try_wait().unwrap() {
            break st;
        }
        if start.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            panic!("`{what}` did not finish within {limit:?}");
        }
        std::thread::sleep(Duration::from_millis(20));
    };
    let out = std::process::Output {
        status,
        stdout: std::fs::read(&out_path).unwrap_or_default(),
        stderr: std::fs::read(&err_path).unwrap_or_default(),
    };
    let _ = std::fs::remove_file(&out_path);
    let _ = std::fs::remove_file(&err_path);
    out
}

// ---------------------------------------------------------------------------
// Markdown parsing
// ---------------------------------------------------------------------------

/// Fenced code blocks as `(language, body)`.
fn fenced_blocks(md: &str) -> Vec<(String, String)> {
    let mut blocks = Vec::new();
    let mut current: Option<(String, String)> = None;
    for line in md.lines() {
        let trimmed = line.trim_start();
        match current.take() {
            None => {
                if let Some(lang) = trimmed.strip_prefix("```") {
                    current = Some((lang.trim().to_string(), String::new()));
                }
            }
            Some((lang, mut body)) => {
                if trimmed.starts_with("```") {
                    blocks.push((lang, body));
                } else {
                    body.push_str(line);
                    body.push('\n');
                    current = Some((lang, body));
                }
            }
        }
    }
    blocks
}

/// The Markdown with fenced blocks removed (prose and inline code only).
fn prose(md: &str) -> String {
    let mut out = String::new();
    let mut in_fence = false;
    for line in md.lines() {
        if line.trim_start().starts_with("```") {
            in_fence = !in_fence;
            continue;
        }
        if !in_fence {
            out.push_str(line);
            out.push('\n');
        }
    }
    out
}

/// Inline code spans that start with `yonk `, whitespace collapsed (a span
/// may wrap onto the next line).
fn inline_yonk_commands(md: &str) -> Vec<String> {
    let text = prose(md);
    text.split('`')
        .skip(1)
        .step_by(2)
        .map(|span| span.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|span| span.starts_with("yonk "))
        .collect()
}

/// Shell-like word splitting with single and double quotes; stops at an
/// unquoted `#` that starts a word (a comment).
fn shell_words(line: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut in_word = false;
    let mut quote: Option<char> = None;
    for c in line.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => word.push(c),
            None => match c {
                '\'' | '"' => {
                    quote = Some(c);
                    in_word = true;
                }
                '#' if !in_word => break,
                c if c.is_whitespace() => {
                    if in_word {
                        words.push(std::mem::take(&mut word));
                        in_word = false;
                    }
                }
                c => {
                    word.push(c);
                    in_word = true;
                }
            },
        }
    }
    if in_word {
        words.push(word);
    }
    words
}

/// Every command line of every `bash` block in the docs, as `(doc, line)`.
fn fenced_bash_lines() -> Vec<(&'static str, String)> {
    let mut lines = Vec::new();
    for doc in DOCS {
        for (lang, body) in fenced_blocks(&read(doc)) {
            if lang != "bash" {
                continue;
            }
            for line in body.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                lines.push((doc, line.to_string()));
            }
        }
    }
    lines
}

#[test]
fn parsers_handle_quotes_comments_and_wrapped_spans() {
    assert_eq!(
        shell_words("yonk refactor signature a::foo --add 0 'ctx: Ctx' ctx  # c"),
        [
            "yonk",
            "refactor",
            "signature",
            "a::foo",
            "--add",
            "0",
            "ctx: Ctx",
            "ctx"
        ]
    );
    assert_eq!(shell_words("echo a#b"), ["echo", "a#b"]);
    assert_eq!(
        inline_yonk_commands("Use `yonk blame\npath::fn` and `jj x`.\n```bash\n`yonk no`\n```\n"),
        ["yonk blame path::fn"]
    );
    let blocks = fenced_blocks("a\n```console\n$ x\n```\n```bash\ny\n```\n");
    assert_eq!(
        blocks,
        [
            ("console".to_string(), "$ x\n".to_string()),
            ("bash".to_string(), "y\n".to_string())
        ]
    );
}

// ---------------------------------------------------------------------------
// The quickstart transcript
// ---------------------------------------------------------------------------

/// A `console` transcript split into a shell script and the output it shows.
struct Transcript {
    script: String,
    expected: Vec<String>,
}

fn parse_transcript(body: &str) -> Transcript {
    let mut script = String::new();
    let mut expected = Vec::new();
    let mut in_command = false;
    for line in body.lines() {
        if let Some(cmd) = line.strip_prefix("$ ") {
            script.push_str(cmd);
            script.push('\n');
            in_command = true;
        } else if in_command && (line == ">" || line.starts_with("> ")) {
            script.push_str(line.strip_prefix("> ").unwrap_or(""));
            script.push('\n');
        } else {
            in_command = false;
            if !line.trim().is_empty() {
                expected.push(line.trim_end().to_string());
            }
        }
    }
    Transcript { script, expected }
}

#[test]
fn transcript_parser_joins_heredocs() {
    let t = parse_transcript("$ cat > f <<'EOF'\n> a\n>\n> EOF\n$ cat f\na\n");
    assert_eq!(t.script, "cat > f <<'EOF'\na\n\nEOF\ncat f\n");
    assert_eq!(t.expected, ["a"]);
}

/// Index of the first `expected` line that isn't found, in order, in `actual`.
fn first_missing(expected: &[String], actual: &[&str]) -> Option<usize> {
    let mut at = 0;
    for (i, want) in expected.iter().enumerate() {
        match actual[at..].iter().position(|got| got.trim_end() == want) {
            Some(p) => at += p + 1,
            None => return Some(i),
        }
    }
    None
}

#[test]
fn quickstart_transcript_matches_a_real_run() {
    let doc = read("docs/QUICKSTART.md");
    let consoles: Vec<String> = fenced_blocks(&doc)
        .into_iter()
        .filter(|(lang, _)| lang == "console")
        .map(|(_, body)| body)
        .collect();
    assert_eq!(
        consoles.len(),
        1,
        "the quickstart has one console transcript"
    );
    let t = parse_transcript(&consoles[0]);
    assert!(t.script.contains("yonk init"), "{}", t.script);
    assert!(
        t.expected
            .iter()
            .any(|l| l.starts_with("conflicts avoided:")),
        "the transcript shows the conflict Yonk avoided: {:?}",
        t.expected
    );

    let dir = tmpdir("quickstart");
    let home = dir.join("home");
    let work = dir.join("work");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&work).unwrap();
    let script = format!("set -e\nexec 2>&1\n{}", t.script);
    let mut cmd = command("bash", &work, &home);
    cmd.arg("-c").arg(&script);
    let out = output_within(cmd, Duration::from_secs(120), "quickstart transcript");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "the quickstart transcript failed:\n{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let actual: Vec<&str> = stdout.lines().collect();
    if let Some(i) = first_missing(&t.expected, &actual) {
        panic!(
            "quickstart shows `{}`, which the real run did not print (in order):\n{stdout}",
            t.expected[i]
        );
    }
    // The merge really is clean and keeps both agents' functions.
    let cart = std::fs::read_to_string(work.join("shop/cart.ts")).unwrap();
    assert!(!cart.contains("<<<<<<<"), "{cart}");
    for f in ["total", "addItem", "discount"] {
        assert!(cart.contains(&format!("export function {f}(")), "{cart}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// `yonk` commands
// ---------------------------------------------------------------------------

struct Capabilities {
    /// `(name, long flags)` per (sub)command, e.g. `("edit replace", [..])`.
    commands: Vec<(String, Vec<String>)>,
    global: Vec<String>,
}

fn long_flags(v: &Value) -> Vec<String> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter_map(|f| f.split_whitespace().next())
        .map(str::to_string)
        .collect()
}

fn capabilities() -> Capabilities {
    let out = Command::new(yonk_bin())
        .args(["capabilities", "--json"])
        .output()
        .expect("run yonk capabilities");
    assert!(out.status.success());
    let doc: Value = serde_json::from_slice(&out.stdout).expect("capabilities JSON");
    let commands = doc["commands"]
        .as_array()
        .expect("commands")
        .iter()
        .map(|c| {
            (
                c["name"].as_str().unwrap().to_string(),
                long_flags(&c["flags"]),
            )
        })
        .collect();
    Capabilities {
        commands,
        global: long_flags(&doc["global_flags"]),
    }
}

/// Checks the subcommand and `--flags` of `words` (after `yonk`); an error
/// message on failure.
fn check_against(caps: &Capabilities, words: &[String]) -> Result<(), String> {
    let first = words.first().ok_or("no subcommand")?;
    let two = words.get(1).map(|w| format!("{first} {w}"));
    let found = two
        .as_ref()
        .and_then(|n| caps.commands.iter().find(|(name, _)| name == n))
        .or_else(|| caps.commands.iter().find(|(name, _)| name == first));
    let flags: Vec<&String> = match found {
        Some((_, flags)) => flags.iter().chain(caps.global.iter()).collect(),
        // `yonk edit`, `yonk queue`: the command group is named alone.
        None if caps
            .commands
            .iter()
            .any(|(name, _)| name.starts_with(&format!("{first} "))) =>
        {
            return if words.len() == 1 {
                Ok(())
            } else {
                Err(format!("unknown subcommand `{}`", words.join(" ")))
            };
        }
        None => return Err(format!("unknown subcommand `{first}`")),
    };
    for w in words.iter().filter(|w| w.starts_with("--")) {
        let flag = w.split('=').next().unwrap();
        if flag != "--help" && !flags.iter().any(|f| *f == flag) {
            return Err(format!("`yonk {first}` has no flag `{flag}`"));
        }
    }
    Ok(())
}

#[test]
fn inline_yonk_commands_exist() {
    let caps = capabilities();
    let mut checked = 0;
    let mut errors = Vec::new();
    for doc in DOCS {
        for span in inline_yonk_commands(&read(doc)) {
            let words: Vec<String> = span.split(' ').skip(1).map(str::to_string).collect();
            if let Err(e) = check_against(&caps, &words) {
                errors.push(format!("{doc}: `{span}`: {e}"));
            }
            checked += 1;
        }
    }
    assert!(checked >= 20, "only {checked} inline commands found");
    assert!(errors.is_empty(), "{}", errors.join("\n"));
    // The checker itself rejects what it should.
    assert!(check_against(&caps, &["nosuch".into()]).is_err());
    assert!(check_against(&caps, &["stats".into(), "--nope".into()]).is_err());
    assert!(check_against(&caps, &["edit".into(), "nope".into()]).is_err());
}

/// A repository with the files the README's examples name.
fn fixture_repo(dir: &Path, home: &Path) {
    let files = [
        (
            "src/cart.ts",
            "export class Cart {\n  items: number[] = [];\n  total(): number {\n    return this.items.reduce((a, b) => a + b, 0);\n  }\n}\n\nexport function discount(cart: Cart, pct: number): number {\n  return cart.total() * (1 - pct / 100);\n}\n",
        ),
        (
            "src/lib.ts",
            "export function foo(a: number): number {\n  return a + 1;\n}\n\nexport function useFoo(): number {\n  return foo(1);\n}\n",
        ),
        (
            "src/api.ts",
            "export function handleLogin(user: string): boolean {\n  return user.length > 0;\n}\n",
        ),
        (
            "src/util.ts",
            "export function slugify(s: string): string {\n  return s.toLowerCase().replace(/ /g, \"-\");\n}\n",
        ),
    ];
    for (rel, text) in files {
        let path = dir.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    for args in [
        &["init", "-q", "-b", "main"][..],
        &["add", "-A"],
        &["commit", "-qm", "fixture"],
    ] {
        let st = command("git", dir, home).args(args).status().unwrap();
        assert!(st.success(), "git {args:?}");
    }
}

/// clap's usage errors (exit 2) all print a usage line or one of these.
fn is_usage_error(stderr: &str) -> bool {
    stderr.contains("Usage: yonk")
        || stderr.contains("unexpected argument")
        || stderr.contains("unrecognized subcommand")
        || stderr.contains("invalid value")
}

#[test]
fn fenced_yonk_commands_run() {
    let caps = capabilities();
    let dir = tmpdir("fenced");
    let home = dir.join("home");
    let repo = dir.join("repo");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::create_dir_all(&repo).unwrap();
    fixture_repo(&repo, &home);

    let mut seen = std::collections::BTreeSet::new();
    let mut errors = Vec::new();
    for (doc, line) in fenced_bash_lines() {
        let words = shell_words(&line);
        if words.first().map(String::as_str) != Some("yonk") || !seen.insert(words.clone()) {
            continue;
        }
        if let Err(e) = check_against(&caps, &words[1..]) {
            errors.push(format!("{doc}: `{line}`: {e}"));
            continue;
        }
        let mut cmd = command(yonk_bin(), &repo, &home);
        cmd.arg("--dry-run").args(&words[1..]);
        let out = output_within(cmd, Duration::from_secs(120), &line);
        let stderr = String::from_utf8_lossy(&out.stderr);
        if is_usage_error(&stderr) {
            errors.push(format!("{doc}: `{line}` is not a valid command:\n{stderr}"));
        }
        if stderr.contains("panicked") {
            errors.push(format!("{doc}: `{line}` panicked:\n{stderr}"));
        }
    }
    assert!(seen.len() >= 20, "only {} fenced yonk commands", seen.len());
    assert!(errors.is_empty(), "{}", errors.join("\n\n"));
    // The detector catches a real usage error.
    let out = command(yonk_bin(), &repo, &home)
        .args(["show", "--bogus"])
        .output()
        .unwrap();
    assert!(is_usage_error(&String::from_utf8_lossy(&out.stderr)));
    let _ = std::fs::remove_dir_all(&dir);
}

// ---------------------------------------------------------------------------
// Other commands
// ---------------------------------------------------------------------------

const INSTALL_SH: &str =
    "curl -fsSL https://raw.githubusercontent.com/kaiserarg/yonk/main/install.sh | sh";

#[test]
fn fenced_other_commands_are_covered() {
    let readme = read("README.md");
    let mut errors = Vec::new();
    for (doc, line) in fenced_bash_lines() {
        let words = shell_words(&line);
        match words.first().map(String::as_str) {
            Some("yonk") => {}
            // The install script: the same line as the README's install
            // table, which `install_channels.rs` checks and smoke-tests.
            Some("curl") => {
                if line != INSTALL_SH
                    || !readme.contains(&INSTALL_SH.replace('|', "\\|"))
                    || !repo_root().join("install.sh").is_file()
                {
                    errors.push(format!("{doc}: `{line}` is not the tested install line"));
                }
            }
            // A source build of this workspace's `yonk` package, which CI
            // builds on every run.
            Some("cargo") => {
                let ok = words[1..]
                    == [
                        "install",
                        "--git",
                        "https://github.com/kaiserarg/yonk",
                        "yonk",
                    ]
                    && read("crates/yonk/Cargo.toml").contains("name = \"yonk\"");
                if !ok {
                    errors.push(format!("{doc}: `{line}` is not the source build"));
                }
            }
            // The flake at the repository root.
            Some("nix") => {
                if words[1..] != ["run", "github:kaiserarg/yonk"]
                    || !read("flake.nix").contains("yonk")
                {
                    errors.push(format!("{doc}: `{line}` is not the flake"));
                }
            }
            _ => errors.push(format!(
                "{doc}: `{line}`: no test covers this command; add one to readme_commands.rs"
            )),
        }
    }
    assert!(errors.is_empty(), "{}", errors.join("\n"));
}
