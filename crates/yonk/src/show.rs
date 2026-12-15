//! `yonk show <path>::<name>[.<member>] [--rev <rev>] [--json]
//! [--with-callers]`: print one entity's source with its line range, so an
//! agent reads one function instead of the whole file. Bead yonk-5ns.11.
//!
//! The file is loaded and outlined with `yonk outline`'s helpers (parsed
//! once). A name matches an entity's full name (`Counter.inc`, Go's
//! `Server.Name`) first, then its last part (`inc`, or `foo` for
//! `if TYPE_CHECKING/foo`), then the same without a member's key prefix
//! (`S.x` or `x` for a Rust field `S.field x` or a JS getter `C.get x`).
//! Exit codes: 0 shown, 1 no such entity (the
//! closest names are listed) or an error, 2 the name is ambiguous (the
//! candidates are listed).

use std::path::Path;
use std::process::ExitCode;

use anyhow::{anyhow, bail, Result};
use clap::Args;
use serde_json::json;
use yonk_core::checks::identifier_offsets;
use yonk_core::{EntityKind, Language};

use crate::outline::{self, Item, Outline};

const EXIT_MISSING: u8 = 1;
const EXIT_AMBIGUOUS: u8 = 2;

#[derive(Args, Debug)]
pub struct ShowArgs {
    /// `<path>::<name>`, `<path>::<Class>.<member>` (or `<member>` alone when unique).
    pub target: String,
    /// Read the file at this git revision instead of the working tree.
    #[arg(long)]
    pub rev: Option<String>,
    /// Print the entity as JSON.
    #[arg(long)]
    pub json: bool,
    /// Also list the entities in the same file that call this one.
    #[arg(long)]
    pub with_callers: bool,
}

pub fn run(args: ShowArgs) -> Result<ExitCode> {
    match show(&args) {
        Ok(shown) if shown.code == 0 => {
            print!("{}", shown.out);
            crate::stats_cmd::record_view("show", shown.out.len(), shown.git_bytes);
            Ok(ExitCode::SUCCESS)
        }
        Ok(shown) => {
            eprint!("{}", shown.out);
            Ok(ExitCode::from(shown.code))
        }
        Err(err) => Ok(crate::capabilities::report_error(
            "yonk show",
            &err,
            args.json,
            EXIT_MISSING,
        )),
    }
}

/// What `yonk show` prints: on stdout when `code` is 0, else on stderr
/// with `code` as the exit code.
pub(crate) struct Shown {
    pub code: u8,
    pub out: String,
    /// What reading the whole file would have printed (the tokens-saved
    /// meter's git equivalent); 0 when nothing was shown.
    pub git_bytes: u64,
}

/// Run `yonk show` and return its output instead of printing it (shared
/// with the MCP `yonk_show` tool).
pub(crate) fn show(args: &ShowArgs) -> Result<Shown> {
    use std::fmt::Write;
    let fail = |code: u8, out: String| {
        Ok(Shown {
            code,
            out,
            git_bytes: 0,
        })
    };
    let (path, name) = args
        .target
        .split_once("::")
        .filter(|(p, n)| !p.is_empty() && !n.is_empty())
        .ok_or_else(|| anyhow!("expected <path>::<entity>, got `{}`", args.target))?;
    let src = outline::load(path, args.rev.as_deref())?;
    let lang = Language::from_path(Path::new(path));
    let outline = outline::outline(lang, &src);
    let items = match &outline {
        Outline::Entities { items, .. } => items,
        Outline::Unsupported { .. } => {
            bail!("{path}: unsupported language, no entities (read the file instead)")
        }
        Outline::Unparsed { error, .. } => bail!("{path}: {error}, no entities"),
    };
    let all = flat(items);
    let found = match lookup(&all, name) {
        Lookup::Found(item) => item,
        Lookup::Ambiguous(candidates) => {
            let mut out = format!("yonk show: `{name}` is ambiguous in {path}; use one of:\n");
            for c in candidates {
                let _ = writeln!(
                    out,
                    "  {path}::{}  ({} {}-{})",
                    c.display, c.label, c.start, c.end
                );
            }
            return fail(EXIT_AMBIGUOUS, out);
        }
        Lookup::Missing => {
            let close = closest(&all, name, 5);
            let mut out = if close.is_empty() {
                format!("yonk show: no entity `{name}` in {path} (it has none)\n")
            } else {
                format!(
                    "yonk show: no entity `{name}` in {path}; closest: {}\n",
                    close.join(", ")
                )
            };
            if crate::agent_out::hints() {
                let _ = writeln!(out, "hint: `yonk outline {path}` lists every entity");
            }
            return fail(EXIT_MISSING, out);
        }
    };
    let text = src.get(found.bytes.clone()).unwrap_or("");
    let callers = args.with_callers.then(|| callers(lang, items, found, &src));
    let out = if args.json {
        let mut v = json!({
            "path": path,
            "name": found.name,
            "kind": found.label,
            "start": found.start,
            "end": found.end,
            "text": text,
        });
        if found.display != found.name {
            v["display"] = json!(found.display);
        }
        if let Some(callers) = &callers {
            v["callers"] = json!(callers);
        }
        format!("{}\n", crate::json_out::stamp("show", v))
    } else {
        let mut out = format!(
            "# {path}:{}-{} {} {}\n{text}",
            found.start, found.end, found.label, found.display
        );
        if !out.ends_with('\n') {
            out.push('\n');
        }
        if let Some(callers) = &callers {
            let list = if callers.is_empty() {
                "none".to_string()
            } else {
                callers.join(", ")
            };
            out.push_str(&format!("# callers: {list}\n"));
        }
        out
    };
    Ok(Shown {
        code: 0,
        out,
        git_bytes: yonk_core::stats::git_file_bytes(&src),
    })
}

