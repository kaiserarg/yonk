//! TS/JS imports where one side only changed module paths and the other
//! rewrote the block: sorted it, dropped its blank lines, joined two
//! statements from one module (bead yonk-cw5k9.5).
//!
//! ```ts
//! import { a } from './old/a';     // ours: './new/a'
//!
//! import { b } from './b';         // theirs: sorted, no blank line
//! ```
//!
//! [`crate::imports::merge_imports`] needs the same lines between the
//! statements in every version and one statement per key, so it declines. Here
//! the result is the rewriting side's text with the other side's new paths put
//! into it, and nothing else. It is only given when each statement with a new
//! path is still there, with the same names and the old path, and when neither
//! side's new code uses a name (or a quoted path) that the other side changed.
//! Every doubt declines, and the conflict stays.
//!
//! The other shape, [`beside`], is an import one side added next to one that
//! the other side removed, took names from or gave names to (bead
//! yonk-cw5k9.25). The same checks follow.
//!
//! Python imports have a rule of their own, [`python`] (bead yonk-cw5k9.38):
//! the names both sides added at one place are merged as a set.
//!
//! The third, [`prefixed`], is a side that only wrote `@/` before its import
//! paths (bead yonk-cw5k9.44). It has checks of its own.
//!
//! The fourth, [`respaced`], is two sides that made the same edit and differ in
//! blank lines only (bead yonk-k6kjg). Each side's code was written against
//! exactly the statements of the result, so no code has to be looked at.
//!
//! The last, [`as_sets`], is two sides that each rewrote one block their own
//! way: ours' block with theirs' names taken out and put in.
//!
//! This is also the only place that is handed the whole files for every kind
//! of unit, so it passes the units that are no imports on to the rules that
//! need them.

use super::beside_statement::{self, join_regions};
use super::{line, list_removals, mentions};
use crate::imports::merge_imports;
use crate::parse::{parse_entities_many, parse_with_tree};
use crate::{EntityKind, Language};
use std::borrow::Cow;
use std::collections::{BTreeSet, HashMap, HashSet};
use std::ops::Range;
use tree_sitter::Node;

/// Merge the import unit `texts` (`[base, ours, theirs]`) of `files`.
pub(super) fn merge(
    texts: [&str; 3],
    kind: EntityKind,
    opts: &line::MergeOptions,
    lang: Language,
    files: [&str; 3],
) -> Option<String> {
    if kind != EntityKind::Import {
        return list_removals::with_files(texts, opts, lang, files)
            .or_else(|| beside_statement::jsx(texts, opts, lang, files));
    }
    if lang == Language::Python {
        if files.iter().any(python_unsafe) {
            return None;
        }
        return python(texts, opts, files).or_else(|| as_sets(lang, texts, opts, files));
    }
    if !matches!(
        lang,
        Language::TypeScript | Language::Tsx | Language::JavaScript
    ) {
        return None;
    }
    // A side that changed the line endings is `line_endings`' case.
    let crlf = files.map(|f| f.contains("\r\n"));
    if crlf != [crlf[0]; 3] {
        return None;
    }
    moved(texts, opts, lang, files)
        .or_else(|| prefixed(lang, texts, files))
        .or_else(|| respaced(lang, texts))
        .or_else(|| as_sets(lang, texts, opts, files))
}

/// Both sides have the same statements in the same order; the blank lines
/// around each are merged three ways. `None` with any comment: a blank line
/// can take a directive away from its statement.
fn respaced(lang: Language, [b, o, t]: [&str; 3]) -> Option<String> {
    let ours = Lines::read(lang, o)?;
    let theirs = Lines::read(lang, t)?;
    if ours.items.len() != theirs.items.len() {
        return None;
    }
    let base = Lines::read(lang, b)?;
    if base.items.iter().any(|(_, stmt)| stmt.is_none()) {
        return None;
    }
    let split = |line: &str| line.len() - line.trim_start().len();
    let mut out = String::with_capacity(o.len().max(t.len()));
    for (i, ((one, stmt), (two, _))) in ours.items.iter().zip(&theirs.items).enumerate() {
        let path = stmt.as_ref()?.path;
        let (above, text) = one.split_at(split(one));
        let (other, same) = two.split_at(split(two));
        if text != same {
            return None;
        }
        let above = if above == other {
            above
        } else if i == 0 {
            // These belong to what is above the block.
            return None;
        } else {
            // By path alone: `import` may have become `import type`.
            let mut was = base
                .items
                .iter()
                .filter(|(_, s)| s.as_ref().is_some_and(|s| s.path == path));
            let (line, _) = was.next()?;
            if was.next().is_some() {
                return None;
            }
            either(line.get(..split(line))?, above, other)?
        };
        out.push_str(above);
        out.push_str(text);
    }
    out.push_str(either(base.rest, ours.rest, theirs.rest)?);
    Some(out)
}

/// The three-way merge of a text that is taken whole.
fn either<'a>(base: &str, ours: &'a str, theirs: &'a str) -> Option<&'a str> {
    if ours == theirs || theirs == base {
        Some(ours)
    } else {
        (ours == base).then_some(theirs)
    }
}

/// New paths put into a rewritten block, or [`beside`].
fn moved(
    texts: [&str; 3],
    opts: &line::MergeOptions,
    lang: Language,
    files: [&str; 3],
) -> Option<String> {
    let [b, o, t] = texts;
    let base = Block::read(lang, b)?;
    let ours = Block::read(lang, o)?;
    let theirs = Block::read(lang, t)?;
    let text = match (
        repathed(&base, &ours, &theirs),
        repathed(&base, &theirs, &ours),
    ) {
        (Some(x), Some(y)) if x != y => return None,
        (x, y) => match x.or(y) {
            Some(text) => text,
            None => beside(lang, texts, [&base, &ours, &theirs], opts)?,
        },
    };
    // Neither side's new code may use what the other side changed.
    let [fb, fo, ft] = files;
    let code = base.cut_from(fb)?;
    for (side, file, other) in [(&ours, fo, &theirs), (&theirs, ft, &ours)] {
        let changed = Changed::between(&base, other);
        // Nor may its imports take a new name from a path the other side left.
        let had = base.meanings();
        if side
            .meanings()
            .iter()
            .any(|m| changed.left.contains(m.path) && !had.contains(m))
        {
            return None;
        }
        // Nor may it start on a path near one the other side moved a name away
        // from. `repathed` asks this of the layout only; when both sides just
        // changed paths, either can be the layout, so both are asked here.
        let moved = moved_from(&base, other);
        let known: HashSet<&str> = base.stmts.iter().map(|s| s.path).collect();
        if side
            .stmts
            .iter()
            .any(|s| !known.contains(s.path) && may_have_moved(s.path, &moved))
        {
            return None;
        }
        if new_code_uses(lang, &code, &side.cut_from(file)?, &changed)? {
            return None;
        }
    }
    Some(text)
}

/// The line merge with every conflict joined by [`join`], when it imports what
/// the two sides' changes add up to.
fn beside(
    lang: Language,
    texts: [&str; 3],
    [base, ours, theirs]: [&Block; 3],
    opts: &line::MergeOptions,
) -> Option<String> {
    // A directive could end up on another statement.
    let comment = |l: &str| l.contains("//") || l.contains("/*") || l.trim().starts_with('*');
    let directive = |l: &str| comment(l) && DIRECTIVES.iter().any(|d| l.contains(d));
    if texts.iter().any(|t| t.lines().any(directive)) {
        return None;
    }
    let text = join_regions(texts, opts, |[b, o, t]| {
        let [b, o, t] = [
            Lines::read(lang, b)?,
            Lines::read(lang, o)?,
            Lines::read(lang, t)?,
        ];
        join(&b, &o, &t).or_else(|| join(&b, &t, &o))
    })?;
    (Block::read(lang, &text)?.meanings() == both_changes(base, ours, theirs)).then_some(text)
}

/// What the imports mean with the changes of both sides.
fn both_changes<'a>(
    base: &Block<'a>,
    ours: &Block<'a>,
    theirs: &Block<'a>,
) -> HashSet<Meaning<'a>> {
    both_edits([base, ours, theirs].map(Block::meanings))
}

/// The only prefix that is known to be another spelling of the same module.
/// `src/` before a path can be a folder that moved.
const ALIAS: &str = "@/";

/// One side put [`ALIAS`] before its import paths and the other edited the
/// imports: both spellings are one module, and the statements are merged as a
/// set in the new one.
fn prefixed(lang: Language, [b, o, t]: [&str; 3], [fb, fo, ft]: [&str; 3]) -> Option<String> {
    // Most conflicts end here, before anything is parsed.
    if !o.contains(ALIAS) && !t.contains(ALIAS) {
        return None;
    }
    let [base, ours, theirs] = [
        Block::read(lang, b)?,
        Block::read(lang, o)?,
        Block::read(lang, t)?,
    ];
    let respells = [
        respelled_paths(&base, &ours),
        respelled_paths(&base, &theirs),
    ];
    let (paths, other, cut) = match respells.each_ref().map(HashSet::is_empty) {
        [false, true] => (&ours, &theirs, [fo, ft]),
        [true, false] => (&theirs, &ours, [ft, fo]),
        _ => return None,
    };
    // Imports in the old spelling are no uses, so these are cut out as written.
    let code = [
        base.cut_from(fb)?,
        paths.cut_from(cut[0])?,
        other.cut_from(cut[1])?,
    ];
    let [ours, theirs] = respells;
    let old = if ours.is_empty() { theirs } else { ours };
    in_one_spelling(lang, [&base, paths, other], &old, &code)
}

/// Whether `text` is what [`prefixed`] makes of the import block: a name whose
/// path only got [`ALIAS`] there still stands for the same.
pub(super) fn respelled(lang: Language, texts: [&str; 3], files: [&str; 3], text: &str) -> bool {
    matches!(
        lang,
        Language::TypeScript | Language::Tsx | Language::JavaScript
    ) && prefixed(lang, texts, files).as_deref() == Some(text)
}

/// The paths of `base` that `side` now writes with [`ALIAS`].
fn respelled_paths<'a>(base: &Block<'a>, side: &Block) -> HashSet<&'a str> {
    let now: HashSet<&str> = side.stmts.iter().map(|s| s.path).collect();
    base.stmts
        .iter()
        .map(|s| s.path)
        .filter(|p| !p.starts_with(['.', '@']) && !now.contains(p))
        .filter(|p| now.contains(format!("{ALIAS}{p}").as_str()))
        .collect()
}

/// The part of a path before its first `/`.
fn first(path: &str) -> &str {
    path.split('/').next().unwrap_or(path)
}

