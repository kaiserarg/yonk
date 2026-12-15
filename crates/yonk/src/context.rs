//! `yonk context <path>::<entity> [--json]`: what
//! an agent needs to edit one function safely, in one call: the entity's
//! source, one line per caller (`path::entity  line: text`), then the tests
//! that reach it. Bead yonk-5ns.15.
//!
//! Reuses `yonk show` (outline, lookup, same-file callers) and the
//! `yonk verify` test map ([`TestMap`]): cross-file callers are the map's
//! direct dependents of the entity, narrowed to the entities whose text
//! mentions it (a call for functions and methods); the tests are the ones
//! the map says reach it. The map's scans are cached, so no file is parsed
//! twice beyond what `show` and `verify` already do.
//!
//! One record per line, so the global `--budget <tokens>` (bytes / 4) cuts
//! it on a line boundary and its `--cursor` prints the rest
//! ([`crate::agent_out`]).
//! Exit codes: 0 shown, 1 no such entity or an error, 2 ambiguous name.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{anyhow, bail, Context, Result};
use clap::Args;
use serde_json::{json, Value};
use yonk_core::verify::{ChangedEntity, TestFile, TestMap};
use yonk_core::{EntityKind, Language};

use crate::outline::{self, Item, Outline};
use crate::show::{self, Lookup};

const EXIT_MISSING: u8 = 1;
const EXIT_AMBIGUOUS: u8 = 2;
/// The test map's name for a file's top-level code.
const MODULE: &str = "<module>";

#[derive(Args, Debug)]
pub struct ContextArgs {
    /// `<path>::<name>` or `<path>::<Class>.<member>`, as for `yonk show`.
    pub target: String,
    /// Print the context as JSON.
    #[arg(long)]
    pub json: bool,
}

/// One entity that uses the target.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Caller {
    path: String,
    entity: String,
    line: usize,
    text: String,
}

/// One output line.
enum Unit {
    Header(String),
    Source(String),
    Caller(Caller),
    Test(TestFile),
}

pub fn run(args: ContextArgs) -> Result<ExitCode> {
    match context(&args) {
        Ok(code) => Ok(code),
        Err(err) => {
            eprintln!("yonk context: {err:#}");
            Ok(ExitCode::from(EXIT_MISSING))
        }
    }
}

fn context(args: &ContextArgs) -> Result<ExitCode> {
    let (path, name) = args
        .target
        .split_once("::")
        .filter(|(p, n)| !p.is_empty() && !n.is_empty())
        .ok_or_else(|| anyhow!("expected <path>::<entity>, got `{}`", args.target))?;
    let src = outline::load(path, None)?;
    let lang = Language::from_path(Path::new(path));
    let outline = outline::outline(lang, &src);
    let items = match &outline {
        Outline::Entities { items, .. } => items,
        Outline::Unsupported { .. } => {
            bail!("{path}: unsupported language, no entities (read the file instead)")
        }
        Outline::Unparsed { error, .. } => bail!("{path}: {error}, no entities"),
    };
    let all = show::flat(items);
    let found = match show::lookup(&all, name) {
        Lookup::Found(item) => item,
        Lookup::Ambiguous(candidates) => {
            eprintln!("yonk context: `{name}` is ambiguous in {path}; use one of:");
            for c in candidates {
                eprintln!("  {path}::{}  ({})", c.name, c.label);
            }
            return Ok(ExitCode::from(EXIT_AMBIGUOUS));
        }
        Lookup::Missing => {
            eprintln!("yonk context: no entity `{name}` in {path}");
            eprintln!("hint: `yonk outline {path}` lists every entity");
            return Ok(ExitCode::from(EXIT_MISSING));
        }
    };

    let (root, rel) = locate(path)?;
    let map = match TestMap::build_cached(&root) {
        Ok(map) => Some(map),
        Err(err) => {
            eprintln!("yonk context: test map unavailable ({err}); same-file callers only");
            None
        }
    };

    let mut callers = same_file_callers(lang, items, &all, found, &src, &rel);
    if let Some(map) = &map {
        callers.extend(other_callers(map, &root, &rel, found));
    }
    let tests = map.as_ref().map(|m| {
        m.affected(&[ChangedEntity::entity(rel.clone(), found.name.clone())])
            .tests
    });

    let git_bytes = git_bytes(&src, &callers, tests.as_deref());
    let units = units(path, found, &src, callers, tests);
    let out = if args.json {
        format!(
            "{}\n",
            crate::json_out::stamp("context", to_json(path, found, &units))
        )
    } else {
        let mut out = String::new();
        for u in &units {
            out.push_str(&render(u));
            out.push('\n');
        }
        out
    };
    print!("{out}");
    crate::stats_cmd::record_view("context", out.len(), git_bytes);
    Ok(ExitCode::SUCCESS)
}

