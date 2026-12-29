//! Read-only PostToolUse conflict summary. Fail silently on missing or invalid input.
use serde_json::{json, Value};
use std::collections::HashSet;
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
    if let Some(out) = respond(std::io::stdin()) {
        let _ = writeln!(std::io::stdout(), "{out}");
    }
    ExitCode::SUCCESS
}

fn respond(input: impl Read) -> Option<Value> {
    from_hook(&serde_json::from_reader(input.take(16 * 1024 * 1024)).ok()?)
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
    let mut comment = false;
    let mut words = Vec::new();
    // `Some("")` is an empty quoted argument, `None` no word at all.
    let mut word: Option<String> = None;
    // Two newlines: a trailing backslash takes the first.
    for ch in cmd.chars().chain(['\n', '\n']) {
        if comment && ch != '\n' {
            continue;
        }
        comment = false;
        if escaped {
            escaped = false;
            // A backslash and a newline join two lines.
            if ch != '\n' {
                let word = word.get_or_insert_with(String::new);
                if quote.is_some() && !matches!(ch, '"' | '\\' | '$' | '`') {
                    word.push('\\');
                }
                word.push(ch);
            }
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
            word.get_or_insert_with(String::new).push(ch);
            continue;
        }
        if matches!(ch, '\'' | '"') {
            quote = Some(ch);
            word.get_or_insert_with(String::new);
            continue;
        }
        if ch == '#' && word.is_none() {
            comment = true;
            continue;
        }
        let end = matches!(ch, '&' | '|' | ';' | '\n');
        if !end && !ch.is_whitespace() {
            word.get_or_insert_with(String::new).push(ch);
            continue;
        }
        words.extend(word.take());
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
                    Some("-C") => match args.next() {
                        Some(path) => target.push(path),
                        None => break false,
                    },
                    Some("-c" | "--git-dir" | "--work-tree" | "--namespace" | "--config-env") => {
                        if args.next().is_none() {
                            break false;
                        }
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
    // Two packets can name one file: report it once, if either finds it open.
    let mut seen = HashSet::new();
    let mut files: Vec<_> = packet::packet_files(git_dir)
        .into_iter()
        .filter_map(|file| {
            let p: Value = serde_json::from_slice(&fs::read(file).ok()?).ok()?;
            let path = p["path"].as_str()?;
            let id = packet::packet_file(git_dir, path)?;
            let work = top.join(path);
            if !work.symlink_metadata().ok()?.is_file() {
                return None;
            }
            let size = p["marker_size"]
                .as_u64()
                .and_then(|v| usize::try_from(v).ok())
                .filter(|v| *v > 0)
                .unwrap_or(7);
            // Lossy: a file that is not UTF-8 can hold markers too.
            let text = fs::read(work).ok()?;
            if packet::is_resolved(&String::from_utf8_lossy(&text), size) || !seen.insert(id) {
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

    pub(super) fn repo() -> TempDir {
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

    // Shrunk cases of the bugs the properties below found.
    #[test]
    fn line_continuation_joins_the_command() {
        let cwd = Path::new("/repo");
        for cmd in [
            "git \\\n merge x",
            "git\\\n merge x",
            "git -C sub/.. \"me\\\nrge\"",
        ] {
            assert!(sync_dir(cmd, cwd).is_some(), "{cmd}");
        }
        assert!(sync_dir("git merge\\", cwd).is_some());
    }
    #[test]
    fn double_quotes_keep_a_plain_backslash() {
        let cwd = Path::new("/repo");
        assert_eq!(
            sync_dir(r#"git -C "a\b" merge"#, cwd),
            Some(cwd.join(r"a\b"))
        );
        assert_eq!(
            sync_dir(r#"git -C "\$a\"\\\`" merge"#, cwd),
            Some(cwd.join(r#"$a"\`"#))
        );
    }
    #[test]
    fn comments_are_skipped() {
        let cwd = Path::new("/repo");
        assert!(sync_dir("# don't\ngit merge x", cwd).is_some());
        assert!(sync_dir("# a \\\ngit merge x", cwd).is_some());
        assert_eq!(sync_dir("# a; git merge", cwd), None);
        assert_eq!(sync_dir("ls # a; git merge", cwd), None);
        assert_eq!(
            sync_dir("git -C a#b merge", cwd),
            Some(cwd.join("a#b")),
            "a # inside a word is no comment"
        );
    }
    #[test]
    fn empty_quoted_argument_is_a_word() {
        let cwd = Path::new("/repo");
        for cmd in ["git -C \"\" merge", "git -C '' merge"] {
            assert_eq!(sync_dir(cmd, cwd).as_deref(), Some(cwd), "{cmd}");
        }
    }
    #[test]
    fn option_without_its_value_only_ends_its_own_command() {
        let cwd = Path::new("/repo");
        for cmd in ["git -C; git merge", "git -c\ngit merge"] {
            assert_eq!(sync_dir(cmd, cwd).as_deref(), Some(cwd), "{cmd}");
        }
    }
    #[test]
    fn two_packets_of_one_file_report_it_once() {
        let tmp = repo();
        let git_dir = tmp.path().join(".git");
        write_packet(tmp.path(), json!({"path":"a.py"}));
        let copy = git_dir.join(packet::DIR).join("copy.json");
        fs::write(copy, json!({"path":"./a.py"}).to_string()).unwrap();
        assert_eq!(
            open_conflicts(&git_dir, tmp.path()),
            [("a.py".to_owned(), vec![])]
        );
    }
    #[test]
    fn stale_packet_does_not_hide_an_open_one() {
        let tmp = repo();
        let git_dir = tmp.path().join(".git");
        write_packet(tmp.path(), json!({"path":"a.py","marker_size":9}));
        let copy = git_dir.join(packet::DIR).join("copy.json");
        fs::write(copy, json!({"path":"a.py"}).to_string()).unwrap();
        assert_eq!(open_conflicts(&git_dir, tmp.path()).len(), 1);
    }
    #[test]
    fn non_utf8_file_is_reported() {
        let tmp = repo();
        write_packet(tmp.path(), json!({"path":"a.py"}));
        fs::write(tmp.path().join("a.py"), b"\xff\n<<<<<<< ours\n").unwrap();
        assert_eq!(
            open_conflicts(&tmp.path().join(".git"), tmp.path()).len(),
            1
        );
    }
}

#[cfg(test)]
mod properties {
    //! Check the hook against models of shell commands and of conflicted repos.
    use super::tests::repo;
    use super::*;
    use crate::test_support::TempDir;
    use proptest::{
        prelude::*,
        sample::{select, Index},
        test_runner::{Config, RngSeed, TestRunner},
    };
    use std::cell::Cell;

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

    fn count(hits: &Cell<u32>, hit: bool) {
        hits.set(hits.get() + u32::from(hit));
    }

    /// The generator must reach each named situation in an eighth of the cases.
    fn assert_reached(hits: &[(&str, &Cell<u32>)]) {
        for (what, n) in hits {
            assert!(n.get() >= config().cases / 8, "{what}: only {}", n.get());
        }
    }

    // ---- Shell commands -------------------------------------------------

    #[derive(Debug, Clone, Copy)]
    enum Quoting {
        Bare,
        Single,
        Double,
        Backslash,
    }

    #[derive(Debug, Clone)]
    struct Word {
        text: &'static str,
        quoting: Quoting,
    }

    impl Word {
        fn render(&self) -> String {
            let t = self.text;
            let plain = |c: char| c.is_alphanumeric() || "/._-".contains(c);
            match self.quoting {
                Quoting::Bare if !t.is_empty() && t.chars().all(plain) => t.to_owned(),
                Quoting::Backslash if !t.is_empty() => t
                    .chars()
                    .flat_map(|c| (!plain(c)).then_some('\\').into_iter().chain([c]))
                    .collect(),
                Quoting::Double => {
                    let mut out = String::from('"');
                    let mut chars = t.chars().peekable();
                    while let Some(c) = chars.next() {
                        // The shell keeps a backslash before a plain character.
                        let special = match c {
                            '"' | '$' | '`' => true,
                            '\\' => chars.peek().map_or(true, |n| "\"$`\\".contains(*n)),
                            _ => false,
                        };
                        if special {
                            out.push('\\');
                        }
                        out.push(c);
                    }
                    out + "\""
                }
                _ => format!("'{}'", t.replace('\'', r"'\''")),
            }
        }
    }

    #[derive(Debug, Clone)]
    enum GitOpt {
        Dir(Word),
        Other(&'static str),
    }

    #[derive(Debug, Clone)]
    enum Step {
        Cd(Word),
        Git {
            env: Vec<&'static str>,
            opts: Vec<GitOpt>,
            verb: &'static str,
            args: &'static str,
        },
        /// Another tool's command that starts a merge.
        Tool(&'static str),
        /// Starts no merge.
        Noise(&'static str),
        Comment(&'static str),
    }

    #[derive(Debug, Clone)]
    struct Part {
        step: Step,
        /// Which separator goes before the step, and whether spaces surround it.
        sep: usize,
        spaced: bool,
        gaps: [&'static str; 3],
    }

    const PATHS: &[&str] = &[
        "sub", "a b", "../x", "/abs", "é", "it's", "a;b", r"a\b", "a\"$b", "a#b", "#c", "",
    ];

    fn word(paths: &'static [&'static str]) -> impl Strategy<Value = Word> {
        let quoting = select(vec![
            Quoting::Bare,
            Quoting::Single,
            Quoting::Double,
            Quoting::Backslash,
        ]);
        (select(paths), quoting).prop_map(|(text, quoting)| Word { text, quoting })
    }

    fn step(paths: &'static [&'static str]) -> impl Strategy<Value = Step> {
        let env = select(&["X=1", "X='a b'", "GIT_EDITOR=true", "X=\"a;b\""][..]);
        let opt = prop_oneof![
            2 => word(paths).prop_map(GitOpt::Dir),
            1 => select(&["-c k=v", "--no-pager", "-c 'k=a b'", "--git-dir=.git"][..])
                .prop_map(GitOpt::Other),
        ];
        let git = (
            prop::collection::vec(env, 0..3),
            prop::collection::vec(opt, 0..4),
            select(&["merge", "pull", "rebase", "cherry-pick"][..]),
            select(&["", "main", "--no-edit -q", "origin 'a b'", "-m 'x; y'"][..]),
        )
            .prop_map(|(env, opts, verb, args)| Step::Git {
                env,
                opts,
                verb,
                args,
            });
        let tool = select(
            &[
                "yonk sync",
                "jj git fetch",
                "jj git pull",
                "jj rebase -d main",
                "jj new a b",
                "jj squash",
                "jj restore",
                "jj resolve",
            ][..],
        );
        let noise = select(
            &[
                "ls",
                "git",
                "git status 2>&1",
                "git merge-base a b",
                "git -C sub log merge",
                "git -C",
                "git -c",
                "echo git merge",
                "echo \"a; git pull\"",
                "echo a\\;git merge",
                "echo a#b 'git merge'",
                "git commit -m 'x && git rebase'",
                "grep \"\\\"; git pull\" f",
                "jj log",
                "jj git push",
                "yonk status sync",
                "X=1",
            ][..],
        );
        let comment = select(&["# don't", "# a; git merge", "#\"git pull && x", "# a \\"][..]);
        prop_oneof![
            4 => word(paths).prop_map(Step::Cd),
            3 => git,
            1 => tool.prop_map(Step::Tool),
            5 => noise.prop_map(Step::Noise),
            1 => comment.prop_map(Step::Comment),
        ]
    }

    fn commands(paths: &'static [&'static str]) -> impl Strategy<Value = Vec<Part>> {
        let gap = prop_oneof![4 => Just(" "), 1 => Just("\t "), 1 => Just(" \\\n")];
        let part = (
            step(paths),
            0usize..6,
            any::<bool>(),
            [gap.clone(), gap.clone(), gap],
        )
            .prop_map(|(step, sep, spaced, gaps)| Part {
                step,
                sep,
                spaced,
                gaps,
            });
        prop::collection::vec(part, 1..7)
    }

    fn render_part(part: &Part) -> String {
        let words: Vec<String> = match &part.step {
            Step::Cd(path) => vec!["cd".into(), path.render()],
            Step::Git {
                env,
                opts,
                verb,
                args,
            } => {
                let mut words: Vec<String> = env.iter().map(|e| (*e).into()).collect();
                words.push("git".into());
                for opt in opts {
                    match opt {
                        GitOpt::Dir(path) => words.extend(["-C".into(), path.render()]),
                        GitOpt::Other(text) => words.push((*text).into()),
                    }
                }
                words.push((*verb).into());
                if !args.is_empty() {
                    words.push((*args).into());
                }
                words
            }
            Step::Tool(text) | Step::Noise(text) | Step::Comment(text) => vec![(*text).into()],
        };
        let mut out = String::new();
        for (i, word) in words.iter().enumerate() {
            if i > 0 {
                out.push_str(part.gaps[i % part.gaps.len()]);
            }
            out.push_str(word);
        }
        out
    }

    fn render_command(parts: &[Part]) -> String {
        let mut out = String::new();
        // A list with a `cd` in it must not end in `&`: it would run in a subshell.
        let mut cd_in_list = false;
        for (i, part) in parts.iter().enumerate() {
            let is_cd = matches!(part.step, Step::Cd(_));
            if i > 0 {
                let prev = &parts[i - 1].step;
                let sep = if matches!(prev, Step::Comment(_)) {
                    "\n"
                } else if matches!(part.step, Step::Comment(_)) && part.sep % 2 == 0 {
                    " "
                } else if is_cd || matches!(prev, Step::Cd(_)) {
                    // `cd` in a pipe, after `||` or before `&` moves nothing for sure.
                    ["&&", ";", "\n"][part.sep % 3]
                } else {
                    match ["&&", ";", "\n", "||", "|", "&"][part.sep] {
                        "&" if cd_in_list => ";",
                        sep => sep,
                    }
                };
                if matches!(sep, ";" | "\n" | "&") {
                    cd_in_list = false;
                }
                if part.spaced && sep != " " {
                    out.push_str(&format!(" {sep} "));
                } else {
                    out.push_str(sep);
                }
            }
            cd_in_list |= is_cd;
            out.push_str(&render_part(part));
        }
        out
    }

    #[derive(Debug, Default)]
    struct Expected {
        dir: Option<PathBuf>,
        after_cd: bool,
        with_dir_option: bool,
    }

    /// The directory of the first merge, from the model and never from its text.
    fn expected_dir(parts: &[Part], cwd: &Path) -> Expected {
        let mut dir = cwd.to_owned();
        let mut after_cd = false;
        for part in parts {
            let mut with_dir_option = false;
            match &part.step {
                Step::Cd(path) => {
                    dir.push(path.text);
                    after_cd = true;
                    continue;
                }
                Step::Git { opts, .. } => {
                    for opt in opts {
                        if let GitOpt::Dir(path) = opt {
                            dir.push(path.text);
                            with_dir_option = true;
                        }
                    }
                }
                Step::Tool(_) => {}
                Step::Noise(_) | Step::Comment(_) => continue,
            }
            return Expected {
                dir: Some(dir),
                after_cd,
                with_dir_option,
            };
        }
        Expected::default()
    }

    #[test]
    fn finds_the_directory_of_every_sync_command() {
        let [sync, none, after_cd, with_dir] = [const { Cell::new(0) }; 4];
        TestRunner::new(config())
            .run(&commands(PATHS), |parts| {
                let cwd = Path::new("/repo");
                let cmd = render_command(&parts);
                let want = expected_dir(&parts, cwd);
                prop_assert_eq!(sync_dir(&cmd, cwd), want.dir.clone(), "{}", cmd);
                count(&sync, want.dir.is_some());
                count(&none, want.dir.is_none());
                count(&after_cd, want.after_cd);
                count(&with_dir, want.with_dir_option);
                Ok(())
            })
            .unwrap();
        assert_reached(&[
            ("sync", &sync),
            ("no sync", &none),
            ("sync after cd", &after_cd),
            ("sync with -C", &with_dir),
        ]);
    }

    #[test]
    fn never_panics_on_truncated_or_garbage_commands() {
        let token = select(
            &[
                "'",
                "\"",
                "\\",
                "#",
                "&",
                "|",
                ";",
                "\n",
                "\r",
                " ",
                " ",
                " ",
                "=",
                "$(",
                ")",
                "git",
                "git merge",
                "-C",
                "-c",
                "merge",
                "pull",
                "cd",
                "jj",
                "yonk",
                "sync",
                "é",
                "\0",
                "\u{2003}",
                "/",
            ][..],
        );
        let truncated = (commands(PATHS), any::<Index>()).prop_map(|(parts, at)| {
            let cmd = render_command(&parts);
            let at = at.index(cmd.chars().count() + 1);
            cmd.chars().take(at).collect::<String>()
        });
        let garbage = prop::collection::vec(token, 0..40).prop_map(|t| t.concat());
        let input = prop_oneof![3 => truncated, 3 => garbage, 1 => any::<String>()];
        let [sync, none] = [const { Cell::new(0) }; 2];
        TestRunner::new(config())
            .run(&input, |cmd| {
                let found = sync_dir(&cmd, Path::new("/repo"));
                count(&sync, found.is_some());
                count(&none, found.is_none());
                Ok(())
            })
            .unwrap();
        assert_reached(&[("sync", &sync), ("no sync", &none)]);
    }

    // ---- Conflicted repositories ----------------------------------------

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum State {
        // Open.
        Markers,
        OnlyOurs,
        OnlyTheirs,
        Crlf,
        NonUtf8,
        // Not open.
        Resolved,
        OtherSize,
        Deleted,
        Directory,
        NoPacket,
        BrokenPacket,
        Outside,
        Absolute,
    }

    impl State {
        fn is_open(self) -> bool {
            use State::*;
            matches!(self, Markers | OnlyOurs | OnlyTheirs | Crlf | NonUtf8)
        }
    }

    #[derive(Debug, Clone)]
    struct FileCase {
        state: State,
        /// `None`: the packet has no `marker_size`. It and 0 mean 7.
        size: Option<usize>,
        /// A second packet names the file, spelled `./path` if `Some(true)`.
        copy: Option<bool>,
        /// An older packet lists `entities`, a newer one `conflicts`.
        old_packet: bool,
        names: Vec<Option<&'static str>>,
    }

    /// Everything a case writes is in `w/`, `.git/yonk` or beside the repo.
    const FILES: [&str; 6] = [
        "w/a.py",
        "w/b c.ts",
        "w/dir/é.go",
        "w/dir/x.py",
        "w/it's.js",
        "w/d/e/f",
    ];

    fn files() -> impl Strategy<Value = Vec<FileCase>> {
        use State::*;
        let open = select(vec![Markers, OnlyOurs, OnlyTheirs, Crlf, NonUtf8]);
        let closed = select(vec![
            Resolved,
            OtherSize,
            Deleted,
            Directory,
            NoPacket,
            BrokenPacket,
            Outside,
            Absolute,
        ]);
        let file = (
            prop_oneof![1 => open, 2 => closed],
            select(vec![None, Some(0), Some(7), Some(3), Some(12)]),
            prop_oneof![2 => Just(None), 1 => any::<bool>().prop_map(Some)],
            any::<bool>(),
            prop::collection::vec(select(vec![None, Some("f"), Some("C::g"), Some("é")]), 0..5),
        )
            .prop_map(|(state, size, copy, old_packet, names)| FileCase {
                state,
                size,
                copy,
                old_packet,
                names,
            });
        prop::collection::vec(file, 0..=FILES.len())
    }

    fn remove(path: &Path) {
        if path.exists() {
            fs::remove_dir_all(path).unwrap();
        }
    }

    fn write(path: &Path, content: impl AsRef<[u8]>) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }

    /// Replaces the conflicts in `top` by `files` and returns the open ones.
    fn set_up(git_dir: &Path, top: &Path, files: &[FileCase]) -> Vec<Conflict> {
        remove(&git_dir.join("yonk"));
        remove(&top.join("w"));
        let mut open = Vec::new();
        for (i, (file, path)) in files.iter().zip(FILES).enumerate() {
            let size = file.size.filter(|s| *s > 0).unwrap_or(7);
            let marks = |ch: &str, n: usize| ch.repeat(n);
            let (ours, theirs) = (marks("<", size), marks(">", size));
            let full = format!("{ours} ours\na\n{}\nb\n{theirs} theirs\n", marks("=", size));
            let content: Vec<u8> = match file.state {
                State::OnlyOurs => format!("a\n{ours} ours\nb\n").into(),
                State::OnlyTheirs => format!("a\n{theirs}").into(),
                State::Crlf => full.replace('\n', "\r\n").into(),
                State::NonUtf8 => [b"\xff\xfe\n", full.as_bytes()].concat(),
                State::Resolved => format!("a\n{}\n {ours} ours\nb\n", marks("=", size)).into(),
                State::OtherSize => {
                    let n = size + 1;
                    format!("{} ours\n{} theirs\n", marks("<", n), marks(">", n)).into()
                }
                _ => full.into(),
            };
            // A real conflicted file, but one the packet may not point at.
            let outside = top.parent().unwrap().join("outside.py");
            let name = match file.state {
                State::Outside => "../outside.py".to_owned(),
                State::Absolute => outside.to_str().unwrap().to_owned(),
                _ => path.to_owned(),
            };
            match file.state {
                State::Deleted => {}
                State::Directory => fs::create_dir_all(top.join(path)).unwrap(),
                State::Outside | State::Absolute => write(&outside, content),
                _ => write(&top.join(path), content),
            }

            if file.state == State::NoPacket {
                continue;
            }
            let packet = |path: &str| {
                let (list, key) = if file.old_packet {
                    ("entities", "name")
                } else {
                    ("conflicts", "entity")
                };
                let items: Vec<Value> = file.names.iter().map(|n| json!({ key: n })).collect();
                let mut packet = json!({ "path": path, list: items });
                if let Some(size) = file.size {
                    packet["marker_size"] = json!(size);
                }
                let mut text = packet.to_string();
                if file.state == State::BrokenPacket {
                    text.pop();
                }
                text
            };
            write(&packet::packet_file(git_dir, path).unwrap(), packet(&name));
            if let Some(dotted) = file.copy {
                let dot = if dotted && name == path { "./" } else { "" };
                write(
                    &git_dir.join(packet::DIR).join(format!("copy-{i}.json")),
                    packet(&format!("{dot}{name}")),
                );
            }
            if file.state.is_open() {
                let names = file.names.iter().flatten().take(3);
                open.push((path.to_owned(), names.map(|n| (*n).to_owned()).collect()));
            }
        }
        open.sort();
        open
    }

    #[test]
    fn reports_each_open_conflict_once() {
        let tmp = TempDir::new("conflict-hook-files");
        let top = tmp.path().join("r");
        let git_dir = top.join(".git");
        let [open, closed, copies] = [const { Cell::new(0) }; 3];
        TestRunner::new(config())
            .run(&files(), |files| {
                let want = set_up(&git_dir, &top, &files);
                // Either spelling of a path will do, so compare without `./`.
                let mut got = open_conflicts(&git_dir, &top);
                for (path, _) in &mut got {
                    *path = path.trim_start_matches("./").to_owned();
                }
                got.sort();
                prop_assert_eq!(got, want);
                count(&open, files.iter().any(|f| f.state.is_open()));
                count(&closed, files.iter().any(|f| !f.state.is_open()));
                let copied = |f: &FileCase| f.state.is_open() && f.copy.is_some();
                count(&copies, files.iter().any(copied));
                Ok(())
            })
            .unwrap();
        assert_reached(&[
            ("open", &open),
            ("not open", &closed),
            ("open with two packets", &copies),
        ]);
    }

    // ---- The whole hook --------------------------------------------------

    /// A repo with the directories `sub` and `a b`, inside a scratch directory.
    fn nested_repo() -> (TempDir, PathBuf) {
        let outer = TempDir::new("conflict-hook-repo");
        let top = outer.path().join("r");
        fs::rename(repo().path(), &top).unwrap();
        for dir in ["sub", "a b"] {
            fs::create_dir(top.join(dir)).unwrap();
        }
        (outer, top)
    }

    #[test]
    fn hook_output_matches_repo_and_command() {
        let (_outer, top) = nested_repo();
        // From `sub`, every sequence of these stays in the repo and exists.
        let commands = commands(&["", ".", "../sub", "../a b"]);
        let [reported, clean, unrelated] = [const { Cell::new(0) }; 3];
        TestRunner::new(config())
            .run(&(commands, files(), any::<bool>()), |(parts, files, workdir)| {
                let want = set_up(&top.join(".git"), &top, &files).len();
                let cmd = render_command(&parts);
                let input = if workdir {
                    json!({"tool_name":"shell","cwd":top,"tool_input":{"cmd":cmd,"workdir":"sub"}})
                } else {
                    json!({"hook_event_name":"PostToolUse","tool_name":"Bash",
                        "cwd":top.join("sub"),"tool_input":{"command":cmd}})
                };
                let syncs = expected_dir(&parts, &top).dir.is_some();
                let out = from_hook(&input);
                if syncs && want > 0 {
                    prop_assert!(out.is_some(), "no output for {}", cmd);
                    let out = out.unwrap();
                    let ctx = out["hookSpecificOutput"]["additionalContext"].as_str();
                    let start = format!("Yonk: {want} file{} left", if want == 1 { "" } else { "s" });
                    prop_assert!(ctx.unwrap().starts_with(&start), "{:?}, not {}", ctx, start);
                } else {
                    prop_assert_eq!(out, None, "{}", cmd);
                }
                count(&reported, syncs && want > 0);
                count(&clean, syncs && want == 0);
                count(&unrelated, !syncs && want > 0);
                Ok(())
            })
            .unwrap();
        assert_reached(&[
            ("reported", &reported),
            ("merge without conflicts", &clean),
            ("conflicts without a merge", &unrelated),
        ]);
    }

    const KEYS: &[&str] = &[
        "hook_event_name",
        "tool_name",
        "tool_input",
        "cwd",
        "command",
        "cmd",
        "workdir",
        "x",
    ];

    /// No string here names an existing directory, so git only ever runs in
    /// the test's repo or fails.
    fn any_json() -> impl Strategy<Value = Value> {
        let text = select(
            &[
                "git merge",
                "Bash",
                "PostToolUse",
                "/no-such-yonk-dir",
                "é\0",
            ][..],
        );
        let leaf = prop_oneof![
            Just(Value::Null),
            any::<bool>().prop_map(Value::from),
            any::<i64>().prop_map(Value::from),
            any::<f64>().prop_map(Value::from),
            text.prop_map(Value::from),
        ];
        leaf.prop_recursive(4, 24, 5, |inner| {
            prop_oneof![
                prop::collection::vec(inner.clone(), 0..4).prop_map(Value::from),
                prop::collection::vec((select(KEYS), inner), 0..6).prop_map(|fields| fields
                    .into_iter()
                    .map(|(k, v)| (k.to_owned(), v))
                    .collect::<serde_json::Map<_, _>>()
                    .into()),
            ]
        })
    }

    #[test]
    fn any_input_is_silent_or_valid_output() {
        let (_outer, top) = nested_repo();
        let file = FileCase {
            state: State::Markers,
            size: None,
            copy: None,
            old_packet: false,
            names: vec![Some("f")],
        };
        set_up(&top.join(".git"), &top, &vec![file; FILES.len()]);

        let valid = (any::<bool>(), any::<bool>()).prop_map(move |(argv, event)| {
            let mut v = json!({"tool_name":"Bash","cwd":top,
                "tool_input":{"command":"git merge x","workdir":"sub"}});
            if argv {
                v["tool_input"]["command"] = json!(["bash", "-lc", "git merge x"]);
            }
            if event {
                v["hook_event_name"] = json!("PostToolUse");
            }
            v
        });
        let edit = (select(KEYS), prop::option::of(any_json()));
        let mutated =
            (valid.clone(), prop::collection::vec(edit, 0..3)).prop_map(|(mut v, edits)| {
                for (key, new) in edits {
                    let inner = matches!(key, "command" | "cmd" | "workdir");
                    let at = if inner { &mut v["tool_input"] } else { &mut v };
                    // An earlier edit may have replaced the object itself.
                    let Some(at) = at.as_object_mut() else {
                        continue;
                    };
                    match new {
                        Some(new) => at.insert(key.to_owned(), new),
                        None => at.remove(key),
                    };
                }
                v.to_string().into_bytes()
            });
        let truncated = (valid, any::<Index>()).prop_map(|(v, at)| {
            let mut bytes = v.to_string().into_bytes();
            bytes.truncate(at.index(bytes.len() + 1));
            bytes
        });
        let input = prop_oneof![
            2 => any_json().prop_map(|v| v.to_string().into_bytes()),
            4 => mutated,
            1 => truncated,
            1 => prop::collection::vec(any::<u8>(), 0..64),
        ];
        let [some, none] = [const { Cell::new(0) }; 2];
        TestRunner::new(config())
            .run(&input, |bytes| {
                let out = respond(&bytes[..]);
                count(&some, out.is_some());
                count(&none, out.is_none());
                if let Some(out) = out {
                    let hook = &out["hookSpecificOutput"];
                    prop_assert_eq!(&hook["hookEventName"], "PostToolUse");
                    prop_assert!(hook["additionalContext"].is_string());
                    prop_assert!(out.to_string().len() <= MAX_OUT);
                }
                Ok(())
            })
            .unwrap();
        assert_reached(&[("output", &some), ("silence", &none)]);
    }
}