/// `paths` wrote [`ALIAS`] before the paths `old` of `base`; `other` did not.
/// `code` is the three files without these imports, in the same order.
fn in_one_spelling(
    lang: Language,
    [base, paths, other]: [&Block; 3],
    old: &HashSet<&str>,
    code: &[String; 3],
) -> Option<String> {
    // The top folders that have the new spelling. A name without a `/` can also
    // be a package that got a wrapper: nothing new may come from those.
    let tops: HashSet<&str> = old.iter().map(|p| first(p)).collect();
    let folders = old.iter().filter(|p| p.contains('/'));
    let folders: HashSet<&str> = folders.map(|p| first(p)).collect();
    let unsure = |path: &str| {
        let path = path.strip_prefix(ALIAS).unwrap_or(path);
        tops.contains(first(path)) && !folders.contains(first(path))
    };
    let bare: HashSet<&str> = paths.stmts.iter().map(|s| first(s.path)).collect();
    if !tops.is_disjoint(&bare) {
        return None;
    }
    // A new path in a folder that nothing is known about.
    let known: HashSet<&str> = base.stmts.iter().map(|s| s.path).collect();
    if other.stmts.iter().map(|s| s.path).any(|p| {
        !known.contains(p)
            && p.contains('/')
            && !p.starts_with(['.', '@'])
            && !tops.contains(first(p))
            && !bare.contains(first(p))
    }) {
        return None;
    }
    let (base_text, other_text) = (with_alias(base, &tops)?, with_alias(other, &tops)?);
    let base = Block::read(lang, &base_text)?;
    let other = Block::read(lang, &other_text)?;

    // A name that a side kept must still be the same thing: a new path is a
    // move here, and a new alias is no set edit.
    let had = base.meanings();
    let locals: HashSet<&str> = had.iter().map(|m| m.local).collect();
    if [paths, &other].iter().any(|side| {
        let now = side.meanings();
        now.iter()
            .any(|m| locals.contains(m.local) && !had.contains(m))
    }) {
        return None;
    }

    let [base_code, paths_code, other_code] = code;
    let (new_paths, new_other) = (added(&base, paths), added(&base, &other));
    if new_other.iter().any(|m| unsure(m.path)) {
        return None;
    }
    let shared: HashSet<&str> = new_paths
        .intersection(&new_other)
        .map(|m| m.local)
        .collect();
    for (new, side_code, against, respells) in [
        (&new_paths, paths_code, &other, false),
        (&new_other, other_code, paths, true),
    ] {
        let mut changed = Changed::between(&base, against);
        if new.iter().any(|m| changed.left.contains(m.path)) {
            return None;
        }
        // Both sides mean the same by these.
        changed.locals.retain(|l| !shared.contains(l));
        // Code may still name a module in the old spelling, and any module in
        // these folders once the other side gave that spelling up.
        let in_quotes = |p: String| ['"', '\'', '`'].map(|q| format!("{q}{p}"));
        for path in &changed.left {
            if let Some(p) = path.strip_prefix(ALIAS) {
                changed.quoted.extend(in_quotes(p.to_owned()));
            }
        }
        if respells {
            let unsure = had.iter().filter(|m| unsure(m.path));
            changed.locals.extend(unsure.map(|m| m.local));
            for top in &tops {
                changed.quoted.extend(in_quotes(format!("{top}/")));
            }
        }
        if new_code_uses(lang, base_code, side_code, &changed)? {
            return None;
        }
    }
    if used_twice(lang, [paths_code, other_code], &shared)? {
        return None;
    }

    let text = join_as_set(lang, [&base, paths, &other], code)?;
    let result = Block::read(lang, &text)?;
    (once_each(&result) && result.meanings() == both_changes(&base, paths, &other)).then_some(text)
}

/// The block's text with [`ALIAS`] before every path in the folders `tops`.
fn with_alias(block: &Block, tops: &HashSet<&str>) -> Option<String> {
    let new: HashMap<usize, String> = block
        .stmts
        .iter()
        .enumerate()
        .filter(|(_, s)| tops.contains(first(s.path)))
        .map(|(i, s)| (i, format!("{ALIAS}{}", s.path)))
        .collect();
    block.with_paths(&new.iter().map(|(i, p)| (*i, p.as_str())).collect())
}

/// What `side` imports and `base` does not.
fn added<'a>(base: &Block<'a>, side: &Block<'a>) -> HashSet<Meaning<'a>> {
    let had = base.meanings();
    side.meanings().difference(&had).copied().collect()
}

/// Whether both sides use one of `names`, which both started to import, in
/// the same entity, and not in the same way: likely one addition, made in two
/// places, that a merge would leave there twice.
fn used_twice(lang: Language, code: [&str; 2], names: &HashSet<&str>) -> Option<bool> {
    if names.is_empty() {
        return Some(false);
    }
    let [one, two] = parse_entities_many(lang, code);
    let (one, two) = (one.ok()?, two.ok()?);
    let mut texts: HashMap<_, Vec<&str>> = HashMap::new();
    for e in &one {
        let text = code[0].get(e.span.clone())?.trim();
        texts
            .entry((e.kind, e.name.as_str()))
            .or_default()
            .push(text);
    }
    for e in &two {
        let text = code[1].get(e.span.clone())?.trim();
        let same = texts.get(&(e.kind, e.name.as_str()));
        if same
            .into_iter()
            .flatten()
            .any(|was| *was != text && names.iter().any(|n| mentions(was, n) && mentions(text, n)))
        {
            return Some(true);
        }
    }
    Some(false)
}

/// Whether no two statements import from one module in the same way.
fn once_each(block: &Block) -> bool {
    let mut seen = HashSet::new();
    block.stmts.iter().all(|s| seen.insert((s.path, s.typed)))
}

/// An import statement with the lines around it.
struct Item<'a> {
    /// The blank lines above it.
    above: &'a str,
    /// The statement with its line end.
    text: Cow<'a, str>,
    path: &'a str,
    typed: bool,
}

/// The statements of a block, by module. `None` when it has a comment, which
/// could end up on another statement, or a module twice.
fn items<'a>(lang: Language, block: &Block<'a>) -> Option<(Vec<Item<'a>>, &'a str)> {
    if !once_each(block) {
        return None;
    }
    let lines = Lines::read(lang, block.text)?;
    let mut out = Vec::with_capacity(lines.items.len());
    for (line, stmt) in lines.items {
        let stmt = stmt?;
        let (above, text) = line.split_at(line.len() - line.trim_start().len());
        out.push(Item {
            above,
            text: Cow::Borrowed(text),
            path: stmt.path,
            typed: stmt.typed,
        });
    }
    Some((out, lines.rest))
}

/// `paths`' block, statement by statement, with what `other` did to base's.
fn join_as_set(
    lang: Language,
    [base, paths, other]: [&Block; 3],
    code: &[String; 3],
) -> Option<String> {
    let (was, _) = items(lang, base)?;
    let (mine, rest) = items(lang, paths)?;
    let (theirs, _) = items(lang, other)?;
    let find =
        |list: &[Item], key: (&str, bool)| list.iter().position(|i| (i.path, i.typed) == key);
    // Where `other` moved a statement to cannot be carried over.
    let order: Vec<usize> = theirs
        .iter()
        .filter_map(|i| find(&was, (i.path, i.typed)))
        .collect();
    if order.iter().zip(order.iter().skip(1)).any(|(a, b)| a > b) {
        return None;
    }
    let same = |a: &Item, b: &Item| a.text.trim_end() == b.text.trim_end();

    // Blank lines before the first statement belong to what is above it.
    let top = mine.first()?.above;
    let mut out: Vec<Item> = Vec::with_capacity(mine.len() + theirs.len());
    let mut above = "";
    for mut item in mine {
        let key = (item.path, item.typed);
        if item.above.is_empty() {
            item.above = above;
        }
        let b = find(&was, key).and_then(|i| was.get(i));
        let t = find(&theirs, key).and_then(|i| theirs.get(i));
        match (b, t) {
            // Only `paths` has it.
            (None, None) => {}
            (Some(_), None) => {
                // `other` removed it, so `paths` may have changed its layout only.
                if !same_names(base, paths, key) {
                    return None;
                }
                above = item.above;
                continue;
            }
            (Some(b), Some(t)) if same(b, t) => {}
            (_, Some(t)) if same(&item, t) => {}
            (Some(b), Some(t)) if same(b, &item) => item.text = t.text.clone(),
            (b, Some(t)) => {
                // The files as `merge_imports` expects them, with the statement.
                let b = b.map_or("", |b| &b.text);
                let [cb, cp, ct] = code;
                let files = [(b, cb), (&*item.text, cp), (&*t.text, ct)];
                let [fb, fp, ft] = files.map(|(stmt, code)| format!("{stmt}{code}"));
                let text = merge_imports(lang, b, &item.text, &t.text, [&fb, &fp, &ft])?;
                item.text = Cow::Owned(text);
            }
        }
        above = "";
        out.push(item);
    }
    // Statements that `paths` removed.
    for b in &was {
        let key = (b.path, b.typed);
        let gone = !paths.stmts.iter().any(|s| (s.path, s.typed) == key);
        if gone && find(&theirs, key).is_some() && !same_names(base, other, key) {
            return None;
        }
    }
    // Statements that only `other` has, each beside one that was near it.
    let alias = |i: &Item| i.path.starts_with(ALIAS);
    for (n, new) in theirs.iter().enumerate() {
        let key = (new.path, new.typed);
        if find(&was, key).is_some() || find(&out, key).is_some() {
            continue;
        }
        let near = |i: &&Item| alias(i) == alias(new);
        let place = |i: &Item| find(&out, (i.path, i.typed));
        let after = theirs.get(..n)?.iter().rev().filter(near).find_map(place);
        let before = theirs.get(n + 1..)?.iter().filter(near).find_map(place);
        let (at, above) = match (after, before) {
            (Some(i), _) => (i + 1, ""),
            (None, Some(i)) => (i, std::mem::take(&mut out.get_mut(i)?.above)),
            (None, None) => (out.len(), ""),
        };
        out.insert(
            at,
            Item {
                above,
                text: new.text.clone(),
                path: new.path,
                typed: new.typed,
            },
        );
    }
    out.first_mut()?.above = top;
    let mut text = String::with_capacity(paths.text.len() + 128);
    for item in &out {
        text.push_str(item.above);
        text.push_str(&item.text);
    }
    text.push_str(rest);
    Some(text)
}

/// Whether both blocks import the same names from the module `key`.
fn same_names(one: &Block, two: &Block, key: (&str, bool)) -> bool {
    let here = |s: &&Stmt| (s.path, s.typed) == key;
    let (one, two) = (one.stmts.iter().find(here), two.stmts.iter().find(here));
    one.zip(two).is_some_and(|(a, b)| a.bindings == b.bindings)
}

/// The set that both sides' additions to and removals from base make.
fn both_edits<T: Copy + Eq + std::hash::Hash>([b, o, t]: [HashSet<T>; 3]) -> HashSet<T> {
    b.iter()
        .filter(|m| o.contains(m) && t.contains(m))
        .chain(o.difference(&b))
        .chain(t.difference(&b))
        .copied()
        .collect()
}

/// Comments (in lower case) that say something about an import's line or place.
const PYTHON_DIRECTIVES: &[&str] = &["noqa", "fmt:", "ruff:", "type:", "pylint:", "\\"];

/// Whether the imports of the Python file `f` cannot be read line by line: a
/// star import can bind any name, and a `\` may hide one on the next line.
fn python_unsafe(f: &&str) -> bool {
    let star = |l: &str| {
        let mut after = l.split("import").skip(1);
        after.any(|r| r.trim_start().starts_with(['*', '\\']))
    };
    f.contains('\r') || f.contains("isort:") || f.lines().any(star)
}

