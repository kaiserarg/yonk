//! The public docs follow main, but people install the last release. Every
//! `yonk` command and long flag in the docs' shell blocks must be one that
//! release has, as listed in docs/released-commands.json (written by
//! scripts/released_commands.py), unless the text near the block says which
//! version it needs, in this form:
//!
//! ```text
//! <!-- needs 0.0.1-beta.2 -->
//! From version 0.0.1-beta.2: ...
//! ```
//!
//! The mark is the first line after the block that isn't blank. "From version"
//! is for the reader: in the paragraph after the mark or the one before the
//! block. Once that version is published, the mark fails: remove it.

#[path = "../src/test_support.rs"]
mod test_support;

use std::cmp::Ordering;
use std::path::PathBuf;

use serde_json::Value;

fn repo_root() -> PathBuf {
    test_support::manifest_dir().join("../..")
}

fn read(rel: &str) -> String {
    std::fs::read_to_string(repo_root().join(rel)).unwrap_or_else(|e| panic!("read {rel}: {e}"))
}

fn released() -> Value {
    serde_json::from_str(&read("docs/released-commands.json")).expect("released-commands.json")
}

fn documents() -> Vec<String> {
    let mut docs: Vec<String> = [
        "README.md",
        "docs/QUICKSTART.md",
        "action/README.md",
        "verify-action/README.md",
        "setup-action/README.md",
    ]
    .map(String::from)
    .to_vec();
    let guides = std::fs::read_dir(repo_root().join("docs/guides")).expect("docs/guides");
    for entry in guides {
        let name = entry.unwrap().file_name().into_string().unwrap();
        if name.ends_with(".md") {
            docs.push(format!("docs/guides/{name}"));
        }
    }
    docs.sort();
    docs
}

/// A fenced block that holds commands.
struct Block {
    /// Index of the line that opens it, and of the one that closes it.
    open: usize,
    close: usize,
    /// Each command line, continuations joined, with its line number.
    commands: Vec<(usize, String)>,
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// The shell of the `run:`, `*-command:` and `*-cmd:` values of YAML.
fn yaml_commands(lines: &[(usize, &str)]) -> Vec<(usize, String)> {
    let mut found = Vec::new();
    let mut at = 0;
    while at < lines.len() {
        let (number, line) = lines[at];
        at += 1;
        let trimmed = line.trim_start();
        let entry = trimmed.strip_prefix("- ").unwrap_or(trimmed);
        // A commented-out workflow is read by nobody's shell.
        let Some((key, value)) = entry.split_once(':') else {
            continue;
        };
        if !(key == "run" || key.ends_with("-command") || key.ends_with("-cmd")) {
            continue;
        }
        let value = value.trim();
        if value.starts_with('|') || value.starts_with('>') {
            let outer = indent(line) + (trimmed.len() - entry.len());
            while at < lines.len() && (lines[at].1.trim().is_empty() || indent(lines[at].1) > outer)
            {
                found.push((lines[at].0, lines[at].1.trim().to_string()));
                at += 1;
            }
        } else {
            found.push((number, value.to_string()));
        }
    }
    found
}

/// Join lines that end in a backslash to the next one.
fn continued(lines: Vec<(usize, String)>) -> Vec<(usize, String)> {
    let mut joined: Vec<(usize, String)> = Vec::new();
    let mut open = false;
    for (number, line) in lines {
        let goes_on = line.trim_end().ends_with('\\');
        let text = match goes_on {
            true => line.trim_end().trim_end_matches('\\'),
            false => &line,
        };
        match joined.last_mut() {
            Some(last) if open => last.1.push_str(text),
            _ => joined.push((number, text.to_string())),
        }
        open = goes_on;
    }
    joined
}

fn blocks(markdown: &str) -> Vec<Block> {
    let lines: Vec<&str> = markdown.lines().collect();
    let mut found = Vec::new();
    let mut at = 0;
    while at < lines.len() {
        let start = lines[at].trim_start();
        let ticks = start.chars().take_while(|&c| c == '`').count();
        if ticks < 3 {
            at += 1;
            continue;
        }
        let language = start[ticks..].split_whitespace().next().unwrap_or("");
        let open = at;
        let mut close = at + 1;
        while close < lines.len() {
            let end = lines[close].trim();
            if end.len() >= ticks && end.chars().all(|c| c == '`') {
                break;
            }
            close += 1;
        }
        let body = (open + 1..close.min(lines.len())).map(|i| (i + 1, lines[i]));
        let commands = match language {
            "bash" | "sh" | "shell" | "zsh" | "powershell" | "pwsh" => body
                .map(|(n, l)| (n, l.trim().trim_start_matches("$ ").to_string()))
                .collect(),
            "yaml" | "yml" => yaml_commands(&body.collect::<Vec<_>>()),
            // A transcript: only what follows a prompt is a command.
            _ => {
                let mut prompted = false;
                body.filter_map(|(n, l)| {
                    let line = l.trim();
                    let command = line.strip_prefix("$ ").or(prompted.then_some(line));
                    prompted = command.is_some_and(|c| c.ends_with('\\'));
                    command.map(|c| (n, c.to_string()))
                })
                .collect()
            }
        };
        found.push(Block {
            open,
            close,
            commands: continued(commands),
        });
        at = close + 1;
    }
    found
}

/// The simple commands of one shell line, each as its words without quotes.
/// A comment ends the line, and `$( )` inside double quotes is read too.
fn simple_commands(line: &str) -> Vec<Vec<String>> {
    let mut commands = vec![Vec::new()];
    let mut inner = Vec::new();
    let mut word: Option<String> = None;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '#' if word.is_none() => break,
            '\'' | '"' => {
                let quoted: String = chars.by_ref().take_while(|&q| q != c).collect();
                if c == '"' {
                    for part in quoted.split("$(").skip(1) {
                        inner.extend(simple_commands(part.split(')').next().unwrap_or("")));
                    }
                }
                word.get_or_insert_with(String::new).push_str(&quoted);
            }
            ' ' | '\t' => commands.last_mut().unwrap().extend(word.take()),
            ';' | '&' | '|' | '(' | ')' => {
                commands.last_mut().unwrap().extend(word.take());
                commands.push(Vec::new());
            }
            _ => word.get_or_insert_with(String::new).push(c),
        }
    }
    commands.last_mut().unwrap().extend(word);
    commands.extend(inner);
    commands.retain(|words| !words.is_empty());
    commands
}

