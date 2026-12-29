//! The dependency-bots guide (`docs/guides/dependency-bots.md`) and its
//! script (`docs/guides/dependency-bots.sh`) stay true:
//!
//! - `dependency_bots_guide_script` runs the script against the built binary
//!   in a temp directory and checks, by inspecting the repositories it
//!   leaves, that plain git conflicts in all three files and the Yonk merge
//!   is clean with the higher version of every bumped dependency. It then
//!   redoes the second Yonk merge to check that the `took higher` lines the
//!   guide shows are what the driver prints, and that
//!   `merge.yonk.bumps=conflict` turns the double bumps back into conflicts.
//! - `guide_links_resolve`: every relative link in the guide points at a file
//!   that exists, and an `#anchor` into a Markdown file matches a heading.
//! - `guide_commands_exist`: every `yonk <command>` in the guide's code and
//!   in the script is a real subcommand.

#[path = "../src/test_support.rs"]
mod test_support;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const GUIDE: &str = "docs/guides/dependency-bots.md";
const SCRIPT: &str = "docs/guides/dependency-bots.sh";
const FILES: [&str; 3] = [
    "package.json",
    "requirements.txt",
    ".pre-commit-config.yaml",
];

/// (file, the line the Yonk merge must keep: the higher bump, the lower one
/// it must drop).
const HIGHER: [(&str, &str, &str); 6] = [
    ("package.json", "\"express\": \"^4.21.1\"", "^4.19.2"),
    ("package.json", "\"typescript\": \"^5.6.2\"", "^5.4.5"),
    ("requirements.txt", "flask==3.1.0", "flask==3.0.3"),
    ("requirements.txt", "requests==2.32.3", "requests==2.32.0"),
    (".pre-commit-config.yaml", "rev: v0.6.9", "rev: v0.5.0"),
    (".pre-commit-config.yaml", "rev: v5.0.0", "rev: v4.6.0"),
];

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

fn read(rel: &str) -> String {
    let path = repo_root().join(rel);
    std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("reading {}: {e}", path.display()))
}

/// Removes the temp directory even when an assertion fails.
struct TempDir(PathBuf);

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Keep the user's and system git config, and any outer repository, out of
/// the commands the test runs.
fn isolate(cmd: &mut Command, home: &Path) {
    cmd.env("GIT_CONFIG_NOSYSTEM", "1")
        .env("HOME", home)
        .env("GIT_CONFIG_GLOBAL", home.join(".no-global-config"))
        .env("XDG_CONFIG_HOME", home.join(".config"))
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .env_remove("GIT_INDEX_FILE")
        .env_remove("GIT_OBJECT_DIRECTORY")
        .env_remove("GIT_CONFIG_PARAMETERS")
        .env_remove("GIT_CONFIG_COUNT");
}