/// The line merge of a Python import block with every conflict joined by
/// [`python_region`], when it imports what the two sides' changes add up to,
/// moves no import past another, and neither side's new code uses a name or a
/// module that means something else in the result.
fn python(texts: [&str; 3], opts: &line::MergeOptions, files: [&str; 3]) -> Option<String> {
    let lang = Language::Python;
    let directive = |t: &&str| {
        let t = t.to_lowercase();
        PYTHON_DIRECTIVES.iter().any(|d| t.contains(d))
    };
    if texts.iter().any(directive) {
        return None;
    }
    let [b, o, t] = texts;
    let base = Block::read(lang, b)?;
    let ours = Block::read(lang, o)?;
    let theirs = Block::read(lang, t)?;
    if base.futures() != ours.futures() || base.futures() != theirs.futures() {
        return None;
    }

    let text = join_regions(texts, opts, python_region)?;
    let result = Block::read(lang, &text)?;
    let merged = result.meanings();
    if merged != both_edits([&base, &ours, &theirs].map(Block::meanings)) {
        return None;
    }
    // One thing under two names, or two statements for one module.
    let things: HashSet<_> = merged.iter().map(|m| (m.path, m.imported)).collect();
    let keys: Vec<_> = result.stmts.iter().map(Stmt::key).collect();
    let once: HashSet<_> = keys.iter().copied().collect();
    if things.len() != merged.len() || once.len() != keys.len() {
        return None;
    }
    // An import can have side effects: none may run before another that it ran
    // after in any version.
    for version in [&base, &ours, &theirs] {
        let was: Vec<_> = version.stmts.iter().map(Stmt::key).collect();
        let now = keys.iter().filter(|k| was.contains(k));
        if !now.eq(was.iter().filter(|k| once.contains(k))) {
            return None;
        }
    }
    let [fb, fo, ft] = files;
    let [code, code_o, code_t] = [base.cut_from(fb)?, ours.cut_from(fo)?, theirs.cut_from(ft)?];
    let others = other_imports(&code)?;
    if others != other_imports(&code_o)? || others != other_imports(&code_t)? {
        return None;
    }
    for (side, side_code, other) in [(&ours, &code_o, &theirs), (&theirs, &code_t, &ours)] {
        if !python_side_fits(&base, &code, side, side_code, other, &merged)? {
            return None;
        }
    }
    Some(text)
}

/// Every import statement in Python `code`, in order, with the kinds of the
/// nodes around it. `None` when it does not parse.
///
/// `code` is a file without its import block, so these are the imports after
/// other code or a comment, or in a block (`if`, `try`, a function). They may
/// bind any name again, and the checks here do not read them: a side that
/// adds, drops, moves or changes one is not merged.
fn other_imports(code: &str) -> Option<Vec<(Vec<&'static str>, &str)>> {
    let parsed = parse_with_tree(Language::Python, code).ok()?;
    if parsed.tree.root_node().has_error() {
        return None;
    }
    let mut out = Vec::new();
    let mut todo = vec![parsed.tree.root_node()];
    while let Some(node) = todo.pop() {
        if matches!(
            node.kind(),
            "import_statement" | "import_from_statement" | "future_import_statement"
        ) {
            let around = std::iter::successors(node.parent(), Node::parent);
            out.push((
                around.map(|n| n.kind()).collect(),
                code.get(node.byte_range())?,
            ));
        } else {
            let at = todo.len();
            todo.extend(children(node));
            todo.get_mut(at..)?.reverse();
        }
    }
    Some(out)
}

/// Whether what `side` changed, and what it left in place there, still means
/// the same with the imports `merged`:
/// `code` and `side_code` are base's and its files without their imports.
/// `None` when one does not parse.
fn python_side_fits(
    base: &Block,
    code: &str,
    side: &Block,
    side_code: &str,
    other: &Block,
    merged: &HashSet<Meaning>,
) -> Option<bool> {
    let had = base.meanings();
    let has = side.meanings();
    let added: Vec<_> = has.difference(&had).collect();
    // An import nothing uses may be there for its side effects.
    let used = python_names(side_code)?;
    let used_names: HashSet<&str> = used.iter().map(|&(_, n)| n).collect();
    if added.iter().any(|m| !used_names.contains(m.local)) {
        return Some(false);
    }
    // A module the other side left may be gone, and what is in it too.
    let left = Changed::between(base, other).left;
    if added.iter().any(|m| {
        let dot = if m.path.ends_with('.') { "" } else { "." };
        let whole = slashed(&[m.path, dot, m.imported].concat());
        left.iter().any(|l| {
            let l = slashed(l);
            whole == l || is_below(&whole, l.trim_end_matches('/'))
        })
    }) {
        return Some(false);
    }
    let moved: Vec<String> = moved_from(base, other).into_iter().map(slashed).collect();
    let moved = moved.iter().map(String::as_str).collect();
    let known: HashSet<&str> = base.stmts.iter().map(|s| s.path).collect();
    if side
        .stmts
        .iter()
        .any(|s| !known.contains(s.path) && may_have_moved(&slashed(s.path), &moved))
    {
        return Some(false);
    }
    // Names the result binds to something else than `side` does, or only one
    // of the two binds, and those modules, as in `patch("old.mod.f")`.
    let names = has.symmetric_difference(merged).map(|m| m.local);
    let modules = left.iter().map(|p| p.trim_start_matches('.'));
    let changed = Changed {
        locals: names.chain(modules).filter(|n| !n.is_empty()).collect(),
        left: HashSet::new(),
        quoted: Vec::new(),
    };
    if new_code_uses(Language::Python, code, side_code, &changed)? {
        return Some(false);
    }
    // The other side changed every use of a name it dropped, but not in the
    // code that `side` edited. And code that `side` edited may have stopped
    // binding a name (a parameter, a local, a constant) that the result
    // imports: a use that `side` left in place would then read the import.
    let lost: HashSet<&str> = has.difference(merged).map(|m| m.local).collect();
    let gained: HashSet<&str> = merged.difference(&has).map(|m| m.local).collect();
    if lost.is_empty() && gained.is_empty() {
        return Some(true);
    }
    let [old, new] = parse_entities_many(Language::Python, [code, side_code]);
    let (old, new) = (old.ok()?, new.ok()?);
    let was = if gained.is_empty() {
        Vec::new()
    } else {
        python_names(code)?
    };
    // The old text counts too: a deleted `Tray = 3` is only there.
    let versions = [(code, &old, was, -1isize), (side_code, &new, used, 1)];
    let mut count: HashMap<(EntityKind, &str, &str), isize> = HashMap::new();
    for (code, entities, _, n) in &versions {
        for e in entities.iter() {
            let text = code.get(e.span.clone())?.trim();
            *count.entry((e.kind, &e.name, text)).or_insert(0) += n;
        }
    }
    for (code, entities, mut names, _) in versions {
        names.retain(|(_, n)| gained.contains(n));
        for e in entities {
            let text = code.get(e.span.clone())?.trim();
            if *count.get(&(e.kind, e.name.as_str(), text))? != 0
                && (lost.iter().any(|n| mentions(text, n))
                    || names.iter().any(|(at, _)| e.span.contains(at)))
            {
                return Some(false);
            }
        }
    }
    Some(true)
}

/// Every name that Python `code` reads or binds, imports and members
/// (`x.name`, `f(name=1)`) aside, with the byte it starts at. `None` when it
/// does not parse.
fn python_names(code: &str) -> Option<Vec<(usize, &str)>> {
    let parsed = parse_with_tree(Language::Python, code).ok()?;
    if parsed.tree.root_node().has_error() {
        return None;
    }
    let mut names = Vec::new();
    let mut todo = vec![parsed.tree.root_node()];
    while let Some(node) = todo.pop() {
        match node.kind() {
            "identifier" => {
                names.push((node.start_byte(), code.get(node.byte_range())?));
            }
            "attribute" => todo.extend(node.child_by_field_name("object")),
            "keyword_argument" => todo.extend(node.child_by_field_name("value")),
            "import_statement" | "import_from_statement" => {}
            _ => todo.extend(children(node)),
        }
    }
    Some(names)
}

/// A Python module path the way [`may_have_moved`] reads one: `a.b` is `a/b`,
/// `.a` is `./a` and `...a` is `../../a`.
fn slashed(path: &str) -> String {
    let name = path.trim_start_matches('.');
    let up = match path.len() - name.len() {
        0 => String::new(),
        1 => "./".to_owned(),
        dots => "../".repeat(dots - 1),
    };
    up + &name.replace('.', "/")
}

/// One conflict in a Python import block: the statements of both sides, sorted
/// by module, with the names of each merged as a set. `None` unless every
/// version holds only whole import statements, already sorted.
fn python_region(parts: [&str; 3]) -> Option<String> {
    let [b, o, t] = parts;
    let parts = [whole_imports(b)?, whole_imports(o)?, whole_imports(t)?];
    let stmts = || parts.iter().flatten().map(|(_, s)| s);
    let order = |s: &Stmt| (s.path.to_lowercase(), s.typed);
    let sorted = |p: &Vec<(&str, Stmt)>| {
        p.iter()
            .zip(p.iter().skip(1))
            .all(|(a, b)| order(&a.1) < order(&b.1))
    };
    let relative = stmts().filter(|s| s.path.starts_with('.')).count();
    if !parts.iter().all(sorted)
        || (relative != 0 && relative != stmts().count())
        || stmts().any(|s| s.path == FUTURE)
    {
        return None;
    }
    // Both replaced one import, maybe each with its own idea of the new one.
    let [b, o, t] = parts
        .each_ref()
        .map(|p| -> HashSet<Meaning> { p.iter().flat_map(|(_, s)| s.meanings()).collect() });
    let replaced = b.iter().any(|m| !o.contains(m) && !t.contains(m));
    if replaced && !(o.is_subset(&b) && t.is_subset(&b)) {
        return None;
    }
    let by = NAME_ORDERS.iter().find(|by| {
        stmts().all(|s| {
            let names: Vec<_> = s.bindings.iter().map(|b| by(b.imported)).collect();
            names.windows(2).all(|w| w.first() <= w.last())
        })
    })?;

    let keys: BTreeSet<_> = stmts().map(|s| (order(s), s.path)).collect();
    let mut out = String::new();
    for ((_, typed), path) in keys {
        let found = parts
            .each_ref()
            .map(|p| p.iter().find(|(_, s)| s.key() == (typed, path)));
        let names = found.map(|f| -> HashSet<Binding> {
            f.iter().flat_map(|(_, s)| &s.bindings).copied().collect()
        });
        let want = both_edits(names.clone());
        if want.is_empty() {
            continue;
        }
        // A side's own text, unless each wrote the same names its own way.
        let own: BTreeSet<&str> = found
            .iter()
            .zip(&names)
            .skip(1)
            .filter(|(_, n)| **n == want)
            .filter_map(|(f, _)| f.map(|(text, _)| *text))
            .collect();
        if let (Some(text), 1) = (own.first(), own.len()) {
            out.push_str(text);
            continue;
        }
        // `import a` has no list of names.
        if !typed {
            return None;
        }
        let mut want: Vec<Binding> = want.into_iter().collect();
        want.sort_by_cached_key(|b| (by(b.imported), b.imported, b.local));
        let names: Vec<String> = want
            .iter()
            .map(|b| match b.local == b.imported && !b.reexport {
                true => b.local.to_owned(),
                false => format!("{} as {}", b.imported, b.local),
            })
            .collect();
        let line = format!("from {path} import {}", names.join(", "));
        if line.chars().count() <= PYTHON_LINE {
            out.push_str(&line);
        } else {
            out.push_str(&format!("from {path} import (\n"));
            for name in names {
                out.push_str(&format!("    {name},\n"));
            }
            out.push(')');
        }
        out.push('\n');
    }
    Some(out)
}

const FUTURE: &str = "__future__";

/// The longest line Black and Ruff write.
const PYTHON_LINE: usize = 88;

/// What to sort a name by.
type NameOrder = fn(&str) -> (u8, String);

/// How import sorters order names: isort's constants, classes, the rest; by
/// bytes; without regard to case.
const NAME_ORDERS: [NameOrder; 3] = [
    |n| {
        let upper = n.chars().any(char::is_uppercase) && !n.chars().any(char::is_lowercase);
        let rank = match n.chars().next().is_some_and(char::is_uppercase) {
            _ if upper && n.len() > 1 => 0,
            true => 1,
            false => 2,
        };
        (rank, n.to_lowercase())
    },
    |n| (0, n.to_owned()),
    |n| (0, n.to_lowercase()),
];