/// The arguments of `words`, if the command they run is yonk.
fn yonk_arguments(words: &[String]) -> Option<&[String]> {
    let prefix = |w: &String| {
        matches!(
            w.as_str(),
            "if" | "then" | "elif" | "else" | "while" | "until" | "do" | "!" | "{"
        ) || matches!(w.as_str(), "time" | "sudo" | "exec" | "env" | "xargs" | "$")
            || w.split_once('=').is_some_and(|(name, _)| {
                !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
            })
    };
    let start = words.iter().position(|w| !prefix(w))?;
    let (program, rest) = words[start..].split_first()?;
    if program == "npx" {
        let at = rest.iter().position(|w| !w.starts_with('-'))?;
        let package = &rest[at];
        let ours = package == "yonk-cli" || package.starts_with("yonk-cli@");
        return ours.then(|| &rest[at + 1..]);
    }
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
    (name == "yonk" || name == "yonk.exe").then_some(rest)
}

/// What `line` uses that the release described by `commands` lacks.
fn missing(line: &str, commands: &Value) -> Vec<String> {
    let mut found = Vec::new();
    for words in simple_commands(line) {
        // A command handed to another: `--test-cmd '...'`, `sh -c '...'`.
        for pair in words.windows(2) {
            if pair[0] == "-c" || (pair[0].starts_with("--") && pair[0].ends_with("-cmd")) {
                found.extend(missing(&pair[1], commands));
            }
        }
        if let Some(arguments) = yonk_arguments(&words) {
            found.extend(check(arguments, commands));
        }
    }
    found
}

fn check(arguments: &[String], commands: &Value) -> Option<String> {
    let has = |list: &Value, name: &str| list.as_array().unwrap().iter().any(|f| f == name);
    let mut path = String::new();
    let joined = |path: &str, word: &str| format!("{path} {word}").trim().to_string();
    let shown = |path: &str, word: &str| format!("yonk {}", joined(path, word));
    let mut words = arguments.iter().peekable();
    while let Some(word) = words.next() {
        let command = &commands[&path];
        let below = |w: &str| commands.get(joined(&path, w)).is_some();
        let has_subcommands = commands.as_object().unwrap().keys().any(|k| {
            let rest = match path.is_empty() {
                true => Some(k.as_str()),
                false => k.strip_prefix(&path).and_then(|r| r.strip_prefix(' ')),
            };
            rest.is_some_and(|r| !r.is_empty())
        });
        if word == "--" {
            break;
        } else if word.starts_with("--") {
            let (flag, value) = match word.split_once('=') {
                Some((flag, value)) => (flag, Some(value)),
                None => (word.as_str(), None),
            };
            if !has(&command["flags"], flag) {
                return Some(shown(&path, flag));
            }
            if value.is_none() && has(&command["values"], flag) {
                words.next();
            }
        } else if word.starts_with('-') {
            // A short flag, such as `-C dir`: its value is no subcommand.
            if has_subcommands {
                words.next_if(|w| !w.starts_with('-') && !below(w));
            }
        } else if below(word) {
            path = joined(&path, word);
        } else if word == "help" {
            continue;
        } else if word.starts_with(['<', '[', '$', '>', '…']) {
            // A placeholder or a redirection: what follows can't be judged.
            if has_subcommands {
                break;
            }
        } else if has_subcommands && command["arguments"] == false {
            return Some(shown(&path, word));
        }
    }
    None
}

