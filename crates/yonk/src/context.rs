//! `yonk context <path>::<entity> [--json]`: what
//! an agent needs to edit one function safely, in one call: the entity's
//! source, one line per caller (`path::entity  line: text`), then the tests
//! that reach it. Bead yonk-5ns.15.
//!
//! Reuses `yonk show` (outline, lookup) and the `yonk verify` test map
//! ([`TestMap`]). A caller is an entity whose code uses the target's name (a
//! call for functions and methods), wherever in the file its identifier
//! nodes are, so comments, strings and definitions don't count; top-level
//! code is `<module>`. In other files only the map's direct dependents of
//! the target count, and a name imported `as` another is followed. The tests
//! are the ones the map says reach it. The map's scans are cached; a file is
//! parsed again only for its outline and for each name looked up in it.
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
use yonk_core::checks::identifier_offsets;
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
    let found = match show::lookup(lang, &all, name) {
        Lookup::Found(item) => item,
        Lookup::Ambiguous(candidates) => {
            eprintln!("yonk context: `{name}` is ambiguous in {path}; use one of:");
            for c in candidates {
                eprintln!("  {path}::{}  ({})", c.printed(), c.label);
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

    let (callers, tests) = collect(map.as_ref(), &root, &rel, lang, items, found, &src);
    let git_bytes = git_bytes(&src, &callers, tests.as_deref());
    let out = output(path, found, &src, callers, tests, args.json);
    print!("{out}");
    crate::stats_cmd::record_view("context", out.len(), git_bytes);
    Ok(ExitCode::SUCCESS)
}

/// The callers of `found`, an entity of the file at `rel` (its own file's
/// first), and the tests that reach it (`None` without a map).
fn collect(
    map: Option<&TestMap>,
    root: &Path,
    rel: &str,
    lang: Option<Language>,
    items: &[Item],
    found: &Item,
    src: &str,
) -> (Vec<Caller>, Option<Vec<TestFile>>) {
    let mut callers = same_file_callers(lang, items, found, src, rel);
    if let Some(map) = map {
        callers.extend(other_callers(map, root, rel, found));
    }
    let tests = map.map(|m| {
        m.affected(&[ChangedEntity::entity(rel, found.name.clone())])
            .tests
    });
    (callers, tests)
}

/// What the command prints.
fn output(
    path: &str,
    found: &Item,
    src: &str,
    callers: Vec<Caller>,
    tests: Option<Vec<TestFile>>,
    json: bool,
) -> String {
    let units = units(path, found, src, callers, tests);
    if json {
        return format!(
            "{}\n",
            crate::json_out::stamp("context", to_json(path, found, src, &units))
        );
    }
    let mut out = String::new();
    for u in &units {
        out.push_str(&render(u));
        out.push('\n');
    }
    out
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

/// Callers in the target's own file.
fn same_file_callers(
    lang: Option<Language>,
    items: &[Item],
    target: &Item,
    src: &str,
    rel: &str,
) -> Vec<Caller> {
    let (word, call) = word(target);
    let uses = uses(lang, src, items, &[word], call);
    let by = owners(items, &uses, Some(target));
    let mut out = Vec::new();
    for (item, uses) in &by.items {
        out.extend(caller(rel, item.printed(), src, uses, target));
    }
    // A type or constant is often mentioned at the top level (`export { T }`):
    // only calls are worth a line.
    if call {
        out.extend(caller(rel, MODULE, src, &by.module, target));
    }
    out
}

/// Callers in other files: the test map's direct dependents of the target,
/// narrowed to the entities whose code uses it.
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
        let lang = Language::from_path(Path::new(&path));
        let Outline::Entities { items, .. } = outline::outline(lang, &src) else {
            continue;
        };
        let aliases = aliases(&src, word);
        let mut names = vec![word];
        names.extend(aliases.iter().map(String::as_str));
        let uses = uses(lang, &src, &items, &names, call);
        let by = owners(&items, &uses, None);
        let before = out.len();
        for (item, uses) in &by.items {
            if symbols.iter().any(|s| belongs(&item.name, s)) {
                out.extend(caller(&path, item.printed(), &src, uses, target));
            }
        }
        // Top-level code: every call, but a mere mention only when no entity
        // of the file accounts for the use.
        if (call || out.len() == before) && symbols.iter().any(|s| s == MODULE) {
            out.extend(caller(&path, MODULE, &src, &by.module, target));
        }
    }
    out
}

/// Whether the entity `name` is the map's `symbol` or a member of it. The map
/// cuts a top-level name at its first `.`, `#` or space (`test('case a')` is
/// `test('case`).
fn belongs(name: &str, symbol: &str) -> bool {
    let cut = |stops: &[char]| name.split(stops).next() == Some(symbol);
    name == symbol
        || cut(&['#'])
        || cut(&['.', '#', ' '])
        || name
            .strip_prefix(symbol)
            .is_some_and(|rest| rest.starts_with('.'))
}

/// The caller `entity`, on the line of the best of its `uses`: a function is
/// called by its bare name and a method through a receiver when there is a
/// choice, else the first use counts. `None` without a use.
fn caller(path: &str, entity: &str, src: &str, uses: &[Use], target: &Item) -> Option<Caller> {
    let method = target.kind == EntityKind::Method;
    let best = uses
        .iter()
        .find(|u| u.dotted == method)
        .or_else(|| uses.first())?;
    let (head, tail) = src.split_at_checked(best.at)?;
    let start = head.rfind('\n').map_or(0, |i| i + 1);
    let end = tail.find('\n').map_or(src.len(), |i| best.at + i);
    Some(Caller {
        path: path.to_string(),
        entity: entity.to_string(),
        line: head.matches('\n').count() + 1,
        text: src.get(start..end)?.trim().to_string(),
    })
}

/// The name a use of `target` spells, and whether it must be a call.
fn word(target: &Item) -> (&str, bool) {
    (
        target.word(),
        matches!(target.kind, EntityKind::Function | EntityKind::Method),
    )
}

/// One use of a name.
#[derive(Debug, Clone, Copy)]
struct Use {
    /// Byte offset of the name.
    at: usize,
    /// Reached through a receiver or a namespace (`x.name`).
    dotted: bool,
}

/// Every use in `src` of one of `names`, in order: identifier nodes, or whole
/// words where there is no syntax tree. With `call`, only the ones called,
/// not the ones defined; without, every mention but an import.
fn uses(lang: Option<Language>, src: &str, items: &[Item], names: &[&str], call: bool) -> Vec<Use> {
    let mut out = Vec::new();
    for &name in names {
        if name.is_empty() || !src.contains(name) {
            continue;
        }
        let offsets = lang
            .and_then(|l| identifier_offsets(l, src, name))
            .unwrap_or_else(|| word_offsets(src, name));
        let all: Vec<Use> = offsets
            .into_iter()
            .map(|at| Use {
                at,
                dotted: src
                    .get(..at)
                    .map(str::trim_end)
                    .is_some_and(|h| h.ends_with('.') && !h.ends_with("..")),
            })
            .collect();
        if !call {
            // An import only makes the name available.
            let imported = |u: &Use| {
                items
                    .iter()
                    .any(|i| i.kind == EntityKind::Import && i.bytes.contains(&u.at))
            };
            out.extend(all.into_iter().filter(|u| !imported(u)));
            continue;
        }
        // A member has no keyword before its name (`add(x) {}`): its first
        // plain use is its definition.
        let defined: Vec<usize> = show::flat(items)
            .into_iter()
            .filter(|i| defines(i.cs.as_ref().map_or(&i.name, |c| &c.word), name))
            .filter_map(|i| {
                all.iter()
                    .find(|u| {
                        let decorator = src.get(..u.at).is_some_and(|h| h.ends_with('@'));
                        i.bytes.contains(&u.at) && !u.dotted && !decorator
                    })
                    .map(|u| u.at)
            })
            .collect();
        out.extend(all.into_iter().filter(|u| {
            src.split_at_checked(u.at).is_some_and(|(head, tail)| {
                tail.get(name.len()..).is_some_and(|t| called(lang, t))
                    && !after_definer(lang, head)
                    && !defined.contains(&u.at)
            })
        }));
    }
    out.sort_by_key(|u| u.at);
    out
}

/// Whether the entity `entity` (`C.add`, `C.add#2`, `C.get add`) is named
/// `name`.
fn defines(entity: &str, name: &str) -> bool {
    let last = show::last_part(entity);
    let last = last.split('#').next().unwrap_or(last);
    let bare = ["get ", "set "].iter().find_map(|p| last.strip_prefix(p));
    bare.unwrap_or(last) == name
}

/// Whether the text `head` ends in the keyword that defines the name after it.
fn after_definer(lang: Option<Language>, head: &str) -> bool {
    let head = head.trim_end();
    let ends = |head: &str, keyword: &str| {
        head.strip_suffix(keyword)
            .is_some_and(|h| !h.ends_with(is_ident))
    };
    match lang {
        Some(Language::TypeScript | Language::Tsx | Language::JavaScript) => ends(
            head.strip_suffix('*').unwrap_or(head).trim_end(),
            "function",
        ),
        Some(Language::Python) => ends(head, "def"),
        _ => ends(head, "func") || ends(head, "fn"),
    }
}

/// Whether `after`, the text that follows a name, calls it: `(`, and in
/// TypeScript and JavaScript also `?.(`, `!(` and `<T>(`.
fn called(lang: Option<Language>, after: &str) -> bool {
    let mut after = after.trim_start();
    let typed = matches!(lang, Some(Language::TypeScript | Language::Tsx));
    // `f<T>(`, which C# writes too.
    let generic = typed || lang.is_some_and(|l| l.name() == "csharp");
    if typed || lang == Some(Language::JavaScript) {
        after = after.strip_prefix("?.").unwrap_or(after).trim_start();
    }
    if typed {
        after = after.strip_prefix('!').unwrap_or(after).trim_start();
    }
    if generic && after.starts_with('<') {
        after = after_type_args(after).unwrap_or(after).trim_start();
    }
    after.starts_with('(')
}

/// The text after the `<...>` that `text` starts with. `None` if it doesn't
/// close soon or is a comparison.
fn after_type_args(text: &str) -> Option<&str> {
    const MAX_CHARS: usize = 4096;
    let mut depth = 0usize;
    let mut last = ' ';
    for (i, c) in text.char_indices().take(MAX_CHARS) {
        match c {
            '<' => depth += 1,
            '>' if last != '=' => {
                depth = depth.checked_sub(1)?;
                if depth == 0 {
                    return text.get(i + 1..);
                }
            }
            '&' | '|' if last == c => return None,
            _ => {}
        }
        last = c;
    }
    None
}

/// Uses by the entity they are in.
struct Owners<'a> {
    /// In source order, only entities with a use.
    items: Vec<(&'a Item, Vec<Use>)>,
    /// Outside every entity.
    module: Vec<Use>,
}

/// Give each use to the innermost entity it is in. A use in `target` or in a
/// member of it is not a caller's. An entity's range is whole lines, so
/// entities that share a line share its uses.
fn owners<'a>(items: &'a [Item], uses: &[Use], target: Option<&Item>) -> Owners<'a> {
    // Each entity, and whether it is (in) the target. Imports are top-level
    // code.
    let mut all: Vec<(&Item, bool)> = Vec::new();
    for item in items.iter().filter(|i| i.kind != EntityKind::Import) {
        let is = |i: &Item| target.is_some_and(|t| std::ptr::eq(t, i));
        all.push((item, is(item)));
        all.extend(item.members.iter().map(|m| (m, is(item) || is(m))));
    }
    let mut found: Vec<Vec<Use>> = vec![Vec::new(); all.len()];
    let mut module = Vec::new();
    for &u in uses {
        // Smallest first; on a tie, a member rather than its class.
        let size = |i: &Item| (i.bytes.len(), !i.members.is_empty());
        let holds = |i: &Item| i.bytes.contains(&u.at);
        let Some(least) = all
            .iter()
            .filter(|(i, _)| holds(i))
            .map(|(i, _)| size(i))
            .min()
        else {
            module.push(u);
            continue;
        };
        for ((item, skip), found) in all.iter().zip(&mut found) {
            if !skip && holds(item) && size(item) == least {
                found.push(u);
            }
        }
    }
    Owners {
        items: all
            .into_iter()
            .map(|(item, _)| item)
            .zip(found)
            .filter(|(_, uses)| !uses.is_empty())
            .collect(),
        module,
    }
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// Byte offsets of `word` as a whole identifier in the text of `src`.
fn word_offsets(src: &str, word: &str) -> Vec<usize> {
    if word.is_empty() {
        return Vec::new();
    }
    src.match_indices(word)
        .map(|(at, _)| at)
        .filter(|&at| {
            let before = src.get(..at).and_then(|t| t.chars().next_back());
            let after = src.get(at + word.len()..).and_then(|t| t.chars().next());
            !before.is_some_and(is_ident) && !after.is_some_and(is_ident)
        })
        .collect()
}