/// The Python import statements in `text`, each with its whole lines. `None`
/// when there is anything else, also a blank line.
fn whole_imports(text: &str) -> Option<Vec<(&str, Stmt<'_>)>> {
    let parsed = parse_with_tree(Language::Python, text).ok()?;
    if parsed.tree.root_node().has_error() {
        return None;
    }
    let (mut out, mut done) = (Vec::new(), 0);
    for node in children(parsed.tree.root_node()) {
        let stmt = Stmt::read(Language::Python, node, text)?;
        let end = node.end_byte() + 1;
        let lines = text.get(done..end)?;
        if node.start_byte() != done || !lines.ends_with('\n') {
            return None;
        }
        out.push((lines, stmt));
        done = end;
    }
    (done == text.len()).then_some(out)
}

/// Comments that say something about the next line or the whole file.
const DIRECTIVES: &[&str] = &[
    "@ts-",
    "@jsx",
    "@flow",
    "@vite",
    "eslint",
    "tslint",
    "oxlint",
    "biome-",
    "prettier-",
    "deno-",
    "istanbul",
    "c8 ",
    "v8 ",
    "webpack",
    "///",
    "sourceMappingURL",
];

/// Some lines of an import block: whole statements and comments.
struct Lines<'a> {
    /// The text of each with the space before it and its line end, and the
    /// statement; `None` for a comment.
    items: Vec<(&'a str, Option<Stmt<'a>>)>,
    /// The blank lines after the last one.
    rest: &'a str,
}

impl<'a> Lines<'a> {
    fn read(lang: Language, text: &'a str) -> Option<Self> {
        let parsed = parse_with_tree(lang, text).ok()?;
        if parsed.tree.root_node().has_error() {
            return None;
        }
        let (mut items, mut done) = (Vec::new(), 0);
        for node in children(parsed.tree.root_node()) {
            let stmt = match node.kind() {
                "import_statement" => Some(Stmt::read(lang, node, text)?),
                "comment" => None,
                _ => return None,
            };
            // Up to the end of the line, which nothing else may be on.
            let end = node.end_byte() + text.get(node.end_byte()..)?.find('\n')? + 1;
            let item = text.get(done..end)?;
            if item.trim() != text.get(node.byte_range())?.trim_end() {
                return None;
            }
            items.push((item, stmt));
            done = end;
        }
        let rest = text.get(done..)?;
        rest.trim().is_empty().then_some(Self { items, rest })
    }
}

/// `adder`'s lines, which are base's with new statements among them, with what
/// `other` did to base's: statements removed, a comment put in the place of
/// one, names in the braces changed.
fn join(base: &Lines, adder: &Lines, other: &Lines) -> Option<String> {
    // What becomes of each of base's statements.
    let mut now = vec![String::new(); base.items.len()];
    let mut kept = vec![false; base.items.len()];
    let mut next = 0;
    let mut comments = String::new();
    for (text, stmt) in &other.items {
        let Some(stmt) = stmt else {
            comments.push_str(text);
            continue;
        };
        let at = next
            + base.items.get(next..)?.iter().position(|(_, was)| {
                was.as_ref().is_some_and(|was| {
                    (was.path, was.typed) == (stmt.path, stmt.typed)
                        && unbraced(was) == unbraced(stmt)
                })
            })?;
        *now.get_mut(at)? = (*text).to_owned();
        *kept.get_mut(at)? = true;
        put(&mut now, next..at, &mut comments)?;
        next = at + 1;
    }
    put(&mut now, next..base.items.len(), &mut comments)?;
    // Base's own statements, in order, among the new ones.
    let mut now = now.into_iter().zip(kept);
    let mut was = base.items.iter().peekable();
    let mut out = String::new();
    let mut new = 0;
    for (text, stmt) in &adder.items {
        stmt.as_ref()?;
        let same = |b: &&(&str, Option<Stmt>)| b.1.is_some() && b.0.trim() == text.trim();
        if was.next_if(same).is_none() {
            new += 1;
            out.push_str(text);
            continue;
        }
        let (now, kept) = now.next()?;
        // Keep the adder's blank lines above a statement that stays.
        let blank = |s: &str| s.len() - s.trim_start().len();
        if kept {
            out.push_str(text.get(..blank(text))?);
            out.push_str(now.get(blank(&now)..)?);
        } else {
            out.push_str(&now);
        }
    }
    (new > 0 && was.next().is_none()).then(|| out + adder.rest)
}

/// Put `comments`, if any, in the place of the first of the removed statements
/// `gap`. `None` when none was removed there.
fn put(now: &mut [String], mut gap: Range<usize>, comments: &mut String) -> Option<()> {
    if !comments.is_empty() {
        *now.get_mut(gap.next()?)? = std::mem::take(comments);
    }
    Some(())
}

/// The names a statement binds outside its braces.
fn unbraced<'a>(s: &Stmt<'a>) -> Vec<Binding<'a>> {
    let outside = |b: &&Binding| matches!(b.imported, "default" | "*");
    s.bindings.iter().filter(outside).copied().collect()
}

/// One name an import statement binds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
struct Binding<'a> {
    local: &'a str,
    /// `default`, `*` or the name in the module.
    imported: &'a str,
    /// `import { type A }`.
    typed: bool,
    /// Python's `A as A`, which exports `A` again where `A` alone does not.
    reexport: bool,
}

/// One `import ... from '...'` statement, or a Python import.
struct Stmt<'a> {
    range: Range<usize>,
    /// Where the module path is, without its quotes.
    path_at: Range<usize>,
    path: &'a str,
    /// `import type ...`; in Python `from ... import ...`.
    typed: bool,
    /// Never empty. Sorted, but in Python as written.
    bindings: Vec<Binding<'a>>,
}

impl<'a> Stmt<'a> {
    /// `None` for every form this module does not know to be safe.
    fn read(lang: Language, node: Node, src: &'a str) -> Option<Self> {
        if lang == Language::Python {
            return Self::python(node, src);
        }
        if node.kind() != "import_statement" {
            return None;
        }
        let (mut typed, mut source, mut bindings) = (false, None, Vec::new());
        for child in children(node) {
            match child.kind() {
                "import" | "from" | ";" => {}
                "type" => typed = true,
                "string" => source = Some(child),
                "import_clause" => read_clause(child, src, &mut bindings)?,
                // Attributes, `x = require()`, `typeof`, a comment.
                _ => return None,
            }
        }
        // A side-effect import, or one that binds nothing.
        if bindings.is_empty() {
            return None;
        }
        bindings.sort_unstable();
        let source = source?;
        let path_at = source.start_byte() + 1..source.end_byte().checked_sub(1)?;
        Some(Self {
            range: node.byte_range(),
            path: src.get(path_at.clone())?,
            path_at,
            typed,
            bindings,
        })
    }

    /// A Python import of one module: `import a.b as c` binds `c` to the
    /// module (`*`), `import a.b` binds `a` (with no name in the module).
    fn python(node: Node, src: &'a str) -> Option<Self> {
        // A comment inside, or a line joined to the next.
        if src.get(node.byte_range())?.contains(['#', '\\']) {
            return None;
        }
        let from = match node.kind() {
            "import_statement" => false,
            "import_from_statement" | "future_import_statement" => true,
            _ => return None,
        };
        let mut names = Vec::new();
        let mut module = None;
        for child in children(node) {
            match child.kind() {
                "from" | "import" | "(" | ")" | "," => {}
                FUTURE => module = Some(child),
                "relative_import" | "dotted_name" if from && module.is_none() => {
                    module = Some(child);
                }
                "dotted_name" => names.push((child, None)),
                "aliased_import" => names.push((
                    child.child_by_field_name("name")?,
                    Some(child.child_by_field_name("alias")?),
                )),
                // `*`.
                _ => return None,
            }
        }
        if !from {
            let [(name, _)] = names.as_slice() else {
                return None;
            };
            module = Some(*name);
        }
        let path_at = module?.byte_range();
        let path = src.get(path_at.clone())?;
        if path.contains(char::is_whitespace) {
            return None;
        }
        let mut bindings = Vec::with_capacity(names.len());
        for (name, alias) in names {
            let name = src.get(name.byte_range())?;
            let alias = match alias {
                Some(alias) => Some(src.get(alias.byte_range())?),
                None => None,
            };
            let (local, imported) = match (from, alias, name.split_once('.')) {
                (true, alias, _) => (alias.unwrap_or(name), name),
                (false, Some(alias), _) => (alias, "*"),
                (false, None, Some((top, _))) => (top, ""),
                (false, None, None) => (name, "*"),
            };
            bindings.push(Binding {
                local,
                imported,
                typed: false,
                reexport: alias == Some(name),
            });
        }
        (!bindings.is_empty()).then_some(Self {
            range: node.byte_range(),
            path_at,
            path,
            typed: from,
            bindings,
        })
    }

    fn key(&self) -> (bool, &'a str) {
        (self.typed, self.path)
    }

    /// What each local name stands for, however the statement is written.
    fn meanings(&self) -> impl Iterator<Item = Meaning<'a>> + '_ {
        self.bindings.iter().map(|b| Meaning {
            local: b.local,
            path: self.path,
            imported: b.imported,
            typed: self.typed || b.typed,
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Meaning<'a> {
    pub(super) local: &'a str,
    pub(super) path: &'a str,
    imported: &'a str,
    typed: bool,
}

fn children(node: Node) -> impl Iterator<Item = Node> {
    let mut cursor = node.walk();
    let all: Vec<_> = node.children(&mut cursor).collect();
    all.into_iter()
}

fn read_clause<'a>(clause: Node, src: &'a str, out: &mut Vec<Binding<'a>>) -> Option<()> {
    let text = |n: Node| src.get(n.byte_range());
    for child in children(clause) {
        match child.kind() {
            "," => {}
            "identifier" => out.push(Binding {
                local: text(child)?,
                imported: "default",
                typed: false,
                reexport: false,
            }),
            "namespace_import" => {
                for n in children(child) {
                    match n.kind() {
                        "*" | "as" => {}
                        "identifier" => out.push(Binding {
                            local: text(n)?,
                            imported: "*",
                            typed: false,
                            reexport: false,
                        }),
                        _ => return None,
                    }
                }
            }
            "named_imports" => {
                for n in children(child) {
                    match n.kind() {
                        "{" | "}" | "," => {}
                        "import_specifier" => out.push(read_specifier(n, src)?),
                        _ => return None,
                    }
                }
            }
            _ => return None,
        }
    }
    Some(())
}

fn read_specifier<'a>(node: Node, src: &'a str) -> Option<Binding<'a>> {
    let mut typed = false;
    for n in children(node) {
        match n.kind() {
            "identifier" | "default" | "as" => {}
            "type" => typed = true,
            // `typeof`, a name in quotes, a comment.
            _ => return None,
        }
    }
    let name = node.child_by_field_name("name")?;
    let local = node.child_by_field_name("alias").unwrap_or(name);
    Some(Binding {
        local: src.get(local.byte_range())?,
        imported: src.get(name.byte_range())?,
        typed,
        reexport: false,
    })
}

/// One version of the import unit.
struct Block<'a> {
    text: &'a str,
    stmts: Vec<Stmt<'a>>,
}

impl<'a> Block<'a> {
    /// `None` when the text has anything but import statements and comments,
    /// or binds one name twice.
    fn read(lang: Language, text: &'a str) -> Option<Self> {
        let parsed = parse_with_tree(lang, text).ok()?;
        // Also an error or a missing token deep inside a statement.
        if parsed.tree.root_node().has_error() {
            return None;
        }
        let mut stmts = Vec::new();
        for node in children(parsed.tree.root_node()) {
            match node.kind() {
                "comment" => {}
                _ => stmts.push(Stmt::read(lang, node, text)?),
            }
        }
        let mut locals = HashSet::new();
        let once = stmts
            .iter()
            .flat_map(|s| &s.bindings)
            .all(|b| locals.insert(b.local));
        (once && !stmts.is_empty()).then_some(Self { text, stmts })
    }

