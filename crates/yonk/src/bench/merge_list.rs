//! `yonk bench --merges FILE`: replay an explicit list of merges instead of
//! the merge commits in HEAD's history (bead yonk-m0fk). `bench/run.sh
//! --corpus` writes such a file per repo of the agent-PR corpus
//! (`bench/agent-prs/corpus.toml`), whose squash merges have one parent, so a
//! line can name the two sides itself.
//!
//! One merge per line, `#` starts a comment, blank lines are skipped:
//!
//! ```text
//! <merge>                   # a two-parent merge commit: its own parents
//! <merge> <ours> <theirs>   # any commit whose tree is the expected result
//! ```
//!
//! Every name is anything `git rev-parse` takes and is resolved to a full
//! commit id. A bare `<merge>` that is not in the repo, or has other than two
//! parents, fails the whole run with the line number: the list is explicit,
//! so a wrong line is a mistake to fix, not a merge to skip. A three-name line
//! whose commits are missing (an agent-PR head that could not be fetched) is
//! kept as written, so its replay fails and is skipped like any other merge
//! that fails to replay. Merges run in file order; `--limit N` keeps the first
//! N lines.

use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{bail, Context, Result};

use super::replay::{git_cmd, MergeCommit};

/// One line of a merge list, as written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// 1-based line number, for error messages.
    pub line: usize,
    pub merge: String,
    /// `(ours, theirs)`, or `None` to take the merge commit's own parents.
    pub parents: Option<(String, String)>,
}

/// Parse a merge list; `file` names it in error messages.
pub fn parse(text: &str, file: &str) -> Result<Vec<Entry>> {
    let mut out = Vec::new();
    for (i, raw) in text.lines().enumerate() {
        let line = i + 1;
        let body = raw.split_once('#').map_or(raw, |(b, _)| b);
        let names: Vec<&str> = body.split_whitespace().collect();
        let entry = match names.as_slice() {
            [] => continue,
            [m] => Entry {
                line,
                merge: (*m).to_owned(),
                parents: None,
            },
            [m, ours, theirs] => Entry {
                line,
                merge: (*m).to_owned(),
                parents: Some(((*ours).to_owned(), (*theirs).to_owned())),
            },
            _ => bail!(
                "{file}:{line}: expected `<merge>` or `<merge> <ours> <theirs>`, found {} names",
                names.len()
            ),
        };
        for name in names {
            // `git rev-parse` would take these as options, not revisions.
            if name.starts_with('-') {
                bail!("{file}:{line}: `{name}` is not a commit name");
            }
        }
        out.push(entry);
    }
    Ok(out)
}

/// Read the merge list at `path` and resolve it in the repo at `repo`.
pub fn load(repo: &Path, path: &Path, limit: Option<usize>) -> Result<Vec<MergeCommit>> {
    let text = std::fs::read_to_string(path)
        .with_context(|| format!("reading the merge list {}", path.display()))?;
    let file = path.display().to_string();
    let mut entries = parse(&text, &file)?;
    if let Some(n) = limit {
        entries.truncate(n);
    }
    resolve(repo, &entries, &file)
}

/// Turn `entries` into the merges to replay: full commit ids, and the parents
/// of each bare merge. Errors name `file` and the line.
pub fn resolve(repo: &Path, entries: &[Entry], file: &str) -> Result<Vec<MergeCommit>> {
    let mut names: Vec<&str> = Vec::new();
    for e in entries {
        names.push(&e.merge);
        if let Some((o, t)) = &e.parents {
            names.push(o);
            names.push(t);
        }
    }
    let ids = commit_ids(repo, &names)?;
    let id = |name: &str| ids.get(name).cloned();

    let bare: Vec<String> = entries
        .iter()
        .filter(|e| e.parents.is_none())
        .map(|e| {
            id(&e.merge).with_context(|| {
                format!(
                    "{file}:{}: no commit `{}` in this repository",
                    e.line, e.merge
                )
            })
        })
        .collect::<Result<_>>()?;
    let parents = parents_of(repo, &bare)?;

    let mut seen: HashMap<String, usize> = HashMap::new();
    let mut out = Vec::with_capacity(entries.len());
    for e in entries {
        let m = match &e.parents {
            Some((o, t)) => MergeCommit {
                commit: id(&e.merge).unwrap_or_else(|| e.merge.clone()),
                parent1: id(o).unwrap_or_else(|| o.clone()),
                parent2: id(t).unwrap_or_else(|| t.clone()),
            },
            None => {
                // Resolved above, or the run already failed.
                let commit = id(&e.merge).unwrap_or_else(|| e.merge.clone());
                match parents.get(&commit).map(Vec::as_slice) {
                    Some([p1, p2]) => MergeCommit {
                        commit,
                        parent1: p1.clone(),
                        parent2: p2.clone(),
                    },
                    other => bail!(
                        "{file}:{}: `{}` has {} parents, not 2; name the two sides: `<merge> <ours> <theirs>`",
                        e.line,
                        e.merge,
                        other.map_or(0, <[String]>::len)
                    ),
                }
            }
        };
        if let Some(first) = seen.insert(m.commit.clone(), e.line) {
            bail!(
                "{file}:{}: merge `{}` is already listed on line {first}",
                e.line,
                e.merge
            );
        }
        out.push(m);
    }
    Ok(out)
}