/// The names `src` imports `word` under: `import { word as x }`,
/// `from m import word as x`, `const { word: x } = require("m")`. Only extra
/// names to look for, so a text scan will do.
fn aliases(src: &str, word: &str) -> Vec<String> {
    let mut out: Vec<String> = word_offsets(src, word)
        .into_iter()
        .filter_map(|at| alias(src.get(..at)?, src.get(at + word.len()..)?))
        .filter(|name| *name != word)
        .map(str::to_string)
        .collect();
    out.sort();
    out.dedup();
    out
}

/// The local name of an imported name with `head` before it and `tail` after.
fn alias<'a>(head: &str, tail: &'a str) -> Option<&'a str> {
    let tail = tail.trim_start();
    let ident = |t: &'a str| {
        let t = t.trim_start();
        let name = t.split(|c| !is_ident(c)).next()?;
        (!name.is_empty()).then(|| (name, &t[name.len()..]))
    };
    if let Some(rest) = tail.strip_prefix("as").filter(|r| !r.starts_with(is_ident)) {
        // Nothing but other imported names back to the `import` keyword.
        let list = head
            .rsplit(|c: char| !(is_ident(c) || c.is_whitespace() || ",({\\".contains(c)))
            .next()?;
        let import = list.split(|c| !is_ident(c)).any(|w| w == "import");
        return ident(rest).filter(|_| import).map(|(name, _)| name);
    }
    let (name, rest) = ident(tail.strip_prefix(':')?)?;
    let (names, value) = rest.split_once('}')?;
    let value = value.trim_start().strip_prefix('=')?.trim_start();
    let value = value.strip_prefix("await").unwrap_or(value).trim_start();
    let load = ["require", "import"]
        .iter()
        .find_map(|p| value.strip_prefix(p))?;
    let plain = |c: char| is_ident(c) || c.is_whitespace() || ",:.".contains(c);
    (load.trim_start().starts_with('(') && names.chars().all(plain)).then_some(name)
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
        found.start,
        found.end,
        found.label,
        found.printed()
    ))];
    let text = src.get(found.bytes.clone()).unwrap_or("");
    // Not `lines()`, which drops the `\r` of a CRLF file.
    let text = text.strip_suffix('\n').unwrap_or(text);
    out.extend(text.split('\n').map(|l| Unit::Source(l.to_string())));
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