    /// The block's text with the paths of some statements (by index) replaced.
    fn with_paths(&self, paths: &HashMap<usize, &str>) -> Option<String> {
        let mut out = String::with_capacity(self.text.len() + 64);
        let mut done = 0;
        for (i, s) in self.stmts.iter().enumerate() {
            let Some(path) = paths.get(&i) else {
                continue;
            };
            out.push_str(self.text.get(done..s.path_at.start)?);
            out.push_str(path);
            done = s.path_at.end;
        }
        out.push_str(self.text.get(done..)?);
        Some(out)
    }

    /// `file` without this block's import statements: moved import lines are
    /// no uses. `None` unless the block is in `file` exactly once.
    fn cut_from(&self, file: &str) -> Option<String> {
        let mut found = file.match_indices(self.text);
        let (at, _) = found.next()?;
        if found.next().is_some() {
            return None;
        }
        let mut out = String::with_capacity(file.len());
        let mut done = 0;
        for s in &self.stmts {
            out.push_str(file.get(done..at + s.range.start)?);
            done = at + s.range.end;
        }
        out.push_str(file.get(done..)?);
        Some(out)
    }

    /// The names of Python's `from __future__` imports.
    fn futures(&self) -> HashSet<&'a str> {
        let all = self.stmts.iter().filter(|s| s.path == FUTURE);
        all.flat_map(|s| &s.bindings).map(|b| b.local).collect()
    }

    fn meanings(&self) -> HashSet<Meaning<'a>> {
        self.stmts.iter().flat_map(Stmt::meanings).collect()
    }
}

/// `layout`'s text with the paths that `paths` changed, when `paths` changed
/// nothing else and `layout` still has each of those statements as in base.
fn repathed(base: &Block, paths: &Block, layout: &Block) -> Option<String> {
    if paths.stmts.len() != base.stmts.len() {
        return None;
    }
    let old = base.stmts.iter().map(|s| s.path).enumerate().collect();
    if paths.with_paths(&old)? != base.text {
        return None;
    }
    let mut new_paths: HashMap<usize, &str> = HashMap::new();
    let mut left: HashSet<&str> = HashSet::new();
    for (was, now) in base.stmts.iter().zip(&paths.stmts) {
        if was.path == now.path {
            continue;
        }
        if now.path.contains(['"', '\'', '\\', '\n', '\r']) {
            return None;
        }
        let shares = |s: &Stmt| {
            let has = |b: &Binding| was.bindings.iter().any(|w| w.local == b.local);
            s.bindings.iter().any(has)
        };
        let mut at = layout.stmts.iter().enumerate().filter(|(_, s)| shares(s));
        let (i, s) = at.next()?;
        if at.next().is_some()
            || (s.path, s.typed, &s.bindings) != (was.path, was.typed, &was.bindings)
        {
            return None;
        }
        new_paths.insert(i, now.path);
        left.insert(was.path);
    }
    if new_paths.is_empty() {
        return None;
    }
    // A name `layout` newly takes from a path that `paths` left: that module
    // may be gone.
    let had = base.meanings();
    if layout
        .meanings()
        .iter()
        .any(|m| left.contains(m.path) && !had.contains(m))
    {
        return None;
    }
    let known: HashSet<&str> = base.stmts.iter().map(|s| s.path).collect();
    if layout
        .stmts
        .iter()
        .any(|s| !known.contains(s.path) && may_have_moved(s.path, &left))
    {
        return None;
    }
    // Two statements from one module where neither side has two.
    let in_paths = counts(paths.stmts.iter().map(|s| (s.typed, s.path)));
    let in_layout = counts(layout.stmts.iter().map(|s| (s.typed, s.path)));
    let in_result = counts(
        layout
            .stmts
            .iter()
            .enumerate()
            .map(|(i, s)| (s.typed, new_paths.get(&i).copied().unwrap_or(s.path))),
    );
    if in_result.iter().any(|(k, n)| {
        n > in_paths
            .get(k)
            .unwrap_or(&0)
            .max(in_layout.get(k).unwrap_or(&0))
    }) {
        return None;
    }
    layout.with_paths(&new_paths)
}

/// `None` for a path without a `/`.
fn folder(path: &str) -> Option<&str> {
    path.rsplit_once('/').map(|(dir, _)| dir)
}

/// The paths `side` no longer imports from although it still has one of their
/// names, now from another path. A path whose names are all gone was only
/// removed.
fn moved_from<'a>(base: &Block<'a>, side: &Block<'a>) -> HashSet<&'a str> {
    let kept: HashSet<&str> = side.stmts.iter().map(|s| s.path).collect();
    let locals: HashSet<&str> = side
        .stmts
        .iter()
        .flat_map(|s| &s.bindings)
        .map(|b| b.local)
        .collect();
    base.stmts
        .iter()
        .filter(|s| !kept.contains(s.path))
        .filter(|s| s.bindings.iter().any(|b| locals.contains(b.local)))
        .map(|s| s.path)
        .collect()
}

/// Whether the module at `new`, a path one side started to import from, may
/// have moved with the paths the other side `left`: it is in the same folder
/// or below it, it is that folder or below the old module, or both are
/// relative and the importing file itself may have moved.
fn may_have_moved(new: &str, left: &HashSet<&str>) -> bool {
    let dir = folder(new);
    left.iter().any(|old| {
        let old_dir = folder(old);
        (dir.is_some() && dir == old_dir)
            || is_below(new, old)
            // The top of a package (`@app`) is too wide to have moved whole.
            || old_dir.is_some_and(|d| d.contains('/') && (new == d || is_below(new, d)))
            || (new.starts_with('.') && old.starts_with('.'))
    })
}

fn is_below(path: &str, dir: &str) -> bool {
    path.strip_prefix(dir).is_some_and(|r| r.starts_with('/'))
}

fn counts<'a>(list: impl Iterator<Item = (bool, &'a str)>) -> HashMap<(bool, &'a str), usize> {
    let mut n = HashMap::new();
    for key in list {
        *n.entry(key).or_insert(0) += 1;
    }
    n
}

/// What one side changed in the imports.
struct Changed<'a> {
    /// Names it added, removed or bound to something else.
    locals: HashSet<&'a str>,
    /// Paths it no longer imports from.
    left: HashSet<&'a str>,
    /// The same in each kind of quotes, as code would name them.
    quoted: Vec<String>,
}

impl<'a> Changed<'a> {
    fn between(base: &Block<'a>, side: &Block<'a>) -> Self {
        let (was, now) = (base.meanings(), side.meanings());
        let kept: HashSet<&str> = side.stmts.iter().map(|s| s.path).collect();
        let left: HashSet<&str> = base
            .stmts
            .iter()
            .map(|s| s.path)
            .filter(|p| !kept.contains(p))
            .collect();
        Self {
            locals: was.symmetric_difference(&now).map(|m| m.local).collect(),
            quoted: left
                .iter()
                .flat_map(|p| ['"', '\'', '`'].map(|q| format!("{q}{p}{q}")))
                .collect(),
            left,
        }
    }

    fn used_in(&self, text: &str) -> bool {
        self.locals.iter().any(|n| mentions(text, n))
            || self.quoted.iter().any(|p| text.contains(p.as_str()))
    }
}

/// Whether code that `side` has and `base` lacks uses something in `changed`:
/// a line it inserted, or any line of an entity it added, even one that the
/// line diff matches to a line elsewhere. An entity it edited may keep its old
/// uses. Both texts are without their imports. `None` when one does not parse.
fn new_code_uses(lang: Language, base: &str, side: &str, changed: &Changed) -> Option<bool> {
    // Nothing to find: save the diff and the parses.
    if !changed.used_in(side) {
        return Some(false);
    }
    let lines: Vec<&str> = side.split_inclusive('\n').collect();
    let inserted = crate::line::inserted_hunks(base, side);
    if inserted
        .into_iter()
        .flat_map(|r| lines.get(r).unwrap_or_default())
        .any(|l| changed.used_in(l))
    {
        return Some(true);
    }
    let [old, new] = parse_entities_many(lang, [base, side]);
    let (old, new) = (old.ok()?, new.ok()?);
    // Code between entities has no name to go by: its text must be old.
    let loose = |k: EntityKind| k == EntityKind::Interstitial;
    let mut known = HashSet::new();
    for e in &old {
        let text = base.get(e.span.clone())?.trim();
        known.insert((e.kind, if loose(e.kind) { text } else { e.name.as_str() }));
    }
    for e in &new {
        let text = side.get(e.span.clone())?.trim();
        let key = (e.kind, if loose(e.kind) { text } else { e.name.as_str() });
        if !known.contains(&key) && changed.used_in(text) {
            return Some(true);
        }
    }
    Some(false)
}

/// Two blocks that both sides rewrote, each in its own way, merged as sets of
/// names: ours' block without the names theirs removed and with the names
/// theirs added, each once. What a name stands for (module, name there,
/// `type`, default, namespace, alias) is part of the name.
///
/// The order is ours'. A new statement goes where the fewest statements
/// change places with it compared to theirs, so what theirs put first for its
/// side effects (a mock) stays first. No statement crosses an import without
/// names, and a Python side may only have reordered its imports by sorting.
///
/// `None` with a comment or an import without names in a conflict, for a name
/// that moved to another module, and when a side's new code uses a name that
/// the result binds to something else than that side did.
fn as_sets(
    lang: Language,
    texts: [&str; 3],
    opts: &line::MergeOptions,
    files: [&str; 3],
) -> Option<String> {
    if !texts.iter().all(|t| t.ends_with('\n')) || !only_names_conflict(lang, texts, opts)? {
        return None;
    }
    let python = lang == Language::Python;
    let [b, o, t] = texts;
    let base = Written::read(lang, b)?;
    let ours = Written::read(lang, o)?;
    let theirs = Written::read(lang, t)?;
    let want = wanted(&base, &ours, &theirs)?;
    if !same_shape(&base, &ours, &theirs)
        || !same_frame([&base, &ours, &theirs])
        || (python && !only_sorted([&base, &ours, &theirs]))
    {
        return None;
    }
    let result = join_names(lang, &ours, &theirs, &want, o)?;

    // The text must say what was meant.
    let read = Written::read(lang, &result)?;
    if read.atoms() != want || read.walls != ours.walls || !same_frame([&base, &ours, &read]) {
        return None;
    }
    // Python wants these first.
    let futures = |p: &Piece| p.path != Some(FUTURE);
    if python && !in_order(read.pieces().map(futures)) {
        return None;
    }
    let merged: HashSet<Meaning> = want.iter().map(|(m, _)| *m).collect();
    let [base, ours, theirs] = [&base, &ours, &theirs].map(|w| &w.block);
    if base.futures() != ours.futures() || base.futures() != theirs.futures() {
        return None;
    }
    let [fb, fo, ft] = files;
    let code = [base.cut_from(fb)?, ours.cut_from(fo)?, theirs.cut_from(ft)?];
    let [code_b, code_o, code_t] = &code;
    if !same_outside(lang, [code_b, code_o, code_t])? {
        return None;
    }
    let bound: HashSet<&str> = merged.iter().map(|m| m.local).collect();
    for (side, side_code, other) in [(ours, code_o, theirs), (theirs, code_t, ours)] {
        // A side may use a name it dropped. The result would then bind it
        // less often than the other side did.
        let has = side.meanings();
        let gone = base.meanings();
        let gone = gone.difference(&has).map(|m| m.local);
        let gone: HashSet<&str> = gone.filter(|l| !bound.contains(l)).collect();
        if !gone.is_empty() {
            let names = match lang {
                Language::Python => python_names(side_code)?,
                _ => ecma_names(lang, side_code)?,
            };
            if names.iter().any(|(_, n)| gone.contains(n)) {
                return None;
            }
            // JSX can use `React` without naming it. A side that has JSX and
            // no `React` shows that it does not here.
            let jsx = |code: &str| code.contains("/>") || code.contains("</");
            if gone.contains("React") && !jsx(side_code) && (jsx(code_o) || jsx(code_t)) {
                return None;
            }
        }
        let fits = if lang == Language::Python {
            python_side_fits(base, code_b, side, side_code, other, &merged)?
        } else {
            ecma_side_fits(lang, base, code_b, side, side_code, other, &merged)?
        };
        if !fits {
            return None;
        }
    }
    Some(result)
}