/// Order of `major.minor.patch[-pre]` versions.
fn compare(a: &str, b: &str) -> Ordering {
    fn key(v: &str) -> (Vec<u64>, bool, Vec<(u64, String)>) {
        let (core, pre) = v.split_once('-').unwrap_or((v, ""));
        let core = core.split('.').map(|n| n.parse().unwrap_or(0)).collect();
        let parts = pre.split('.').map(|p| match p.parse() {
            Ok(n) => (n, String::new()),
            Err(_) => (u64::MAX, p.to_string()),
        });
        // A release comes after its pre-releases.
        (core, pre.is_empty(), parts.collect())
    }
    key(a).cmp(&key(b))
}

fn mark(line: &str) -> Option<&str> {
    line.trim()
        .strip_prefix("<!-- needs ")?
        .strip_suffix(" -->")
}

/// Whether `block` is marked for a version and says so to the reader.
fn marked(lines: &[&str], block: &Block) -> bool {
    let blank = |l: &&&str| l.trim().is_empty();
    let after = lines.get(block.close + 1..).unwrap_or_default();
    let mut after = after.iter().skip_while(blank);
    let Some(version) = after.next().and_then(|l| mark(l)) else {
        return false;
    };
    let says = format!("from version {version}");
    let next = after.skip_while(blank).take_while(|l| !blank(l));
    let before = lines[..block.open].iter().rev().skip_while(blank);
    let before = before.take_while(|l| !blank(l));
    let said = |text: Vec<&str>| text.join(" ").to_lowercase().contains(&says);
    let mut before: Vec<&str> = before.copied().collect();
    before.reverse();
    said(next.copied().collect()) || said(before)
}

/// Everything wrong with `markdown`, as `line: what`.
fn problems(markdown: &str, released: &Value) -> Vec<String> {
    let version = released["version"].as_str().expect("a version");
    let lines: Vec<&str> = markdown.lines().collect();
    let mut found = Vec::new();
    for (i, line) in lines.iter().enumerate() {
        if mark(line).is_some_and(|m| compare(m, version) != Ordering::Greater) {
            found.push(format!(
                "{}: {} is published: remove the mark and its \"from version\"",
                i + 1,
                mark(line).unwrap()
            ));
        }
    }
    for block in blocks(markdown) {
        if marked(&lines, &block) {
            continue;
        }
        for (number, command) in &block.commands {
            for what in missing(command, &released["commands"]) {
                found.push(format!("{number}: `{what}` is not in yonk {version}"));
            }
        }
    }
    found
}

#[test]
fn the_docs_only_use_what_the_published_release_has() {
    let released = released();
    let mut found = Vec::new();
    for doc in documents() {
        for problem in problems(&read(&doc), &released) {
            found.push(format!("{doc}:{problem}"));
        }
    }
    assert!(
        found.is_empty(),
        "the docs use what people can't install yet. Change the text, or put \
         `<!-- needs X -->` and \"from version X\" next to the block:\n{}",
        found.join("\n")
    );
}

fn fake_release() -> Value {
    let command = |flags: &[&str], values: &[&str], arguments: bool| serde_json::json!({"flags": flags, "values": values, "arguments": arguments});
    serde_json::json!({"version": "0.0.1-beta.1", "commands": {
        "": command(&["--version", "--dry-run"], &[], false),
        "check": command(&["--base"], &["--base"], false),
        "merge": command(&["--output"], &["--output"], true),
        "queue": command(&["--remote"], &["--remote"], false),
        "queue run": command(&["--test-cmd", "--remote"], &["--test-cmd", "--remote"], false),
        "verify": command(&["--base"], &["--base"], false),
    }})
}