/// Full commit ids of the names git can resolve to a commit; names it can't
/// (missing, ambiguous, not a commit) are absent from the map.
fn commit_ids(repo: &Path, names: &[&str]) -> Result<HashMap<String, String>> {
    let mut map = HashMap::new();
    if names.is_empty() {
        return Ok(map);
    }
    let mut input = String::new();
    for n in names {
        input.push_str(n);
        input.push_str("^{commit}\n");
    }
    let mut cmd = git_cmd(repo, None);
    cmd.args(["cat-file", "--batch-check=%(objectname) %(objecttype)"]);
    let out = run_piped(&mut cmd, input.into_bytes(), "resolving the merge list")?;
    let text = String::from_utf8_lossy(&out);
    // One output line per input line, in order: "<id> commit", or
    // "<name> missing" / "<name> ambiguous".
    for (name, line) in names.iter().zip(text.lines()) {
        if let Some((oid, "commit")) = line.split_once(' ') {
            if is_object_id(oid) {
                map.insert((*name).to_owned(), oid.to_owned());
            }
        }
    }
    Ok(map)
}

/// Each commit's parents, for full commit ids that exist.
fn parents_of(repo: &Path, commits: &[String]) -> Result<HashMap<String, Vec<String>>> {
    let mut map = HashMap::new();
    if commits.is_empty() {
        return Ok(map);
    }
    let mut cmd = git_cmd(repo, None);
    cmd.args(["rev-list", "--no-walk=unsorted", "--parents", "--stdin"]);
    let input = commits.iter().fold(String::new(), |mut s, c| {
        s.push_str(c);
        s.push('\n');
        s
    });
    let out = run_piped(
        &mut cmd,
        input.into_bytes(),
        "reading the listed merges' parents",
    )?;
    for line in String::from_utf8_lossy(&out).lines() {
        let mut it = line.split_whitespace();
        if let Some(c) = it.next() {
            map.insert(c.to_owned(), it.map(str::to_owned).collect());
        }
    }
    Ok(map)
}

fn is_object_id(s: &str) -> bool {
    matches!(s.len(), 40 | 64) && s.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Run `cmd` with `input` on stdin, written from another thread so a long
/// list can't deadlock against git's output; fail unless it exits 0.
fn run_piped(cmd: &mut Command, input: Vec<u8>, what: &str) -> Result<Vec<u8>> {
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("{what}: running git"))?;
    let mut stdin = child.stdin.take().context("git's stdin")?;
    let writer = std::thread::spawn(move || stdin.write_all(&input));
    let out = child
        .wait_with_output()
        .with_context(|| format!("{what}: waiting for git"))?;
    let written = writer.join();
    if !out.status.success() {
        bail!("{what}: {}", String::from_utf8_lossy(&out.stderr).trim());
    }
    match written {
        Ok(r) => r.with_context(|| format!("{what}: writing to git"))?,
        Err(_) => bail!("{what}: writing to git failed"),
    }
    Ok(out.stdout)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(line: usize, merge: &str, parents: Option<(&str, &str)>) -> Entry {
        Entry {
            line,
            merge: merge.to_owned(),
            parents: parents.map(|(o, t)| (o.to_owned(), t.to_owned())),
        }
    }

    #[test]
    fn parses_bare_and_three_name_lines() {
        let text = "# agent PRs\n\nabc123\n  def456 aaa bbb  # squash\n\t\nfff\n";
        assert_eq!(
            parse(text, "m.txt").unwrap(),
            vec![
                e(3, "abc123", None),
                e(4, "def456", Some(("aaa", "bbb"))),
                e(6, "fff", None),
            ]
        );
    }

    #[test]
    fn rejects_bad_lines_with_their_number() {
        for (text, want) in [
            ("abc\nx y\n", "m.txt:2: expected"),
            ("a b c d\n", "m.txt:1: expected"),
            ("ok\n\n--all\n", "m.txt:3: `--all` is not a commit name"),
            ("a -b c\n", "m.txt:1: `-b` is not a commit name"),
        ] {
            let err = parse(text, "m.txt").unwrap_err().to_string();
            assert!(err.contains(want), "{text:?}: {err}");
        }
    }

    #[test]
    fn empty_list_is_empty() {
        assert_eq!(parse("", "m").unwrap(), vec![]);
        assert_eq!(parse("# nothing\n\n", "m").unwrap(), vec![]);
    }

    #[test]
    fn object_ids() {
        assert!(is_object_id(&"a".repeat(40)));
        assert!(is_object_id(&"0".repeat(64)));
        assert!(!is_object_id("abc"));
        assert!(!is_object_id(&"g".repeat(40)));
    }
}