/// Whether the block conflicts, and no conflict has a comment on a line of its
/// own or an import without names.
fn only_names_conflict(
    lang: Language,
    texts: [&str; 3],
    opts: &line::MergeOptions,
) -> Option<bool> {
    let python = lang == Language::Python;
    let doubt = |l: &str| {
        let l = l.trim_start();
        let bare = |l: &str| {
            l.strip_prefix("import")
                .is_some_and(|r| r.trim_start().starts_with(['"', '\'']))
        };
        if python {
            l.starts_with('#')
        } else {
            l.starts_with("//") || l.starts_with("/*") || l.starts_with("*/") || bare(l)
        }
    };
    let found = beside_statement::regions(texts, opts)?;
    Some(found.iter().all(|r| match r {
        beside_statement::Region::Merged(_) => true,
        beside_statement::Region::Conflict(parts) => !parts.iter().any(|p| p.lines().any(doubt)),
    }))
}

/// A name with what it stands for, and whether Python exports it again.
pub(super) type Atom<'a> = (Meaning<'a>, bool);

/// The names that `text`, the whole lines of one import statement, binds.
/// `None` for one that binds none, and for every form not known to be safe.
pub(super) fn names_of(lang: Language, text: &str) -> Option<HashSet<Atom<'_>>> {
    let names = Written::read(lang, text)?.atoms();
    (!names.is_empty()).then_some(names)
}

/// The names the result must import. `None` when they are a guess.
fn wanted<'a>(
    base: &Written<'a>,
    ours: &Written<'a>,
    theirs: &Written<'a>,
) -> Option<HashSet<Atom<'a>>> {
    let all = [base, ours, theirs].map(Written::atoms);
    let [b, o, t] = &all;
    // Both replaced an import, maybe each with its own idea of the new one.
    let replaced = b.iter().any(|a| !o.contains(a) && !t.contains(a));
    if replaced && !(o.is_subset(b) && t.is_subset(b)) {
        return None;
    }
    // A name that now comes from elsewhere: the module may have moved.
    let was: HashMap<&str, _> = b
        .iter()
        .map(|(m, _)| (m.local, (m.path, m.imported)))
        .collect();
    let moved = |(m, _): &Atom| was.get(m.local).is_some_and(|w| *w != (m.path, m.imported));
    if o.iter().chain(t).any(moved) {
        return None;
    }
    // One thing under two names, where no side has both.
    let doubled = |atoms: &HashSet<Atom>| {
        let things: HashSet<_> = atoms.iter().map(|(m, _)| (m.path, m.imported)).collect();
        things.len() != atoms.len()
    };
    let sides_double = doubled(o) || doubled(t);
    let want = both_edits(all);
    let locals: HashSet<&str> = want.iter().map(|(m, _)| m.local).collect();
    let once = locals.len() == want.len();
    (once && !want.is_empty() && (sides_double || !doubled(&want))).then_some(want)
}

/// Whether the sides import a module that is new to both in one way: with the
/// same default and namespace, and the same end of the statement.
fn same_shape(base: &Written, ours: &Written, theirs: &Written) -> bool {
    let shape = |p: &Piece| {
        let outside = [&p.default, &p.namespace].map(|n| n.map(|n| n.text.to_owned()));
        let tail = p.text.get(p.clause.end..).unwrap_or_default();
        (outside, tail.trim_end().trim_end_matches(')').to_owned())
    };
    ours.pieces().filter(|p| p.path.is_some()).all(|p| {
        let here = |w: &Written| w.pieces().any(|q| q.key() == p.key());
        let mut other = theirs.pieces().filter(|q| q.key() == p.key());
        here(base) || other.all(|q| shape(q) == shape(p))
    })
}

/// Whether the versions agree on what the names stand between: the imports
/// without names, which of those each module is between, and the comments on
/// lines of their own, each with the module below it.
fn same_frame(all: [&Written; 3]) -> bool {
    let [first, rest @ ..] = all;
    let above = |w: &Written| -> Vec<(String, String)> {
        w.pieces()
            .filter(|p| !p.above.trim().is_empty())
            .map(|p| (p.above.trim().to_owned(), p.key().1.to_owned()))
            .collect()
    };
    let mut place: HashMap<(bool, &str), usize> = HashMap::new();
    rest.iter()
        .all(|w| w.walls == first.walls && above(w) == above(first))
        && all.iter().all(|w| {
            w.parts.iter().enumerate().all(|(i, part)| {
                part.iter()
                    .flat_map(Piece::keys)
                    .all(|k| *place.entry(k).or_insert(i) == i)
            })
        })
}

/// Whether the Python sides that put modules in another order than base, or
/// than each other, did that by sorting. Any other new order may have a reason.
fn only_sorted([base, ours, theirs]: [&Written; 3]) -> bool {
    let order = |w: &Written| -> Vec<(bool, String)> {
        let keys = w.pieces().flat_map(Piece::keys);
        keys.map(|(from, path)| (from, path.to_owned())).collect()
    };
    let same = |one: &Written, two: &Written| {
        let (one, two) = (order(one), order(two));
        let a = one.iter().filter(|k| two.contains(k));
        a.eq(two.iter().filter(|k| one.contains(k)))
    };
    let sorted = |w: &Written| {
        let mut runs: Vec<Vec<(bool, String)>> = vec![Vec::new()];
        for p in w.pieces() {
            if !p.above.is_empty() {
                runs.push(Vec::new());
            }
            if let Some(run) = runs.last_mut() {
                run.extend(p.keys().map(|(from, path)| (from, path.to_lowercase())));
            }
        }
        // `import a` above `from b import c`, or both in one list.
        runs.iter().all(in_order) || runs.iter().all(|r| in_order(r.iter().map(|k| &k.1)))
    };
    let (o, t) = (same(base, ours), same(base, theirs));
    (o || sorted(ours))
        && (t || sorted(theirs))
        && (!(o && t) || same(ours, theirs) || (sorted(ours) && sorted(theirs)))
}

/// Whether no item is greater than the next one.
fn in_order<T: PartialOrd>(items: impl IntoIterator<Item = T>) -> bool {
    let mut items = items.into_iter();
    let Some(mut last) = items.next() else {
        return true;
    };
    items.all(|next| {
        let fits = last <= next;
        last = next;
        fits
    })
}

/// Whether the imports outside the block are the same in every version. New
/// Python code may import inside its own functions.
fn same_outside(lang: Language, code: [&str; 3]) -> Option<bool> {
    if lang != Language::Python {
        let mut all = Vec::with_capacity(3);
        for text in code {
            let parsed = parse_with_tree(lang, text).ok()?;
            if parsed.tree.root_node().has_error() {
                return None;
            }
            let found: Option<Vec<&str>> = children(parsed.tree.root_node())
                .filter(|n| n.kind() == "import_statement")
                .map(|n| text.get(n.byte_range()))
                .collect();
            all.push(found?);
        }
        return Some(all.windows(2).all(|w| w.first() == w.last()));
    }
    let [b, o, t] = code;
    let all = [other_imports(b)?, other_imports(o)?, other_imports(t)?];
    let [(base_in, base_out), ours, theirs] = all.map(|found| -> (Vec<_>, Vec<_>) {
        found
            .into_iter()
            .partition(|(around, _)| around.contains(&"function_definition"))
    });
    Some([ours, theirs].into_iter().all(|(inside, outside)| {
        let mut inside = inside.into_iter();
        outside == base_out && base_in.iter().all(|b| inside.any(|i| i == *b))
    }))
}

/// Whether the code of `side` still means the same with the imports `merged`:
/// what it changed uses no name that `merged` lacks, adds or binds to
/// something else, and no module the other side left. `None` when a version
/// does not parse.
fn ecma_side_fits(
    lang: Language,
    base: &Block,
    code: &str,
    side: &Block,
    side_code: &str,
    other: &Block,
    merged: &HashSet<Meaning>,
) -> Option<bool> {
    let (had, has) = (base.meanings(), side.meanings());
    let left = Changed::between(base, other);
    if has
        .difference(&had)
        .any(|m| left.left.contains(m.path) || left.left.iter().any(|l| is_below(m.path, l)))
    {
        return Some(false);
    }
    let quoted = Changed {
        locals: HashSet::new(),
        left: HashSet::new(),
        quoted: left.quoted,
    };
    if new_code_uses(lang, code, side_code, &quoted)? {
        return Some(false);
    }
    // A type is still there when the name is now imported whole.
    let whole = |m: &&Meaning| {
        !(m.typed
            && merged.contains(&Meaning {
                typed: false,
                ..**m
            }))
    };
    let lost: HashSet<&str> = has
        .difference(merged)
        .filter(whole)
        .map(|m| m.local)
        .collect();
    let bound: HashSet<&str> = has.iter().map(|m| m.local).collect();
    let changed: HashSet<&str> = merged
        .difference(&has)
        .map(|m| m.local)
        .filter(|l| !bound.contains(l))
        .chain(lost)
        .collect();
    if changed.is_empty() {
        return Some(true);
    }
    let (Some(was), Some(now)) = (ecma_names(lang, code), ecma_names(lang, side_code)) else {
        return None;
    };
    let hit = |names: &[(usize, &str)], at: &Range<usize>| {
        names
            .iter()
            .any(|(i, n)| at.contains(i) && changed.contains(n))
    };
    // Lines that one version has and the other has not.
    for (one, two, names) in [(code, side_code, &now), (side_code, code, &was)] {
        let starts: Vec<usize> = std::iter::once(0)
            .chain(two.match_indices('\n').map(|(i, _)| i + 1))
            .chain([two.len()])
            .collect();
        for h in crate::line::inserted_hunks(one, two) {
            let at = *starts.get(h.start)?..*starts.get(h.end)?;
            if hit(names, &at) {
                return Some(false);
            }
        }
    }
    // Definitions that are not the same in both, whole: a use that the other
    // side removed or a binding of its own may be on a line beside the change.
    let [old, new] = parse_entities_many(lang, [code, side_code]);
    let versions = [(code, old.ok()?, was), (side_code, new.ok()?, now)];
    let mut texts = [HashSet::new(), HashSet::new()];
    for ((code, entities, _), texts) in versions.iter().zip(&mut texts) {
        for e in entities {
            texts.insert((e.kind, e.name.clone(), code.get(e.span.clone())?.trim()));
        }
    }
    let [a, b] = &texts;
    for (code, entities, names) in &versions {
        for e in entities {
            let key = (e.kind, e.name.clone(), code.get(e.span.clone())?.trim());
            if !(a.contains(&key) && b.contains(&key)) && hit(names, &e.span) {
                return Some(false);
            }
        }
    }
    Some(true)
}

/// Every name that `code` reads or binds, members (`x.name`, `{ name: 1 }`)
/// aside, with the byte it starts at. `None` when it does not parse.
fn ecma_names(lang: Language, code: &str) -> Option<Vec<(usize, &str)>> {
    let parsed = parse_with_tree(lang, code).ok()?;
    if parsed.tree.root_node().has_error() {
        return None;
    }
    let mut names = Vec::new();
    let mut todo = vec![parsed.tree.root_node()];
    while let Some(node) = todo.pop() {
        match node.kind() {
            "identifier"
            | "type_identifier"
            | "shorthand_property_identifier"
            | "shorthand_property_identifier_pattern" => {
                names.push((node.start_byte(), code.get(node.byte_range())?));
            }
            _ => todo.extend(children(node)),
        }
    }
    Some(names)
}