#[test]
fn the_parser_finds_what_a_release_lacks() {
    let release = fake_release();
    let cases: &[(&str, &[&str])] = &[
        ("yonk check --base main", &[]),
        ("yonk check --base=main", &[]),
        ("yonk check --wrong", &["yonk check --wrong"]),
        ("yonk nothing", &["yonk nothing"]),
        ("yonk queue walk", &["yonk queue walk"]),
        (
            "yonk queue --remote origin run --watch-only",
            &["yonk queue run --watch-only"],
        ),
        // A comment, and a `#` inside a word.
        ("yonk check # then: yonk check --wrong", &[]),
        ("# yonk nothing", &[]),
        ("yonk merge a#b c d --wrong", &["yonk merge --wrong"]),
        // `yonk` inside a longer word, or as another command's argument.
        (
            "myyonk --wrong && yonkers nothing && ./yonk-old --wrong",
            &[],
        ),
        ("echo yonk nothing; which yonk", &[]),
        ("~/.local/bin/yonk check --wrong", &["yonk check --wrong"]),
        ("npx yonk-cli check --wrong", &["yonk check --wrong"]),
        ("npx -y yonk-cli@0.0.1 nothing", &["yonk nothing"]),
        ("npm install -g yonk-cli --wrong", &[]),
        // Other commands on the line, and commands handed to another.
        (
            "X=1 yonk check && git log --wrong | yonk nothing",
            &["yonk nothing"],
        ),
        ("echo \"$(yonk check --wrong)\"", &["yonk check --wrong"]),
        (
            "yonk queue run --test-cmd 'npm ci && yonk verify --wrong'",
            &["yonk verify --wrong"],
        ),
        // A flag's value and what follows `--` are not flags of yonk.
        ("yonk check --base --weird -- --wrong", &[]),
        ("yonk <command> --help", &[]),
    ];
    for (line, want) in cases {
        assert_eq!(missing(line, &release["commands"]), *want, "{line}");
    }
}

#[test]
fn the_parser_reads_shell_yaml_and_transcripts() {
    let cases: &[(&str, &[&str])] = &[
        ("```bash\nyonk queue run \\\n  --test-cmd x \\\n  --wrong\n```\n", &["2: `yonk queue run --wrong`"]),
        ("```yaml\n- run: yonk check --wrong\n```\n", &["2: `yonk check --wrong`"]),
        (
            "```yaml\n  - run: |\n      npm ci\n      yonk check --wrong\n    name: yonk nothing\n```\n",
            &["4: `yonk check --wrong`"],
        ),
        (
            "```yaml\nwith:\n  test-command: npm ci && yonk verify --wrong\n```\n",
            &["3: `yonk verify --wrong`"],
        ),
        ("```console\n$ yonk nothing\nyonk check: clear\n```\n", &["2: `yonk nothing`"]),
        ("```text\nyonk nothing\n```\n", &[]),
        ("Run `yonk nothing`.\n\n```ts\nyonk nothing\n```\n", &[]),
        ("1. Step:\n\n   ```sh\n   yonk nothing\n   ```\n", &["4: `yonk nothing`"]),
    ];
    for (doc, want) in cases {
        let want: Vec<String> = want
            .iter()
            .map(|w| format!("{w} is not in yonk 0.0.1-beta.1"))
            .collect();
        assert_eq!(problems(doc, &fake_release()), want, "{doc}");
    }
}

#[test]
fn a_mark_needs_words_for_the_reader_and_ends_when_published() {
    let release = fake_release();
    let count = |doc: &str| problems(doc, &release).len();
    let block = "```sh\nyonk nothing\n```\n";
    let mark = "<!-- needs 0.0.1-beta.2 -->\n";
    let words = "From version 0.0.1-beta.2.\n";
    assert_eq!(count(&format!("{block}{mark}{words}")), 0);
    assert_eq!(count(&format!("{block}\n{mark}\n{words}")), 0);
    assert_eq!(
        count(&format!(
            "Works from version 0.0.1-beta.2:\n\n{block}{mark}"
        )),
        0
    );
    assert_eq!(count(&format!("{block}{mark}")), 1, "no words");
    assert_eq!(count(&format!("{block}{words}")), 1, "no mark");
    assert_eq!(
        count(&format!("{block}Text.\n\n{mark}{words}")),
        1,
        "mark too far"
    );
    let other = "From version 0.0.1-beta.3.\n";
    assert_eq!(count(&format!("{block}{mark}{other}")), 1, "other version");
    for published in ["0.0.1-beta.1", "0.0.1-alpha.9"] {
        let doc = format!("<!-- needs {published} -->\n");
        assert_eq!(count(&doc), 1, "{published}");
    }
    for later in ["0.0.1-beta.10", "0.0.1-rc.1", "0.0.1", "0.1.0-beta.1"] {
        assert_eq!(count(&format!("<!-- needs {later} -->\n")), 0, "{later}");
    }
}