fn git(dir: &Path, home: &Path, args: &[&str]) -> Output {
    let mut cmd = Command::new("git");
    cmd.current_dir(dir)
        .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"])
        .args(args);
    isolate(&mut cmd, home);
    cmd.output().expect("git runs")
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

#[cfg(unix)]
#[test]
fn dependency_bots_guide_script() {
    let tmp = std::env::temp_dir().join(format!("yonk-guide-db-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).unwrap();
    let tmp = TempDir(tmp);
    let home = tmp.0.join("home");
    let work = tmp.0.join("work");
    std::fs::create_dir_all(&home).unwrap();

    // The script runs `yonk` from PATH, and so does the merge driver that
    // `yonk setup` registers; put the freshly built binary first.
    let bin = PathBuf::from(env!("CARGO_BIN_EXE_yonk"));
    let bin_dir = bin.parent().unwrap();
    let path = std::env::join_paths(std::iter::once(bin_dir.to_path_buf()).chain(
        std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default()),
    ))
    .unwrap();

    let mut cmd = Command::new("bash");
    cmd.arg(repo_root().join(SCRIPT))
        .arg(&work)
        .current_dir(&tmp.0)
        .env("PATH", &path)
        .env_remove("YONK");
    isolate(&mut cmd, &home);
    let out = cmd.output().expect("bash runs");
    let text = stdout(&out);
    assert!(
        out.status.success(),
        "script failed:\n{text}{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert_eq!(
        text.lines().last(),
        Some("RESULT yonk=clean plain-git=conflict"),
        "unexpected verdict:\n{text}"
    );
    assert!(
        text.contains("plain git: 1 of 2 merges conflicted"),
        "{text}"
    );
    assert!(
        text.contains("yonk:      0 of 2 merges conflicted"),
        "{text}"
    );

    // Yonk: main merged both bot branches, has no unmerged paths, and keeps
    // the higher version of every dependency both bots bumped.
    let app = work.join("app");
    let status = git(&app, &home, &["status", "--porcelain"]);
    assert!(status.status.success());
    assert_eq!(stdout(&status), "", "yonk repo is not clean");
    for b in ["renovate/deps", "dependabot/deps"] {
        let anc = git(&app, &home, &["merge-base", "--is-ancestor", b, "main"]);
        assert!(anc.status.success(), "{b} was not merged into main");
    }
    for f in FILES {
        let attr = git(&app, &home, &["check-attr", "merge", "--", f]);
        assert!(
            stdout(&attr).trim_end().ends_with("merge: yonk"),
            "{f} is not routed to yonk: {}",
            stdout(&attr)
        );
        let body = std::fs::read_to_string(app.join(f)).unwrap();
        assert!(
            !body.contains("<<<<<<<"),
            "conflict markers in {f}:\n{body}"
        );
    }
    for (f, keep, drop) in HIGHER {
        let body = std::fs::read_to_string(app.join(f)).unwrap();
        assert!(
            body.contains(keep),
            "{f} lacks the higher `{keep}`:\n{body}"
        );
        assert!(!body.contains(drop), "{f} kept the lower `{drop}`:\n{body}");
    }
    // The two dependencies nobody bumped are untouched.
    let pkg = std::fs::read_to_string(app.join("package.json")).unwrap();
    assert!(pkg.contains("\"zod\": \"^3.23.8\"") && pkg.contains("\"vitest\": \"^2.0.5\""));

    // Plain git: in the clone without the yonk driver, the same merges
    // conflict in all three files. Check it independently of the script.
    let plain = work.join("plain");
    assert!(
        git(&plain, &home, &["config", "--get", "merge.yonk.driver"])
            .stdout
            .is_empty(),
        "the plain clone must not have the yonk driver"
    );
    let first = git(
        &plain,
        &home,
        &["merge", "--no-edit", "origin/renovate/deps"],
    );
    assert!(first.status.success(), "first plain merge should be clean");
    let second = git(
        &plain,
        &home,
        &["merge", "--no-edit", "origin/dependabot/deps"],
    );
    assert!(
        !second.status.success(),
        "plain git merged without conflict"
    );
    let unmerged = git(&plain, &home, &["diff", "--name-only", "--diff-filter=U"]);
    let unmerged: BTreeSet<String> = stdout(&unmerged).lines().map(str::to_string).collect();
    let want: BTreeSet<String> = FILES.iter().map(|f| f.to_string()).collect();
    assert_eq!(unmerged, want);

    // The bump report: redo the second Yonk merge and check that the lines
    // the driver prints are exactly the ones the guide shows.
    let remerge = |policy: Option<&str>| {
        let reset = git(&app, &home, &["reset", "-q", "--hard", "main^1"]);
        assert!(
            reset.status.success(),
            "{}",
            String::from_utf8_lossy(&reset.stderr)
        );
        let mut cmd = Command::new("git");
        cmd.current_dir(&app)
            .args(["-c", "user.name=t", "-c", "user.email=t@example.invalid"]);
        if let Some(p) = policy {
            cmd.args(["-c", &format!("merge.yonk.bumps={p}")]);
        }
        cmd.args(["merge", "--no-edit", "dependabot/deps"]);
        isolate(&mut cmd, &home);
        cmd.env("PATH", &path).output().expect("git runs")
    };
    let out = remerge(None);
    assert!(out.status.success(), "yonk remerge failed");
    let is_report = |l: &&str| l.starts_with("yonk: ") && l.contains(": took higher ");
    let printed = format!("{}{}", stdout(&out), String::from_utf8_lossy(&out.stderr));
    let reported: BTreeSet<String> = printed
        .lines()
        .filter(is_report)
        .map(str::to_string)
        .collect();
    let guide = read(GUIDE);
    let shown: BTreeSet<String> = guide
        .lines()
        .filter(is_report)
        .map(str::to_string)
        .collect();
    assert_eq!(
        shown, reported,
        "the guide's bump report differs from what the driver printed"
    );
    // One line per double bump: express, typescript, flask, requests, and
    // the two pre-commit revs.
    assert_eq!(reported.len(), HIGHER.len(), "{reported:?}");

    // `merge.yonk.bumps conflict`, the opt-out the guide documents, turns
    // the same double bumps back into conflicts and reports none.
    assert!(
        guide.contains("git config merge.yonk.bumps conflict"),
        "the guide no longer documents the opt-out"
    );
    let _ = git(&app, &home, &["merge", "--abort"]);
    let out = remerge(Some("conflict"));
    assert!(!out.status.success(), "merged cleanly under bumps=conflict");
    let all = format!("{}{}", stdout(&out), String::from_utf8_lossy(&out.stderr));
    assert!(!all.contains("took higher"), "reported a bump:\n{all}");
    let unmerged = git(&app, &home, &["diff", "--name-only", "--diff-filter=U"]);
    let unmerged: BTreeSet<String> = stdout(&unmerged).lines().map(str::to_string).collect();
    assert_eq!(
        unmerged, want,
        "bumps=conflict should conflict in every file"
    );
    let _ = git(&app, &home, &["merge", "--abort"]);
}

/// GitHub's heading anchor.
fn slug(heading: &str) -> String {
    heading
        .trim()
        .replace('`', "")
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
        .map(|c| if c == ' ' { '-' } else { c })
        .collect()
}

/// Lines of a Markdown file outside fenced code blocks.
fn prose(md: &str) -> Vec<&str> {
    let mut fence = false;
    md.lines()
        .filter(|l| {
            if l.trim_start().starts_with("```") {
                fence = !fence;
                return false;
            }
            !fence
        })
        .collect()
}

/// Targets of inline links `[text](target)` in one line, outside code spans.
fn link_targets(line: &str) -> Vec<String> {
    let prose: String = line.split('`').step_by(2).collect();
    let mut out = Vec::new();
    let mut rest = prose.as_str();
    while let Some(i) = rest.find("](") {
        let after = &rest[i + 2..];
        match after.find(')') {
            Some(end) => {
                out.push(after[..end].to_string());
                rest = &after[end..];
            }
            None => break,
        }
    }
    out
}

#[test]
fn guide_links_resolve() {
    let root = repo_root();
    let guide = read(GUIDE);
    let dir = Path::new(GUIDE).parent().unwrap();
    let mut errors = Vec::new();
    let mut checked = 0;
    for line in prose(&guide) {
        for target in link_targets(line) {
            if target.contains("://") || target.starts_with("mailto:") {
                continue;
            }
            let (path, anchor) = target.split_once('#').unwrap_or((&target, ""));
            let file = if path.is_empty() {
                PathBuf::from(GUIDE)
            } else {
                dir.join(path)
            };
            checked += 1;
            let full = root.join(&file);
            if !full.exists() {
                errors.push(format!("`{target}`: {} does not exist", file.display()));
                continue;
            }
            if anchor.is_empty() || !full.extension().is_some_and(|e| e == "md") {
                continue;
            }
            let text = std::fs::read_to_string(&full).unwrap();
            let found = prose(&text).iter().any(|l| {
                let hashes = l.chars().take_while(|&c| c == '#').count();
                (1..=6).contains(&hashes)
                    && l[hashes..].starts_with(' ')
                    && slug(&l[hashes..]) == anchor
            });
            if !found {
                errors.push(format!("`{target}`: no heading #{anchor}"));
            }
        }
    }
    assert!(checked >= 3, "the guide links to its script and sources");
    assert!(errors.is_empty(), "broken links:\n{}", errors.join("\n"));
}

/// Subcommands listed by `yonk --help`, minus clap's `help`.
fn help_commands() -> BTreeSet<String> {
    let out = Command::new(env!("CARGO_BIN_EXE_yonk"))
        .arg("--help")
        .output()
        .expect("run yonk --help");
    assert!(out.status.success());
    stdout(&out)
        .lines()
        .skip_while(|l| l.trim() != "Commands:")
        .skip(1)
        .take_while(|l| !l.trim().is_empty())
        .filter(|l| l.starts_with("  ") && !l.starts_with("   "))
        .filter_map(|l| l.split_whitespace().next())
        .filter(|c| *c != "help")
        .map(str::to_string)
        .collect()
}

/// The word after each `yonk` (or the script's `"$YONK"`) that starts with a
/// lowercase letter, in code: fenced blocks and inline spans of the guide,
/// and non-comment lines of the script.
fn subcommands_used() -> BTreeSet<String> {
    let guide = read(GUIDE);
    let script = read(SCRIPT);
    let mut code: Vec<&str> = Vec::new();
    let mut fence = false;
    for line in guide.lines() {
        if line.trim_start().starts_with("```") {
            fence = !fence;
        } else if fence {
            code.push(line);
        } else {
            code.extend(line.split('`').skip(1).step_by(2));
        }
    }
    code.extend(script.lines().filter(|l| !l.trim_start().starts_with('#')));
    let mut used = BTreeSet::new();
    for line in code {
        let words: Vec<&str> = line
            .split_whitespace()
            .take_while(|w| !w.starts_with('#'))
            .collect();
        for pair in words.windows(2) {
            if (pair[0] == "yonk" || pair[0] == "\"$YONK\"")
                && pair[1].starts_with(|c: char| c.is_ascii_lowercase())
            {
                used.insert(
                    pair[1]
                        .trim_end_matches(|c: char| !c.is_ascii_alphanumeric())
                        .to_string(),
                );
            }
        }
    }
    used
}

#[test]
fn guide_commands_exist() {
    let cli = help_commands();
    let used = subcommands_used();
    assert!(
        used.contains("setup"),
        "the guide no longer shows `yonk setup`"
    );
    let unknown: Vec<&String> = used.iter().filter(|c| !cli.contains(*c)).collect();
    assert!(unknown.is_empty(), "unknown yonk commands: {unknown:?}");
}
