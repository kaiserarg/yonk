//! `yonk show <path>::<name>[.<member>] [--rev <rev>] [--json]
//! [--with-callers]`: print one entity's source with its line range, so an
//! agent reads one function instead of the whole file. Bead yonk-5ns.11.
//!
//! The file is loaded and outlined with `yonk outline`'s helpers (parsed
//! once). A name matches an entity's full name (`Counter.inc`, Go's
//! `Server.Name`) first, then its last part (`inc`, or `foo` for
//! `if TYPE_CHECKING/foo`), then the same without a member's key prefix
//! (`S.x` or `x` for a Rust field `S.field x` or a JS getter `C.get x`).
//! The last two also count the repeats the parser numbers (`Counter.inc#2`,
//! an overload), so `inc` is ambiguous for an overload set, while the full
//! name `Counter.inc` is the key of the first one and means that one.
//! Exit codes: 0 shown, 1 no such entity (the
//! closest names are listed) or an error, 2 the name is ambiguous (the
//! candidates are listed). With `--json`, 1 also prints a `yonk/error` document on
//! stdout.

use std::path::Path;
use std::process::ExitCode;

use anyhow::{anyhow, bail, Result};
use clap::Args;
use serde_json::json;
use yonk_core::checks::identifier_offsets;
pub(crate) use yonk_core::parse::last_part;
use yonk_core::parse::{member_keys, type_constructor_key};
use yonk_core::{EntityKind, Language};

use crate::capabilities::ErrorCode;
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
            if args.json && shown.code == EXIT_MISSING {
                crate::json_out::print(&missing(&shown));
            }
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

/// The `yonk/error` document for a name that is not in the file: the text on
/// stderr without its `yonk show: ` prefix.
fn missing(shown: &Shown) -> serde_json::Value {
    let text = shown.out.trim_end();
    let message = text.strip_prefix("yonk show: ").unwrap_or(text);
    crate::json_out::error(ErrorCode::NotFound, message, shown.code)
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
    let found = match lookup(lang, &all, name) {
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
/// Rust field or a JS accessor (bead yonk-d1r9). Below the full name, a
/// numbered repeat (`C.f#2`) answers to the name without its number too, so
/// `f` never silently means the first of an overload set (bead yonk-0qlup);
/// `C.f`, a full name, still does. A number in the query is never dropped.
/// When nothing matches, a TS/JS member still answers to the other spellings
/// of its name: `C."k"`, `['k']` and `'k'` find `C.k` ([`member_keys`]), and
/// `I['constructor']` finds the member `I.constructor` of an interface, an
/// object type or an enum, but never the constructor of a class.
pub(crate) fn lookup<'a>(lang: Option<Language>, all: &[&'a Item], name: &str) -> Lookup<'a> {
    let found = lookup_key(all, name);
    if !matches!(found, Lookup::Missing) {
        return found;
    }
    let keys = lang.map_or_else(Vec::new, |l| member_keys(l, name));
    // Only a member's name can be in quotes, not a function's.
    let members: Vec<&Item> = all
        .iter()
        .copied()
        .filter(|i| i.kind == EntityKind::Method)
        .collect();
    let mut found = keys.iter().map(|key| lookup_key(&members, key));
    if let Some(found) = found.find(|f| !matches!(f, Lookup::Missing)) {
        return found;
    }
    let Some(key) = lang.and_then(|l| type_constructor_key(l, name)) else {
        return Lookup::Missing;
    };
    let members: Vec<&Item> = all
        .iter()
        .filter(|i| i.label != "class")
        .flat_map(|i| &i.members)
        .collect();
    match lookup_key(&members, &key) {
        // Numbered after the constructor of a class with the type's name.
        Lookup::Missing => members
            .into_iter()
            .find(|i| base(&i.name) == key)
            .map_or(Lookup::Missing, Lookup::Found),
        found => found,
    }
}

fn lookup_key<'a>(all: &[&'a Item], name: &str) -> Lookup<'a> {
    let full = |i: &Item| i.name == name || i.display == name;
    let same = |key: &str| key == name || base(key) == name;
    // C#: `Type.Member` for a type in a block namespace.
    let plain = |i: &Item| i.cs.as_ref().is_some_and(|c| c.plain == name);
    let last = |i: &Item| same(last_part(&i.name));
    let member =
        |i: &Item| bare_member(&i.name).is_some_and(|(head, last)| same(&head) || same(last));
    let tiers: [&dyn Fn(&Item) -> bool; 4] = [&full, &plain, &last, &member];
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