/// What an agent would read with git instead (the tokens-saved meter): the
/// whole file, a `git grep -n` line per caller, and a `git grep -l` line per
/// test file that reaches the entity.
fn git_bytes(src: &str, callers: &[Caller], tests: Option<&[TestFile]>) -> u64 {
    use yonk_core::stats;
    let grep = stats::git_grep_bytes(
        callers
            .iter()
            .map(|c| (c.path.as_str(), c.line, c.text.as_str())),
    );
    let tests: u64 = tests
        .unwrap_or_default()
        .iter()
        .map(|t| t.path.len() as u64 + 1)
        .sum();
    stats::git_file_bytes(src) + grep + tests
}

/// The repository root (the current directory outside git) and `path`
/// relative to it, with `/` separators.
fn locate(path: &str) -> Result<(PathBuf, String)> {
    let cwd = std::env::current_dir().context("reading the current directory")?;
    let root = crate::gitread::git(&cwd, &["rev-parse", "--show-toplevel"])
        .map(|t| PathBuf::from(t.trim()))
        .unwrap_or_else(|_| cwd.clone());
    let root = root.canonicalize().unwrap_or(root);
    let abs = cwd.join(path);
    let abs = abs.canonicalize().unwrap_or(abs);
    let rel = abs
        .strip_prefix(&root)
        .with_context(|| format!("{path} is outside the repository"))?;
    Ok((root, rel.to_string_lossy().replace('\\', "/")))
}

/// Callers in the target's own file, from `yonk show --with-callers`.
fn same_file_callers(
    lang: Option<Language>,
    items: &[Item],
    all: &[&Item],
    target: &Item,
    src: &str,
    rel: &str,
) -> Vec<Caller> {
    let (word, call) = word(target);
    show::callers(lang, items, target, src)
        .into_iter()
        .filter_map(|name| {
            let item = all.iter().find(|i| i.name == name)?;
            let (line, text) = first_mention(src, item, word, call)
                .unwrap_or_else(|| (item.start, first_line(src, item)));
            Some(Caller {
                path: rel.to_string(),
                entity: name,
                line,
                text,
            })
        })
        .collect()
}

/// Callers in other files: the test map's direct dependents of the target,
/// narrowed to the entities whose text mentions it.
fn other_callers(map: &TestMap, root: &Path, rel: &str, target: &Item) -> Vec<Caller> {
    let (word, call) = word(target);
    let mut by_file: BTreeMap<String, Vec<String>> = BTreeMap::new();
    for (path, symbol) in map.dependents(rel, &target.name) {
        if path != rel {
            by_file.entry(path).or_default().push(symbol);
        }
    }
    let mut out = Vec::new();
    for (path, symbols) in by_file {
        let Ok(src) = std::fs::read_to_string(root.join(&path)) else {
            continue;
        };
        let Outline::Entities { items, .. } =
            outline::outline(Language::from_path(Path::new(&path)), &src)
        else {
            continue;
        };
        let all = show::flat(&items);
        let mut found = false;
        for symbol in symbols.iter().filter(|s| s.as_str() != MODULE) {
            // The symbol's top-level entity and its members (Go methods
            // `T.M` are top-level entities of their own).
            let prefix = format!("{symbol}.");
            for item in all
                .iter()
                .filter(|i| i.name == *symbol || i.name.starts_with(&prefix))
            {
                // A class counts through its members, not its whole text.
                if !item.members.is_empty() {
                    let header = item.bytes.start..item.members[0].bytes.start;
                    if let Some((line, text)) = mention_in(&src, header, word, call) {
                        out.push(caller(&path, &item.name, line, text));
                        found = true;
                    }
                    continue;
                }
                if let Some((line, text)) = first_mention(&src, item, word, call) {
                    out.push(caller(&path, &item.name, line, text));
                    found = true;
                }
            }
        }
        // Top-level code, when no entity of the file accounts for the use.
        if !found && symbols.iter().any(|s| s == MODULE) {
            if let Some((line, text)) = module_mention(&src, &items, word, call) {
                out.push(caller(&path, MODULE, line, text));
            }
        }
    }
    out
}

fn caller(path: &str, entity: &str, line: usize, text: String) -> Caller {
    Caller {
        path: path.to_string(),
        entity: entity.to_string(),
        line,
        text,
    }
}