fn to_json(path: &str, found: &Item, src: &str, units: &[Unit]) -> Value {
    let mut callers = Vec::new();
    let mut tests = Vec::new();
    for u in units {
        match u {
            Unit::Header(_) | Unit::Source(_) => {}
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
    let mut out = json!({
        "path": path,
        "name": found.name,
        "kind": found.label,
        "start": found.start,
        "end": found.end,
        "source": src.get(found.bytes.clone()).unwrap_or(""),
        "callers": callers,
        "tests": tests,
    });
    // As in `show`: the name to print, where it isn't the key.
    if found.display != found.name && found.cs.is_none() {
        out["display"] = json!(found.display);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    /// `path::entity line` per caller of `name` in the first of `files`.
    fn callers(files: &[(&str, &str)], name: &str) -> Vec<String> {
        let dir = TempDir::new("context");
        for (path, text) in files {
            std::fs::write(dir.join(path), text).unwrap();
        }
        let map = TestMap::build(&dir, None).unwrap();
        let (rel, src) = files[0];
        let lang = Language::from_path(Path::new(rel));
        let Outline::Entities { items, .. } = outline::outline(lang, src) else {
            panic!("{rel} has no outline");
        };
        let all = show::flat(&items);
        let found = all.iter().find(|i| i.name == name).expect(name);
        let (callers, _) = collect(Some(&map), &dir, rel, lang, &items, found, src);
        callers
            .iter()
            .map(|c| format!("{}::{} {}", c.path, c.entity, c.line))
            .collect()
    }

    const TS: &str = "export function add(a) {\n  return a;\n}\n";
    const PY: &str = "def add(a):\n    return a\n";

    /// Bugs the property found, one user file or addition to the target's own
    /// file each.
    #[test]
    fn callers_in_the_same_file() {
        let cases: &[(&str, &[&str])] = &[
            // The line of the call, not of a comment or a string before it.
            (
                "function f() {\n  // add(1)\n  const s = 'add(1)';\n  return add(1);\n}\n",
                &["m.ts::f 7"],
            ),
            // A comment before a call over two lines.
            ("function f() {\n  return add\n  (1);\n}\n", &["m.ts::f 5"]),
            ("function f() {\n  return add?.(1);\n}\n", &["m.ts::f 5"]),
            (
                "function f() {\n  return add<(a: X<1>) => void>(1);\n}\n",
                &["m.ts::f 5"],
            ),
            ("function f(b) {\n  return add < b && b > (1);\n}\n", &[]),
            // A definition is not a call.
            ("class Other {\n  add(a) {\n    return a;\n  }\n}\n", &[]),
            ("class Other { add(a) { return a; } b() {} }\n", &[]),
            // Top-level code, next to an entity that calls too.
            (
                "function f() {\n  return add(1);\n}\nadd(2);\n",
                &["m.ts::f 5", "m.ts::<module> 7"],
            ),
            // The bare call, not another object's method.
            (
                "function f(o) {\n  o.add(1);\n  return [...add(1)];\n}\n",
                &["m.ts::f 6"],
            ),
        ];
        for (more, want) in cases {
            let src = format!("{TS}{more}");
            assert_eq!(callers(&[("m.ts", &src)], "add"), *want, "{more}");
        }
        let src = format!("{PY}class Other:\n    def add(self, a):\n        return a\nadd(1)\n");
        assert_eq!(callers(&[("m.py", &src)], "add"), ["m.py::<module> 6"]);
    }

    #[test]
    fn callers_in_another_file() {
        let cases: &[(&str, &[&str])] = &[
            (
                "import { add as plus } from './m';\nfunction f() {\n  return plus(1);\n}\n",
                &["u.ts::f 3"],
            ),
            (
                "const { add: plus } = require('./m');\nfunction f() {\n  return plus(1);\n}\n",
                &["u.ts::f 3"],
            ),
            // The map cuts a symbol's name at a space.
            (
                "import { add } from './m';\ntest('case a', () => {\n  add(1);\n});\n",
                &["u.ts::test('case a') 3"],
            ),
            (
                "import { add } from './m';\nfunction f() {\n  return add(1);\n}\nadd(2);\n",
                &["u.ts::f 3", "u.ts::<module> 5"],
            ),
        ];
        for (user, want) in cases {
            assert_eq!(
                callers(&[("m.ts", TS), ("u.ts", user)], "add"),
                *want,
                "{user}"
            );
        }
        let user = "from m import (\n    add as plus,\n)\ndef f():\n    return plus(1)\n";
        assert_eq!(
            callers(&[("m.py", PY), ("u.py", user)], "add"),
            ["u.py::f 5"]
        );
    }

    /// A class is used by any mention, but not by an import of it.
    #[test]
    fn users_of_a_class() {
        let class = "export class Calc {\n  a() {\n    return new Calc();\n  }\n}\nexport { Calc as Other };\n";
        for (user, want) in [
            (
                "import { Calc } from './m';\nnew Calc();\n",
                &["u.ts::<module> 2"][..],
            ),
            ("import { Calc } from './m';\n", &[]),
            (
                "import { Calc as C } from './m';\nfunction f(c: C) {}\nnew C();\n",
                &["u.ts::f 2"],
            ),
        ] {
            let files = [("m.ts", class), ("u.ts", user)];
            assert_eq!(callers(&files, "Calc"), want, "{user}");
        }
    }

    #[test]
    fn aliases_come_from_imports_only() {
        for (src, want) in [
            ("import { x, add as plus } from 'm'", &["plus"][..]),
            ("from m import x, add as plus", &["plus"]),
            ("const { add: plus, x } = await import('m')", &["plus"]),
            ("import 'm'; export { add as plus }", &[]),
            ("return (add as any)", &[]),
            ("const o = { add: plus }", &[]),
            ("import { add as", &[]),
            ("import { add assert", &[]),
        ] {
            assert_eq!(aliases(src, "add"), want, "{src}");
        }
    }

    /// Line endings, and a missing final newline, are part of the source.
    #[test]
    fn source_is_exact() {
        let src = "def add(a):\r\n    return a";
        let Outline::Entities { items, .. } = outline::outline(Some(Language::Python), src) else {
            panic!("no outline");
        };
        let text = output("m.py", &items[0], src, vec![], None, false);
        assert!(
            text.contains(&format!("\n{src}\n# callers: none\n")),
            "{text:?}"
        );
        let json: Value =
            serde_json::from_str(&output("m.py", &items[0], src, vec![], None, true)).unwrap();
        assert_eq!(json["source"], src);
    }
}

/// `yonk context` against generated TypeScript and Python repos whose calls
/// to one function or method are known. The model is what the renderer wrote;
/// it uses no helper of the code under test.
///
/// Not generated, because the command gets them wrong today: default imports
/// under another name, renaming re-exports, callbacks (`xs.map(add)`), and a
/// lone `obj.add()` on an unrelated object (listed).
#[cfg(test)]
mod property {
    use std::cell::RefCell;
    use std::collections::{BTreeMap, BTreeSet};

    use proptest::{
        prelude::*,
        sample::Index,
        test_runner::{Config, RngSeed, TestRunner},
    };

    use super::*;
    use crate::test_support::TempDir;

    const CASES: u32 = 256;

    fn config() -> Config {
        let env = Config::default();
        Config {
            cases: match std::env::var_os("PROPTEST_CASES") {
                Some(_) => env.cases,
                None => CASES,
            },
            rng_seed: match env.rng_seed {
                RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
                fixed => fixed,
            },
            failure_persistence: None,
            ..env
        }
    }

    /// How often each interesting case came up, so no test passes vacuously.
    #[derive(Default)]
    struct Counts(RefCell<BTreeMap<String, usize>>);

    impl Counts {
        fn hit(&self, name: impl Into<String>) {
            *self.0.borrow_mut().entry(name.into()).or_default() += 1;
        }

        /// `floor` is for [`CASES`] cases; fewer cases lower it.
        fn at_least(&self, floor: usize, names: impl IntoIterator<Item = String>) {
            let floor = floor * config().cases.min(CASES) as usize / CASES as usize;
            let counts = self.0.borrow();
            for name in names {
                let n = counts.get(&name).copied().unwrap_or(0);
                assert!(n >= floor, "{name}: {n} < {floor} in {counts:#?}");
            }
        }
    }

    /// How a call is written, and where.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Shape {
        /// In a function; through a plain import from another file.
        Plain,
        /// `import { add as plus }`.
        Alias,
        /// `import * as m`, `import m`.
        Namespace,
        /// In a method of another class.
        InMethod,
        /// In a template literal or an f-string.
        Template,
        TopLevel,
        /// In a test case of a test file.
        TestCase,
        /// `add\n(1)`.
        SplitLine,
        /// `this.add(1)` in a sibling method; `Plain` for a function.
        Sibling,
        /// `add?.(1)`; TypeScript only, as is the next.
        Optional,
        /// `add<number>(1)`.
        Generic,
    }
    use Shape::*;
    const SHAPES: [Shape; 11] = [
        Plain, Alias, Namespace, InMethod, Template, TopLevel, TestCase, SplitLine, Sibling,
        Optional, Generic,
    ];

    /// Text that looks like a call of the target and is none.
    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Decoy {
        Text,
        Comment,
        /// A comment above the entity.
        Leading,
        /// `adder(1)`.
        Longer,
        /// `my_add(1)`.
        Suffix,
        /// `other.add(1)` before a bare call.
        Receiver,
        /// Another class, or for a method a function, that defines `add`.
        Definition,
    }
    const DECOYS: [Decoy; 7] = [
        Decoy::Text,
        Decoy::Comment,
        Decoy::Leading,
        Decoy::Longer,
        Decoy::Suffix,
        Decoy::Receiver,
        Decoy::Definition,
    ];

    #[derive(Debug, Clone)]
    struct Step {
        shape: Shape,
        /// 0: the target's own file, where the shape allows it.
        file: usize,
        decoys: Vec<Decoy>,
        /// Whether the call is there, or only its decoys.
        real: bool,
    }

    #[derive(Debug, Clone)]
    struct Plan {
        python: bool,
        method: bool,
        crlf: bool,
        final_newline: bool,
        target_last: bool,
        recursive: bool,
        /// Another module with the same function, and a file that calls it.
        stray: bool,
        steps: Vec<Step>,
    }

    fn plan() -> impl Strategy<Value = Plan> {
        let step = (
            prop::sample::select(&SHAPES[..]),
            0..3usize,
            prop::sample::subsequence(&DECOYS[..], 0..=3),
            prop::bool::weighted(0.8),
        )
            .prop_map(|(shape, file, decoys, real)| Step {
                shape,
                file,
                decoys,
                real,
            });
        (any::<[bool; 7]>(), prop::collection::vec(step, 1..=6)).prop_map(|(b, steps)| Plan {
            python: b[0],
            method: b[1],
            crlf: b[2],
            final_newline: b[3],
            target_last: b[4],
            recursive: b[5],
            stray: b[6],
            steps,
        })
    }

    /// `(path, entity, line, text)`.
    type Row = (String, String, usize, String);

    /// A file being written.
    #[derive(Default)]
    struct Draft {
        imports: BTreeSet<String>,
        body: Vec<String>,
        /// Entity and body line of each call.
        calls: Vec<(String, usize)>,
    }

    impl Draft {
        fn push(&mut self, line: impl Into<String>) {
            self.body.push(line.into());
        }

        /// Write `line`, the first line of a call that `entity` makes.
        fn call(&mut self, entity: &str, line: String) {
            // Top-level code is one caller, on its first call.
            if entity != "<module>" || self.calls.iter().all(|(e, _)| e != entity) {
                self.calls.push((entity.to_string(), self.body.len()));
            }
            self.push(line);
        }
    }

    struct Repo {
        files: BTreeMap<String, String>,
        rel: String,
        name: &'static str,
        source: String,
        callers: Vec<Row>,
        /// Test files that call the target.
        tests: BTreeSet<String>,
    }

    impl Plan {
        fn ext(&self) -> &'static str {
            if self.python {
                "py"
            } else {
                "ts"
            }
        }

        fn shape(&self, step: &Step) -> Shape {
            match step.shape {
                Optional | Generic if self.python => Plain,
                Sibling if !self.method => Plain,
                shape => shape,
            }
        }

        /// The file a step goes in.
        fn path(&self, step: &Step) -> String {
            let (i, ext) = (step.file, self.ext());
            match self.shape(step) {
                Sibling => format!("lib.{ext}"),
                TestCase if self.python => format!("test_u{i}.py"),
                TestCase => format!("u{i}.test.ts"),
                Alias | Namespace => format!("u{i}.{ext}"),
                _ if i == 0 => format!("lib.{ext}"),
                _ => format!("u{i}.{ext}"),
            }
        }

        /// The lines of the target, unindented.
        fn target(&self) -> Vec<String> {
            let recurse = |call: &str| match self.recursive {
                true => format!("{call}(a)"),
                false => "a".to_string(),
            };
            let lines = match (self.python, self.method) {
                (true, true) => [
                    "def add(self, a):".into(),
                    format!("    return {}", recurse("self.add")),
                ]
                .to_vec(),
                (true, false) => [
                    "def add(a):".into(),
                    format!("    return {}", recurse("add")),
                ]
                .to_vec(),
                (false, true) => [
                    "add(a) {".into(),
                    format!("  return {};", recurse("this.add")),
                    "}".into(),
                ]
                .to_vec(),
                (false, false) => [
                    "export function add(a) {".into(),
                    format!("  return {};", recurse("add")),
                    "}".into(),
                ]
                .to_vec(),
            };
            lines
        }

        /// Write the target (in its class, with the sibling methods) and
        /// return its body lines.
        fn write_target(&self, out: &mut Draft) -> std::ops::Range<usize> {
            let pad = if self.python { "    " } else { "  " };
            if !self.method {
                let start = out.body.len();
                out.body.extend(self.target());
                return start..out.body.len();
            }
            out.push(if self.python {
                "class Calc:"
            } else {
                "export class Calc {"
            });
            let siblings = |out: &mut Draft, first: bool| {
                for (n, step) in self.steps.iter().enumerate() {
                    if self.shape(step) == Sibling && (step.file == 0) == first {
                        self.write_function(out, n, step, pad);
                    }
                }
            };
            siblings(out, true);
            let start = out.body.len();
            out.body
                .extend(self.target().iter().map(|l| format!("{pad}{l}")));
            let end = out.body.len();
            siblings(out, false);
            if !self.python {
                out.push("}");
            }
            start..end
        }

        /// Decoy statements of step `n`.
        fn write_decoys(&self, out: &mut Draft, n: usize, step: &Step, pad: &str) {
            let end = if self.python { "" } else { ";" };
            for decoy in &step.decoys {
                match decoy {
                    Decoy::Text if self.python => out.push(format!("{pad}s{n} = \"add(1)\"")),
                    Decoy::Text => out.push(format!("{pad}const s{n} = \"add(1)\";")),
                    Decoy::Comment if self.python => out.push(format!("{pad}# add(1)")),
                    Decoy::Comment => out.push(format!("{pad}// add(1)")),
                    Decoy::Longer => out.push(format!("{pad}adder(1){end}")),
                    Decoy::Suffix => out.push(format!("{pad}my_add(1){end}")),
                    Decoy::Receiver if self.receiver_decoy(step) => {
                        out.push(format!("{pad}other.add(1){end}"))
                    }
                    Decoy::Receiver | Decoy::Leading | Decoy::Definition => {}
                }
            }
        }

        /// `other.add(1)` alone is listed, so it only goes before a bare call.
        fn receiver_decoy(&self, step: &Step) -> bool {
            step.real && !self.method && !matches!(self.shape(step), Namespace | TopLevel)
        }

        /// The call of `step`: one line, or two.
        fn expr(&self, step: &Step) -> (String, Option<String>) {
            let shape = self.shape(step);
            let new = if self.python { "" } else { "new " };
            let name = match (self.method, shape) {
                (true, Sibling) if self.python => "self.add".into(),
                (true, Sibling) => "this.add".into(),
                (true, Alias) => format!("{new}Plus().add"),
                (true, Namespace) => format!("{new}m.Calc().add"),
                (true, _) => format!("{new}Calc().add"),
                (false, Alias) => "plus".into(),
                (false, Namespace) => "m.add".into(),
                (false, _) => "add".into(),
            };
            match shape {
                SplitLine if self.python => (format!("({name}"), Some("(1))".into())),
                SplitLine => (name, Some("(1)".into())),
                Optional => (format!("{name}?.(1)"), None),
                Generic => (format!("{name}<number>(1)"), None),
                Template if self.python => (format!("f\"n {{{name}(1)}}\""), None),
                Template => (format!("`n ${{{name}(1)}}`"), None),
                _ => (format!("{name}(1)"), None),
            }
        }

        /// Decoys, then the call.
        fn write_body(&self, out: &mut Draft, n: usize, step: &Step, entity: &str, pad: &str) {
            self.write_decoys(out, n, step, pad);
            let end = if self.python { "" } else { ";" };
            let ret = if entity == "<module>" { "" } else { "return " };
            if !step.real {
                out.push(format!("{pad}{ret}0{end}"));
                return;
            }
            match self.expr(step) {
                (call, None) => out.call(entity, format!("{pad}{ret}{call}{end}")),
                (call, Some(rest)) => {
                    out.call(entity, format!("{pad}{ret}{call}"));
                    out.push(format!("{pad}  {rest}{end}"));
                }
            }
        }

        /// A function, or a method when `pad` indents it, or a test case.
        fn write_function(&self, out: &mut Draft, n: usize, step: &Step, pad: &str) {
            let shape = self.shape(step);
            if step.decoys.contains(&Decoy::Leading) {
                let mark = if self.python { "#" } else { "//" };
                out.push(format!("{pad}{mark} add(1)"));
            }
            let inner = format!("{pad}{}", if self.python { "    " } else { "  " });
            let entity = match shape {
                Sibling => format!("Calc.f{n}"),
                InMethod => format!("K{n}.f{n}"),
                TestCase if self.python => format!("test_f{n}"),
                TestCase => format!("test('case {n} of it')"),
                _ => format!("f{n}"),
            };
            let short = entity.rsplit('.').next().unwrap_or(&entity);
            out.push(match (self.python, shape) {
                (true, Sibling | InMethod) => format!("{pad}def {short}(self):"),
                (true, _) => format!("def {short}():"),
                (false, Sibling | InMethod) => format!("{pad}{short}() {{"),
                (false, TestCase) => format!("test('case {n} of it', () => {{"),
                (false, _) => format!("export function {short}() {{"),
            });
            self.write_body(out, n, step, &entity, &inner);
            match (self.python, shape) {
                (true, _) => {}
                (false, TestCase) => out.push("});"),
                (false, _) => out.push(format!("{pad}}}")),
            }
        }

        fn write_import(&self, out: &mut Draft, shape: Shape) {
            let name = if self.method { "Calc" } else { "add" };
            let alias = if self.method { "Plus" } else { "plus" };
            out.imports.insert(match (self.python, shape) {
                (true, Alias) => format!("from lib import {name} as {alias}"),
                (true, Namespace) => "import lib as m".into(),
                (true, _) => format!("from lib import {name}"),
                (false, Alias) => format!("import {{ {name} as {alias} }} from \"./lib\";"),
                (false, Namespace) => "import * as m from \"./lib\";".into(),
                (false, _) => format!("import {{ {name} }} from \"./lib\";"),
            });
        }

        fn write_step(&self, out: &mut Draft, n: usize, step: &Step) {
            if step.decoys.contains(&Decoy::Definition) {
                let lines: &[&str] = match (self.python, self.method) {
                    (true, false) => &[
                        "class Other{n}:",
                        "    def add(self, a):",
                        "        return a",
                    ],
                    (false, false) => &[
                        "class Other{n} {",
                        "  add(a) {",
                        "    return a;",
                        "  }",
                        "}",
                    ],
                    (true, true) => &["def add(a):", "    return a"],
                    (false, true) => &["function add(a) {", "  return a;", "}"],
                };
                // One function of a name per file.
                if !self.method || !out.body.iter().any(|l| l == lines[0]) {
                    for l in lines {
                        out.push(l.replace("{n}", &n.to_string()));
                    }
                }
            }
            match self.shape(step) {
                TopLevel => self.write_body(out, n, step, "<module>", ""),
                InMethod if self.python => {
                    out.push(format!("class K{n}:"));
                    self.write_function(out, n, step, "    ");
                }
                InMethod => {
                    out.push(format!("export class K{n} {{"));
                    self.write_function(out, n, step, "  ");
                    out.push("}");
                }
                _ => self.write_function(out, n, step, ""),
            }
        }

        fn text(&self, lines: &[String], last: bool) -> String {
            let eol = if self.crlf { "\r\n" } else { "\n" };
            let mut text = lines.join(eol);
            if !last || self.final_newline {
                text.push_str(eol);
            }
            text
        }

        fn render(&self) -> Repo {
            let ext = self.ext();
            let rel = format!("lib.{ext}");
            let mut drafts: BTreeMap<String, Draft> = BTreeMap::new();
            let mut tests = BTreeSet::new();
            let mut range = 0..0;
            let lib = drafts.entry(rel.clone()).or_default();
            if !self.target_last {
                range = self.write_target(lib);
            }
            for (n, step) in self.steps.iter().enumerate() {
                let shape = self.shape(step);
                if shape == Sibling {
                    continue;
                }
                let path = self.path(step);
                let out = drafts.entry(path.clone()).or_default();
                if path != rel {
                    self.write_import(out, shape);
                }
                self.write_step(out, n, step);
                if shape == TestCase && step.real {
                    tests.insert(path);
                }
            }
            let lib = drafts.entry(rel.clone()).or_default();
            if self.target_last {
                range = self.write_target(lib);
            }
            let source = self.text(&lib.body[range.clone()], range.end == lib.body.len());

            let mut files = BTreeMap::new();
            let mut callers = Vec::new();
            for (path, draft) in drafts {
                let head = draft.imports.len();
                for (entity, at) in draft.calls {
                    let text = draft.body[at].trim().to_string();
                    callers.push((path.clone(), entity, head + at + 1, text));
                }
                let lines: Vec<String> = draft.imports.into_iter().chain(draft.body).collect();
                files.insert(path, self.text(&lines, true));
            }
            // The map links a Python method by its name alone, so a stray
            // class would be listed.
            if self.stray && !self.method {
                let (def, user) = if self.python {
                    (
                        "def add(a):\n    return a\n",
                        "from stray import add\ndef lost():\n    return add(1)\n",
                    )
                } else {
                    (
                        "export function add(a) { return a; }\n",
                        "import { add } from \"./stray\";\nfunction lost() { return add(1); }\n",
                    )
                };
                files.insert(format!("stray.{ext}"), def.into());
                files.insert(format!("stray_user.{ext}"), user.into());
            }
            callers.sort();
            Repo {
                files,
                rel,
                name: if self.method { "Calc.add" } else { "add" },
                source,
                callers,
                tests,
            }
        }

        fn count(&self, counts: &Counts) {
            let lang = self.ext();
            let kind = if self.method { "method" } else { "function" };
            counts.hit(format!("{lang} {kind}"));
            for (on, name) in [
                (self.crlf, "crlf"),
                (self.recursive, "recursive"),
                (
                    !self.final_newline && self.target_last,
                    "target ends the file",
                ),
                (self.stray && !self.method, "stray"),
            ] {
                if on {
                    counts.hit(name);
                }
            }
            for step in &self.steps {
                let shape = self.shape(step);
                if step.real {
                    counts.hit(format!("{lang} {kind} {shape:?}"));
                }
                for decoy in &step.decoys {
                    if *decoy != Decoy::Receiver || self.receiver_decoy(step) {
                        let place = if step.real { "before a call" } else { "alone" };
                        counts.hit(format!("{decoy:?} {place}"));
                    }
                }
            }
        }
    }

    /// What the command prints for `name`: text, then JSON.
    fn print(dir: &Path, repo: &Repo) -> (String, String) {
        let map = TestMap::build(dir, None).unwrap();
        let src = &repo.files[&repo.rel];
        let lang = Language::from_path(Path::new(&repo.rel));
        let Outline::Entities { items, .. } = outline::outline(lang, src) else {
            panic!("no outline: {src}");
        };
        let all = show::flat(&items);
        let Lookup::Found(found) = show::lookup(lang, &all, repo.name) else {
            panic!("no {}: {src}", repo.name);
        };
        let (callers, tests) = collect(Some(&map), dir, &repo.rel, lang, &items, found, src);
        let print = |json| output(&repo.rel, found, src, callers.clone(), tests.clone(), json);
        (print(false), print(true))
    }

    fn write(dir: &Path, repo: &Repo) {
        for (path, text) in &repo.files {
            std::fs::write(dir.join(path), text).unwrap();
        }
    }

    type Listed = (Vec<Row>, Vec<(String, String)>);

    /// Source, callers and tests of the JSON output.
    fn parse_json(out: &str) -> (String, Listed) {
        let v: Value = serde_json::from_str(out).unwrap();
        let s = |v: &Value| v.as_str().unwrap().to_string();
        let callers = v["callers"].as_array().unwrap().iter().map(|c| {
            let line = c["line"].as_u64().unwrap() as usize;
            (s(&c["path"]), s(&c["entity"]), line, s(&c["text"]))
        });
        let tests = v["tests"].as_array().unwrap().iter();
        let tests = tests.map(|t| (s(&t["path"]), s(&t["framework"])));
        (s(&v["source"]), (callers.collect(), tests.collect()))
    }

    /// The same from the text output, whose source is `lines` lines.
    fn parse_text(out: &str, lines: usize) -> (String, Listed) {
        let all: Vec<&str> = out.strip_suffix('\n').unwrap().split('\n').collect();
        let (source, rest) = all[1..].split_at(lines);
        let (mut callers, mut tests) = (Vec::new(), Vec::new());
        let at = rest.iter().position(|l| l.starts_with("# tests")).unwrap();
        assert!(rest[0].starts_with("# callers"), "{out}");
        for l in &rest[1..at] {
            let (path, l) = l.split_once("::").unwrap();
            let (entity, l) = l.split_once("  ").unwrap();
            let (line, text) = l.split_once(": ").unwrap();
            callers.push((
                path.into(),
                entity.into(),
                line.parse().unwrap(),
                text.into(),
            ));
        }
        for l in &rest[at + 1..] {
            let (path, framework) = l.split_once("  ").unwrap();
            tests.push((path.into(), framework.into()));
        }
        let count = |n: usize, none: &str, some: &str| match n {
            0 => none.to_string(),
            n => format!("{some} ({n})"),
        };
        assert_eq!(
            rest[0],
            count(callers.len(), "# callers: none", "# callers")
        );
        assert_eq!(
            rest[at],
            count(tests.len(), "# tests: none reach it", "# tests")
        );
        (source.join("\n"), (callers, tests))
    }

    #[test]
    fn lists_every_modelled_caller() {
        let counts = Counts::default();
        TestRunner::new(config())
            .run(&plan(), |plan| {
                let repo = plan.render();
                let dir = TempDir::new("context-prop");
                write(&dir, &repo);
                let (text, json) = print(&dir, &repo);
                let (source, listed) = parse_json(&json);
                prop_assert_eq!(&source, &repo.source);
                let mut callers = listed.0.clone();
                callers.sort();
                prop_assert_eq!(&callers, &repo.callers, "{:#?}", repo.files);
                for test in &repo.tests {
                    prop_assert!(listed.1.iter().any(|(path, _)| path == test), "{}", test);
                }
                // Text and JSON list the same.
                let shown = source.strip_suffix('\n').unwrap_or(&source);
                let (text_source, text_listed) = parse_text(&text, shown.split('\n').count());
                prop_assert_eq!(text_source, shown);
                prop_assert_eq!(text_listed, listed);
                plan.count(&counts);
                Ok(())
            })
            .unwrap_or_else(|e| panic!("{e}"));
        let mut names: Vec<String> = Vec::new();
        for lang in ["ts", "py"] {
            for kind in ["function", "method"] {
                for shape in SHAPES {
                    let absent = (lang == "py" && matches!(shape, Optional | Generic))
                        || (kind == "function" && shape == Sibling);
                    if !absent {
                        names.push(format!("{lang} {kind} {shape:?}"));
                    }
                }
            }
        }
        counts.at_least(SHAPE_FLOOR, names);
        let decoys = DECOYS.iter().flat_map(|d| {
            let alone = (*d != Decoy::Receiver).then(|| format!("{d:?} alone"));
            alone.into_iter().chain([format!("{d:?} before a call")])
        });
        counts.at_least(DECOY_FLOOR, decoys);
        let plans = [
            "ts function",
            "ts method",
            "py function",
            "py method",
            "crlf",
            "recursive",
            "target ends the file",
            "stray",
        ];
        counts.at_least(PLAN_FLOOR, plans.map(String::from));
    }

    // About half of what a run of 256 cases counts for the rarest of each.
    const SHAPE_FLOOR: usize = 5;
    const DECOY_FLOOR: usize = 18;
    const PLAN_FLOOR: usize = 27;

    const SOUP: [&str; 24] = [
        "add",
        "add(",
        "add<",
        "add?.(",
        ".add(1)",
        "import",
        "from m import",
        "{",
        "}",
        "(",
        ")",
        "as",
        "as é",
        ": plus } = require(",
        "function",
        "def ",
        "class Calc",
        "\"",
        "`${",
        "//",
        "é",
        "\u{2028}",
        "\r",
        "\n",
    ];

    /// Cut the text, or put token soup in it.
    fn damage() -> impl Strategy<Value = Option<Vec<&'static str>>> {
        prop::option::of(prop::collection::vec(
            prop::sample::select(&SOUP[..]),
            1..12,
        ))
    }

    #[test]
    fn never_panics() {
        let counts = Counts::default();
        let strategy = (plan(), any::<Index>(), any::<Index>(), damage());
        TestRunner::new(config())
            .run(&strategy, |(plan, file, at, damage)| {
                let repo = plan.render();
                let (path, old) = repo.files.iter().nth(file.index(repo.files.len())).unwrap();
                let cuts: Vec<usize> = (0..=old.len())
                    .filter(|&i| old.is_char_boundary(i))
                    .collect();
                let (head, tail) = old.split_at(*at.get(&cuts));
                let src = match &damage {
                    None => head.to_string(),
                    Some(soup) => [head, &soup.join(" "), tail].concat(),
                };
                let lang = Language::from_path(Path::new(path));
                aliases(&src, "add");
                let view = |items: &[Item], src: &str| {
                    for found in show::flat(items) {
                        let (callers, tests) =
                            collect(None, Path::new("."), path, lang, items, found, src);
                        for json in [false, true] {
                            output(path, found, src, callers.clone(), tests.clone(), json);
                        }
                    }
                };
                match outline::outline(lang, &src) {
                    Outline::Entities { items, .. } => {
                        view(&items, &src);
                        counts.hit("parsed");
                    }
                    _ => counts.hit("unparsed"),
                }
                // The intact file's entities on the damaged text: ranges that
                // are off, and the scan for text that doesn't parse.
                if let Outline::Entities { items, .. } = outline::outline(lang, old) {
                    view(&items, &src);
                    counts.hit("stale");
                }
                Ok(())
            })
            .unwrap_or_else(|e| panic!("{e}"));
        counts.at_least(20, ["parsed", "unparsed", "stale"].map(String::from));
    }

    /// A caller's file cut at any byte, even inside a character, hides no
    /// caller in another file.
    #[test]
    fn broken_caller_file() {
        let counts = Counts::default();
        let strategy = (plan(), any::<Index>(), any::<Index>());
        TestRunner::new(config())
            .run(&strategy, |(plan, file, at)| {
                let repo = plan.render();
                let users: Vec<&String> = repo.files.keys().filter(|p| **p != repo.rel).collect();
                if users.is_empty() {
                    return Ok(());
                }
                let broken = *file.get(&users);
                let dir = TempDir::new("context-prop");
                write(&dir, &repo);
                let text = format!("{}\n// é\n", repo.files[broken]);
                let cut = &text.as_bytes()[..at.index(text.len())];
                std::fs::write(dir.join(broken), cut).unwrap();
                let (_, listed) = parse_json(&print(&dir, &repo).1);
                let intact = |rows: &[Row]| {
                    let mut rows: Vec<Row> =
                        rows.iter().filter(|r| r.0 != *broken).cloned().collect();
                    rows.sort();
                    rows
                };
                let want = intact(&repo.callers);
                prop_assert_eq!(intact(&listed.0), want.clone());
                if want.iter().any(|r| r.0 != repo.rel) {
                    counts.hit("intact caller in another file");
                }
                Ok(())
            })
            .unwrap_or_else(|e| panic!("{e}"));
        counts.at_least(50, ["intact caller in another file".to_string()]);
    }
}