/// A key without the `#2` the parser numbers a repeated one with. A private
/// TS/JS member (`#x`) keeps its name.
fn base(name: &str) -> &str {
    match name.rsplit_once('#') {
        Some((head, n))
            if !head.is_empty() && !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) =>
        {
            head
        }
        _ => name,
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
    let word = target.word();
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
            out.push(item.printed().to_string());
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
    let Some(first) = word.chars().next() else {
        return false;
    };
    let is_ident = |c: char| c.is_alphanumeric() || c == '_' || c == '$';
    // Not `match_indices`: it skips a hit that overlaps a rejected one
    // (`x x` in `ax x x`).
    let mut from = 0;
    while let Some(found) = text[from..].find(word) {
        let at = from + found;
        from = at + first.len_utf8();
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

    /// A last part counts the numbered repeats; a full name and a numbered
    /// query name one entity. One key wanted: found; several: ambiguous.
    #[test]
    fn lookup_counts_numbered_repeats() {
        let overloads = "class C {\n  f(a: string): void;\n  f(a: any) {}\n}\n";
        let methods = "class A:\n    def m(self): pass\nclass B:\n    def m(self): pass\n    def m(self, a): pass\n";
        let accessors = "class C {\n  get x() { return 1; }\n  static get x() { return 2; }\n}\nclass D {\n  get x() { return 3; }\n}\n";
        let private = "class C {\n  #x() {}\n  x() {}\n}\n";
        let top = "function f(a: string): void;\nfunction f(a: any) {}\n";
        // A `#1` the source spells is part of the name, not a repeat's number.
        let quoted = "class C {\n  \"a#1\"() {}\n}\n";
        let spelled = "class C {\n  constructor() {}\n  ['constructor']() {}\n  'k'(a: string): void;\n  [\"k\"](a: any) {}\n  get \"g\"() { return 1; }\n  \"x.y\"() {}\n  0x1() {}\n}\nfunction f() {}\n";
        let title = "describe('v1.fix#3', () => {});\n";
        let cases: &[(&str, &str, &str, &[&str])] = &[
            ("a.ts", overloads, "f", &["C.f", "C.f#2"]),
            ("a.ts", overloads, "C.f", &["C.f"]),
            ("a.ts", overloads, "C.f#2", &["C.f#2"]),
            ("a.ts", overloads, "f#2", &["C.f#2"]),
            ("a.py", methods, "m", &["A.m", "B.m", "B.m#2"]),
            ("a.ts", accessors, "C.x", &["C.get x", "C.get x#2"]),
            ("a.ts", accessors, "D.x", &["D.get x"]),
            ("a.ts", accessors, "x", &["C.get x", "C.get x#2", "D.get x"]),
            ("a.ts", accessors, "x#2", &["C.get x#2"]),
            ("a.ts", private, "#x", &["C.#x"]),
            ("a.ts", private, "x", &["C.x"]),
            ("a.ts", top, "f", &["f"]),
            ("a.ts", top, "f#2", &["f#2"]),
            ("a.ts", quoted, "a", &[]),
            ("a.ts", quoted, "\"a#1\"", &["C.'a#1'"]),
            ("a.ts", quoted, "'a#1'", &["C.'a#1'"]),
            ("a.ts", quoted, "['a#1']", &["C.'a#1'"]),
            ("a.ts", quoted, "C.\"a#1\"", &["C.'a#1'"]),
            ("a.ts", quoted, "C[\"a#1\"]", &["C.'a#1'"]),
            ("a.ts", quoted, "'a'", &[]),
            ("a.ts", spelled, "k", &["C.k", "C.k#2"]),
            ("a.ts", spelled, "'k'", &["C.k", "C.k#2"]),
            ("a.ts", spelled, "\"k\"", &["C.k", "C.k#2"]),
            ("a.ts", spelled, "['k']", &["C.k", "C.k#2"]),
            ("a.ts", spelled, "C.k", &["C.k"]),
            ("a.ts", spelled, "C.'k'", &["C.k"]),
            ("a.ts", spelled, "C.\"k\"", &["C.k"]),
            ("a.ts", spelled, "C['k']", &["C.k"]),
            ("a.ts", spelled, "C.['k']", &["C.k"]),
            ("a.ts", spelled, "'k'#2", &["C.k#2"]),
            ("a.ts", spelled, "\"k\"#2", &["C.k#2"]),
            ("a.ts", spelled, "['k']#2", &["C.k#2"]),
            ("a.ts", spelled, "C.'k'#2", &["C.k#2"]),
            ("a.ts", spelled, "C[\"k\"]#2", &["C.k#2"]),
            ("a.ts", spelled, "'k'#3", &[]),
            ("a.ts", spelled, "D.'k'", &[]),
            ("a.ts", spelled, "'g'", &["C.get g"]),
            ("a.ts", spelled, "C.\"g\"", &["C.get g"]),
            ("a.ts", spelled, "C.get 'g'", &["C.get g"]),
            ("a.ts", spelled, "\"x.y\"", &["C.'x.y'"]),
            ("a.ts", spelled, "'x.y'", &["C.'x.y'"]),
            ("a.ts", spelled, "C['x.y']", &["C.'x.y'"]),
            ("a.ts", spelled, "y", &[]),
            ("a.ts", spelled, "0x1", &["C.1"]),
            ("a.ts", spelled, "C[1]", &["C.1"]),
            // The function `f` is not a member, so no name in quotes.
            ("a.ts", spelled, "'f'", &[]),
            // A method, not the constructor.
            ("a.ts", spelled, "['constructor']", &["C.['constructor']"]),
            ("a.ts", spelled, "C['constructor']", &["C.['constructor']"]),
            ("a.py", methods, "A.'m'", &[]),
            ("a.test.js", title, "fix", &[]),
            ("a.ts", overloads, "", &[]),
            ("a.ts", overloads, "#", &[]),
            ("a.ts", overloads, "#2", &[]),
            ("a.ts", overloads, "f#", &[]),
            ("a.ts", overloads, "f#3", &[]),
        ];
        for (path, src, query, want) in cases {
            let lang = Language::from_path(Path::new(path));
            let Outline::Entities { items, .. } = outline::outline(lang, src) else {
                panic!("{path}: no entities in {src}");
            };
            let all = flat(&items);
            let got: Vec<&str> = match lookup(lang, &all, query) {
                Lookup::Found(i) => vec![&i.name],
                Lookup::Ambiguous(hits) => hits.iter().map(|i| i.name.as_str()).collect(),
                Lookup::Missing => Vec::new(),
            };
            assert_eq!(got, *want, "`{query}` in {src}");
        }
    }

    #[test]
    fn mentions_whole_words_only() {
        assert!(mentions(Some("x = add(1, 2)"), "add", true));
        assert!(mentions(Some("x = add (1, 2)"), "add", true));
        assert!(!mentions(Some("x = adder(1)"), "add", true));
        assert!(!mentions(Some("x = add"), "add", true));
        assert!(mentions(Some("let p: Point"), "Point", false));
        assert!(!mentions(None, "add", false));
        assert!(!mentions(Some("éadd(1)"), "add", true));
        // The rejected hit at byte 1 overlaps the whole one at byte 3.
        assert!(mentions(Some("ax x x"), "x x", false));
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

/// Generated outlines, queries and texts, checked against simple references
/// written from the module doc.
#[cfg(test)]
mod property {
    use super::*;
    use proptest::{
        prelude::*,
        sample::{select, Index},
        test_runner::{Config, RngSeed, TestRunner},
    };
    use std::cell::Cell;

    /// At least 256 cases; a larger `PROPTEST_CASES` raises it.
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

    const TS: Option<Language> = Some(Language::TypeScript);

    // ---- outlines and queries ----

    /// Entity names from small pools, so that they repeat.
    fn name() -> impl Strategy<Value = String> {
        (
            prop_oneof![
                2 => Just(""),
                5 => select(&["S.", "C.", "A.B.", "Éa.", "if T/"][..]),
            ],
            prop_oneof![
                3 => Just(""),
                2 => select(&["field ", "get ", "set "][..]),
            ],
            prop_oneof![
                4 => select(&["x", "inc", "get", "имя"][..]),
                2 => Just("x#2"),
                2 => select(&["'a.b'", "'a#1'", "'a-b'#2"][..]),
            ],
        )
            .prop_map(|(owner, prefix, last)| format!("{owner}{prefix}{last}"))
    }

    fn item() -> impl Strategy<Value = Item> {
        let kind = select(
            &[
                EntityKind::Function,
                EntityKind::Method,
                EntityKind::Class,
                EntityKind::Import,
            ][..],
        );
        (kind, name(), prop::option::weighted(0.15, name())).prop_map(|(kind, name, display)| {
            let display = display.unwrap_or_else(|| name.clone());
            Item {
                kind,
                label: outline::kind_label(kind),
                short: name.clone(),
                display_short: display.clone(),
                name,
                display,
                start: 0,
                end: 0,
                cs: None,
                bytes: 0..0,
                members: Vec::new(),
            }
        })
    }

    /// Up to 8 items with up to 4 members each. `start` is a unique id, in
    /// file order.
    fn items() -> impl Strategy<Value = Vec<Item>> {
        let members = prop_oneof![
            2 => Just(Vec::new()),
            1 => prop::collection::vec(item(), 0..=4),
        ];
        prop::collection::vec((item(), members), 0..=8).prop_map(|list| {
            let mut id = 0..;
            let mut number = |mut item: Item| {
                item.start = id.next().unwrap();
                item
            };
            list.into_iter()
                .map(|(top, members)| {
                    let mut top = number(top);
                    top.members = members.into_iter().map(&mut number).collect();
                    top
                })
                .collect()
        })
    }

    #[derive(Debug, Clone, Copy)]
    enum Ask {
        Name,
        Display,
        Last,
        PlainLast,
        BareFull,
        BareLast,
        Spelled,
        SpelledFull,
        Delete,
        Insert,
        Replace,
        Truncate,
    }

    impl Ask {
        fn of(self, item: &Item, at: Index) -> String {
            let (owner, last) = split(&item.name);
            let bare = bare(last).unwrap_or(last);
            let mut chars: Vec<char> = item.name.chars().collect();
            let i = at.index(chars.len());
            match self {
                Ask::Name => return item.name.clone(),
                Ask::Display => return item.display.clone(),
                Ask::Last => return last.to_string(),
                Ask::PlainLast => return plain(last).to_string(),
                Ask::BareFull => return format!("{owner}{bare}"),
                Ask::BareLast => return bare.to_string(),
                Ask::Spelled => return spell(bare, at),
                Ask::SpelledFull => return format!("{owner}{}", spell(bare, at)),
                Ask::Delete => drop(chars.remove(i)),
                Ask::Insert => chars.insert(i, 'ж'),
                Ask::Replace => chars[i] = 'q',
                Ask::Truncate => chars.truncate(i),
            }
            chars.into_iter().collect()
        }
    }

    /// An outline and a query, mostly made from one of its names.
    fn asked() -> impl Strategy<Value = (Vec<Item>, String)> {
        let ask = prop_oneof![
            2 => Just(Ask::Name),
            1 => Just(Ask::Display),
            2 => Just(Ask::Last),
            4 => Just(Ask::PlainLast),
            2 => Just(Ask::BareFull),
            2 => Just(Ask::BareLast),
            3 => Just(Ask::Spelled),
            3 => Just(Ask::SpelledFull),
            1 => Just(Ask::Delete),
            1 => Just(Ask::Insert),
            1 => Just(Ask::Replace),
            1 => Just(Ask::Truncate),
        ];
        let other = prop_oneof![2 => name(), 1 => any::<String>()];
        let query = (prop::option::weighted(0.85, ask), other);
        (items(), query, any::<Index>(), any::<Index>()).prop_map(
            |(items, (ask, other), pick, at)| {
                let all = flat(&items);
                let query = match ask {
                    Some(ask) if !all.is_empty() => ask.of(all[pick.index(all.len())], at),
                    _ => other,
                };
                (items, query)
            },
        )
    }

    // ---- references ----

    /// The names in the pools, as keys and without their quotes.
    const NAMES: [(&str, &str); 7] = [
        ("x", "x"),
        ("inc", "inc"),
        ("get", "get"),
        ("имя", "имя"),
        ("'a.b'", "a.b"),
        ("'a#1'", "a#1"),
        ("'a-b'", "a-b"),
    ];

    /// Every way to write the name `text` that needs no escape.
    fn spellings(text: &str) -> [String; 4] {
        [
            format!("'{text}'"),
            format!("\"{text}\""),
            format!("['{text}']"),
            format!("[\"{text}\"]"),
        ]
    }

    /// The last part `last` of a name, in one of its spellings.
    fn spell(last: &str, at: Index) -> String {
        let Some((key, text)) = NAMES.iter().find(|(key, _)| last.starts_with(key)) else {
            return last.to_string();
        };
        format!("{}{}", at.get(&spellings(text)), &last[key.len()..])
    }

    /// `query` with its last name spelled as the key, if it is spelled in
    /// another way.
    fn keyed(query: &str) -> Option<String> {
        ["", "#2"].iter().find_map(|number| {
            let name = query.strip_suffix(number)?;
            NAMES.iter().find_map(|(key, text)| {
                spellings(text).iter().find_map(|s| {
                    let head = name.strip_suffix(s.as_str())?;
                    let whole = head.is_empty() || head.ends_with(['.', '/', ' ']);
                    (whole && s != key).then(|| format!("{head}{key}{number}"))
                })
            })
        })
    }

    /// `A.B.x` -> (`A.B.`, `x`), `C.'a.b'` -> (`C.`, `'a.b'`).
    fn split(name: &str) -> (&str, &str) {
        if let Some(at) = name.find("'a.b'") {
            let start = ["get ", "set ", "field "]
                .iter()
                .find(|a| name[..at].ends_with(**a));
            return name.split_at(at - start.map_or(0, |a| a.len()));
        }
        name.split_at(name.rfind(['/', '.']).map_or(0, |i| i + 1))
    }

    /// `field x` -> `x`.
    fn bare(last: &str) -> Option<&str> {
        let (word, rest) = last.split_once(' ')?;
        ["field", "get", "set"].contains(&word).then_some(rest)
    }

    /// The first level at which `item` answers to `query`, in the module
    /// doc's order.
    fn level(item: &Item, query: &str) -> Option<usize> {
        let (owner, last) = split(&item.name);
        if item.name == query || item.display == query {
            Some(0)
        } else if last == query || plain(last) == query {
            Some(1)
        } else {
            let bare = bare(last)?;
            [bare, plain(bare)]
                .iter()
                .any(|b| *b == query || format!("{owner}{b}") == query)
                .then_some(2)
        }
    }

    /// `x#2` -> `x`. The pools have no other number, and no private `#x`.
    fn plain(last: &str) -> &str {
        last.strip_suffix("#2").unwrap_or(last)
    }

    /// The level reached, and the ids of every item at it.
    fn reference(all: &[&Item], query: &str) -> (Option<usize>, Vec<usize>) {
        let (best, hits) = by_key(all, query);
        let Some(key) = keyed(query).filter(|_| best.is_none()) else {
            return (best, hits);
        };
        // Another spelling names a member only.
        let members: Vec<&Item> = all
            .iter()
            .copied()
            .filter(|i| i.kind == EntityKind::Method)
            .collect();
        by_key(&members, &key)
    }

    fn by_key(all: &[&Item], query: &str) -> (Option<usize>, Vec<usize>) {
        let best = all.iter().filter_map(|i| level(i, query)).min();
        let hits = all
            .iter()
            .filter(|i| best.is_some() && level(i, query) == best)
            .map(|i| i.start)
            .collect();
        (best, hits)
    }

    /// `Lookup` in a comparable form.
    fn outcome(found: Lookup) -> (&'static str, Vec<usize>) {
        match found {
            Lookup::Found(i) => ("found", vec![i.start]),
            Lookup::Ambiguous(list) => ("ambiguous", list.iter().map(|i| i.start).collect()),
            Lookup::Missing => ("missing", Vec::new()),
        }
    }

    /// Levenshtein distance by the full matrix.
    fn levenshtein(a: &str, b: &str) -> usize {
        let a: Vec<char> = a.chars().collect();
        let b: Vec<char> = b.chars().collect();
        let mut d = vec![vec![0; b.len() + 1]; a.len() + 1];
        for i in 0..=a.len() {
            for j in 0..=b.len() {
                d[i][j] = if i == 0 || j == 0 {
                    i + j
                } else {
                    let replace = d[i - 1][j - 1] + usize::from(a[i - 1] != b[j - 1]);
                    replace.min(d[i - 1][j] + 1).min(d[i][j - 1] + 1)
                };
            }
        }
        d[a.len()][b.len()]
    }

    /// How far `display` is from `query`; 0 when it contains it.
    fn score(display: &str, query: &str) -> usize {
        let (display, query) = (display.to_lowercase(), query.to_lowercase());
        if display.contains(&query) {
            return 0;
        }
        levenshtein(&query, &display).min(levenshtein(last_part(&query), last_part(&display)))
    }

    /// The sorted scores of every name `closest` may offer, and how many of
    /// them are near.
    fn scores(all: &[&Item], query: &str) -> (Vec<usize>, usize) {
        let mut scores: Vec<usize> = all
            .iter()
            .filter(|i| i.kind != EntityKind::Import)
            .map(|i| score(&i.display, query))
            .collect();
        scores.sort_unstable();
        let limit = query.chars().count().div_ceil(3).max(1);
        let near = scores.iter().filter(|s| **s <= limit).count();
        (scores, near)
    }

    // ---- texts ----

    /// A word and a text made of it and of what may stand next to it. No
    /// combining marks: `mentions` takes one for a word boundary (`cafe` in
    /// `cafe\u{301}`), a known limit of the text scan.
    fn texts() -> impl Strategy<Value = (String, String)> {
        let plain = &["add", "é", "имя", "日本", "_x", ""][..];
        // Hits of these can overlap.
        let spaced = &["x x", "a-a"][..];
        let glue = &["a", "é", "я", "_", "$", "-", " ", "\n", "(", " ("][..];
        prop_oneof![3 => select(plain), 2 => select(spaced)].prop_flat_map(move |word| {
            // The word without its first char makes hits that overlap.
            let tail = word.char_indices().nth(1).map_or("", |(i, _)| &word[i..]);
            // The first hit is rejected for the `a`, the one it overlaps is not.
            let overlap = format!("a{word}{tail}");
            let piece = prop_oneof![
                4 => Just(word.to_string()),
                4 => Just(tail.to_string()),
                6 => select(glue).prop_map(str::to_string),
                1 => Just(overlap),
            ];
            (
                Just(word.to_string()),
                prop::collection::vec(piece, 0..8).prop_map(|p| p.concat()),
            )
        })
    }

    fn ident(c: char) -> bool {
        c.is_alphanumeric() || c == '_' || c == '$'
    }

    /// Try every position of `text`.
    fn scan(text: &str, word: &str, call: bool, ident: fn(char) -> bool) -> bool {
        !word.is_empty()
            && text.char_indices().any(|(at, _)| {
                let Some(after) = text[at..].strip_prefix(word) else {
                    return false;
                };
                !text[..at].chars().next_back().is_some_and(ident)
                    && !after.chars().next().is_some_and(ident)
                    && (!call || after.chars().find(|c| !c.is_whitespace()) == Some('('))
            })
    }

    // ---- real sources ----

    const SOURCES: [(&str, &str); 4] = [
        (
            "a.ts",
            "import { q } from './q';\n\nexport function over(a: string): void;\nexport function over(a: number): void;\nexport function over(a: any) { q(a); }\n\nclass C {\n  y = 1;\n  get x() { return over(1); }\n  set x(v) { this.y = v; }\n  имя() { return this.x; }\n}\n\ndescribe('a.b/c', () => {\n  it('is \\'x\\'', () => { over(2); });\n});\n",
        ),
        (
            "a.py",
            "import os\n\nclass C:\n    y = 1\n\n    @property\n    def x(self):\n        return self.y\n\n    @x.setter\n    def x(self, v):\n        self.y = v\n\n    def имя(self):\n        return top(self.x)\n\nif os:\n    def top(a):\n        return a\nelse:\n    def top(a):\n        return C()\n",
        ),
        (
            "a.go",
            "package a\n\nimport \"fmt\"\n\ntype S struct {\n\tName string\n\tИмя  int\n}\n\ntype I interface {\n\tGet() int\n}\n\nfunc (s *S) Get() int { return s.Имя }\n\nfunc top(s *S) { fmt.Println(s.Get()) }\n",
        ),
        (
            "a.rs",
            "use std::fmt;\n\nstruct S {\n    x: u8,\n    имя: u8,\n}\n\nimpl S {\n    fn x(&self) -> u8 { self.x }\n    fn get(&self) -> u8 { self.x() }\n}\n\nimpl fmt::Display for S {\n    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result { write!(f, \"{}\", self.get()) }\n}\n\nmod m {\n    fn top() {}\n}\n",
        ),
    ];

    #[derive(Debug, Clone)]
    struct Source {
        path: &'static str,
        text: String,
        intact: bool,
    }

    impl Source {
        fn outline(&self) -> Outline {
            outline::outline(self.lang(), &self.text)
        }
        fn lang(&self) -> Option<Language> {
            Language::from_path(Path::new(self.path))
        }
    }

    /// A source as it is, cut short, or with garbage put in.
    fn source() -> impl Strategy<Value = Source> {
        let garbage = prop_oneof![
            select(&["{", "}", "\"", "/*", "é", "\0", "\r\n", "class ", "def ("][..])
                .prop_map(str::to_string),
            any::<String>(),
        ];
        (select(&SOURCES[..]), 0..3, any::<Index>(), garbage).prop_map(
            |((path, src), change, at, garbage)| {
                let ends: Vec<usize> = src.char_indices().map(|(i, _)| i).collect();
                let at = *at.get(&ends);
                let text = match change {
                    0 => src.to_string(),
                    1 => src[..at].to_string(),
                    _ => format!("{}{garbage}{}", &src[..at], &src[at..]),
                };
                Source {
                    path,
                    text,
                    intact: change == 0,
                }
            },
        )
    }

    proptest! {
        #![proptest_config(config())]

        #[test]
        fn lookup_agrees_with_reference((items, query) in asked()) {
            let all = flat(&items);
            let (_, hits) = reference(&all, &query);
            let tag = match hits.len() {
                0 => "missing",
                1 => "found",
                _ => "ambiguous",
            };
            prop_assert_eq!(outcome(lookup(TS, &all, &query)), (tag, hits));
        }

        #[test]
        fn same_level_is_ambiguous(
            mut items in items().prop_filter("an item", |i| !i.is_empty()),
            pick in any::<Index>(),
            place in any::<Index>(),
        ) {
            let mut twin = (*pick.get(&flat(&items))).clone();
            let ids = [twin.start, usize::MAX];
            twin.start = ids[1];
            twin.members.clear();
            let name = twin.name.clone();
            items.insert(place.index(items.len() + 1), twin);
            let all = flat(&items);

            let (tag, hits) = outcome(lookup(TS, &all, &name));
            prop_assert_eq!(tag, "ambiguous");
            prop_assert!(ids.iter().all(|id| hits.contains(id)), "{:?}", hits);

            // A shorter query may stop at another item's level, but never
            // shows one of the two without the other.
            let (owner, last) = split(&name);
            let bare = bare(last).unwrap_or(last);
            for query in [last.to_string(), bare.to_string(), format!("{owner}{bare}")] {
                let (tag, hits) = outcome(lookup(TS, &all, &query));
                prop_assert_eq!(hits.contains(&ids[0]), hits.contains(&ids[1]));
                prop_assert!(tag != "missing", "{}", query);
            }
        }

        #[test]
        fn closest_is_bounded_and_sorted((items, query) in asked(), n in 0usize..8) {
            let all = flat(&items);
            let got = closest(&all, &query, n);
            let (scores, near) = scores(&all, &query);
            let len = if near == 0 { n.min(3).min(scores.len()) } else { near.min(n) };
            prop_assert!(got.len() <= n);
            prop_assert_eq!(got.len(), len);
            for name in &got {
                let in_file = all
                    .iter()
                    .filter(|i| i.kind != EntityKind::Import && i.display == *name)
                    .count();
                let listed = got.iter().filter(|g| *g == name).count();
                prop_assert!(listed <= in_file, "{} listed {} times", name, listed);
            }
            let got: Vec<usize> = got.iter().map(|name| score(name, &query)).collect();
            prop_assert_eq!(&got[..], &scores[..len]);
        }

        #[test]
        fn mentions_agrees_with_scan((word, text) in texts()) {
            for call in [false, true] {
                prop_assert_eq!(
                    mentions(Some(&text), &word, call),
                    scan(&text, &word, call, ident),
                    "call: {}", call
                );
            }
        }

        #[test]
        fn real_outlines_never_panic(
            source in source(),
            pick in any::<Index>(),
            query in any::<String>(),
            n in 0usize..8,
        ) {
            mentions(Some(&source.text), &query, false);
            mentions(Some(&query), "x", true);
            if let Outline::Entities { items, .. } = source.outline() {
                let all = flat(&items);
                lookup(TS, &all, &query);
                closest(&all, &query, n);
                for item in &all {
                    for name in [&item.name, &item.display] {
                        let shown = match lookup(TS, &all, name) {
                            Lookup::Found(i) => std::ptr::eq(i, *item),
                            Lookup::Ambiguous(list) => list.iter().any(|i| std::ptr::eq(*i, *item)),
                            Lookup::Missing => false,
                        };
                        prop_assert!(shown, "`{}` shows another entity or none", name);
                        prop_assert!(closest(&all, name, n).len() <= n);
                    }
                }
                if !all.is_empty() {
                    let target = *pick.get(&all);
                    for name in callers(source.lang(), &items, target, &source.text) {
                        prop_assert!(all.iter().any(|i| i.name == name), "{}", name);
                    }
                }
            }
        }
    }

    /// The strategies above reach every outcome, so no property passes on
    /// empty input alone.
    #[test]
    fn generator_reaches_every_outcome() {
        const WHAT: [&str; 13] = [
            "found by full name",
            "found by last part",
            "found by bare member",
            "ambiguous",
            "missing",
            "closest: a near name",
            "closest: no near name",
            "mentioned",
            "not mentioned",
            "rejected for a non-ASCII neighbour only",
            "intact source with entities",
            "mentioned only by a hit that overlaps a rejected one",
            "ambiguous by a numbered repeat",
        ];
        let seen: [Cell<u32>; WHAT.len()] = Default::default();
        let count = |i: usize, hit: bool| seen[i].set(seen[i].get() + u32::from(hit));
        let config = config();
        let least = config.cases / 50;
        TestRunner::new(config)
            .run(
                &(asked(), texts(), source()),
                |((items, query), (word, text), source)| {
                    let all = flat(&items);
                    let (level, _) = reference(&all, &query);
                    match lookup(TS, &all, &query) {
                        Lookup::Found(_) => count(level.unwrap(), true),
                        Lookup::Ambiguous(hits) => {
                            count(3, true);
                            let repeat = hits.iter().any(|i| i.name.ends_with("#2"));
                            count(12, level > Some(0) && repeat && !query.ends_with("#2"));
                        }
                        Lookup::Missing => count(4, true),
                    }
                    let (scores, near) = scores(&all, &query);
                    count(5, near > 0);
                    count(6, near == 0 && !scores.is_empty());
                    let hit = mentions(Some(&text), &word, false);
                    count(7, hit);
                    count(8, !hit);
                    let ascii = |c: char| c.is_ascii() && ident(c);
                    count(9, !hit && scan(&text, &word, false, ascii));
                    // What a scan of `match_indices` would say.
                    let apart = text.match_indices(&word).any(|(at, _)| {
                        !text[..at].chars().next_back().is_some_and(ident)
                            && !text[at + word.len()..].chars().next().is_some_and(ident)
                    });
                    count(11, hit && !apart);
                    if source.intact {
                        let ok = matches!(
                            source.outline(),
                            Outline::Entities { items, .. } if flat(&items).len() >= 5
                        );
                        prop_assert!(ok, "{} has too few entities", source.path);
                        count(10, true);
                    }
                    Ok(())
                },
            )
            .unwrap();
        for (what, seen) in WHAT.iter().zip(&seen) {
            assert!(seen.get() >= least, "{what}: {} of {least}", seen.get());
        }
    }
}