/// The name a use of `target` spells, and whether it must be a call.
fn word(target: &Item) -> (&str, bool) {
    (
        show::last_part(&target.name),
        matches!(target.kind, EntityKind::Function | EntityKind::Method),
    )
}

fn first_mention(src: &str, item: &Item, word: &str, call: bool) -> Option<(usize, String)> {
    mention_in(src, item.bytes.clone(), word, call)
}

/// The first line in byte range `range` of `src` that mentions `word`, with
/// its 1-based line number and trimmed text.
fn mention_in(
    src: &str,
    range: std::ops::Range<usize>,
    word: &str,
    call: bool,
) -> Option<(usize, String)> {
    let text = src.get(range.clone())?;
    let first = src.get(..range.start)?.matches('\n').count() + 1;
    (first..)
        .zip(text.split_inclusive('\n'))
        .find(|(_, l)| show::mentions(Some(l), word, call))
        .map(|(line, l)| (line, l.trim().to_string()))
}

/// The first line outside every entity (imports included) that mentions
/// `word`.
fn module_mention(src: &str, items: &[Item], word: &str, call: bool) -> Option<(usize, String)> {
    for (i, l) in src.lines().enumerate() {
        let n = i + 1;
        if items.iter().any(|it| it.start <= n && n <= it.end) {
            continue;
        }
        if show::mentions(Some(l), word, call) {
            return Some((n, l.trim().to_string()));
        }
    }
    None
}

fn first_line(src: &str, item: &Item) -> String {
    src.get(item.bytes.clone())
        .and_then(|t| t.lines().next())
        .unwrap_or("")
        .trim()
        .to_string()
}

/// The whole output as lines: header and source, callers, tests.
fn units(
    path: &str,
    found: &Item,
    src: &str,
    callers: Vec<Caller>,
    tests: Option<Vec<TestFile>>,
) -> Vec<Unit> {
    let mut out = vec![Unit::Header(format!(
        "# {path}:{}-{} {} {}",
        found.start, found.end, found.label, found.name
    ))];
    let text = src.get(found.bytes.clone()).unwrap_or("");
    out.extend(text.lines().map(|l| Unit::Source(l.to_string())));
    if callers.is_empty() {
        out.push(Unit::Header("# callers: none".into()));
    } else {
        out.push(Unit::Header(format!("# callers ({})", callers.len())));
        out.extend(callers.into_iter().map(Unit::Caller));
    }
    match tests {
        None => out.push(Unit::Header(
            "# tests: unknown (test map unavailable)".into(),
        )),
        Some(t) if t.is_empty() => out.push(Unit::Header("# tests: none reach it".into())),
        Some(t) => {
            out.push(Unit::Header(format!("# tests ({})", t.len())));
            out.extend(t.into_iter().map(Unit::Test));
        }
    }
    out
}

fn render(u: &Unit) -> String {
    match u {
        Unit::Header(h) => h.clone(),
        Unit::Source(l) => l.clone(),
        Unit::Caller(c) => format!("{}::{}  {}: {}", c.path, c.entity, c.line, c.text),
        Unit::Test(t) => format!("{}  {}", t.path, framework(t)),
    }
}

fn framework(t: &TestFile) -> String {
    serde_json::to_value(t.framework)
        .ok()
        .and_then(|v| v.as_str().map(str::to_string))
        .unwrap_or_default()
}

fn to_json(path: &str, found: &Item, units: &[Unit]) -> Value {
    let mut source = String::new();
    let mut callers = Vec::new();
    let mut tests = Vec::new();
    for u in units {
        match u {
            Unit::Header(_) => {}
            Unit::Source(l) => {
                source.push_str(l);
                source.push('\n');
            }
            Unit::Caller(c) => callers.push(json!({
                "path": c.path,
                "entity": c.entity,
                "line": c.line,
                "text": c.text,
            })),
            Unit::Test(t) => tests.push(json!({
                "path": t.path,
                "framework": framework(t),
            })),
        }
    }
    json!({
        "path": path,
        "name": found.name,
        "kind": found.label,
        "start": found.start,
        "end": found.end,
        "source": source,
        "callers": callers,
        "tests": tests,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mention_in_reports_line_numbers() {
        let src = "a\nb = add(1)\nc\n";
        assert_eq!(
            mention_in(src, 0..src.len(), "add", true),
            Some((2, "b = add(1)".to_string()))
        );
        assert_eq!(mention_in(src, 4..src.len(), "add", true).unwrap().0, 2);
        assert_eq!(mention_in(src, 0..2, "add", true), None);
    }
}