pub(crate) fn flat(items: &[Item]) -> Vec<&Item> {
    let mut out = Vec::with_capacity(items.len());
    for item in items {
        out.push(item);
        out.extend(item.members.iter());
    }
    out
}

pub(crate) enum Lookup<'a> {
    Found(&'a Item),
    Ambiguous(Vec<&'a Item>),
    Missing,
}

/// Full name (the key or its display form, [`Item::display`]) first, then
/// the last part of the name. When neither matches,
/// the same two with a member's key prefix dropped (`S.field x`, `C.get x`,
/// `C.set x` answer to `S.x` / `x`), so a bare member name still finds a
/// Rust field or a JS accessor (bead yonk-d1r9).
pub(crate) fn lookup<'a>(all: &[&'a Item], name: &str) -> Lookup<'a> {
    let full = |i: &Item| i.name == name || i.display == name;
    let last = |i: &Item| last_part(&i.name) == name;
    let member =
        |i: &Item| bare_member(&i.name).is_some_and(|(head, last)| head == name || last == name);
    let tiers: [&dyn Fn(&Item) -> bool; 3] = [&full, &last, &member];
    let hits: Vec<&Item> = tiers
        .iter()
        .map(|tier| all.iter().copied().filter(|i| tier(i)).collect::<Vec<_>>())
        .find(|hits| !hits.is_empty())
        .unwrap_or_default();
    match hits.len() {
        0 => Lookup::Missing,
        1 => Lookup::Found(hits[0]),
        _ => Lookup::Ambiguous(hits),
    }
}

/// A member key with its kind prefix dropped, as the full name and the
/// last part: `S.field x` -> (`S.x`, `x`), `C.get x` -> (`C.x`, `x`).
/// `None` for a name without such a prefix.
fn bare_member(name: &str) -> Option<(String, &str)> {
    let last = last_part(name);
    let bare = ["field ", "get ", "set "]
        .iter()
        .find_map(|p| last.strip_prefix(p))?;
    let head = &name[..name.len() - last.len()];
    Some((format!("{head}{bare}"), bare))
}

/// `Counter.inc` -> `inc`, `if TYPE_CHECKING/foo` -> `foo`.
pub(crate) fn last_part(name: &str) -> &str {
    let tail = name.rsplit('/').next().unwrap_or(name);
    tail.rsplit('.').next().unwrap_or(tail)
}

/// Up to `n` entity names closest to `query`: names containing it first,
/// then by edit distance, case ignored. With no close name, the three
/// nearest.
pub(crate) fn closest(all: &[&Item], query: &str, n: usize) -> Vec<String> {
    let q = query.to_lowercase();
    let mut scored: Vec<(usize, &str)> = all
        .iter()
        .filter(|i| i.kind != EntityKind::Import)
        .map(|i| {
            let full = i.display.to_lowercase();
            let last = last_part(&full);
            let d = if full.contains(&q) {
                0
            } else {
                distance(&q, &full).min(distance(last_part(&q), last))
            };
            (d, i.display.as_str())
        })
        .collect();
    scored.sort_by_key(|(d, name)| (*d, *name));
    // Typo-close names only; when none is, still offer the nearest few.
    let limit = query.chars().count().div_ceil(3).max(1);
    let near = scored.iter().take_while(|(d, _)| *d <= limit).count();
    let take = if near == 0 { n.min(3) } else { near.min(n) };
    scored
        .into_iter()
        .take(take)
        .map(|(_, name)| name.to_string())
        .collect()
}

/// Levenshtein distance over chars.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut prev = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let cur = row[j + 1];
            row[j + 1] = if ca == *cb {
                prev
            } else {
                1 + prev.min(cur).min(row[j])
            };
            prev = cur;
        }
    }
    row[b.len()]
}