/// One name as a statement writes it.
#[derive(Clone, Copy)]
struct Name<'a> {
    atom: Atom<'a>,
    text: &'a str,
}

/// One import statement, its lines and the names in it, which can be changed.
#[derive(Clone)]
struct Piece<'a> {
    /// The blank lines and comments above it.
    above: &'a str,
    /// From its start to the end of its last line.
    text: &'a str,
    /// `None` for Python's `import a, b`, where each name is a module.
    path: Option<&'a str>,
    /// `import type`; in Python `from`.
    typed: bool,
    /// Where the names are in `text`, with their braces or parentheses.
    clause: Range<usize>,
    default: Option<Name<'a>>,
    namespace: Option<Name<'a>>,
    named: Vec<Name<'a>>,
    /// The text in the braces or parentheses, when it has them.
    inner: Option<&'a str>,
    changed: bool,
}

/// What the braces of a statement that gets new names look like.
struct Style<'a> {
    python: bool,
    eol: &'a str,
    indent: &'a str,
    width: usize,
}

impl<'a> Piece<'a> {
    fn names(&self) -> impl Iterator<Item = &Name<'a>> {
        self.default
            .iter()
            .chain(&self.namespace)
            .chain(&self.named)
    }

    /// The modules it imports from, with the kind of import.
    fn keys(&self) -> impl Iterator<Item = (bool, &'a str)> + '_ {
        let many = if self.path.is_none() {
            self.named.len()
        } else {
            0
        };
        let names = self.named.iter().take(many);
        self.path
            .iter()
            .map(|p| (self.typed, *p))
            .chain(names.map(|n| (self.typed, n.atom.0.path)))
    }

    fn key(&self) -> (bool, &'a str) {
        self.keys().next().unwrap_or((self.typed, ""))
    }

    /// Keep the names that `keep` is true for.
    fn retain(&mut self, keep: impl Fn(&Name<'a>) -> bool) {
        let before = self.names().count();
        self.default = self.default.filter(&keep);
        self.namespace = self.namespace.filter(&keep);
        self.named.retain(&keep);
        self.changed |= self.names().count() != before;
    }

    /// Whether `name` can stand in this statement beside its names.
    fn takes(&self, name: &Name, python: bool) -> bool {
        if python {
            return self.typed && self.path.is_some();
        }
        match name.atom.0.imported {
            "*" => false,
            // `import type A, { b }` is an error.
            "default" if name.text == name.atom.0.local => {
                !self.typed && self.default.is_none() && self.namespace.is_none()
            }
            _ => self.namespace.is_none() && !(self.typed && self.default.is_some()),
        }
    }

    /// Put `name` in, where the order of the names in `like` has it.
    fn add(&mut self, name: Name<'a>, python: bool, like: &[Name]) {
        self.changed = true;
        if !python && name.atom.0.imported == "default" && name.text == name.atom.0.local {
            self.default = Some(name);
            return;
        }
        let by = |order: &NameOrder, n: &Name| order(n.atom.0.imported);
        let sorted =
            |names: &[Name], order: &NameOrder| in_order(names.iter().map(|n| by(order, n)));
        // Python's own order comes first there, the plain one elsewhere.
        let mut orders: Vec<&NameOrder> = NAME_ORDERS.iter().collect();
        if !python {
            orders.reverse();
        }
        orders.retain(|order| sorted(&self.named, order));
        let both = orders.iter().find(|order| sorted(like, order));
        let order = both.or(orders.first());
        let at = match order {
            Some(order) => {
                let new = by(order, &name);
                self.named.partition_point(|n| by(order, n) <= new)
            }
            None => self.named.len(),
        };
        self.named.insert(at, name);
    }

    /// Whether no line of a list over several lines has two names.
    fn one_per_line(&self) -> bool {
        let count = |n: std::str::Split<char>| n.filter(|n| !n.trim().is_empty()).count();
        self.inner.map_or(true, |i| {
            !i.contains('\n') || count(i.split(',')) == count(i.split('\n'))
        })
    }

    /// The statement with its names as they are now.
    fn write(&self, style: &Style) -> Option<String> {
        if !self.changed {
            return Some(self.text.to_owned());
        }
        let head = self.text.get(..self.clause.start)?;
        let tail = self.text.get(self.clause.end..)?;
        let (open, close, pad) = match style.python {
            true => ("(", ")", ""),
            false => ("{", "}", " "),
        };
        let mut outside: Vec<&str> = Vec::new();
        outside.extend(self.default.iter().map(|n| n.text));
        outside.extend(self.namespace.iter().map(|n| n.text));
        let before = match outside.is_empty() {
            true => String::new(),
            false => outside.join(", "),
        };
        if self.named.is_empty() {
            return Some([head, &before, tail].concat());
        }
        let before = match outside.is_empty() {
            true => before,
            false => before + ", ",
        };
        let names: Vec<&str> = self.named.iter().map(|n| n.text).collect();
        let lines = |indent: &str, last: &str, end: &str| {
            let mut out = format!("{head}{before}{open}{}", style.eol);
            for (i, name) in names.iter().enumerate() {
                let comma = if i + 1 == names.len() { last } else { "," };
                out.push_str(&[indent, name, comma, style.eol].concat());
            }
            out + end + close + tail
        };
        let inner = self.inner.unwrap_or(pad);
        if let Some((first, rest)) = inner.split_once('\n') {
            // Names beside the brace or each other have a layout of their own.
            if !first.trim().is_empty() || !self.one_per_line() {
                return None;
            }
            let indent = rest.get(..rest.len() - rest.trim_start().len())?;
            let (_, end) = inner.rsplit_once('\n')?;
            let last = if inner.trim_end().ends_with(',') {
                ","
            } else {
                ""
            };
            if indent.contains('\n') || !end.trim().is_empty() {
                return None;
            }
            return Some(lines(indent, last, end));
        }
        let (open_one, close_one) = match style.python && self.inner.is_none() {
            true => ("", ""),
            false => (open, close),
        };
        let pad = inner.get(..inner.len() - inner.trim_start().len())?;
        let one = format!(
            "{head}{before}{open_one}{pad}{}{pad}{close_one}{tail}",
            names.join(", ")
        );
        if one.trim_end().chars().count() <= style.width {
            return Some(one);
        }
        // `import a, b` has no parentheses.
        if self.path.is_none() {
            return Some(one);
        }
        Some(lines(style.indent, ",", ""))
    }
}

/// One version of the block, as it is written.
struct Written<'a> {
    block: Block<'a>,
    /// The statements with names, between the imports without.
    parts: Vec<Vec<Piece<'a>>>,
    /// Those, with the blank lines and comments above each.
    walls: Vec<&'a str>,
    /// The blank lines after the last statement.
    rest: &'a str,
}

impl<'a> Written<'a> {
    /// `None` for anything but import statements, each on lines of its own, and
    /// comments above them that are no directives.
    fn read(lang: Language, text: &'a str) -> Option<Self> {
        let parsed = parse_with_tree(lang, text).ok()?;
        let root = parsed.tree.root_node();
        if root.has_error() {
            return None;
        }
        let python = lang == Language::Python;
        let (mut parts, mut walls) = (vec![Vec::new()], Vec::new());
        let (mut stmts, mut done) = (Vec::new(), 0);
        for node in children(root) {
            if node.kind() == "comment" {
                // It is read with what follows it.
                continue;
            }
            let above = text.get(done..node.start_byte())?;
            if !(above.is_empty() || above.ends_with('\n')) || directive(python, above) {
                return None;
            }
            let end = node.end_byte() + text.get(node.end_byte()..)?.find('\n')? + 1;
            // A comment behind an import ends the block, so there is none here.
            if !text.get(node.end_byte()..end)?.trim().is_empty() {
                return None;
            }
            done = end;
            let whole = text.get(node.start_byte()..end)?;
            let bare = |n: &Node| matches!(n.kind(), "import" | "string" | ";");
            if !python && node.kind() == "import_statement" && children(node).all(|n| bare(&n)) {
                walls.push(text.get(node.start_byte() - above.len()..end)?);
                parts.push(Vec::new());
                continue;
            }
            let piece = Piece {
                above,
                text: whole,
                path: None,
                typed: false,
                clause: 0..0,
                default: None,
                namespace: None,
                named: Vec::new(),
                inner: None,
                changed: false,
            };
            let piece = if python {
                python_piece(node, text, piece, &mut stmts)?
            } else {
                stmts.push(Stmt::read(lang, node, text)?);
                ecma_piece(node, text, piece)?
            };
            parts.last_mut()?.push(piece);
        }
        let rest = text.get(done..)?;
        let written = Self {
            block: Block { text, stmts },
            parts,
            walls,
            rest,
        };
        let mut locals = HashSet::new();
        let once = written
            .pieces()
            .flat_map(Piece::names)
            .all(|n| locals.insert(n.atom.0.local));
        (once && rest.trim().is_empty()).then_some(written)
    }

    fn pieces(&self) -> impl Iterator<Item = &Piece<'a>> {
        self.parts.iter().flatten()
    }

    fn atoms(&self) -> HashSet<Atom<'a>> {
        self.pieces()
            .flat_map(Piece::names)
            .map(|n| n.atom)
            .collect()
    }
}

/// Whether `comment` speaks to a tool about a place in the file.
fn directive(python: bool, comment: &str) -> bool {
    let text = comment.to_lowercase();
    let list = if python {
        PYTHON_DIRECTIVES
    } else {
        DIRECTIVES
    };
    list.iter().any(|d| text.contains(&d.to_lowercase()))
}

/// The names of the TS/JS import `node`, which [`Stmt::read`] accepts.
fn ecma_piece<'a>(node: Node, src: &'a str, mut piece: Piece<'a>) -> Option<Piece<'a>> {
    let start = node.start_byte();
    let mut clause = None;
    for child in children(node) {
        match child.kind() {
            "type" => piece.typed = true,
            "string" => {
                piece.path = src.get(child.start_byte() + 1..child.end_byte().checked_sub(1)?);
            }
            "import_clause" => clause = Some(child),
            _ => {}
        }
    }
    let (path, typed, clause) = (piece.path?, piece.typed, clause?);
    piece.clause = clause.start_byte() - start..clause.end_byte() - start;
    let name = |n: Node, b: Binding<'a>| {
        let meaning = Meaning {
            local: b.local,
            path,
            imported: b.imported,
            typed: typed || b.typed,
        };
        let text = src.get(n.byte_range())?;
        Some(Name {
            atom: (meaning, false),
            text,
        })
    };
    for child in children(clause) {
        let outside = |local, imported| Binding {
            local,
            imported,
            typed: false,
            reexport: false,
        };
        match child.kind() {
            "identifier" => {
                let local = src.get(child.byte_range())?;
                piece.default = Some(name(child, outside(local, "default"))?);
            }
            "namespace_import" => {
                let id = children(child).find(|n| n.kind() == "identifier")?;
                let local = src.get(id.byte_range())?;
                piece.namespace = Some(name(child, outside(local, "*"))?);
            }
            "named_imports" => {
                piece.inner = src.get(child.start_byte() + 1..child.end_byte().checked_sub(1)?);
                for n in children(child).filter(|n| n.kind() == "import_specifier") {
                    piece.named.push(name(n, read_specifier(n, src)?)?);
                }
            }
            _ => {}
        }
    }
    Some(piece)
}

