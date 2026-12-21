//! Read-only PostToolUse conflict summary. Fail silently on missing or invalid input.
use serde_json::{json, Value};
use std::ffi::OsString;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use yonk_core::packet;

pub fn requested(argv: &[OsString]) -> bool {
    matches!(argv, [_, cmd, flag] if cmd=="conflicts" && flag=="--from-hook")
}

pub fn run() -> ExitCode {
    if let Ok(payload) = serde_json::from_reader(std::io::stdin().take(16 * 1024 * 1024)) {
        if let Some(out) = from_hook(&payload) {
            let _ = writeln!(std::io::stdout(), "{out}");
        }
    }
    ExitCode::SUCCESS
}

fn from_hook(input: &Value) -> Option<Value> {
    if input
        .get("hook_event_name")
        .is_some_and(|v| v != "PostToolUse")
        || !matches!(
            input["tool_name"].as_str()?,
            "Bash" | "shell" | "local_shell" | "exec_command"
        )
    {
        return None;
    }
    let tool = &input["tool_input"];
    let command = tool.get("command").or_else(|| tool.get("cmd"))?;
    let cmd = command
        .as_str()
        .or_else(|| command.as_array()?.last()?.as_str())?;
    let cwd = Path::new(input["cwd"].as_str()?);
    let dir = sync_dir(cmd, &cwd.join(tool["workdir"].as_str().unwrap_or("")))?;
    let output = Command::new("git")
        .arg("-C")
        .arg(&dir)
        .args(["rev-parse", "--git-dir", "--show-toplevel"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let mut lines = std::str::from_utf8(&output.stdout).ok()?.lines();
    let git_dir = dir.join(lines.next()?);
    render(&open_conflicts(&git_dir, Path::new(lines.next()?)))
}

// Recognize simple shell commands without evaluating substitutions or quoted separators.
fn sync_dir(cmd: &str, cwd: &Path) -> Option<PathBuf> {
    let mut dir = cwd.to_owned();
    let mut quote = None;
    let mut escaped = false;
    let mut words = Vec::new();
    let mut word = String::new();
    for ch in cmd.chars().chain(['\n']) {
        if escaped {
            word.push(ch);
            escaped = false;
            continue;
        }
        if ch == '\\' && quote != Some('\'') {
            escaped = true;
            continue;
        }
        if quote == Some(ch) {
            quote = None;
            continue;
        }
        if quote.is_some() {
            word.push(ch);
            continue;
        }
        if matches!(ch, '\'' | '"') {
            quote = Some(ch);
            continue;
        }
        let end = matches!(ch, '&' | '|' | ';' | '\n');
        if !end && !ch.is_whitespace() {
            word.push(ch);
            continue;
        }
        if !word.is_empty() {
            words.push(std::mem::take(&mut word));
        }
        if !end {
            continue;
        }
        let mut args = words.drain(..).skip_while(|s| s.contains('='));
        let mut target = dir.clone();
        let sync = match args.next().as_deref() {
            Some("cd") => {
                if let Some(path) = args.next() {
                    dir.push(path)
                }
                continue;
            }
            Some("git") => loop {
                match args.next().as_deref() {
                    Some("-C") => target.push(args.next()?),
                    Some("-c" | "--git-dir" | "--work-tree" | "--namespace" | "--config-env") => {
                        args.next()?;
                    }
                    Some(opt) if opt.starts_with('-') => continue,
                    next => {
                        break matches!(next, Some("merge" | "pull" | "rebase" | "cherry-pick"))
                    }
                }
            },
            Some("yonk") => args.next().as_deref() == Some("sync"),
            Some("jj") => match args.next().as_deref() {
                Some("git") => matches!(args.next().as_deref(), Some("fetch" | "pull")),
                Some("rebase" | "new" | "squash" | "restore" | "resolve") => true,
                _ => false,
            },
            _ => false,
        };
        if sync {
            return Some(target);
        }
    }
    None
}

type Conflict = (String, Vec<String>);
fn open_conflicts(git_dir: &Path, top: &Path) -> Vec<Conflict> {
    let mut files: Vec<_> = packet::packet_files(git_dir)
        .into_iter()
        .filter_map(|file| {
            let p: Value = serde_json::from_slice(&fs::read(file).ok()?).ok()?;
            let path = p["path"].as_str()?;
            packet::packet_file(git_dir, path)?;
            let work = top.join(path);
            if !work.symlink_metadata().ok()?.is_file() {
                return None;
            }
            let size = p["marker_size"]
                .as_u64()
                .and_then(|v| usize::try_from(v).ok())
                .filter(|v| *v > 0)
                .unwrap_or(7);
            if packet::is_resolved(&fs::read_to_string(work).ok()?, size) {
                return None;
            }
            let (items, key) = if p["conflicts"].is_array() {
                (&p["conflicts"], "entity")
            } else {
                (&p["entities"], "name")
            };
            let names = items
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|v| v[key].as_str())
                .take(3)
                .map(String::from)
                .collect();
            Some((path.to_owned(), names))
        })
        .collect();
    files.sort();
    files
}

const MAX_OUT: usize = 580;
fn render(files: &[Conflict]) -> Option<Value> {
    let n = files.len();
    if n == 0 {
        return None;
    }
    let mut items = Vec::new();
    let mut best = None;
    for shown in 0..=n {
        let mut list = items.join("; ");
        if shown < n {
            if shown > 0 {
                list.push_str("; … ")
            }
            list.push_str(&format!("+{} more", n - shown));
        }
        let plural = if n == 1 { "" } else { "s" };
        let ctx=format!("Yonk: {n} file{plural} left in conflict: {list}. Next: `yonk conflicts <path>` shows each conflicted function (ours/base/theirs); fix it with `yonk resolve`, then continue the merge.");
        let out =
            json!({"hookSpecificOutput":{"hookEventName":"PostToolUse","additionalContext":ctx}});
        if out.to_string().len() > MAX_OUT {
            break;
        }
        best = Some(out);
        if let Some((path, names)) = files.get(shown) {
            items.push(if names.is_empty() {
                path.clone()
            } else {
                format!("{path} ({})", names.join(", "))
            });
        }
    }
    best
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{manifest_dir, TempDir};

    fn repo() -> TempDir {
        let tmp = TempDir::new("conflict-hook");
        assert!(Command::new("git")
            .args(["init", "-q"])
            .arg(tmp.path())
            .status()
            .unwrap()
            .success());
        tmp
    }
    fn fixture(root: &Path, name: &str) -> Option<Value> {
        let path = manifest_dir()
            .join("../../integrations/hooks/fixtures/conflicts")
            .join(format!("{name}.json"));
        let mut payload: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(payload["cwd"], "$CWD");
        payload["cwd"] = json!(root);
        from_hook(&payload)
    }
    fn write_packet(root: &Path, p: Value) -> PathBuf {
        let path = p["path"].as_str().unwrap();
        let file = packet::packet_file(&root.join(".git"), path).unwrap();
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        fs::write(&file, p.to_string()).unwrap();
        fs::write(
            root.join(path),
            "<<<<<<< ours\na\n=======\nb\n>>>>>>> theirs\n",
        )
        .unwrap();
        file
    }
    #[test]
    fn only_reports_open_conflicts_after_sync() {
        let tmp = repo();
        let root = tmp.path();
        let merge = "claude-post-bash-merge";
        assert!(fixture(root, merge).is_none());
        let file = write_packet(
            root,
            json!({"path":"a.py","marker_size":0,"conflicts":[{"entity":null},{"entity":"charge"}]}),
        );
        assert!(fixture(root, "claude-post-bash-ls").is_none());
        for name in [merge, "codex-post-bash-rebase"] {
            let out = fixture(root, name).unwrap();
            let ctx = out["hookSpecificOutput"]["additionalContext"]
                .as_str()
                .unwrap();
            assert_eq!(ctx.matches("a.py").count(), 1);
            assert_eq!(ctx.matches("yonk conflicts").count(), 1);
            assert!(ctx.contains("(charge)"));
        }
        fs::write(root.join("a.py"), "fixed").unwrap();
        assert!(fixture(root, merge).is_none());
        assert!(file.exists());
    }
    #[test]
    fn pull_in_subdirectory_reads_v1() {
        let tmp = repo();
        let root = tmp.path();
        write_packet(root, json!({"path":"b.ts","entities":[{"name":"refund"}]}));
        let parent = TempDir::new("pull");
        fs::rename(root, parent.path().join("x")).unwrap();
        assert!(fixture(parent.path(), "claude-post-bash-pull")
            .unwrap()
            .to_string()
            .contains("b.ts (refund)"));
    }
    #[test]
    fn matches_commands() {
        let cwd = Path::new("/repo");
        for cmd in [
            "git merge",
            "X=1 git -c k=v --no-pager pull",
            "git --git-dir=.git rebase",
            "git cherry-pick",
            "ls || yonk sync",
            "jj rebase",
            "jj new",
            "jj squash",
            "jj restore",
            "jj resolve",
            "jj git fetch",
            "jj git pull",
        ] {
            assert_eq!(sync_dir(cmd, cwd).as_deref(), Some(cwd), "{cmd}");
        }
        assert_eq!(
            sync_dir("ls; git -C 'a b' merge feat", cwd),
            Some(cwd.join("a b"))
        );
        for cmd in [
            "git merge-base",
            "git log",
            "echo git merge",
            "jj log",
            "yonk syncx",
            "grep \"git pull\"",
            "echo 'a; git merge'",
        ] {
            assert_eq!(sync_dir(cmd, cwd), None, "{cmd}");
        }
    }
    #[test]
    fn bounded_serialized_summary() {
        let tmp = repo();
        for i in 0..10 {
            write_packet(
                tmp.path(),
                json!({"path":format!("{i}{}.py","é".repeat(45)),"conflicts":[{"entity":"one"},{"entity":"two"},{"entity":"three"},{"entity":"four"},{"entity":"five"}]}),
            );
        }
        let out = fixture(tmp.path(), "claude-post-bash-merge")
            .unwrap()
            .to_string();
        assert!(
            out.len() < 600
                && out.contains('+')
                && out.contains("Next:")
                && out.contains("one, two, three")
                && !out.contains("four")
        );
        let escaped = render(&[("\"é".repeat(150), vec![])]).unwrap().to_string();
        assert!(escaped.len() < 600 && escaped.contains("+1 more"));
    }
}