/// Names of the other entities in the file whose own text calls `target`:
/// its last name part followed by `(` (functions, methods), or any mention
/// of it as a word (classes, types, constants). Mentions are the tree-sitter
/// identifier nodes the semantic checks count
/// ([`yonk_core::checks::identifier_offsets`]), so a name in a comment or a
/// string doesn't count; a language without a grammar falls back to a text
/// scan. A class's own members are not its callers.
pub(crate) fn callers(
    lang: Option<Language>,
    items: &[Item],
    target: &Item,
    src: &str,
) -> Vec<String> {
    let word = last_part(&target.name);
    let call = matches!(target.kind, EntityKind::Function | EntityKind::Method);
    let uses = Uses {
        src,
        word,
        call,
        offsets: lang.and_then(|l| identifier_offsets(l, src, word)),
    };
    let mut out = Vec::new();
    for item in items {
        // A class's own text is its header: its members are scanned apart.
        let own_end = item
            .members
            .first()
            .map_or(item.bytes.end, |m| m.bytes.start);
        let in_target = std::ptr::eq(item, target);
        if !in_target && uses.within(item.bytes.start..own_end) {
            out.push(item.name.clone());
        }
        let skip_members = in_target;
        for m in &item.members {
            if skip_members || std::ptr::eq(m, target) {
                continue;
            }
            if uses.within(m.bytes.clone()) {
                out.push(m.name.clone());
            }
        }
    }
    out
}

/// Where `word` is used in `src`.
struct Uses<'a> {
    src: &'a str,
    word: &'a str,
    /// Only uses followed by `(` count.
    call: bool,
    /// Identifier nodes spelled `word`; `None`: no syntax tree, scan text.
    offsets: Option<Vec<usize>>,
}

impl Uses<'_> {
    /// Whether `range` of the source holds a use.
    fn within(&self, range: std::ops::Range<usize>) -> bool {
        let Some(offsets) = &self.offsets else {
            return mentions(self.src.get(range), self.word, self.call);
        };
        let first = offsets.partition_point(|&at| at < range.start);
        offsets[first..]
            .iter()
            .take_while(|&&at| at < range.end)
            .any(|&at| {
                !self.call
                    || self
                        .src
                        .get(at + self.word.len()..)
                        .is_some_and(|after| after.trim_start().starts_with('('))
            })
    }
}

/// Text-scan fallback: whether `text` holds `word` as a whole identifier
/// (followed by `(` when `call`).
pub(crate) fn mentions(text: Option<&str>, word: &str, call: bool) -> bool {
    let Some(text) = text else { return false };
    if word.is_empty() {
        return false;
    }
    let is_ident = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    for (at, _) in text.match_indices(word) {
        let before = text[..at].chars().next_back();
        let after = &text[at + word.len()..];
        if before.is_some_and(is_ident) || after.chars().next().is_some_and(is_ident) {
            continue;
        }
        if !call || after.trim_start().starts_with('(') {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn last_part_and_distance() {
        assert_eq!(last_part("Counter.inc"), "inc");
        assert_eq!(last_part("if TYPE_CHECKING/foo"), "foo");
        assert_eq!(last_part("add"), "add");
        assert_eq!(distance("kitten", "sitting"), 3);
        assert_eq!(distance("", "abc"), 3);
    }

    #[test]
    fn mentions_whole_words_only() {
        assert!(mentions(Some("x = add(1, 2)"), "add", true));
        assert!(mentions(Some("x = add (1, 2)"), "add", true));
        assert!(!mentions(Some("x = adder(1)"), "add", true));
        assert!(!mentions(Some("x = add"), "add", true));
        assert!(mentions(Some("let p: Point"), "Point", false));
        assert!(!mentions(None, "add", false));
    }

    #[test]
    fn uses_by_offsets_or_text() {
        let src = "a: add(1)\nb: add\nc: // add(2)\n";
        let at = |s: &str| src.find(s).unwrap();
        let line = |n: usize| {
            let start = src
                .split_inclusive('\n')
                .take(n)
                .map(str::len)
                .sum::<usize>();
            start..start + src.split_inclusive('\n').nth(n).unwrap().len()
        };
        // Offsets from a syntax tree: the comment's `add(2)` is no node.
        let tree = Uses {
            src,
            word: "add",
            call: true,
            offsets: Some(vec![at("add(1)"), at("add\nc")]),
        };
        assert!(tree.within(line(0)));
        assert!(!tree.within(line(1)), "not followed by `(`");
        assert!(!tree.within(line(2)), "in a comment");
        let word = Uses {
            call: false,
            ..tree
        };
        assert!(word.within(line(1)));
        // No tree: the text scan sees the comment.
        let text = Uses {
            src,
            word: "add",
            call: true,
            offsets: None,
        };
        assert!(text.within(line(2)));
    }
}