/// The names of the Python import `node`. Each module of an `import a, b` is a
/// statement of its own for the checks.
fn python_piece<'a>(
    node: Node,
    src: &'a str,
    mut piece: Piece<'a>,
    stmts: &mut Vec<Stmt<'a>>,
) -> Option<Piece<'a>> {
    let start = node.start_byte();
    let names = |n: &Node| matches!(n.kind(), "dotted_name" | "aliased_import");
    if node.kind() == "import_statement" {
        if src.get(node.byte_range())?.contains(['#', '\\', '\n']) {
            return None;
        }
        let all: Vec<Node> = children(node).filter(names).collect();
        let (first, last) = (all.first()?, all.last()?);
        piece.clause = first.start_byte() - start..last.end_byte() - start;
        for (i, n) in all.iter().enumerate() {
            let text = src.get(n.byte_range())?;
            let (path, alias) = match n.child_by_field_name("alias") {
                Some(alias) => (n.child_by_field_name("name")?, src.get(alias.byte_range())),
                None => (*n, None),
            };
            let path_at = path.byte_range();
            let path = src.get(path_at.clone())?;
            if path.contains(char::is_whitespace) {
                return None;
            }
            let (local, imported) = match (alias, path.split_once('.')) {
                (Some(alias), _) => (alias, "*"),
                (None, Some((top, _))) => (top, ""),
                (None, None) => (path, "*"),
            };
            let reexport = alias == Some(path);
            let binding = Binding {
                local,
                imported,
                typed: false,
                reexport,
            };
            let meaning = Meaning {
                local,
                path,
                imported,
                typed: false,
            };
            piece.named.push(Name {
                atom: (meaning, reexport),
                text,
            });
            stmts.push(Stmt {
                // The first stands for the whole statement.
                range: if i == 0 {
                    node.byte_range()
                } else {
                    node.end_byte()..node.end_byte()
                },
                path_at,
                path,
                typed: false,
                bindings: vec![binding],
            });
        }
        return Some(piece);
    }
    let stmt = Stmt::python(node, src)?;
    piece.path = Some(stmt.path);
    piece.typed = true;
    let after = children(node).skip_while(|n| n.kind() != "import").skip(1);
    let after: Vec<Node> = after.collect();
    let (first, last) = (after.first()?, after.last()?);
    piece.clause = first.start_byte() - start..last.end_byte() - start;
    if first.kind() == "(" {
        piece.inner = src.get(first.end_byte()..last.start_byte());
    }
    let listed: Vec<&Node> = after.iter().filter(|n| names(n)).collect();
    if listed.len() != stmt.bindings.len() {
        return None;
    }
    for (n, (b, m)) in listed.iter().zip(stmt.bindings.iter().zip(stmt.meanings())) {
        piece.named.push(Name {
            atom: (m, b.reexport),
            text: src.get(n.byte_range())?,
        });
    }
    stmts.push(stmt);
    Some(piece)
}

/// `ours` with exactly the names `want`; those it lacks are in `theirs`.
fn join_names<'a>(
    lang: Language,
    ours: &Written<'a>,
    theirs: &Written<'a>,
    want: &HashSet<Atom<'a>>,
    text: &str,
) -> Option<String> {
    let python = lang == Language::Python;
    let here = ours.atoms();
    let indented = text.lines().find(|l| l.starts_with([' ', '\t']));
    let longest = text.lines().filter(|l| l.contains("import"));
    let style = Style {
        python,
        eol: if text.contains("\r\n") { "\r\n" } else { "\n" },
        indent: match indented {
            Some(l) => l.get(..l.len() - l.trim_start().len())?,
            None if python => "    ",
            None => "  ",
        },
        // The sides' formatter may allow longer lines than most do.
        width: longest
            .map(|l| l.chars().count())
            .max()?
            .max(if python { PYTHON_LINE } else { 80 }),
    };
    let mut out = String::with_capacity(text.len() + 256);
    for (i, (mine, other)) in ours.parts.iter().zip(&theirs.parts).enumerate() {
        if let Some(wall) = i.checked_sub(1).and_then(|i| ours.walls.get(i)) {
            out.push_str(wall);
        }
        for piece in join_part(mine, other, want, &here, python)? {
            out.push_str(piece.above);
            out.push_str(&piece.write(&style)?);
        }
    }
    out.push_str(ours.rest);
    Some(out)
}

/// The statements between two imports without names.
fn join_part<'a>(
    mine: &[Piece<'a>],
    other: &[Piece<'a>],
    want: &HashSet<Atom<'a>>,
    here: &HashSet<Atom<'a>>,
    python: bool,
) -> Option<Vec<Piece<'a>>> {
    let mut out: Vec<Piece> = Vec::with_capacity(mine.len() + other.len());
    let mut above = "";
    for piece in mine {
        let mut piece = piece.clone();
        piece.retain(|n| want.contains(&n.atom));
        if piece.above.is_empty() {
            piece.above = above;
        }
        above = "";
        if piece.names().next().is_some() {
            out.push(piece);
        } else if piece.above.trim().is_empty() {
            above = piece.above;
        } else {
            // Its comment would be left over.
            return None;
        }
    }
    join_split(&mut out, other, python);

    for (n, piece) in other.iter().enumerate() {
        let mut new = piece.clone();
        new.retain(|n| want.contains(&n.atom) && !here.contains(&n.atom));
        let mut rest = Vec::new();
        for name in new.names() {
            let to = out
                .iter_mut()
                .filter(|p| p.key() == piece.key() && p.path.is_some())
                .find(|p| p.takes(name, python));
            match to {
                // A list laid out by hand is not taken apart.
                Some(_) if !piece.one_per_line() => return None,
                Some(p) => p.add(*name, python, &piece.named),
                None => rest.push(name.atom),
            }
        }
        if rest.is_empty() {
            continue;
        }
        new.retain(|n| rest.contains(&n.atom));
        new.above = if piece.above.trim().is_empty() {
            piece.above
        } else {
            ""
        };
        insert(&mut out, new, n, other);
    }
    if let (Some(first), Some(was)) = (out.first_mut(), mine.first()) {
        first.above = was.above;
    }
    Some(out)
}

/// Theirs wrote one statement for a module that has several here: one is
/// enough, when they only have names in braces.
fn join_split<'a>(out: &mut Vec<Piece<'a>>, other: &[Piece<'a>], python: bool) {
    let mut i = 0;
    while let Some(piece) = out.get(i) {
        let key = piece.key();
        let plain = |p: &Piece| {
            p.key() == key && p.path.is_some() && p.default.is_none() && p.namespace.is_none()
        };
        let one = other.iter().filter(|p| p.key() == key).count() == 1;
        let next = out.iter().skip(i + 1).position(plain).map(|n| n + i + 1);
        match next {
            Some(n)
                if one && plain(piece) && out.get(n).is_some_and(|p| p.above.trim().is_empty()) =>
            {
                let gone = out.remove(n);
                if let Some(after) = out.get_mut(n).filter(|p| p.above.is_empty()) {
                    after.above = gone.above;
                }
                if let Some(to) = out.get_mut(i) {
                    for name in gone.named {
                        to.add(name, python, &[]);
                    }
                }
            }
            _ => i += 1,
        }
    }
}

/// Put `new`, statement `n` of `other`, where the fewest statements that both
/// have change places with it; among those places by name, else behind the one
/// it follows there.
fn insert<'a>(out: &mut Vec<Piece<'a>>, mut new: Piece<'a>, n: usize, other: &[Piece<'a>]) {
    let shares = |a: &Piece, b: &Piece| a.keys().any(|k| b.keys().any(|l| l == k));
    // Where each statement here is in `other`.
    let there: Vec<Option<usize>> = out
        .iter()
        .map(|p| other.iter().position(|o| shares(p, o)))
        .collect();
    let swaps = |at: usize| {
        let before = there.iter().take(at).flatten().filter(|t| **t > n).count();
        before + there.iter().skip(at).flatten().filter(|t| **t < n).count()
    };
    let least = (0..=out.len()).map(swaps).min().unwrap_or(0);
    let places: Vec<usize> = (0..=out.len()).filter(|at| swaps(*at) == least).collect();
    let order = |p: &Piece| (p.key().1.to_lowercase(), p.typed);
    let sorted = places.iter().copied().find(|&at| {
        let (before, after) = (at.checked_sub(1).and_then(|i| out.get(i)), out.get(at));
        before.is_some_and(|p| p.typed == new.typed && order(p) <= order(&new))
            && after.is_some_and(|p| {
                p.above.is_empty() && p.typed == new.typed && order(&new) <= order(p)
            })
    });
    let follows = (0..n)
        .rev()
        .find_map(|t| there.iter().position(|p| *p == Some(t)))
        .map(|i| i + 1);
    let at = sorted
        .or(follows.filter(|at| places.contains(at)))
        .or(places.last().copied())
        .unwrap_or(out.len());

    // Blank lines: as in `other`, when it has the same neighbour there.
    let next = there.get(at).copied().flatten() == Some(n + 1);
    let joined = other.get(n + 1).is_some_and(|p| p.above.is_empty());
    if follows != Some(at) || sorted.is_some() {
        new.above = "";
    }
    if let Some(after) = out.get_mut(at).filter(|p| p.above.trim().is_empty()) {
        if next && joined {
            new.above = std::mem::take(&mut after.above);
        }
    }
    out.insert(at, new);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_imports_are_read() {
        let ok = "import { a } from './a';\n// b\nimport b, * as c from './b';\n";
        assert_eq!(
            Block::read(Language::TypeScript, ok).unwrap().stmts.len(),
            2
        );
        for text in [
            "",
            // A syntax error inside the braces.
            "import { a b } from './a';\n",
            "import { a, from './a';\n",
            // A side-effect import, and one that binds nothing.
            "import { a } from './a';\nimport './b';\n",
            "import {} from './a';\n",
            // One name bound twice.
            "import { a, a } from './a';\n",
            "import { a } from './a';\nimport { b as a } from './b';\n",
            // Not an import.
            "import { a } from './a';\na();\n",
        ] {
            assert!(Block::read(Language::TypeScript, text).is_none(), "{text}");
        }
    }

    /// `Cup as Cup` exports the name again in a stub, so it is not just `Cup`.
    #[test]
    fn an_alias_to_the_same_name_stays() {
        for [base, ours, theirs, want] in [
            [
                "Cup as Cup",
                "Cup as Cup, Lid",
                "Cup as Cup, Tray",
                "Cup as Cup, Lid, Tray",
            ],
            // One side adds or drops the alias.
            [
                "Cup",
                "Cup as Cup, Lid",
                "Cup, Tray",
                "Cup as Cup, Lid, Tray",
            ],
            [
                "Cup as Cup",
                "Cup, Lid",
                "Cup as Cup, Tray",
                "Cup, Lid, Tray",
            ],
            [
                "Cup",
                "Cup, Lid as Lid",
                "Cup, Tray as Tray",
                "Cup, Lid as Lid, Tray as Tray",
            ],
        ] {
            let [b, o, t, want] =
                [base, ours, theirs, want].map(|names| format!("from box import {names}\n"));
            for sides in [[&b, &o, &t], [&b, &t, &o]] {
                let got = python_region(sides.map(String::as_str));
                assert_eq!(got.as_deref(), Some(want.as_str()), "{ours}");
            }
        }
    }

    #[test]
    fn a_path_near_one_that_was_left_may_have_moved() {
        for (new, old, want) in [
            ("@app/old/lib", "@app/old/Picker", true),
            ("@app/old/sub/Row", "@app/old/Picker", true),
            ("@app/old", "@app/old/Picker", true),
            ("@app/lib/Row", "@app/lib", true),
            ("../b/x", "./a", true),
            ("@app/older/Row", "@app/old/Picker", false),
            ("@app/library", "@app/old/Picker", false),
            ("@app/web/Row", "@app/lib", false),
            ("react", "@app/lib", false),
        ] {
            assert_eq!(
                may_have_moved(new, &HashSet::from([old])),
                want,
                "{new} {old}"
            );
        }
    }
}
