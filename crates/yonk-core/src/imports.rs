//! Import blocks merged as a set. Owned by bead `yonk-mla`.
//!
//! The most common false conflict between agents: both sides add a different
//! import at the end of the same import block. A line merge sees two
//! insertions at the same spot and conflicts. [`merge_imports`] instead
//! splits each version of the block into import statements, keys each one by
//! what it imports (the module or package path), and merges the keys as a
//! set:
//!
//! - added on one side, or on both sides with the same text: kept once;
//! - changed on one side only: that side's text;
//! - deleted on one side and unchanged on the other: dropped;
//! - a TS/JS `import { ... } from "m"` or Python `from m import ...` that both
//!   sides edited, or in TS/JS both added: its names are merged as a set in
//!   turn (see `NameMerge`);
//! - any other change (or deletion) on both sides, differently: not safe,
//!   `None`.
//!
//! A simple Python join or one-item-per-line split that preserves all
//! imported items can also carry the other side's additions and removals.
//!
//! When every run of statements in all three versions is strictly sorted, each
//! run in the result is sorted by module path too (byte order, or ASCII
//! case-insensitive order when that is what the inputs use). Otherwise the
//! result follows ours' order; theirs' additions go right after the statement
//! that precedes them in theirs (after ours' own additions there), or at the
//! top of the block if nothing precedes them. Comments, Python `__future__`
//! imports and Ecma side-effect imports disable sorted placement.
//!
//! For a Go block with a blank line between its imports, git's layout is used
//! instead when git's line merge is clean and keeps the same imports (see
//! `git_layout`). Otherwise, such as where git conflicts, every import is
//! placed by its group, the lines between two blank lines or comments (see
//! `group_layout`): one that a side added or moved goes to the group that side
//! gave it. Either way the groups do not depend on which side is ours; only the
//! order within a group that is not sorted still follows ours.
//!
//! Anything that is not clearly safe returns `None`, so the caller keeps the
//! line merge: a statement edited on both sides in more than its TS/JS or
//! Python names, such an edit in a Python file with a star import, a name that
//! was dropped, added or bound anew on one side and is used in the other's new
//! code, a multi-line statement that does not split cleanly,
//! blank lines or comments between statements that differ between versions,
//! code between statements, a Go `import (...)` group that was opened, closed
//! or split differently, a block comment, a duplicate key, a changed `__future__` import, two statements in the
//! result that bind the same name where neither side had that, or a name
//! that one side still uses but the result no longer binds (one side removed
//! `import * as sinon` while the other added a test calling `sinon.spy()`;
//! see `still_used` and `SideCode::uncovers`), that both sides still bind but
//! the result does not (base imported it twice and each side removed another of
//! the two; see `lost_by_both`), that the result binds to something else than
//! the side whose new code uses it (see `Block::rebound`), or that the result
//! binds while a side's new code reads it as something its imports do not
//! bind, such as a builtin (see `captures`). A false clean merge is the worst
//! bug, so every doubt falls back.

use crate::line::{merge_lines_with_options, DiffAlgorithm, Labels, MergeOptions};
use crate::merge::unbound::{new_read, uncovered};
use crate::parse::{parse_with_tree_many, Parsed};
use crate::{Entity, EntityKind, Language};
use std::cell::OnceCell;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

pub(crate) mod captured;
mod layout;

/// Merge three versions of one import block (the text of an
/// [`EntityKind::Import`] unit, which may carry a
/// prefix such as a file header and a suffix of trailing code). `base` may be
/// empty when both sides added the block. `files` are the whole base, ours
/// and theirs files the blocks come from: a name the result stops binding
/// must not be used in the lines the side that kept it added there. Returns
/// `None` when a set merge is not safe; the caller then keeps its line merge.
pub fn merge_imports(
    lang: Language,
    base: &str,
    ours: &str,
    theirs: &str,
    files: [&str; 3],
) -> Option<String> {
    let syn = Syntax::of(lang)?;
    let mut b = Block::split(syn, base)?;
    let mut o = Block::split(syn, ours)?;
    let mut t = Block::split(syn, theirs)?;
    let mut layouts = Relayouts::default();
    if syn == Syntax::Python {
        let mut repeated = repeated_from(&b.stmts);
        repeated.extend(repeated_from(&o.stmts));
        repeated.extend(repeated_from(&t.stmts));
        for blk in [&mut b, &mut o, &mut t] {
            refine_from(&mut blk.stmts, &repeated)?;
        }
        if !repeated.is_empty() {
            layouts = python_relayouts([&b, &o, &t], &repeated)?;
        }
    }
    if o.stmts.is_empty() || t.stmts.is_empty() {
        return None;
    }
    // The frame around the statements: merged trivially or not at all.
    let prefix = trivial(b.prefix, o.prefix, t.prefix)?;
    let suffix = trivial(b.suffix, o.suffix, t.suffix)?;
    // Blank lines, comments and Go group delimiters between statements must
    // be the same everywhere: ours' layout is kept as is.
    if o.others() != t.others() || (!b.stmts.is_empty() && b.others() != o.others()) {
        return None;
    }
    let (bk, ok, tk) = (b.keyed()?, o.keyed()?, t.keyed()?);
    if b.futures() != o.futures() || b.futures() != t.futures() {
        return None;
    }

    // Decide every key.
    let keys: HashSet<&str> = bk
        .keys()
        .chain(ok.keys())
        .chain(tk.keys())
        .copied()
        .collect();
    let mut merged: HashMap<&str, Option<&str>> = HashMap::with_capacity(keys.len());
    let (mut removed_both, mut added) = (false, false);
    // Statements both sides edited, with their names merged.
    let mut named: HashMap<&str, String> = HashMap::new();
    let mut code: Option<[SideCode; 2]> = None;
    for k in keys {
        if layouts.anchors.contains_key(k) {
            continue;
        }
        let (bs, os, ts) = (text(&bk, k), text(&ok, k), text(&tk, k));
        let pick = if os == ts {
            os
        } else if bs == os {
            ts
        } else if bs == ts {
            os
        } else if let (true, Some(os), Some(ts)) = (
            has_names(syn, k) && (bs.is_some() || syn == Syntax::Ecma),
            os,
            ts,
        ) {
            // A star import can silently rebind any merged name.
            if syn == Syntax::Python && files.iter().any(|f| f.lines().any(imports_star)) {
                return None;
            }
            let names = NameMerge::new(syn, bs, os, ts)?;
            let code = code.get_or_insert_with(|| side_codes((lang, syn), [&b, &o, &t], files));
            if !names.fits(code) {
                return None;
            }
            named.insert(k, names.text);
            Some(os)
        } else {
            // Changed or deleted on both sides, differently; or added on
            // both sides with different text, other than in TS/JS names.
            return None;
        };
        removed_both |= bs.is_some() && os.is_none() && ts.is_none();
        added |= bs.is_none();
        merged.insert(k, pick);
    }
    // A statement removed on both sides while something was added usually
    // means both sides rewrote it (say, a new module path) differently.
    if removed_both && added {
        return None;
    }

    // Theirs' additions, grouped by the ours statement they follow.
    let mut after: HashMap<Option<&str>, Vec<Emit>> = HashMap::new();
    let mut anchor: Option<&str> = None;
    for s in &t.stmts {
        if let Some(first) = layouts.anchors.get(s.key.as_str()) {
            anchor = Some(*first);
        } else if ok.contains_key(s.key.as_str()) {
            anchor = Some(s.key.as_str());
        } else if !bk.contains_key(s.key.as_str()) {
            after.entry(anchor).or_default().push(Emit::Stmt {
                sort_key: sort_key(syn, &s.key),
                merge_key: &s.key,
                text: s.text,
            });
        }
    }
    let ours_added = |k: &str| !bk.contains_key(k) && !tk.contains_key(k);

    let mut emitted = Vec::with_capacity(o.items.len() + t.stmts.len());
    let mut pending = after.remove(&None).unwrap_or_default();
    let synthesized: usize = layouts
        .texts
        .values()
        .map(|text| text.lines().count())
        .sum();
    for item in &o.items {
        match *item {
            Item::Stmt(i)
                if !layouts.anchors.contains_key(o.stmts[i].key.as_str())
                    && ours_added(&o.stmts[i].key) =>
            {
                let s = &o.stmts[i];
                emitted.push(Emit::Stmt {
                    sort_key: sort_key(syn, &s.key),
                    merge_key: &s.key,
                    text: s.text,
                });
            }
            Item::Stmt(i) => {
                flush(&mut emitted, &mut pending);
                let key = o.stmts[i].key.as_str();
                if let Some(text) = layouts
                    .texts
                    .get(key)
                    .or_else(|| named.get(key))
                    .map(String::as_str)
                    .or_else(|| merged.get(key).copied().flatten())
                {
                    emitted.push(Emit::Stmt {
                        sort_key: sort_key(syn, key),
                        merge_key: key,
                        text,
                    });
                }
                pending = after.remove(&Some(key)).unwrap_or_default();
            }
            Item::Other(line) => {
                flush(&mut emitted, &mut pending);
                emitted.push(Emit::Other(line));
            }
        }
    }
    flush(&mut emitted, &mut pending);
    if !after.is_empty() {
        // An anchor that was never emitted: should not happen, never guess.
        return None;
    }

    let cmp = sorted_mode(syn, &b, &o, &t);
    if let Some(cmp) = cmp {
        let unsorted = emitted.clone();
        // `sort_by` is stable. `Other` lines bound runs, so an import never
        // crosses a blank line, a comment or a Go group delimiter.
        for run in emitted.split_mut(|e| matches!(e, Emit::Other(_))) {
            run.sort_by(|a, b| match (a, b) {
                (Emit::Stmt { sort_key: a, .. }, Emit::Stmt { sort_key: b, .. }) => cmp(a, b),
                _ => Ordering::Equal,
            });
        }
        // Sorting may only insert additions between a side's existing
        // statements, never reorder either side. Keep the old output if that
        // invariant is ever violated; sorting must not add a conflict.
        if ![&o, &t]
            .into_iter()
            .all(|side| keeps_side_order(&emitted, side))
        {
            emitted = unsorted;
        }
    }

    let mut out = String::with_capacity(ours.len().max(theirs.len()) + 64);
    out.push_str(prefix);
    for item in emitted {
        out.push_str(item.text());
    }
    out.push_str(suffix);

    // No name bound twice where neither side had it bound twice.
    let mut result = Block::split(syn, &out)?;
    if syn == Syntax::Python {
        let repeated = repeated_from(&result.stmts);
        refine_from(&mut result.stmts, &repeated)?;
    }
    result.keyed()?;
    let (nr, no, nt) = (result.names(), o.names(), t.names());
    for (name, &n) in &nr {
        let most = no
            .get(name)
            .copied()
            .unwrap_or(0)
            .max(nt.get(name).copied().unwrap_or(0));
        if n > 1 && n > most {
            return None;
        }
    }
    if syn == Syntax::Go && result.new_go_clash(&o, &t) {
        return None;
    }
    let packages: HashSet<&str> = result
        .stmts
        .iter()
        .flat_map(|s| s.packages.iter().map(String::as_str))
        .collect();
    if packages
        .iter()
        .any(|p| result.package_clash(p) && !o.package_clash(p) && !t.package_clash(p))
    {
        return None;
    }
    // Every statement of the result is accounted for exactly once.
    let want = synthesized + merged.values().filter(|v| v.is_some()).count();
    if result.stmts.len() != want {
        return None;
    }
    // A name one side binds and the result does not (the other side removed
    // or changed its import) must not be used in code that side added, nor in
    // code it kept but took the parameter or local of that name away from.
    let dropped = [&o, &t].map(|side| result.dropped(syn, side));
    for (names, (side, file)) in dropped.iter().zip([(&o, files[1]), (&t, files[2])]) {
        if !names.is_empty() && still_used(syn, names, [&b, side], [files[0], file]) {
            return None;
        }
    }
    if uncovers_dropped((lang, syn), &dropped, [&b, &o, &t], files, &mut code) {
        return None;
    }
    if lost_by_both(syn, &result, [&o, &t], [files[1], files[2]]) {
        return None;
    }
    // Nor may new code use a name that the result binds to something else than
    // its side does. Where the name stays bound, no later check can notice.
    if new_code_changed((lang, syn), &result, [&b, &o, &t], files, &mut code) {
        return None;
    }
    // Every check has passed: only the layout can still change.
    let layout = match syn {
        Syntax::Go => git_layout(&result, base, ours, theirs)
            .or_else(|| group_layout(&result, [&b, &o, &t], [prefix, suffix], cmp)),
        Syntax::Ecma | Syntax::Python => None,
    };
    Some(layout.unwrap_or(out))
}

/// Whether `result`, another merge of the import blocks `texts` (base, ours,
/// theirs), binds a name that one side's new code uses to something else than
/// that side does: to another import ([`new_code_rebound`]), or where that side
/// has no import of the name at all ([`captures`]). Or whether it loses a name
/// that both bind ([`lost_by_both`]), or one that a line a side kept came to
/// use ([`uncovers_dropped`]). A block that does not split into statements has
/// no answer: `false`.
///
/// `respelled`: the result is known to write the same modules another way, so
/// the first is not asked. The others are: they go by the names a block binds,
/// and another path leaves those as they are. A name that is gone from a
/// respelled result is gone because a side removed it.
pub(crate) fn rebinds(
    lang: Language,
    [base, ours, theirs]: [&str; 3],
    result: &str,
    files: [&str; 3],
    respelled: bool,
) -> bool {
    let Some(syn) = Syntax::of(lang) else {
        return false;
    };
    let [b, o, t, r] = [base, ours, theirs, result].map(|text| Block::split(syn, text));
    let (Some(b), Some(o), Some(t), Some(r)) = (b, o, t, r) else {
        return false;
    };
    let blocks = [&b, &o, &t];
    let syntax = (lang, syn);
    let mut code = None;
    if lost_by_both(syn, &r, [&o, &t], [files[1], files[2]]) {
        return true;
    }
    let changed = if respelled {
        captures(syntax, &r, blocks, files, &mut code)
    } else {
        new_code_changed(syntax, &r, blocks, files, &mut code)
    };
    changed || {
        let dropped = [&o, &t].map(|side| r.dropped(syn, side));
        uncovers_dropped(syntax, &dropped, blocks, files, &mut code)
    }
}

/// Whether a side took away the parameter or local that hid one of the names
/// it imports and the result does not: `dropped`, ours' and theirs' (see
/// [`Block::dropped`]). A line the side kept then uses a name that is gone.
/// `code` as in [`new_code_changed`].
fn uncovers_dropped<'a>(
    syntax: (Language, Syntax),
    dropped: &[Vec<&str>; 2],
    blocks: [&'a Block<'a>; 3],
    files: [&'a str; 3],
    code: &mut Option<[SideCode<'a>; 2]>,
) -> bool {
    if dropped.iter().all(Vec::is_empty) {
        return false;
    }
    let code = code.get_or_insert_with(|| side_codes(syntax, blocks, files));
    code.iter()
        .zip(dropped)
        .any(|(code, names)| code.uncovers_any(names))
}

/// Whether a side's new code uses a name that `result` binds to something else
/// than that side does, for blocks that are split already. `code` is the sides'
/// code, read and parsed once for all rules, and only when one needs it.
fn new_code_changed<'a>(
    syntax: (Language, Syntax),
    result: &Block,
    blocks: [&'a Block<'a>; 3],
    files: [&'a str; 3],
    code: &mut Option<[SideCode<'a>; 2]>,
) -> bool {
    new_code_rebound(syntax, result, blocks, files, code)
        || captures(syntax, result, blocks, files, code)
}

/// Whether `result` no longer binds a name that both `sides` bind: base
/// imported it twice, and each side removed a different one of the two because
/// the other was left. Neither side meant the name to go, so it counts even
/// where no code of the file uses it (another file may import it from here).
///
/// A Go path only hints at its name, and a dotted Python import is there for
/// its submodule (`import a.b` and `import a.c` both bind `a`), so for those a
/// line that both sides have must use the name. [`still_used`] sees the lines
/// that one side added. `files` are the sides'.
fn lost_by_both(syn: Syntax, result: &Block, sides: [&Block; 2], files: [&str; 2]) -> bool {
    let binds = |block: &Block, name: &str| {
        let mut bound = block.stmts.iter().flat_map(Stmt::meanings);
        bound.any(|(n, _)| n == name)
    };
    let named = sides.map(Block::names);
    let mut lost = sides[0]
        .stmts
        .iter()
        .flat_map(Stmt::meanings)
        .map(|(name, _)| name)
        .filter(|name| binds(sides[1], name) && !binds(result, name))
        .peekable();
    if lost.peek().is_none() {
        return false;
    }
    let ours = code_lines(files[0], sides[0]);
    let theirs: HashSet<&str> = code_lines(files[1], sides[1]).into_iter().collect();
    lost.any(|name| {
        (syn != Syntax::Go && named.iter().all(|n| n.contains_key(name)))
            || ours
                .iter()
                .any(|line| uses(syn, line, name) && theirs.contains(line))
    })
}

/// Whether a side's new code uses a name that it imports and that `result`
/// binds to something else.
fn new_code_rebound<'a>(
    syntax: (Language, Syntax),
    result: &Block,
    blocks: [&'a Block<'a>; 3],
    files: [&'a str; 3],
    code: &mut Option<[SideCode<'a>; 2]>,
) -> bool {
    let [_, ours, theirs] = blocks;
    let rebound = [ours, theirs].map(|side| result.rebound(side));
    if rebound.iter().all(HashSet::is_empty) {
        return false;
    }
    let code = code.get_or_insert_with(|| side_codes(syntax, blocks, files));
    rebound
        .iter()
        .zip(code.iter())
        .any(|(names, code)| names.iter().any(|name| code.new_use(name, false)))
}

/// Whether `result` binds a name that a side's block does not, and that side's
/// new code reads it: it meant a builtin (`open`), a global (`fetch`) or a
/// definition of its own, and would now read the other side's import.
///
/// A name that a scope of that code binds itself is no such read. Nor is one
/// that base and the side both bind at the top level outside the block (in a
/// `try` or `if TYPE_CHECKING:`): the other side moved that import up. Nor is
/// one that the same definition had in base, on a line the side edited: the
/// import was written for that read.
fn captures<'a>(
    (lang, syn): (Language, Syntax),
    result: &Block,
    blocks: [&'a Block<'a>; 3],
    files: [&'a str; 3],
    code: &mut Option<[SideCode<'a>; 2]>,
) -> bool {
    let bound = |block: &Block, name: &str| {
        let mut names = block
            .stmts
            .iter()
            .flat_map(|s| s.names.iter().chain(&s.packages));
        names.any(|n| n == name)
    };
    let [base, ours, theirs] = blocks;
    let [base_file, sides @ ..] = files;
    let mut sides = [ours, theirs].into_iter().zip(sides).enumerate();
    sides.any(|(i, (side, file))| {
        // Most imports end here, before anything is diffed or parsed.
        let names: HashSet<&str> = result
            .stmts
            .iter()
            .flat_map(|s| s.names.iter().chain(&s.packages))
            .map(String::as_str)
            .filter(|n| file.contains(n) && !bound(side, n))
            .collect();
        if names.is_empty() {
            return false;
        }
        let lines = code_lines(file, side);
        let names: Vec<&str> = names.into_iter().filter(|n| used(syn, &lines, n)).collect();
        if names.is_empty() {
            return false;
        }
        let code = code.get_or_insert_with(|| side_codes((lang, syn), blocks, files));
        let Some([was, now]) = code[i].parsed() else {
            return true;
        };
        let versions = [(base_file, was), (file, now)];
        names
            .iter()
            .any(|name| new_read(lang, versions, name, bound(base, name)))
    })
}

/// The text `git merge` gives a Go block with blank lines between its
/// imports, when that is clean and differs from the accepted `result` only in
/// where its statements stand among the other lines. `None` keeps `result`.
fn git_layout(result: &Block, base: &str, ours: &str, theirs: &str) -> Option<String> {
    let others = result.others();
    if !others.iter().any(|line| line.trim().is_empty()) {
        return None;
    }
    let opts = MergeOptions {
        diff_algorithm: DiffAlgorithm::Histogram,
        ..MergeOptions::default()
    };
    let git = merge_lines_with_options(base, ours, theirs, &Labels::default(), &opts);
    if !git.is_clean() {
        return None;
    }
    let block = Block::split(Syntax::Go, &git.text)?;
    let (want, got) = (result.keyed()?, block.keyed()?);
    let same = block.prefix == result.prefix
        && block.suffix == result.suffix
        && block.others() == others
        && got.len() == want.len()
        && want.iter().all(|(k, s)| text(&got, k) == Some(s.text));
    same.then_some(git.text)
}

/// The accepted `result` of a Go block with blank lines between its imports,
/// with every import in the group its side gave it: the group of the side that
/// added or moved it, or the first of the two when both sides did, differently.
/// `sides` are base, ours and theirs, `frame` the merged prefix and suffix.
/// Only places statements, never adds, drops or edits one; `None` keeps
/// `result`.
fn group_layout(
    result: &Block,
    sides: [&Block; 3],
    frame: [&str; 2],
    cmp: Option<Order>,
) -> Option<String> {
    // Ours' lines, not the result's: those lack the ones after a first group
    // that lost all its imports. Theirs' are the same.
    let others = sides[1].others();
    if !others.iter().any(|line| line.trim().is_empty()) {
        return None;
    }
    let want = result.keyed()?;
    let [_, ours, theirs] = sides.map(groups);
    let [in_base, in_ours, in_theirs] = sides.map(group_numbers);
    let chosen = |key: &str| match (in_ours.get(key), in_theirs.get(key)) {
        (Some(&o), Some(&t)) => match in_base.get(key) {
            Some(&b) if b == o => Some(t),
            Some(&b) if b == t => Some(o),
            _ => Some(o.min(t)),
        },
        (o, t) => o.or(t).copied(),
    };

    // Ours' statements that stay in their group. One the merge drops still
    // marks its position for theirs' additions.
    let mut placed: Vec<Vec<&str>> = ours
        .iter()
        .enumerate()
        .map(|(n, group)| {
            let stays = |key: &&str| chosen(key) == Some(n);
            group.iter().copied().filter(stays).collect()
        })
        .collect();
    // Theirs' statements go after the one they follow in their own group, and
    // after ours' additions there.
    let ours_only = |key: &str| !in_base.contains_key(key) && !in_theirs.contains_key(key);
    for (n, group) in theirs.iter().enumerate() {
        let bucket = placed.get_mut(n)?;
        let mut next = 0;
        for &key in group {
            if !want.contains_key(key) || chosen(key) != Some(n) {
                continue;
            }
            if let Some(at) = bucket.iter().position(|k| *k == key) {
                next = at + 1;
                continue;
            }
            let added = bucket.iter().skip(next).take_while(|k| ours_only(k));
            next += added.count();
            bucket.insert(next, key);
            next += 1;
        }
    }

    let [prefix, suffix] = frame;
    let mut out = String::from(prefix);
    let mut heading = prefix.lines().last();
    for (n, bucket) in placed.iter_mut().enumerate() {
        bucket.retain(|key| want.contains_key(key));
        if let Some(cmp) = cmp {
            // Paths that differ only in case must not follow the side order.
            let path = |key| sort_key(Syntax::Go, key);
            bucket.sort_by(|a, b| cmp(path(a), path(b)).then_with(|| a.cmp(b)));
        }
        // A comment may belong to the import below it (cgo's does): only one
        // that a side has there may follow it.
        let first = bucket.first();
        if first.is_some()
            && heading.is_some_and(|line| line.trim_start().starts_with("//"))
            && ![&ours, &theirs]
                .iter()
                .any(|side| side.get(n).and_then(|group| group.first()) == first)
        {
            return None;
        }
        for key in bucket.iter() {
            out.push_str(text(&want, key)?);
        }
        heading = others.get(n).copied();
        out.push_str(heading.unwrap_or_default());
    }
    out.push_str(suffix);

    // The same statements, and nothing else moved: this also refuses a bare
    // path placed outside a group, or an `import` line placed inside one.
    let block = Block::split(Syntax::Go, &out)?;
    let got = block.keyed()?;
    let rest =
        |prefix: &str, others: &[&str], suffix: &str| [prefix, &others.concat(), suffix].concat();
    let same = got.len() == want.len()
        && want.iter().all(|(k, s)| text(&got, k) == Some(s.text))
        && rest(block.prefix, &block.others(), block.suffix) == rest(prefix, &others, suffix);
    same.then_some(out)
}

/// The keys of the block's statements, split at every line between them that is
/// not a statement: always one group more than [`Block::others`] has lines.
fn groups<'s>(block: &'s Block) -> Vec<Vec<&'s str>> {
    block
        .items
        .split(|item| matches!(item, Item::Other(_)))
        .map(|run| {
            run.iter()
                .filter_map(|item| match *item {
                    Item::Stmt(i) => block.stmts.get(i).map(|s| s.key.as_str()),
                    Item::Other(_) => None,
                })
                .collect()
        })
        .collect()
}

/// The index in [`groups`] of every statement's group.
fn group_numbers<'s>(block: &'s Block) -> HashMap<&'s str, usize> {
    groups(block)
        .into_iter()
        .enumerate()
        .flat_map(|(n, group)| group.into_iter().map(move |key| (key, n)))
        .collect()
}

/// Whether the statements with this key may list names that merge as a set.
/// A Python key with ` import ` is one of several `from m` statements (see
/// `refine_from`): which of them an edit belongs to is a guess.
fn has_names(syn: Syntax, key: &str) -> bool {
    match syn {
        Syntax::Ecma => true,
        Syntax::Python => key.starts_with("from ") && !key.contains(" import "),
        Syntax::Go => false,
    }
}

/// Whether a Python line may hold a star import: a word `import` before a `*`,
/// or before a `\` that can hide one on the next line. Strings and comments
/// count too: a doubt falls back.
fn imports_star(line: &str) -> bool {
    line.match_indices("import").any(|(i, word)| {
        !line[..i].ends_with(|c: char| c.is_alphanumeric() || c == '_')
            && line[i + word.len()..].trim_start().starts_with(['*', '\\'])
    })
}

/// Whether any of `names` occurs as an identifier in a line that the side has
/// more often than base (a line it added, counted as a multiset so a copied
/// line counts too). `blocks` and `files` are base's and the side's. Each file
/// is read without its block's import statements (see [`code_lines`]), so a
/// code line that reads like a line of an import counts.
/// Strings and comments count as uses: a doubt falls back.
fn still_used(syn: Syntax, names: &[&str], blocks: [&Block; 2], files: [&str; 2]) -> bool {
    let mut seen: HashMap<&str, usize> = HashMap::new();
    for line in code_lines(files[0], blocks[0]) {
        *seen.entry(line).or_insert(0) += 1;
    }
    code_lines(files[1], blocks[1]).into_iter().any(|line| {
        if let Some(n) = seen.get_mut(line).filter(|n| **n > 0) {
            *n -= 1;
            return false;
        }
        names.iter().any(|n| uses(syn, line, n))
    })
}

/// Whether `name` occurs in `line` as a whole identifier that is not a
/// property (`x.name`). A spread (`...name`) is a use.
fn uses(syn: Syntax, line: &str, name: &str) -> bool {
    let ident = |c: char| c.is_alphanumeric() || c == '_' || (syn == Syntax::Ecma && c == '$');
    line.match_indices(name).any(|(i, _)| {
        let head = &line[..i];
        let after = line[i + name.len()..].chars().next();
        let property = head.ends_with('.') && !head.ends_with("...");
        !property && !head.ends_with(ident) && !after.is_some_and(ident)
    })
}

/// The lines of `file` outside the import statements of `block`, which are
/// taken out as a multiset: a code line that reads like a line of a
/// multi-line import (`  b,`) is kept.
fn code_lines<'a>(file: &'a str, block: &Block<'a>) -> Vec<&'a str> {
    let mut own: HashMap<&str, usize> = HashMap::new();
    for line in block.stmts.iter().flat_map(|s| s.text.lines()) {
        *own.entry(line).or_insert(0) += 1;
    }
    file.lines()
        .filter(|line| match own.get_mut(line).filter(|n| **n > 0) {
            Some(n) => {
                *n -= 1;
                false
            }
            None => true,
        })
        .collect()
}

/// What one side's file says outside its import statements.
struct SideCode<'a> {
    lines: Vec<&'a str>,
    /// The `lines` a line diff from base inserts. A moved line counts too:
    /// the other side may have deleted it where it was.
    added: Vec<&'a str>,
    /// Every name the side's import block binds.
    bound: HashSet<&'a str>,
    lang: Language,
    syn: Syntax,
    /// The whole base file and this side's.
    files: [&'a str; 2],
    /// See [`SideCode::parsed`].
    parsed: OnceCell<Option<[Parsed; 2]>>,
    /// See [`SideCode::code`].
    code: OnceCell<Option<layout::Compared>>,
    /// See [`SideCode::rewritten`].
    rewritten: OnceCell<Option<Vec<&'a str>>>,
    /// See [`SideCode::changed`].
    changed: OnceCell<Option<Vec<Changed<'a>>>>,
}

/// The code of ours and theirs; `blocks` and `files` are base's, ours' and
/// theirs'.
fn side_codes<'a>(
    syntax: (Language, Syntax),
    [b, o, t]: [&'a Block<'a>; 3],
    [base, ours, theirs]: [&'a str; 3],
) -> [SideCode<'a>; 2] {
    let lines = code_lines(base, b);
    [(o, ours), (t, theirs)].map(|(side, file)| SideCode::new(syntax, side, [base, file], &lines))
}

/// An entity of one side's file that base does not have, layout aside.
struct Changed<'a> {
    text: &'a str,
    /// Base has an entity of this kind and name: edited, not new. Never set
    /// for code between entities, which has no name to go by.
    edited: bool,
}

impl<'a> SideCode<'a> {
    fn new(
        (lang, syn): (Language, Syntax),
        block: &'a Block<'a>,
        files: [&'a str; 2],
        base: &[&'a str],
    ) -> Self {
        let [_, file] = files;
        let lines = code_lines(file, block);
        // Every line ends in a newline, so the last one compares like the rest.
        let text = |lines: &[&str]| lines.iter().flat_map(|l| [*l, "\n"]).collect::<String>();
        Self {
            added: crate::line::inserted_hunks(&text(base), &text(&lines))
                .into_iter()
                .flat_map(|r| lines.get(r).unwrap_or_default())
                .copied()
                .collect(),
            lines,
            bound: block.names().into_keys().collect(),
            lang,
            syn,
            files,
            parsed: OnceCell::new(),
            code: OnceCell::new(),
            rewritten: OnceCell::new(),
            changed: OnceCell::new(),
        }
    }

    /// Base's file and this side's, parsed at most once, and only when
    /// needed. `None` when one does not parse.
    fn parsed(&self) -> Option<[&Parsed; 2]> {
        self.parsed
            .get_or_init(|| {
                let [base, side] = parse_with_tree_many(self.lang, self.files);
                Some([base.ok()?, side.ok()?])
            })
            .as_ref()
            .map(|both| both.each_ref())
    }

    /// Base's code and this side's without their layout. `None` when one does
    /// not parse.
    fn code(&self) -> Option<&layout::Compared> {
        self.code
            .get_or_init(|| Some(layout::Compared::new(self.files, self.parsed()?)))
            .as_ref()
    }

    /// The lines of this side's file that say something base does not say
    /// there, in whatever layout. `None` when a version does not parse.
    fn rewritten(&self) -> Option<&[&'a str]> {
        self.rewritten
            .get_or_init(|| {
                let code = self.code()?;
                let lines: Vec<&str> = self.files[1].split('\n').collect();
                let rows = code.new_rows().iter();
                rows.map(|&row| lines.get(row).copied()).collect()
            })
            .as_deref()
    }

    /// The entities this side added or edited, imports aside. `None` when a
    /// version does not parse.
    fn changed(&self) -> Option<&[Changed<'a>]> {
        self.changed
            .get_or_init(|| {
                let [base, side] = self.parsed()?.map(|p| &p.entities);
                // Code between entities is matched by its text alone.
                fn name(e: &Entity) -> &str {
                    if e.kind == EntityKind::Interstitial {
                        ""
                    } else {
                        &e.name
                    }
                }
                let keys: HashSet<_> = base.iter().map(|e| (e.kind, name(e))).collect();
                let mut same: HashMap<_, usize> = HashMap::new();
                for e in base {
                    let text = self.files[0].get(e.span.clone())?.trim();
                    *same.entry((e.kind, name(e), text)).or_insert(0) += 1;
                }
                let mut left = Vec::new();
                for e in side.iter().filter(|e| e.kind != EntityKind::Import) {
                    let text = self.files[1].get(e.span.clone())?.trim();
                    match same.get_mut(&(e.kind, name(e), text)) {
                        Some(n) if *n > 0 => *n -= 1,
                        _ => left.push((e, text)),
                    }
                }
                if left.is_empty() {
                    return Some(Vec::new());
                }
                // What has no pair with the same text may have one that only
                // the layout tells apart.
                let code = self.code()?;
                let mut reflowed: HashMap<_, usize> = HashMap::new();
                for e in base {
                    let text = self.files[0].get(e.span.clone())?.trim();
                    if let Some(n) = same.get_mut(&(e.kind, name(e), text)).filter(|n| **n > 0) {
                        *n -= 1;
                        let text = code.in_base(&e.span);
                        *reflowed.entry((e.kind, name(e), text)).or_insert(0) += 1;
                    }
                }
                let mut changed = Vec::new();
                for (e, text) in left {
                    match reflowed.get_mut(&(e.kind, name(e), code.in_side(&e.span))) {
                        Some(n) if *n > 0 => *n -= 1,
                        _ => changed.push(Changed {
                            text,
                            edited: e.kind != EntityKind::Interstitial
                                && keys.contains(&(e.kind, name(e))),
                        }),
                    }
                }
                Some(changed)
            })
            .as_deref()
    }

    /// Whether any code of this side uses `name`.
    fn uses(&self, name: &str) -> bool {
        used(self.syn, &self.lines, name)
    }

    /// Whether code this side wrote may use `name`: a line it added, or any
    /// line of an entity it added, even one that a line diff matches to a
    /// line of the entity it replaced. So does a line it kept, when it took
    /// away the parameter or local that `name` was there. With `edits`, any
    /// line of an entity it edited counts too. Code that only has another
    /// layout is not new (see [`layout`]).
    fn new_use(&self, name: &str, edits: bool) -> bool {
        if !self.uses(name) {
            return false;
        }
        let added = used(self.syn, &self.added, name)
            && self
                .rewritten()
                .map_or(true, |lines| used(self.syn, lines, name));
        added
            || self.changed().map_or(true, |changed| {
                changed
                    .iter()
                    .any(|c| (edits || !c.edited) && uses(self.syn, c.text, name))
            })
            || self.uncovers(name)
    }

    /// Whether [`SideCode::uncovers`] holds for one of `names`.
    fn uncovers_any(&self, names: &[&str]) -> bool {
        names.iter().any(|n| self.uses(n) && self.uncovers(n))
    }

    /// Whether code this side kept now reads the top-level `name`, because
    /// the side took away the parameter or local that hid it. `true` when a
    /// version does not parse.
    fn uncovers(&self, name: &str) -> bool {
        self.parsed().map_or(true, |parsed| {
            uncovered(self.lang, self.files, parsed, name, |at| {
                self.code()?.kept(at)
            })
        })
    }
}

/// Whether any of these lines uses `name`.
fn used(syn: Syntax, lines: &[&str], name: &str) -> bool {
    lines.iter().any(|l| uses(syn, l, name))
}

/// One name of an `import { ... }` or `from m import ...` list. Only TS/JS
/// names can be `typed`.
///
/// Not `PartialEq`: [`Binding::same`] ignores `explicit`, which
/// [`NamedList::locals`] compares.
#[derive(Debug, Clone, Copy)]
struct Binding<'a> {
    imported: &'a str,
    local: &'a str,
    typed: bool,
    /// Written `X as X`: in Python an explicit re-export of `X`. Never set in
    /// TS/JS, where it means plain `X`.
    explicit: bool,
}

impl<'a> Binding<'a> {
    /// `n`, `n as l`, `type n` or `type n as l`.
    fn parse(item: &'a str) -> Option<Self> {
        let words: Vec<&str> = item.split_whitespace().collect();
        let (imported, local, typed) = match *words.as_slice() {
            [n] => (n, n, false),
            [n, "as", l] => (n, l, false),
            ["type", n] => (n, n, true),
            ["type", n, "as", l] => (n, l, true),
            _ => return None,
        };
        // `type` and `as` are legal names, but make the forms ambiguous.
        [imported, local]
            .iter()
            .all(|n| is_ident(n) && !matches!(*n, "type" | "as"))
            .then_some(Self {
                imported,
                local,
                typed,
                explicit: imported == local && words.contains(&"as"),
            })
    }

    /// Whether both bind the same name to the same thing at run time.
    fn same(&self, other: &Self) -> bool {
        (self.imported, self.local, self.typed) == (other.imported, other.local, other.typed)
    }

    fn render(&self) -> String {
        let typed = if self.typed { "type " } else { "" };
        if self.imported == self.local && !self.explicit {
            format!("{typed}{}", self.imported)
        } else {
            format!("{typed}{} as {}", self.imported, self.local)
        }
    }
}

/// An `import { ... } from "m"` statement split at its braces, or a Python
/// `from m import ...` split at its parentheses or, without them, at the ends
/// of its names.
struct NamedList<'a> {
    head: &'a str,
    /// What is written around the names: braces, parentheses or nothing.
    brackets: (&'static str, &'static str),
    inner: &'a str,
    tail: &'a str,
    items: Vec<Binding<'a>>,
}

impl<'a> NamedList<'a> {
    fn parse(syn: Syntax, text: &'a str) -> Option<Self> {
        match syn {
            Syntax::Ecma => Self::parse_ecma(text),
            Syntax::Python => Self::parse_python(text),
            Syntax::Go => None,
        }
    }

    fn parse_ecma(text: &'a str) -> Option<Self> {
        let (head, rest) = text.split_once('{')?;
        let (inner, tail) = rest.rsplit_once('}')?;
        if head.contains(['"', '\'']) || inner.contains("//") {
            return None;
        }
        let mut list = Self::with_items(head, ("{", "}"), inner, tail)?;
        for i in &mut list.items {
            i.explicit = false;
        }
        Some(list)
    }

    fn parse_python(text: &'a str) -> Option<Self> {
        // Look past `from `: the module may be called `importlib`.
        let (module, names) = text.strip_prefix("from ")?.split_once(" import")?;
        if module.trim() == "__future__" || !names.starts_with([' ', '(']) {
            return None;
        }
        let names = names.trim_start_matches(' ');
        let head = text.strip_suffix(names)?;
        let (brackets, inner, tail) = if let Some(rest) = names.strip_prefix('(') {
            // A `)` in a comment between the names leaves its `#` in `inner`.
            let (inner, tail) = rest.split_once(')')?;
            (("(", ")"), inner, tail)
        } else {
            let code = names.split(['#', '\r', '\n']).next()?.trim_end();
            if code.is_empty() || code.ends_with(',') {
                return None;
            }
            (("", ""), code, names.strip_prefix(code)?)
        };
        let after = tail.trim();
        if inner.contains(['#', '\\', ';', '*', '('])
            || !(after.is_empty() || after.starts_with('#'))
        {
            return None;
        }
        // `type a` is no Python.
        Self::with_items(head, brackets, inner, tail).filter(|l| l.items.iter().all(|i| !i.typed))
    }

    fn with_items(
        head: &'a str,
        brackets: (&'static str, &'static str),
        inner: &'a str,
        tail: &'a str,
    ) -> Option<Self> {
        let mut parts: Vec<&str> = inner.split(',').collect();
        if parts.last().is_some_and(|p| p.trim().is_empty()) {
            parts.pop();
        }
        let items: Vec<Binding> = parts
            .into_iter()
            .map(Binding::parse)
            .collect::<Option<_>>()?;
        distinct_locals(&items).then_some(Self {
            head,
            brackets,
            inner,
            tail,
            items,
        })
    }

    /// The local names `imported` has here, each with its `typed` and
    /// `explicit` markers, sorted.
    fn locals(&self, imported: &str) -> Vec<(&'a str, bool, bool)> {
        let mut v: Vec<_> = self
            .items
            .iter()
            .filter(|i| i.imported == imported)
            .map(|i| (i.local, i.typed, i.explicit))
            .collect();
        v.sort_unstable();
        v
    }

    fn sorted(&self, cmp: fn(&str, &str) -> Ordering) -> bool {
        self.items
            .iter()
            .zip(self.items.iter().skip(1))
            .all(|(a, b)| cmp(a.imported, b.imported) != Ordering::Greater)
    }
}

fn distinct_locals(items: &[Binding]) -> bool {
    let mut seen = HashSet::new();
    items.iter().all(|i| seen.insert(i.local))
}

/// How a list is written between its brackets: what follows the opening one,
/// separates two names, and precedes the closing one, and whether the last
/// name has a comma.
struct Layout<'a> {
    open: String,
    separator: String,
    close: &'a str,
    comma: bool,
    multi_line: bool,
}

impl<'a> Layout<'a> {
    /// All names on one line, or each on its own line with one indent and the
    /// closing bracket at the start of a line. `None` for anything else.
    fn of(inner: &'a str) -> Option<Self> {
        let comma = inner.trim_end().ends_with(',');
        if !inner.contains(['\n', '\r']) {
            let names = inner.trim_start();
            return Some(Self {
                open: inner[..inner.len() - names.len()].to_owned(),
                separator: ", ".to_owned(),
                close: &inner[inner.trim_end().len()..],
                comma,
                multi_line: false,
            });
        }
        let eol = if inner.starts_with("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        let body = inner.strip_prefix(eol)?.strip_suffix(eol)?;
        let indent = &body[..body.len() - body.trim_start().len()];
        let mut lines = body.split(eol).peekable();
        while let Some(line) = lines.next() {
            let item = line.strip_prefix(indent)?;
            let name = match item.strip_suffix(',') {
                Some(name) => name,
                None if lines.peek().is_none() => item,
                None => return None,
            };
            if name.is_empty() || name.trim() != name || name.contains([',', '\n', '\r']) {
                return None;
            }
        }
        Some(Self {
            open: format!("{eol}{indent}"),
            separator: format!(",{eol}{indent}"),
            close: eol,
            comma,
            multi_line: true,
        })
    }
}

/// The names of one `import { ... } from "m"` or `from m import ...` statement
/// that both sides edited, or both added, merged as a set: each imported name
/// goes with the side that changed how it is bound (added, dropped, aliased,
/// made a `type`). Python's `X as X` differs from `X` here, so the alias is kept
/// and a change to it is a change to `X`, but it does not rebind `X`.
struct NameMerge<'a> {
    text: String,
    base: Vec<Binding<'a>>,
    sides: [Vec<Binding<'a>>; 2],
    result: Vec<Binding<'a>>,
}

impl<'a> NameMerge<'a> {
    /// Without a `base` statement every name is an addition. `None` when the
    /// statement differs in more than its names, a name changed differently on
    /// both sides, the list has comments or an unusual layout, or a side adds
    /// a statement without names.
    fn new(syn: Syntax, base: Option<&'a str>, ours: &'a str, theirs: &'a str) -> Option<Self> {
        let o = NamedList::parse(syn, ours)?;
        let t = NamedList::parse(syn, theirs)?;
        let b = match base {
            Some(text) => NamedList::parse(syn, text)?,
            None if o.items.is_empty() || t.items.is_empty() => return None,
            None => NamedList {
                head: o.head,
                brackets: o.brackets,
                inner: "",
                tail: o.tail,
                items: Vec::new(),
            },
        };
        if [&o, &t]
            .iter()
            .any(|side| side.head != b.head || side.tail != b.tail)
        {
            return None;
        }

        let mut keep: HashSet<&str> = HashSet::new();
        let mut from_theirs: HashSet<&str> = HashSet::new();
        let (mut removed_both, mut added) = (false, false);
        let mut seen = HashSet::new();
        for i in b.items.iter().chain(&o.items).chain(&t.items) {
            let name = i.imported;
            if !seen.insert(name) {
                continue;
            }
            let (bl, ol, tl) = (b.locals(name), o.locals(name), t.locals(name));
            if ol == tl || bl == tl {
                keep.insert(name);
            } else if bl == ol {
                from_theirs.insert(name);
            } else {
                return None;
            }
            removed_both |= ol.is_empty() && tl.is_empty();
            added |= bl.is_empty();
        }
        // As for whole statements: likely one rename, made differently.
        if removed_both && added {
            return None;
        }

        // Ours' order. Each of theirs' names goes after the name before it in
        // theirs, past ours' own additions there.
        let mut result: Vec<Binding> = o
            .items
            .iter()
            .filter_map(|i| {
                if keep.contains(i.imported) {
                    Some(*i)
                } else {
                    // Theirs may write the same binding with or without `as`.
                    t.items.iter().find(|x| x.same(i)).copied()
                }
            })
            .collect();
        let mut at = 0;
        for i in &t.items {
            if let Some(p) = result.iter().position(|r| r.same(i)) {
                at = p + 1;
            } else if from_theirs.contains(i.imported) {
                while result
                    .get(at)
                    .is_some_and(|r| !t.items.iter().any(|x| x.same(r)))
                {
                    at += 1;
                }
                result.insert(at, *i);
                at += 1;
            }
        }
        if result.is_empty() || !distinct_locals(&result) {
            return None;
        }
        let order = [
            byte_order as fn(&str, &str) -> Ordering,
            ascii_lowercase_order,
        ]
        .into_iter()
        .find(|&cmp| [&b, &o, &t].iter().all(|l| l.sorted(cmp)));
        if let Some(cmp) = order {
            result.sort_by(|a, b| cmp(a.imported, b.imported));
        }

        // Read both layouts before choosing, so the sides can be swapped.
        let (ol, tl) = (Layout::of(o.inner)?, Layout::of(t.inner)?);
        // A layout only fits its own brackets: Python needs parentheses around
        // several lines.
        let (layout, (open, close)) = if tl.multi_line && !ol.multi_line {
            (tl, t.brackets)
        } else {
            (ol, o.brackets)
        };
        let names: Vec<String> = result.iter().map(Binding::render).collect();
        let text = format!(
            "{}{open}{}{}{}{}{close}{}",
            o.head,
            layout.open,
            names.join(&layout.separator),
            if layout.comma { "," } else { "" },
            layout.close,
            o.tail
        );
        Some(Self {
            text,
            base: b.items,
            sides: [o.items, t.items],
            result,
        })
    }

    /// Whether each side's code still means the same with the merged names.
    /// Strings and comments count as uses: a doubt falls back.
    fn fits(&self, code: &[SideCode; 2]) -> bool {
        self.sides.iter().zip(code).all(|(side, code)| {
            // New code must not use, or declare, a name that the merge binds
            // differently than its own side did. Where the name stays bound,
            // no later check can notice, so edited entities count as new.
            let rebound = side
                .iter()
                .filter(|i| !self.result.iter().any(|x| x.same(i)))
                .chain(
                    self.result
                        .iter()
                        .filter(|i| !side.iter().any(|x| x.same(i))),
                )
                .any(|i| {
                    let still_bound = code.bound.contains(i.local)
                        && self.result.iter().any(|r| r.local == i.local);
                    code.new_use(i.local, still_bound)
                });
            // A name this side dropped must be gone from all of its code,
            // unless another of its imports binds it.
            let left_behind = self
                .base
                .iter()
                .any(|i| !code.bound.contains(i.local) && code.uses(i.local));
            !rebound && !left_behind
        })
    }
}

fn text<'a>(m: &HashMap<&str, &Stmt<'a>>, k: &str) -> Option<&'a str> {
    m.get(k).map(|s| s.text)
}

/// One statement or non-statement line ready for the output. `merge_key`
/// identifies a statement across versions; `sort_key` is its module path.
#[derive(Clone)]
enum Emit<'a> {
    Stmt {
        sort_key: &'a str,
        merge_key: &'a str,
        text: &'a str,
    },
    Other(&'a str),
}

impl<'a> Emit<'a> {
    fn text(&self) -> &'a str {
        match *self {
            Self::Stmt { text, .. } | Self::Other(text) => text,
        }
    }
}

fn flush<'a>(out: &mut Vec<Emit<'a>>, pending: &mut Vec<Emit<'a>>) {
    out.append(pending);
}

/// The module path used to place an import in a sorted block.
fn sort_key(_syn: Syntax, key: &str) -> &str {
    let key = ["from ", "import ", "type "]
        .into_iter()
        .find_map(|prefix| key.strip_prefix(prefix))
        .unwrap_or(key);
    key.trim_matches(['\'', '"'])
}

/// How a sorted block orders its module paths.
type Order = fn(&str, &str) -> Ordering;

fn byte_order(a: &str, b: &str) -> Ordering {
    a.cmp(b)
}

fn ascii_lowercase_order(a: &str, b: &str) -> Ordering {
    a.bytes()
        .map(|c| c.to_ascii_lowercase())
        .cmp(b.bytes().map(|c| c.to_ascii_lowercase()))
}

/// The comparator shared by every statement run in all three versions, or
/// `None` when sorting could change the meaning or layout of the block.
fn sorted_mode(syn: Syntax, b: &Block<'_>, o: &Block<'_>, t: &Block<'_>) -> Option<Order> {
    if b.stmts.len() < 2 {
        return None;
    }
    for block in [b, o, t] {
        if block
            .stmts
            .iter()
            .any(|s| s.key.starts_with("side ") || s.key.starts_with("from __future__"))
            || block
                .others()
                .iter()
                .any(|line| line.trim_start().starts_with(syn.line_comment()))
        {
            return None;
        }
    }
    [byte_order as Order, ascii_lowercase_order]
        .into_iter()
        .find(|&cmp| {
            [b, o, t]
                .into_iter()
                .all(|block| runs_sorted(syn, block, cmp))
        })
}

/// Whether every maximal run of statements strictly increases under `cmp`.
fn runs_sorted(syn: Syntax, block: &Block<'_>, cmp: fn(&str, &str) -> Ordering) -> bool {
    let mut previous = None;
    for item in &block.items {
        match *item {
            Item::Stmt(i) => {
                let key = sort_key(syn, &block.stmts[i].key);
                if previous.is_some_and(|prev| cmp(prev, key) != Ordering::Less) {
                    return false;
                }
                previous = Some(key);
            }
            Item::Other(_) => previous = None,
        }
    }
    true
}

/// Whether `emitted` keeps the relative order of the statements in `side`.
fn keeps_side_order(emitted: &[Emit<'_>], side: &Block<'_>) -> bool {
    let present: HashSet<&str> = emitted
        .iter()
        .filter_map(|e| match *e {
            Emit::Stmt { merge_key, .. } => Some(merge_key),
            Emit::Other(_) => None,
        })
        .collect();
    let on_side: HashSet<&str> = side.stmts.iter().map(|s| s.key.as_str()).collect();
    let want: Vec<&str> = side
        .stmts
        .iter()
        .map(|s| s.key.as_str())
        .filter(|key| present.contains(key))
        .collect();
    let got: Vec<&str> = emitted
        .iter()
        .filter_map(|e| match *e {
            Emit::Stmt { merge_key, .. } => Some(merge_key),
            Emit::Other(_) => None,
        })
        .filter(|key| on_side.contains(key))
        .collect();
    want == got
}

/// `o` and `t` merged when at most one side changed `b`.
fn trivial<'a>(b: &'a str, o: &'a str, t: &'a str) -> Option<&'a str> {
    if o == t || t == b {
        Some(o)
    } else if o == b {
        Some(t)
    } else {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Syntax {
    Ecma,
    Python,
    Go,
}

impl Syntax {
    fn of(lang: Language) -> Option<Self> {
        if lang == Language::Python {
            Some(Self::Python)
        } else if lang == Language::Go {
            Some(Self::Go)
        } else if lang == Language::TypeScript
            || lang == Language::Tsx
            || lang == Language::JavaScript
        {
            Some(Self::Ecma)
        } else {
            None
        }
    }

    fn line_comment(self) -> &'static str {
        match self {
            Self::Python => "#",
            Self::Ecma | Self::Go => "//",
        }
    }
}

/// One import statement (one Go import spec): its exact text, newline
/// included, and the identity it is merged by.
#[derive(Debug, Clone)]
struct Stmt<'a> {
    text: &'a str,
    key: String,
    /// Names the statement binds in the file's scope. A Go import whose path
    /// ends in `/vN` lists both names it may bind; only one of them is real.
    names: Vec<String>,
    /// Packages its unaliased dotted imports bind (Python `import a.b`
    /// binds `a`). Kept apart from `names` because several statements may
    /// bind one package to the same object.
    packages: Vec<String>,
    /// What each of `names`, then each of `packages`, stands for: the module
    /// and the name there, however the statement is written. After `type ` in
    /// TS when it is only a type.
    means: Vec<String>,
}

impl Stmt<'_> {
    /// Each name the statement binds with what it stands for.
    fn meanings(&self) -> impl Iterator<Item = (&str, &str)> {
        let names = self.names.iter().chain(&self.packages);
        names
            .map(String::as_str)
            .zip(self.means.iter().map(String::as_str))
    }
}

/// What [`identity`] reads from a statement: its key, names, packages and what
/// they stand for (see [`Stmt::means`]).
type Identity = (String, Vec<String>, Vec<String>, Vec<String>);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Item<'a> {
    /// Index into [`Block::stmts`].
    Stmt(usize),
    /// A blank line, comment or Go group delimiter between statements.
    Other(&'a str),
}

/// A block split into the lines before its first statement, the statements
/// and what lies between them, and the lines after its last statement.
#[derive(Debug)]
struct Block<'a> {
    prefix: &'a str,
    items: Vec<Item<'a>>,
    stmts: Vec<Stmt<'a>>,
    suffix: &'a str,
}

impl<'a> Block<'a> {
    fn split(syn: Syntax, src: &'a str) -> Option<Self> {
        if !src.is_empty() && !src.ends_with('\n') {
            return None;
        }
        let lines: Vec<&str> = src.split_inclusive('\n').collect();
        // Pieces: (byte start, byte end, statement?).
        let mut pieces: Vec<(usize, usize, bool)> = Vec::with_capacity(lines.len());
        let mut multi = Multi::None;
        let mut group = false;
        let (mut i, mut pos) = (0, 0);
        while i < lines.len() {
            let line = lines[i];
            let start = pos;
            pos += line.len();
            i += 1;
            if multi != Multi::None {
                multi = multi.after(syn, line);
                pieces.push((start, pos, false));
                continue;
            }
            let trimmed = line.trim();
            let starts_import = match syn {
                Syntax::Python => word(line, "import") || word(line, "from"),
                Syntax::Ecma => word(line, "import") && !line[6..].trim_start().starts_with('('),
                Syntax::Go => !group && word(line, "import"),
            };
            if syn == Syntax::Go && group {
                if trimmed == ")" {
                    group = false;
                    pieces.push((start, pos, false));
                } else if trimmed.is_empty() || trimmed.starts_with("//") {
                    pieces.push((start, pos, false));
                } else if trimmed.contains("/*") || word(trimmed, "import") {
                    // A single-line import carried into a group: not Go.
                    return None;
                } else {
                    pieces.push((start, pos, true));
                }
                continue;
            }
            if syn == Syntax::Go && starts_import && trimmed.starts_with("import (") {
                if trimmed != "import (" {
                    return None;
                }
                group = true;
                pieces.push((start, pos, false));
                continue;
            }
            if !starts_import {
                multi = Multi::None.after(syn, line);
                pieces.push((start, pos, false));
                continue;
            }
            // A statement: extend while brackets are open or a line ends in
            // a backslash.
            let mut depth = 0i32;
            let mut cur = line;
            loop {
                let (d, cont) = scan(syn, cur)?;
                depth += d;
                if depth < 0 {
                    return None;
                }
                if depth == 0 && !cont {
                    break;
                }
                cur = lines.get(i)?;
                pos += cur.len();
                i += 1;
            }
            pieces.push((start, pos, true));
        }
        if group || multi != Multi::None {
            return None;
        }
        let first = pieces.iter().position(|p| p.2);
        let last = pieces.iter().rposition(|p| p.2);
        let (Some(first), Some(last)) = (first, last) else {
            return Some(Self {
                prefix: src,
                items: Vec::new(),
                stmts: Vec::new(),
                suffix: "",
            });
        };
        let mut items = Vec::with_capacity(last - first + 1);
        let mut stmts = Vec::new();
        for &(s, e, is_stmt) in &pieces[first..=last] {
            let text = &src[s..e];
            if is_stmt {
                let (key, names, packages, means) = identity(syn, text)?;
                items.push(Item::Stmt(stmts.len()));
                stmts.push(Stmt {
                    text,
                    key,
                    names,
                    packages,
                    means,
                });
            } else {
                let tr = text.trim();
                let allowed = tr.is_empty()
                    || tr.starts_with(syn.line_comment())
                    || (syn == Syntax::Go && (tr == "import (" || tr == ")"));
                if !allowed {
                    return None;
                }
                items.push(Item::Other(text));
            }
        }
        Some(Self {
            prefix: &src[..pieces[first].0],
            items,
            stmts,
            suffix: &src[pieces[last].1..],
        })
    }

    /// The non-statement lines between the statements, in order.
    fn others(&self) -> Vec<&str> {
        self.items
            .iter()
            .filter_map(|i| match i {
                Item::Other(s) => Some(*s),
                Item::Stmt(_) => None,
            })
            .collect()
    }

    /// Statements by key; `None` if a key repeats.
    fn keyed(&self) -> Option<HashMap<&str, &Stmt<'a>>> {
        let mut m = HashMap::with_capacity(self.stmts.len());
        for s in &self.stmts {
            if m.insert(s.key.as_str(), s).is_some() {
                return None;
            }
        }
        Some(m)
    }

    /// The `from __future__` statements' texts (Python).
    fn futures(&self) -> Vec<&str> {
        self.stmts
            .iter()
            .filter(|s| s.key == "from __future__" || s.key.starts_with("from __future__ import "))
            .map(|s| s.text)
            .collect()
    }

    /// How many statements bind each name.
    fn names(&self) -> HashMap<&str, usize> {
        let mut m = HashMap::new();
        for s in &self.stmts {
            for n in &s.names {
                *m.entry(n.as_str()).or_insert(0) += 1;
            }
        }
        m
    }

    /// Names that `side` binds, or may bind, and this block does not.
    fn dropped<'s>(&self, syn: Syntax, side: &'s Block) -> Vec<&'s str> {
        let names = self.names();
        let packages: HashSet<&str> = self
            .stmts
            .iter()
            .flat_map(|s| s.packages.iter().map(String::as_str))
            .collect();
        let of_side = side.stmts.iter();
        of_side
            .clone()
            .flat_map(|s| s.names.iter())
            .map(String::as_str)
            .filter(|n| !names.contains_key(n))
            .chain(
                of_side
                    .flat_map(|s| s.packages.iter())
                    .map(String::as_str)
                    .filter(|p| !names.contains_key(p) && !packages.contains(p)),
            )
            .chain(self.go_unsure(syn, side))
            .collect()
    }

    /// Names that both this block and `side` bind, where `side` has one stand
    /// for something that it does not stand for here. A type that is imported
    /// whole here still stands for the same.
    fn rebound<'s>(&self, side: &'s Block) -> HashSet<&'s str> {
        let texts: HashSet<&str> = self.stmts.iter().map(|s| s.text).collect();
        let mut changed = side
            .stmts
            .iter()
            .filter(|s| !texts.contains(s.text))
            .peekable();
        if changed.peek().is_none() {
            return HashSet::new();
        }
        let here: HashSet<(&str, &str)> = self.stmts.iter().flat_map(Stmt::meanings).collect();
        let bound: HashSet<&str> = here.iter().map(|&(name, _)| name).collect();
        let same = |name, means: &str| {
            let whole = means.strip_prefix("type ");
            here.contains(&(name, means)) || whole.is_some_and(|w| here.contains(&(name, w)))
        };
        changed
            .flat_map(Stmt::meanings)
            .filter(|&(name, means)| bound.contains(name) && !same(name, means))
            .map(|(name, _)| name)
            .collect()
    }

    /// Go: whether two statements may bind one name and neither side has that
    /// same pair. Counting names is not enough when a name is a guess: each
    /// side may swap one harmless `/v2` path for a package really named `v2`.
    fn new_go_clash(&self, ours: &Self, theirs: &Self) -> bool {
        let sides = [ours, theirs].map(Self::go_bindings);
        let mut binders: HashMap<&str, Vec<&str>> = HashMap::new();
        for s in &self.stmts {
            for n in &s.names {
                let others = binders.entry(n).or_default();
                let known = |other: &str| {
                    sides
                        .iter()
                        .any(|side| side.contains(&(&s.key, n)) && side.contains(&(other, n)))
                };
                if !others.iter().all(|other| known(other)) {
                    return true;
                }
                others.push(&s.key);
            }
        }
        false
    }

    /// Go: every (path, name it may bind) of the block.
    fn go_bindings(&self) -> HashSet<(&str, &str)> {
        self.stmts
            .iter()
            .flat_map(|s| s.names.iter().map(|n| (s.key.as_str(), n.as_str())))
            .collect()
    }

    /// Go: names `side` may bind with an import this block lacks, where this
    /// block has at best another import that may bind them too.
    fn go_unsure<'s>(&self, syn: Syntax, side: &'s Block) -> Vec<&'s str> {
        if syn != Syntax::Go {
            return Vec::new();
        }
        let have = self.go_bindings();
        let sure: HashSet<&str> = self
            .stmts
            .iter()
            .filter(|s| s.names.len() == 1)
            .map(|s| s.names[0].as_str())
            .collect();
        side.stmts
            .iter()
            .flat_map(|s| s.names.iter().map(|n| (s.key.as_str(), n.as_str())))
            .filter(|b| !have.contains(b) && !sure.contains(b.1))
            .map(|b| b.1)
            .collect()
    }

    /// Whether one statement binds `package` with a dotted import and
    /// another binds the same name to something else (`import os.path` and
    /// `from x import os`; `import os` is the same package).
    fn package_clash(&self, package: &str) -> bool {
        let has = |v: &[String]| v.iter().any(|n| n == package);
        self.stmts.iter().enumerate().any(|(i, s)| {
            has(&s.packages)
                && self.stmts.iter().enumerate().any(|(j, other)| {
                    i != j
                        && has(&other.names)
                        && other.key.strip_prefix("import ") != Some(package)
                })
        })
    }
}

/// An open multi-line construct outside a statement.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Multi {
    None,
    /// `/* ... */` (TS/JS, Go).
    BlockComment,
    /// A Python triple-quoted string, by its quote.
    Triple(&'static str),
    /// A JS template literal.
    Template,
}

impl Multi {
    /// The state after `line`, starting from `self`. Approximate, but only
    /// used to keep a docstring or comment line from being read as an
    /// import; statements themselves reject these constructs outright.
    fn after(self, syn: Syntax, line: &str) -> Self {
        let mut state = self;
        let mut rest = line;
        loop {
            match state {
                Multi::BlockComment => match rest.find("*/") {
                    Some(i) => {
                        rest = &rest[i + 2..];
                        state = Multi::None;
                    }
                    None => return state,
                },
                Multi::Triple(q) => match rest.find(q) {
                    Some(i) => {
                        rest = &rest[i + 3..];
                        state = Multi::None;
                    }
                    None => return state,
                },
                Multi::Template => match rest.find('`') {
                    Some(i) => {
                        rest = &rest[i + 1..];
                        state = Multi::None;
                    }
                    None => return state,
                },
                Multi::None => {
                    let opener = match syn {
                        Syntax::Python => [rest.find("\"\"\""), rest.find("'''")]
                            .into_iter()
                            .flatten()
                            .min()
                            .map(|i| (i, 3, Multi::triple(&rest[i..i + 3] == "'''"))),
                        Syntax::Ecma | Syntax::Go => {
                            let c = rest.find("/*").map(|i| (i, 2, Multi::BlockComment));
                            // JS template literals and Go raw strings.
                            let t = rest.find('`').map(|i| (i, 1, Multi::Template));
                            [c, t].into_iter().flatten().min_by_key(|x| x.0)
                        }
                    };
                    // A line comment before the opener ends the line.
                    let comment = rest.find(syn.line_comment());
                    match opener {
                        Some((i, n, s)) if comment.map_or(true, |c| c > i) => {
                            rest = &rest[i + n..];
                            state = s;
                        }
                        _ => return Multi::None,
                    }
                }
            }
        }
    }
}

impl Multi {
    fn triple(single: bool) -> Multi {
        Multi::Triple(if single { "'''" } else { "\"\"\"" })
    }
}

/// Whether `line` starts, at column 0, with keyword `kw` followed by a
/// non-identifier character.
fn word(line: &str, kw: &str) -> bool {
    line.strip_prefix(kw).is_some_and(|rest| {
        rest.chars()
            .next()
            .is_some_and(|c| !(c.is_alphanumeric() || c == '_' || c == '$'))
    })
}

/// Bracket depth change over one statement line, and whether it ends in a
/// Python line continuation. `None` for constructs a statement must not
/// contain (block comments, triple quotes, template literals, unterminated
/// strings).
fn scan(syn: Syntax, line: &str) -> Option<(i32, bool)> {
    let body = line.trim_end_matches(['\n', '\r']);
    if body.contains("/*") || body.contains("\"\"\"") || body.contains("'''") {
        return None;
    }
    let mut depth = 0;
    let mut quote: Option<char> = None;
    let mut chars = body.char_indices().peekable();
    let mut code_end = body.len();
    while let Some((i, c)) = chars.next() {
        if let Some(q) = quote {
            if c == '\\' {
                chars.next();
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' => quote = Some(c),
            '`' => return None,
            '(' | '{' | '[' => depth += 1,
            ')' | '}' | ']' => depth -= 1,
            '#' if syn == Syntax::Python => {
                code_end = i;
                break;
            }
            '/' if syn != Syntax::Python && body[i..].starts_with("//") => {
                code_end = i;
                break;
            }
            _ => {}
        }
    }
    if quote.is_some() {
        return None;
    }
    let cont = syn == Syntax::Python && body[..code_end].trim_end().ends_with('\\');
    Some((depth, cont))
}

/// Strip line comments, then collapse whitespace.
fn normalize(syn: Syntax, text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for line in text.lines() {
        let code = match comment_start(syn, line) {
            Some(i) => &line[..i],
            None => line,
        };
        for w in code.split_whitespace() {
            if !out.is_empty() {
                out.push(' ');
            }
            out.push_str(w);
        }
    }
    out
}

/// Byte offset of a line comment outside string literals.
fn comment_start(syn: Syntax, line: &str) -> Option<usize> {
    let mut quote: Option<char> = None;
    let mut chars = line.char_indices();
    while let Some((i, c)) = chars.next() {
        if let Some(q) = quote {
            if c == '\\' {
                chars.next();
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' | '`' => quote = Some(c),
            '#' if syn == Syntax::Python => return Some(i),
            '/' if syn != Syntax::Python && line[i..].starts_with("//") => return Some(i),
            _ => {}
        }
    }
    None
}

/// The key a statement is merged by, and the names and packages it binds.
/// `None` if the statement is not understood.
fn identity(syn: Syntax, text: &str) -> Option<Identity> {
    let s = normalize(syn, text);
    match syn {
        Syntax::Python => python_identity(&s),
        Syntax::Ecma => ecma_identity(&s),
        Syntax::Go => go_identity(&s),
    }
}

fn is_ident(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '$')
        && !s.starts_with(|c: char| c.is_ascii_digit())
}

fn is_dotted(s: &str) -> bool {
    !s.is_empty() && s.split('.').all(|p| p.is_empty() || is_ident(p))
}

/// `name` or `name as alias`: the bound name.
fn bound(item: &str) -> Option<String> {
    let item = item.trim();
    let name = match item.split_once(" as ") {
        Some((_, alias)) => alias.trim(),
        None => item,
    };
    is_ident(name).then(|| name.to_owned())
}

/// `name` or `name as alias`: the name in the module.
fn imported(item: &str) -> &str {
    item.split_once(" as ")
        .map_or(item, |(name, _)| name)
        .trim()
}

/// A Python `from X import a, b as c` statement: the module and its import
/// items (`a`, `b as c`), each with its whitespace collapsed.
fn python_from(s: &str) -> Option<(&str, Vec<String>)> {
    let rest = s.trim_end_matches(';').trim().strip_prefix("from ")?;
    let (module, names) = rest.split_once(" import")?;
    let module = module.trim();
    if !is_dotted(module) {
        return None;
    }
    let names = names.trim().replace('\\', " ");
    let names = names.trim();
    let names = match names.strip_prefix('(') {
        Some(inner) => inner.strip_suffix(')')?,
        None => names,
    };
    let items = names
        .split(',')
        .map(|i| i.split_whitespace().collect::<Vec<_>>().join(" "))
        .filter(|i| !i.is_empty())
        .collect();
    Some((module, items))
}

/// The `from X` keys that more than one statement of a Python block has.
/// Python allows `from X import a` and `from X import b` as two statements
/// (ipython 79c9bc8 `test_magic.py`: two `from IPython.testing import`
/// lines).
fn repeated_from(stmts: &[Stmt<'_>]) -> HashSet<String> {
    let mut seen: HashSet<&str> = HashSet::new();
    stmts
        .iter()
        .map(|s| s.key.as_str())
        .filter(|k| k.starts_with("from ") && !seen.insert(k))
        .map(str::to_owned)
        .collect()
}

/// Key every statement whose key is in `keys` by its module and sorted
/// import items too (`from X import a, b as c`), so the set merge can tell
/// repeated `from X` statements apart. Done in all three versions alike, so
/// a statement keeps one key across them; an edit of a refined statement
/// normally reads as a removal plus an addition. `python_relayouts` handles
/// a pure join or split opposite an item edit separately. Two statements that
/// import the same items still share a key, and `Block::keyed` refuses
/// them. `None` if a statement does not parse.
fn refine_from(stmts: &mut [Stmt<'_>], keys: &HashSet<String>) -> Option<()> {
    if keys.is_empty() {
        return Some(());
    }
    for s in stmts.iter_mut().filter(|s| keys.contains(&s.key)) {
        let norm = normalize(Syntax::Python, s.text);
        let (module, mut items) = python_from(&norm)?;
        items.sort_unstable();
        s.key = format!("from {module} import {}", items.join(", "));
    }
    Some(())
}

#[derive(Default)]
struct Relayouts<'a> {
    // Every affected key points to the first statement in ours.
    anchors: HashMap<&'a str, &'a str>,
    texts: HashMap<&'a str, String>,
}

#[derive(Default)]
struct FromGroup<'a> {
    statements: Vec<&'a str>,
    keys: Vec<&'a str>,
    items: Vec<String>,
    counts: HashMap<String, usize>,
    last_position: Option<usize>,
    complex: bool,
    multi_item: bool,
}

/// Preserve the order and shape of a pure join or split, applying the
/// other side's item delta (including aliases and multiplicities).
fn python_relayouts<'a>(
    blocks: [&'a Block<'_>; 3],
    repeated: &HashSet<String>,
) -> Option<Relayouts<'a>> {
    let mut groups: HashMap<&str, [FromGroup; 3]> = HashMap::new();
    for (side, block) in blocks.into_iter().enumerate() {
        for (pos, item) in block.items.iter().enumerate() {
            let Item::Stmt(i) = item else { continue };
            let stmt = block.stmts.get(*i)?;
            let Some((key, _)) = stmt.key.split_once(" import ") else {
                continue;
            };
            if !repeated.contains(key) || key == "from __future__" {
                continue;
            }
            let group = groups.entry(key).or_default().get_mut(side)?;
            let norm = normalize(Syntax::Python, stmt.text);
            let (_, items) = python_from(&norm)?;
            group.multi_item |= items.len() != 1;
            group.complex |= stmt.text.lines().count() != 1
                || stmt.text.contains(['(', '\\', '#', ';'])
                || group.last_position.is_some_and(|prev| prev + 1 != pos);
            group.last_position = Some(pos);
            group.statements.push(stmt.text);
            group.keys.push(&stmt.key);
            for item in items {
                *group.counts.entry(item.clone()).or_default() += 1;
                group.items.push(item);
            }
        }
    }

    let mut result = Relayouts::default();
    for (key, [base, ours, theirs]) in groups {
        if [&base, &ours, &theirs]
            .iter()
            .any(|g| g.counts.contains_key("*"))
        {
            continue;
        }
        let pure = |g: &FromGroup| {
            g.statements.len() != base.statements.len()
                && g.counts == base.counts
                && !g.complex
                && (g.statements.len() == 1 || !g.multi_item)
        };
        let (layout, edit) = match (pure(&ours), pure(&theirs)) {
            (true, false) => (&ours, &theirs),
            (false, true) => (&theirs, &ours),
            _ => continue,
        };
        if edit.counts == base.counts {
            continue;
        }
        // Synthesizing fresh lines would discard comments from the edit.
        if edit.statements.iter().any(|text| text.contains('#')) {
            return None;
        }
        let anchor = *ours.keys.first()?;
        for &k in base.keys.iter().chain(&ours.keys).chain(&theirs.keys) {
            result.anchors.insert(k, anchor);
        }
        // Consume matching occurrences in layout order, then append only
        // surplus occurrences in the edited side's order.
        let mut remaining = edit.counts.clone();
        let mut items = Vec::new();
        for item in &layout.items {
            if let Some(n) = remaining.get_mut(item).filter(|n| **n > 0) {
                *n -= 1;
                items.push(item.as_str());
            }
        }
        let mut original = base.counts;
        for item in &edit.items {
            if let Some(n) = original.get_mut(item).filter(|n| **n > 0) {
                *n -= 1;
            } else {
                items.push(item.as_str());
            }
        }
        if items.is_empty() {
            return None;
        }
        let separator = if layout.statements.len() == 1 {
            ", ".to_owned()
        } else {
            format!("\n{key} import ")
        };
        result
            .texts
            .insert(anchor, format!("{key} import {}\n", items.join(&separator)));
    }
    Some(result)
}

fn python_identity(s: &str) -> Option<Identity> {
    let s = s.trim_end_matches(';').trim();
    if s.starts_with("from ") {
        let (module, items) = python_from(s)?;
        let (mut bound_names, mut means) = (Vec::new(), Vec::new());
        for item in items {
            if item == "*" {
                continue;
            }
            bound_names.push(bound(&item)?);
            means.push(format!("from {module} import {}", imported(&item)));
        }
        return Some((format!("from {module}"), bound_names, Vec::new(), means));
    }
    let rest = s.strip_prefix("import ")?.replace('\\', " ");
    let mut first = None;
    let (mut names, mut packages) = (Vec::new(), Vec::new());
    let (mut means, mut package_means) = (Vec::new(), Vec::new());
    for item in rest.split(',').map(str::trim) {
        let (module, alias) = match item.split_once(" as ") {
            Some((m, a)) => (m.trim(), Some(a.trim())),
            None => (item, None),
        };
        if !is_dotted(module) || module.is_empty() {
            return None;
        }
        first.get_or_insert(module);
        let name = match alias {
            Some(a) => a,
            // `import a.b` and `import a.c` both bind `a` to the same
            // package: harmless, so not counted among the names.
            None if module.contains('.') => {
                let package = module.split('.').next()?;
                packages.push(package.to_owned());
                package_means.push(format!("import {package}"));
                continue;
            }
            None => module,
        };
        if !is_ident(name) {
            return None;
        }
        names.push(name.to_owned());
        means.push(format!("import {module}"));
    }
    means.append(&mut package_means);
    Some((format!("import {}", first?), names, packages, means))
}

/// The string literal `s` starts with, quotes included, and what follows.
fn literal(s: &str) -> Option<(&str, &str)> {
    let q = s.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let end = s[1..].find(q)? + 1;
    Some((&s[..=end], &s[end + 1..]))
}

fn ecma_identity(s: &str) -> Option<Identity> {
    let s = s.trim().trim_end_matches(';').trim_end();
    let rest = s.strip_prefix("import")?.trim_start();
    // `import 'side-effect';`
    if let Some((lit, tail)) = literal(rest) {
        return tail
            .trim()
            .is_empty()
            .then(|| (format!("side {lit}"), Vec::new(), Vec::new(), Vec::new()));
    }
    let at = rest.rfind("from")?;
    let (clause, src) = (rest[..at].trim(), rest[at + 4..].trim());
    if !(rest[..at].ends_with(' ') || rest[..at].ends_with('}')) {
        return None;
    }
    let (lit, tail) = literal(src)?;
    if !tail.trim().is_empty() {
        // Import attributes (`with { type: 'json' }`) and the like.
        return None;
    }
    let (typed, clause) = match clause.strip_prefix("type ") {
        Some(c) => (true, c.trim()),
        None => (false, clause),
    };
    let (default, braces) = match clause.find('{') {
        Some(i) => {
            let inner = clause[i + 1..].trim_end().strip_suffix('}')?;
            (clause[..i].trim().trim_end_matches(',').trim(), Some(inner))
        }
        None => (clause, None),
    };
    // In one kind of quotes: a formatter may change them.
    let path = lit.get(1..lit.len() - 1)?;
    let meaning = |typed: bool, name: &str| {
        let typed = if typed { "type " } else { "" };
        format!("{typed}\"{path}\" {name}")
    };
    let (mut names, mut means) = (Vec::new(), Vec::new());
    for item in default.split(',').map(str::trim).filter(|i| !i.is_empty()) {
        let (item, name) = match item.strip_prefix("* as ") {
            Some(item) => (item, "*"),
            None => (item, "default"),
        };
        names.push(bound(item)?);
        means.push(meaning(typed, name));
    }
    for item in braces
        .unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|i| !i.is_empty())
    {
        let (item, only_type) = match item.strip_prefix("type ") {
            Some(item) => (item, true),
            None => (item, typed),
        };
        names.push(bound(item)?);
        means.push(meaning(only_type, imported(item)));
    }
    if names.is_empty() && braces.is_none() {
        return None;
    }
    let key = if typed {
        format!("type {lit}")
    } else {
        lit.to_owned()
    };
    Some((key, names, Vec::new(), means))
}

fn go_identity(s: &str) -> Option<Identity> {
    let s = s.trim();
    let spec = s.strip_prefix("import ").unwrap_or(s).trim();
    let (alias, path) = match spec.split_once(' ') {
        Some((a, p)) => (Some(a), p.trim()),
        None => (None, spec),
    };
    let body = path.strip_prefix('"')?.strip_suffix('"')?;
    if body.is_empty() || body.contains('"') {
        return None;
    }
    let names = match alias {
        Some("_") | Some(".") => Vec::new(),
        Some(a) if is_ident(a) => vec![a.to_owned()],
        Some(_) => return None,
        None => go_packages(body),
    };
    let means = vec![path.to_owned(); names.len()];
    Some((path.to_owned(), names, Vec::new(), means))
}

/// The names an unaliased Go import of `path` may bind: its last segment
/// without a `.vN` suffix (`gopkg.in/yaml.v3`). After a final `/vN` the path
/// alone can't tell: `math/rand/v2` is package `rand`, `k8s.io/api/core/v1`
/// is package `v1`. Both names count then, so either one makes a doubt.
fn go_packages(path: &str) -> Vec<String> {
    let is_version =
        |s: &str| s.len() > 1 && s.starts_with('v') && s[1..].bytes().all(|b| b.is_ascii_digit());
    let name = |segment: &str| match segment.rsplit_once('.') {
        Some((head, tail)) if is_version(tail) && is_ident(head) => head.to_owned(),
        _ => segment.to_owned(),
    };
    let mut parts = path.rsplit('/');
    let last = parts.next().unwrap_or(path);
    let mut names = vec![name(last)];
    if is_version(last) {
        names.extend(parts.next().map(name).filter(|n| n != last));
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::line::{merge_lines, Labels};
    use crate::merge::{merge_files_report, MergeOptions, MergeOutcome, MergeStrategy};
    use std::path::Path;

    /// What a whole-file merge of (base, ours, theirs) must give.
    #[derive(Debug)]
    enum Want {
        Clean(&'static str),
        Conflict,
    }

    fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> crate::merge::MergeReport {
        merge_files_report(
            Path::new(path),
            base,
            ours,
            theirs,
            &MergeOptions::default(),
        )
        .expect("merge_files_report never errors")
    }

    const TS_TAIL: &str = "\nexport function f() {\n  return 1;\n}\n";
    const PY_TAIL: &str = "\n\ndef f():\n    return 1\n";
    const GO_TAIL: &str = "\nfunc F() int {\n\treturn 1\n}\n";

    /// (case, path, base, ours, theirs, want), each block followed by the
    /// language's tail so the import block is one unit among others.
    #[rustfmt::skip]
    fn cases() -> Vec<(&'static str, &'static str, &'static str, &'static str, &'static str, Want)> {
        use Want::*;
        vec![
            // Both sides append different imports: clean, both kept.
            ("ts append", "a.ts",
             "import { a } from \"./a\";\nimport b from \"./b\";\n",
             "import { a } from \"./a\";\nimport b from \"./b\";\nimport c from \"./c\";\n",
             "import { a } from \"./a\";\nimport b from \"./b\";\nimport { d } from \"./d\";\n",
             Clean("import { a } from \"./a\";\nimport b from \"./b\";\nimport c from \"./c\";\nimport { d } from \"./d\";\n")),
            ("js append", "a.js",
             "import a from './a';\n",
             "import a from './a';\nimport c from './c';\n",
             "import a from './a';\nimport d from './d';\n",
             Clean("import a from './a';\nimport c from './c';\nimport d from './d';\n")),
            ("py append", "a.py",
             "import os\nfrom pathlib import Path\n",
             "import os\nfrom pathlib import Path\nimport json\n",
             "import os\nfrom pathlib import Path\nfrom typing import Any\n",
             Clean("import os\nfrom pathlib import Path\nimport json\nfrom typing import Any\n")),
            ("go append", "a.go",
             "package p\n\nimport (\n\t\"fmt\"\n\t\"os\"\n)\n",
             "package p\n\nimport (\n\t\"fmt\"\n\t\"os\"\n\t\"strings\"\n)\n",
             "package p\n\nimport (\n\t\"fmt\"\n\t\"os\"\n\tfp \"path/filepath\"\n)\n",
             Clean("package p\n\nimport (\n\t\"fmt\"\n\t\"os\"\n\tfp \"path/filepath\"\n\t\"strings\"\n)\n")),
            // Both sides add an import block to a file that had none.
            ("py both add block", "a.py",
             "",
             "import os\nimport json\n",
             "import os\nimport re\n",
             Clean("import os\nimport json\nimport re\n")),
            // Same import added on both sides: kept once.
            ("ts same add", "a.ts",
             "import { a } from \"./a\";\n",
             "import { a } from \"./a\";\nimport c from \"./c\";\nimport x from \"./x\";\n",
             "import { a } from \"./a\";\nimport c from \"./c\";\nimport y from \"./y\";\n",
             Clean("import { a } from \"./a\";\nimport c from \"./c\";\nimport x from \"./x\";\nimport y from \"./y\";\n")),
            ("py same add", "a.py",
             "import os\n",
             "import os\nimport json\nimport re\n",
             "import os\nimport json\nimport sys\n",
             Clean("import os\nimport json\nimport re\nimport sys\n")),
            ("go same add", "a.go",
             "package p\n\nimport (\n\t\"fmt\"\n)\n",
             "package p\n\nimport (\n\t\"fmt\"\n\t\"os\"\n\t\"io\"\n)\n",
             "package p\n\nimport (\n\t\"fmt\"\n\t\"os\"\n\t\"sort\"\n)\n",
             Clean("package p\n\nimport (\n\t\"fmt\"\n\t\"os\"\n\t\"io\"\n\t\"sort\"\n)\n")),
            // One side removes an import the other leaves: removed.
            ("ts remove", "a.ts",
             "import a from \"./a\";\nimport b from \"./b\";\n",
             "import b from \"./b\";\nimport c from \"./c\";\n",
             "import a from \"./a\";\nimport b from \"./b\";\nimport d from \"./d\";\n",
             Clean("import b from \"./b\";\nimport c from \"./c\";\nimport d from \"./d\";\n")),
            ("py remove", "a.py",
             "import os\nimport sys\n",
             "import os\nimport json\n",
             "import os\nimport sys\nimport re\n",
             Clean("import os\nimport json\nimport re\n")),
            ("go remove", "a.go",
             "package p\n\nimport (\n\t\"fmt\"\n\t\"os\"\n)\n",
             "package p\n\nimport (\n\t\"fmt\"\n\t\"io\"\n)\n",
             "package p\n\nimport (\n\t\"fmt\"\n\t\"os\"\n\t\"sort\"\n)\n",
             Clean("package p\n\nimport (\n\t\"fmt\"\n\t\"io\"\n\t\"sort\"\n)\n")),
            // Both sides edit the same import differently: TS/JS and Python
            // names merge as a set, a Go alias is a conflict.
            ("ts edit both", "a.ts",
             "import { a } from \"./a\";\nimport b from \"./b\";\n",
             "import { a, x } from \"./a\";\nimport b from \"./b\";\n",
             "import { a, y } from \"./a\";\nimport b from \"./b\";\n",
             Clean("import { a, x, y } from \"./a\";\nimport b from \"./b\";\n")),
            ("py edit both", "a.py",
             "import os\nfrom typing import Any\n",
             "import os\nfrom typing import Any, Dict\n",
             "import os\nfrom typing import Any, List\n",
             Clean("import os\nfrom typing import Any, Dict, List\n")),
            ("go edit both", "a.go",
             "package p\n\nimport (\n\t\"fmt\"\n\t\"os\"\n)\n",
             "package p\n\nimport (\n\t\"fmt\"\n\tx \"os\"\n)\n",
             "package p\n\nimport (\n\t\"fmt\"\n\ty \"os\"\n)\n",
             Conflict),
            // Edited on one side, removed on the other: conflict.
            ("py edit vs remove", "a.py",
             "import os\nfrom typing import Any\n",
             "import os\nfrom typing import Any, Dict\n",
             "import os\n",
             Conflict),
            // Both sides rewrite the same import to different modules.
            ("ts rekey both", "a.ts",
             "import { a } from \"./a\";\nimport b from \"./b\";\n",
             "import { a } from \"./x\";\nimport b from \"./b\";\n",
             "import { a } from \"./y\";\nimport b from \"./b\";\n",
             Conflict),
            // The same name imported from two places: never clean.
            ("ts same name", "a.ts",
             "import b from \"./b\";\n",
             "import b from \"./b\";\nimport { x } from \"./x\";\n",
             "import b from \"./b\";\nimport { x } from \"./y\";\n",
             Conflict),
        ]
    }

    #[test]
    fn import_blocks_merge_as_sets() {
        for (name, path, base, ours, theirs, want) in cases() {
            let tail = match Path::new(path).extension().and_then(|e| e.to_str()) {
                Some("py") => PY_TAIL,
                Some("go") => GO_TAIL,
                _ => TS_TAIL,
            };
            let (b, o, t) = (
                format!("{base}{tail}"),
                format!("{ours}{tail}"),
                format!("{theirs}{tail}"),
            );
            let r = merge(path, &b, &o, &t);
            match want {
                Want::Clean(text) => {
                    assert_eq!(
                        r.outcome,
                        MergeOutcome::Clean(format!("{text}{tail}")),
                        "{name}"
                    );
                    assert_eq!(r.strategy, MergeStrategy::Entity, "{name}");
                    assert_eq!(r.import_sets, 1, "{name}");
                }
                Want::Conflict => {
                    assert!(r.outcome.conflicts() > 0, "{name}: {:?}", r.outcome);
                    assert_eq!(r.import_sets, 0, "{name}");
                }
            }
        }
    }

    #[test]
    fn fixtures_conflict_in_git_and_merge_cleanly() {
        let cases = [
            (
                "ts",
                include_str!("../../../tests/fixtures/imports_ts/base.ts"),
                include_str!("../../../tests/fixtures/imports_ts/ours.ts"),
                include_str!("../../../tests/fixtures/imports_ts/theirs.ts"),
                include_str!("../../../tests/fixtures/imports_ts/expected.ts"),
            ),
            (
                "py",
                include_str!("../../../tests/fixtures/imports_py/base.py"),
                include_str!("../../../tests/fixtures/imports_py/ours.py"),
                include_str!("../../../tests/fixtures/imports_py/theirs.py"),
                include_str!("../../../tests/fixtures/imports_py/expected.py"),
            ),
            (
                "go",
                include_str!("../../../tests/fixtures/imports_go/base.go"),
                include_str!("../../../tests/fixtures/imports_go/ours.go"),
                include_str!("../../../tests/fixtures/imports_go/theirs.go"),
                include_str!("../../../tests/fixtures/imports_go/expected.go"),
            ),
        ];
        for (ext, base, ours, theirs, want) in cases {
            // `line::merge_lines` is git's line merge (`git merge-file`).
            let git = merge_lines(base, ours, theirs, &Labels::default());
            assert!(!git.is_clean(), "{ext}: git should conflict");
            let r = merge(&format!("f.{ext}"), base, ours, theirs);
            assert_eq!(r.outcome, MergeOutcome::Clean(want.to_owned()), "{ext}");
            assert_eq!(r.strategy, MergeStrategy::Entity, "{ext}");
            assert_eq!(r.import_sets, 1, "{ext}");
        }
    }

    /// The import-set merge runs inside the entity merge, so main's guards
    /// still apply to the whole file: a delete-vs-change or a both-edited
    /// definition elsewhere keeps the merge a conflict, even though the
    /// import block alone merges cleanly as a set.
    #[rustfmt::skip]
    #[test]
    fn import_sets_still_pass_the_merge_guards() {
        let imports = (
            "import os\n",
            "import os\nimport json\n",
            "import os\nimport re\n",
        );
        // (case, base code, ours code, theirs code)
        let cases = [
            ("delete vs change",
             "\n\ndef f():\n    return 1\n\n\ndef g():\n    return 2\n",
             "\n\ndef f():\n    return 1\n",
             "\n\ndef f():\n    return 1\n\n\ndef g():\n    return 3\n"),
            ("both edit one definition",
             "\n\ndef f():\n    return 1\n",
             "\n\ndef f():\n    return 2\n",
             "\n\ndef f():\n    return 3\n"),
        ];
        for (name, bc, oc, tc) in cases {
            let r = merge(
                "a.py",
                &format!("{}{bc}", imports.0),
                &format!("{}{oc}", imports.1),
                &format!("{}{tc}", imports.2),
            );
            assert!(r.outcome.conflicts() > 0, "{name}: {:?}", r.outcome);
        }
        // An import edited differently on both sides, next to clean code
        // changes: a conflict, never a clean merge.
        let r = merge(
            "a.py",
            "from typing import Any\n\n\ndef f():\n    return 1\n",
            "from typing import Any as A\n\n\ndef f():\n    return 2\n",
            "from typing import Any as B\n\n\ndef f():\n    return 1\n\n\ndef g():\n    return 3\n",
        );
        assert!(r.outcome.conflicts() > 0, "{:?}", r.outcome);
        assert_eq!(r.import_sets, 0);
    }

    /// One side removed an import whose name the other side still uses in
    /// code it added (nest 5d1b19bca65c, `server-redis.spec.ts`): the
    /// import-set merge must not drop it. The whole-file merge conflicts,
    /// the block alone (no added code) still merges as a set.
    #[test]
    fn removed_binding_still_used_conflicts() {
        macro_rules! fixture {
            ($dir:literal, $ext:literal) => {
                (
                    $ext,
                    include_str!(concat!("../../../tests/fixtures/", $dir, "/base.", $ext)),
                    include_str!(concat!("../../../tests/fixtures/", $dir, "/ours.", $ext)),
                    include_str!(concat!("../../../tests/fixtures/", $dir, "/theirs.", $ext)),
                )
            };
        }
        let cases = [
            fixture!("imports_removed_binding_still_used", "ts"),
            fixture!("imports_removed_binding_still_used_py", "py"),
            fixture!("imports_removed_binding_still_used_go", "go"),
        ];
        for (ext, base, ours, theirs) in cases {
            let lang = Language::from_path(Path::new(&format!("f.{ext}"))).unwrap();
            let r = merge(&format!("f.{ext}"), base, ours, theirs);
            assert!(r.outcome.conflicts() > 0, "{ext}: {:?}", r.outcome);
            assert_eq!(r.import_sets, 0, "{ext}");
            // The import block alone: everything up to the first blank line
            // after the imports (the package clause too, in Go).
            let block = |s: &'static str| {
                let end = s.find(if ext == "go" { ")\n" } else { "\n\n" }).unwrap();
                &s[..end + 2]
            };
            let (b, o, t) = (block(base), block(ours), block(theirs));
            assert!(merge_imports(lang, b, o, t, [b, o, t]).is_some(), "{ext}");
            assert_eq!(
                merge_imports(lang, b, o, t, [base, ours, theirs]),
                None,
                "{ext}"
            );
        }
    }

    /// A removed import whose uses went with it, next to the other side's
    /// unrelated addition, still merges as a set.
    #[test]
    fn removed_binding_unused_still_merges() {
        let base = "import { expect } from 'chai';\nimport * as sinon from 'sinon';\n\nexport function f() {\n  return sinon.spy();\n}\n";
        let ours =
            "import { expect } from 'chai';\n\nexport function f() {\n  return vi.fn();\n}\n";
        let theirs = "import { expect } from 'chai';\nimport * as sinon from 'sinon';\nimport { x } from './x';\n\nexport function f() {\n  return sinon.spy();\n}\n\nexport function g() {\n  return x;\n}\n";
        let r = merge("f.ts", base, ours, theirs);
        assert_eq!(
            r.outcome,
            MergeOutcome::Clean(
                "import { expect } from 'chai';\nimport { x } from './x';\n\nexport function f() {\n  return vi.fn();\n}\n\nexport function g() {\n  return x;\n}\n".to_owned()
            )
        );
        assert_eq!(r.import_sets, 1);
    }

    #[test]
    fn uses_matches_whole_identifiers() {
        let s = Syntax::Ecma;
        assert!(uses(s, "  const spy = sinon.spy();", "sinon"));
        assert!(!uses(s, "  this.sinon = 1;", "sinon"));
        assert!(uses(s, "  return [...sinon];", "sinon"));
        assert!(!uses(s, "  const sinonx = $sinon;", "sinon"));
        assert!(uses(Syntax::Python, "    q = queue.Queue()", "queue"));
        assert!(!uses(Syntax::Python, "    q = myqueue.Queue()", "queue"));
    }

    mod prop {
        use super::*;
        use proptest::prelude::*;

        const NAMES: [&str; 4] = ["alpha", "beta", "gamma", "delta"];

        fn imports(names: &[&str]) -> String {
            names
                .iter()
                .map(|n| format!("import {{ {n} }} from './{n}';\n"))
                .collect()
        }

        fn body(fname: &str, names: &[&str]) -> String {
            let calls: Vec<String> = names.iter().map(|n| format!("{n}()")).collect();
            format!(
                "\nexport function {fname}() {{\n  return [{}];\n}}\n",
                calls.join(", ")
            )
        }

        /// The names of `mask`'s bits.
        fn names(mask: u8) -> Vec<&'static str> {
            (0..4)
                .filter(|i| mask & (1 << i) != 0)
                .map(|i| NAMES[i])
                .collect()
        }

        /// A base import mask with at least two names, and a proper,
        /// non-empty part of it that ours removes. Generated directly, so
        /// no case is rejected at any `PROPTEST_CASES`.
        fn removal() -> impl Strategy<Value = (u8, u8)> {
            proptest::sample::select(
                (3u8..16)
                    .filter(|m| m.count_ones() >= 2)
                    .collect::<Vec<_>>(),
            )
            .prop_flat_map(|b| {
                let parts: Vec<u8> = (1..b).filter(|r| r & !b == 0).collect();
                (Just(b), proptest::sample::select(parts))
            })
        }

        proptest! {
            #![proptest_config(ProptestConfig::with_cases(256))]

            /// Base imports some names and uses them in `f`, and has a `g`
            /// that calls nothing; ours removes some imports and their uses;
            /// theirs may add an import `eps` anywhere in the block, and adds
            /// calls to any of the names, in a new function `h` or in `g`.
            /// Any clean merge binds every name its code calls, including
            /// where git's own line merge is clean and drops an import (bead
            /// yonk-o35y), and a merge whose new calls need no removed name
            /// stays clean.
            #[test]
            fn merged_code_never_loses_an_import(
                (b_mask, removed) in removal(),
                called in proptest::collection::vec(any::<bool>(), 5),
                eps_at in proptest::option::of(0usize..5),
                in_g in any::<bool>(),
            ) {
                let b = names(b_mask);
                let o = names(b_mask & !removed);
                let mut t = b.clone();
                if let Some(at) = eps_at {
                    t.insert(at.min(t.len()), "eps");
                }
                let h: Vec<&str> = NAMES.iter().copied().chain(["eps"])
                    .enumerate()
                    .filter(|&(i, n)| called[i] && t.contains(&n))
                    .map(|(_, n)| n)
                    .collect();
                let g = |calls: &[&str]| body("g", calls);
                let base = format!("{}{}{}", imports(&b), body("f", &b), g(&[]));
                let ours = format!("{}{}{}", imports(&o), body("f", &o), g(&[]));
                let theirs = if in_g {
                    format!("{}{}{}", imports(&t), body("f", &b), g(&h))
                } else {
                    format!("{}{}{}{}", imports(&t), body("f", &b), g(&[]), body("h", &h))
                };
                let r = merge("f.ts", &base, &ours, &theirs);
                match &r.outcome {
                    MergeOutcome::Clean(text) => {
                        for n in NAMES.iter().chain(["eps"].iter()) {
                            let bound = text.contains(&format!("import {{ {n} }}"));
                            let called = text.contains(&format!("{n}()"));
                            prop_assert!(bound || !called, "{n} called but not imported:\n{text}");
                        }
                    }
                    MergeOutcome::Conflict { .. } => {
                        let lost = h.iter().any(|n| !o.contains(n) && *n != "eps");
                        prop_assert!(lost, "needless conflict: {:?}", r.outcome);
                    }
                }
            }
        }
    }

    fn mode(
        lang: Language,
        base: &str,
        ours: &str,
        theirs: &str,
    ) -> Option<fn(&str, &str) -> Ordering> {
        let syn = Syntax::of(lang).unwrap();
        let b = Block::split(syn, base).unwrap();
        let o = Block::split(syn, ours).unwrap();
        let t = Block::split(syn, theirs).unwrap();
        sorted_mode(syn, &b, &o, &t)
    }

    #[test]
    fn sorted_mode_requires_strict_order_in_every_version() {
        let ts = Language::TypeScript;
        let one = "import a from './a';\n";
        assert!(mode(ts, one, one, one).is_none(), "one base statement");

        let equal = "import a from './a';\nimport type B from './a';\nimport c from './c';\n";
        assert!(mode(ts, equal, equal, equal).is_none(), "equal module keys");

        let base = "import a from './a';\nimport c from './c';\n";
        let ours = "import a from './a';\nimport b from './b';\nimport c from './c';\n";
        let unsorted = "import a from './a';\nimport d from './d';\nimport c from './c';\n";
        assert!(mode(ts, base, ours, unsorted).is_none(), "unsorted theirs");

        let side = "import './setup';\nimport a from './a';\nimport c from './c';\n";
        assert!(mode(ts, side, side, side).is_none(), "side-effect import");

        let future = "from __future__ import annotations\nimport a\nimport c\n";
        assert!(mode(Language::Python, future, future, future).is_none());
    }

    #[test]
    fn sorted_mode_accepts_ascii_case_insensitive_order() {
        let base = "import b from './b';\nimport c from './C';\n";
        let ours = "import a from './a';\nimport b from './b';\nimport c from './C';\n";
        let theirs = "import b from './b';\nimport c from './C';\nimport d from './d';\n";
        let cmp =
            mode(Language::TypeScript, base, ours, theirs).expect("case-insensitive sorted mode");
        assert_eq!(cmp("b", "C"), Ordering::Less);
    }

    #[test]
    fn sorted_placement_is_stable_and_preserves_ours_order() {
        let ts = Language::TypeScript;
        let base = "import a from './a';\nimport d from './d';\n";
        // The type and value imports have equal sort keys. Ours' type import
        // is emitted first, and the stable sort must not swap them.
        let ours = "import a from './a';\nimport type Ours from './b';\nimport d from './d';\n";
        let theirs = "import a from './a';\nimport { theirs } from './b';\nimport d from './d';\n";
        assert_eq!(
            merge_imports(ts, base, ours, theirs, [base, ours, theirs]).as_deref(),
            Some(
                ours.replace("import d", "import { theirs } from './b';\nimport d")
                    .as_str()
            )
        );

        let ours = "import a from './a';\nimport b from './b';\nimport c from './c';\nimport d from './d';\n";
        let theirs = "import a from './a';\nimport bb from './bb';\nimport d from './d';\n";
        let want = "import a from './a';\nimport b from './b';\nimport bb from './bb';\nimport c from './c';\nimport d from './d';\n";
        assert_eq!(
            merge_imports(ts, base, ours, theirs, [base, ours, theirs]).as_deref(),
            Some(want)
        );
    }

    #[test]
    fn sorted_multiline_statements_stay_whole() {
        let ts = Language::TypeScript;
        let base = "import {\n  a,\n} from './a';\nimport z from './z';\n";
        let ours = "import {\n  a,\n} from './a';\nimport m from './m';\nimport z from './z';\n";
        let theirs = "import {\n  a,\n} from './a';\nimport n from './n';\nimport z from './z';\n";
        let want = "import {\n  a,\n} from './a';\nimport m from './m';\nimport n from './n';\nimport z from './z';\n";
        assert_eq!(
            merge_imports(ts, base, ours, theirs, [base, ours, theirs]).as_deref(),
            Some(want)
        );
    }

    /// Direct calls: (case, lang, base, ours, theirs, expected).
    #[rustfmt::skip]
    #[test]
    fn merge_imports_direct() {
        let py = Language::Python;
        let ts = Language::TypeScript;
        let go = Language::Go;
        type Case<'a> = (&'a str, Language, &'a str, &'a str, &'a str, Option<&'a str>);
        let cases: &[Case] = &[
            ("theirs addition follows its anchor", py,
             "import a\nimport b\n", "import a\nimport x\nimport b\n", "import a\nimport y\nimport b\n",
             Some("import a\nimport x\nimport y\nimport b\n")),
            ("addition at the top", py,
             "import b\n", "import b\nimport x\n", "import a\nimport b\n",
             Some("import a\nimport b\nimport x\n")),
            ("one side edits, other appends", py,
             "from a import x\nimport b\n", "from a import x, y\nimport b\n", "from a import x\nimport b\nimport c\n",
             Some("from a import x, y\nimport b\nimport c\n")),
            ("dotted python imports share a package", py,
             "import os\n", "import os\nimport a.b\n", "import os\nimport a.c\n",
             Some("import os\nimport a.b\nimport a.c\n")),
            ("python name bound twice", py,
             "import os\n", "import os\nfrom x import f\n", "import os\nfrom y import f\n", None),
            ("python dotted import binds its package", py,
             "import re\n", "import re\nimport os.path\n", "import re\nfrom x import os\n", None),
            ("python alias over a dotted import's package", py,
             "import re\n", "import re\nimport x as os\n", "import re\nimport os.path\n", None),
            ("python dotted and plain import of one package", py,
             "import re\n", "import re\nimport a.b\n", "import re\nimport a\n",
             Some("import re\nimport a.b\nimport a\n")),
            ("go gopkg.in version suffix", go,
             "import (\n\t\"fmt\"\n)\n", "import (\n\t\"fmt\"\n\t\"gopkg.in/yaml.v3\"\n)\n",
             "import (\n\t\"fmt\"\n\t\"sigs.k8s.io/yaml\"\n)\n", None),
            ("go major version element", go,
             "import (\n\t\"fmt\"\n)\n", "import (\n\t\"fmt\"\n\t\"math/rand\"\n)\n",
             "import (\n\t\"fmt\"\n\t\"math/rand/v2\"\n)\n", None),
            ("go two packages at v2", go,
             "import (\n\t\"fmt\"\n)\n", "import (\n\t\"fmt\"\n\t\"x.io/a/v2\"\n)\n",
             "import (\n\t\"fmt\"\n\t\"x.io/b/v2\"\n)\n",
             None),
            ("go two packages named v1", go,
             "import (\n\t\"fmt\"\n)\n", "import (\n\t\"fmt\"\n\t\"k8s.io/api/apps/v1\"\n)\n",
             "import (\n\t\"fmt\"\n\t\"k8s.io/api/core/v1\"\n)\n", None),
            ("go each side swaps one v2 path", go,
             "import (\n\t\"x.io/a/v2\"\n\t\"x.io/b/v2\"\n)\n",
             "import (\n\t\"k8s.io/api/c/v2\"\n\t\"x.io/b/v2\"\n)\n",
             "import (\n\t\"x.io/a/v2\"\n\t\"k8s.io/api/d/v2\"\n)\n", None),
            ("go aliased and unaliased v1 packages", go,
             "import (\n\t\"fmt\"\n)\n", "import (\n\t\"fmt\"\n\tappsv1 \"k8s.io/api/apps/v1\"\n)\n",
             "import (\n\t\"fmt\"\n\t\"k8s.io/api/core/v1\"\n)\n",
             Some("import (\n\t\"fmt\"\n\tappsv1 \"k8s.io/api/apps/v1\"\n\t\"k8s.io/api/core/v1\"\n)\n")),
            ("go removed on both sides while adding", go,
             "import (\n\t\"a\"\n\t\"b\"\n)\n", "import (\n\t\"b\"\n\t\"x\"\n)\n", "import (\n\t\"b\"\n\t\"y\"\n)\n", None),
            ("multi-line python statement", py,
             "from a import (\n    x,\n)\n",
             "from a import (\n    x,\n)\nimport b\n",
             "from a import (\n    x,\n)\nimport c\n",
             Some("from a import (\n    x,\n)\nimport b\nimport c\n")),
            ("multi-line ts statement", ts,
             "import {\n  a,\n} from \"./a\";\n",
             "import {\n  a,\n} from \"./a\";\nimport b from \"./b\";\n",
             "import {\n  a,\n} from \"./a\";\nimport c from \"./c\";\n",
             Some("import {\n  a,\n} from \"./a\";\nimport b from \"./b\";\nimport c from \"./c\";\n")),
            ("docstring prefix", py,
             "\"\"\"Doc.\nimport fake\n\"\"\"\nimport a\n",
             "\"\"\"Doc.\nimport fake\n\"\"\"\nimport a\nimport b\n",
             "\"\"\"Doc.\nimport fake\n\"\"\"\nimport a\nimport c\n",
             Some("\"\"\"Doc.\nimport fake\n\"\"\"\nimport a\nimport b\nimport c\n")),
            ("prefix changed on both sides", py,
             "# h\nimport a\n", "# o\nimport a\nimport b\n", "# t\nimport a\nimport c\n", None),
            ("interior blank lines differ", py,
             "import a\n\nimport b\n", "import a\nimport b\nimport x\n", "import a\n\nimport b\nimport y\n", None),
            ("code between statements", py,
             "import a\nsys.path.insert(0, 'x')\nimport b\n",
             "import a\nsys.path.insert(0, 'x')\nimport b\nimport x\n",
             "import a\nsys.path.insert(0, 'x')\nimport b\nimport y\n", None),
            ("repeated from key, different items", py,
             "import a\n", "import a\nfrom b import x\nfrom b import y\n", "import a\nimport c\n",
             Some("import a\nfrom b import x\nfrom b import y\nimport c\n")),
            ("duplicate statement", py,
             "import a\n", "import a\nfrom b import x\nfrom b import x\n", "import a\nimport c\n", None),
            ("duplicate import key", py,
             "import a\n", "import a\nimport b\nimport b\n", "import a\nimport c\n", None),
            ("future import changed", py,
             "import a\n", "from __future__ import annotations\nimport a\n", "import a\nimport c\n", None),
            ("go group opened on one side", go,
             "import \"fmt\"\n", "import (\n\t\"fmt\"\n\t\"os\"\n)\n", "import \"fmt\"\nimport \"io\"\n", None),
            ("go one-line group", go,
             "import ( \"fmt\" )\n", "import ( \"fmt\"; \"os\" )\n", "import ( \"fmt\"; \"io\" )\n", None),
            ("ts dynamic import is code", ts,
             "import a from \"./a\";\nimport(\"./x\");\nimport b from \"./b\";\n",
             "import a from \"./a\";\nimport(\"./x\");\nimport b from \"./b\";\nimport c from \"./c\";\n",
             "import a from \"./a\";\nimport(\"./x\");\nimport b from \"./b\";\nimport d from \"./d\";\n", None),
            ("ts import attributes", ts,
             "import a from \"./a\";\n",
             "import a from \"./a\";\nimport j from \"./j.json\" with { type: \"json\" };\n",
             "import a from \"./a\";\nimport c from \"./c\";\n", None),
            ("missing final newline", py,
             "import a\n", "import a\nimport b", "import a\nimport c\n", None),
            ("block comment", ts,
             "import a from \"./a\";\n", "import a from \"./a\"; /* x */\nimport b from \"./b\";\n",
             "import a from \"./a\";\nimport c from \"./c\";\n", None),
            ("javascript without semicolons", Language::JavaScript,
             "import a from './a'\n", "import a from './a'\nimport b from './b'\n", "import a from './a'\nimport c from './c'\n",
             Some("import a from './a'\nimport b from './b'\nimport c from './c'\n")),
        ];
        for (name, lang, b, o, t, want) in cases {
            assert_eq!(merge_imports(*lang, b, o, t, [b, o, t]).as_deref(), *want, "{name}");
        }
    }

    /// One side drops the import that binds a name, the other adds code
    /// using it, where the bound name is not the last path segment.
    #[test]
    fn dropped_package_still_used() {
        let cases = [
            (
                Language::Python,
                "import re\nimport os.path\n",
                "import re\n",
                "def f():\n    return os.path.sep\n",
            ),
            (
                Language::Go,
                "import (\n\t\"fmt\"\n\t\"gopkg.in/yaml.v3\"\n)\n",
                "import (\n\t\"fmt\"\n)\n",
                "func f() { yaml.Marshal(1) }\n",
            ),
            (
                Language::Go,
                "import (\n\t\"fmt\"\n\t\"k8s.io/api/core/v1\"\n)\n",
                "import (\n\t\"fmt\"\n)\n",
                "func h() v1.Pod { return v1.Pod{} }\n",
            ),
            (
                Language::Go,
                "import (\n\t\"fmt\"\n\t\"math/rand/v2\"\n)\n",
                "import (\n\t\"fmt\"\n)\n",
                "func h() int { return rand.Int() }\n",
            ),
            // The `/v1` import that stays may be package `x`, not `v1`.
            (
                Language::Go,
                "import (\n\t\"k8s.io/api/core/v1\"\n\t\"x.io/x/v1\"\n)\n",
                "import (\n\t\"x.io/x/v1\"\n)\n",
                "func h() v1.Pod { return v1.Pod{} }\n",
            ),
        ];
        for (lang, base, ours, code) in cases {
            let theirs = format!("{base}{code}");
            assert_eq!(
                merge_imports(lang, base, ours, base, [base, ours, &theirs]),
                None
            );
            assert_eq!(
                merge_imports(lang, base, base, ours, [base, &theirs, ours]),
                None
            );
            let files = [base, ours, base];
            assert_eq!(
                merge_imports(lang, base, ours, base, files).as_deref(),
                Some(ours)
            );
        }
    }

    /// A `from X import` key that repeats (Python allows it): merged as a
    /// set when every statement is told apart by its items, a conflict
    /// whenever a statement could be dropped or duplicated.
    #[rustfmt::skip]
    #[test]
    fn repeated_python_from_keys() {
        let py = Language::Python;
        type Case<'a> = (&'a str, &'a str, &'a str, &'a str, Option<&'a str>);
        let two = "from a import x\nfrom a import y\n";
        let cases: &[Case] = &[
            ("repeated in base, both sides append",
             two, "from a import x\nfrom a import y\nimport b\n", "from a import x\nfrom a import y\nimport c\n",
             Some("from a import x\nfrom a import y\nimport b\nimport c\n")),
            ("each side adds its own repeat",
             "from a import x\n", "from a import x\nfrom a import y\n", "from a import x\nfrom a import z\n",
             Some("from a import x\nfrom a import y\nfrom a import z\n")),
            ("both sides add the same repeat",
             "from a import x\n", "from a import x\nfrom a import y\nimport b\n", "from a import x\nfrom a import y\nimport c\n",
             Some("from a import x\nfrom a import y\nimport b\nimport c\n")),
            ("item order does not matter for the key",
             "from a import x, w\nfrom a import y\n", "from a import x, w\nfrom a import y\nimport b\n",
             "from a import x, w\nfrom a import y\nimport c\n",
             Some("from a import x, w\nfrom a import y\nimport b\nimport c\n")),
            ("one repeat edited, other side appends",
             two, "from a import x, w\nfrom a import y\n", "from a import x\nfrom a import y\nimport c\n",
             Some("from a import x, w\nfrom a import y\nimport c\n")),
            ("one repeat removed, other side appends",
             two, "from a import x\n", "from a import x\nfrom a import y\nimport c\n",
             Some("from a import x\nimport c\n")),
            ("repeats joined on one side, other side appends",
             two, "from a import x, y\n", "from a import x\nfrom a import y\nimport c\n",
             Some("from a import x, y\nimport c\n")),
            ("same repeat edited on both sides",
             two, "from a import x, v\nfrom a import y\n", "from a import x, w\nfrom a import y\n", None),
            ("same repeat edited and removed",
             two, "from a import x, v\nfrom a import y\n", "from a import y\n", None),
            ("repeats joined on one side, one edited on the other",
             two, "from a import x, y\n", "from a import x, w\nfrom a import y\n", Some("from a import x, y, w\n")),
            ("theirs joins at first ours statement",
             two, "import b\nfrom a import x, w\nimport c\nfrom a import y\n", "from a import x, y\n",
             Some("import b\nfrom a import x, y, w\nimport c\n")),
            ("join and removal", two, "from a import x, y\n", "from a import x\nimport c\n",
             Some("from a import x\nimport c\n")),
            ("join and rename", two, "from a import x, y\n", "from a import x\nfrom a import y2\n",
             Some("from a import x, y2\n")),
            ("alias and repeated occurrence", "from a import x, x as z\nfrom a import x\n",
             "from a import x, x as z, x\n", "from a import x as z\nfrom a import x\n",
             Some("from a import x, x as z\n")),
            ("split and addition", "from a import x, y\n", two, "from a import x, y, z\n",
             Some("from a import x\nfrom a import y\nfrom a import z\n")),
            ("split and removal", "from a import x, y\n", two, "from a import x\n",
             Some("from a import x\n")),
            ("addition after last repeat", two, "from a import y, x\n",
             "from a import x, w\nfrom a import y\nimport c\n", Some("from a import y, x, w\nimport c\n")),
            ("different joins", two, "from a import x, y\n", "from a import y, x\n", None),
            ("commented join", two, "from a import x, y # keep\n", "from a import x\n", None),
            ("comment on edit", two, "from a import x, y\n", "from a import x # keep\n", None),
            ("parenthesized join", two, "from a import (x, y)\n", "from a import x\n", None),
            ("partial split", "from a import x, y, z\n", "from a import x, y\nfrom a import z\n",
             "from a import x, y, z, w\n", None),
            ("separated split", "from a import x, y\n", "from a import x\nimport b\nfrom a import y\n",
             "from a import x, y, z\n", None),
            ("all removed", two, "from a import x, y\n", "import c\n", None),
            ("join creates duplicate binding", two, "from a import x, y\nimport w\n",
             "from a import x, w\nfrom a import y\n", None),
            ("star on edited side", two, "from a import x, y\n", "from a import *\n", None),
            ("edit and separate repeat bind one name twice",
             "from a import x\n", "from a import x, y\n", "from a import x\nfrom a import y\n", None),
            ("both sides add a repeat binding the same name",
             "from a import x\n", "from a import x\nfrom a import y\n", "from a import x\nfrom a import y as z\nfrom b import y\n", None),
            ("identical repeats",
             two, "from a import x\nfrom a import x\nfrom a import y\n", "from a import x\nfrom a import y\nimport c\n", None),
            ("repeated future imports",
             "from __future__ import annotations\nfrom __future__ import division\nimport a\n",
             "from __future__ import annotations\nfrom __future__ import division\nimport a\nimport b\n",
             "from __future__ import annotations\nfrom __future__ import division\nimport a\nimport c\n",
             Some("from __future__ import annotations\nfrom __future__ import division\nimport a\nimport b\nimport c\n")),
            ("repeated future import added",
             "from __future__ import annotations\nimport a\n",
             "from __future__ import annotations\nfrom __future__ import division\nimport a\n",
             "from __future__ import annotations\nimport a\nimport c\n", None),
        ];
        for (name, b, o, t, want) in cases {
            assert_eq!(merge_imports(py, b, o, t, [b, o, t]).as_deref(), *want, "{name}");
        }
    }

    #[test]
    fn joined_import_still_used_conflicts() {
        let base = "from a import x\nfrom a import y\n\ndef f():\n    return x()\n";
        let ours = "from a import x, y\n\ndef f():\n    return y()\n";
        let theirs = "from a import x, w\n\ndef f():\n    return x()\n";
        assert!(merge_imports(
            Language::Python,
            "from a import x\nfrom a import y\n",
            "from a import x, y\n",
            "from a import x\n",
            [base, ours, "from a import x\n"],
        )
        .is_none());
        assert!(!merge_lines(base, ours, theirs, &Labels::default()).is_clean());
        let r = merge("f.py", base, ours, theirs);
        assert!(r.outcome.conflicts() > 0, "{:?}", r.outcome);
        assert_eq!(r.import_sets, 0);
    }

    #[test]
    fn ipython_join_edit_fixture() {
        let base = include_str!("../../../tests/fixtures/py_imports_join_edit/base.py");
        let ours = include_str!("../../../tests/fixtures/py_imports_join_edit/ours.py");
        let theirs = include_str!("../../../tests/fixtures/py_imports_join_edit/theirs.py");
        let want = include_str!("../../../tests/fixtures/py_imports_join_edit/expected.py");
        assert!(!merge_lines(base, ours, theirs, &Labels::default()).is_clean());
        let r = merge("IPython/core/tests/test_magic.py", base, ours, theirs);
        assert_eq!(r.outcome, MergeOutcome::Clean(want.to_owned()));
        assert_eq!(r.strategy, MergeStrategy::Entity);
        assert_eq!(r.import_sets, 1);
    }

    /// ipython 79c9bc8 `IPython/core/tests/test_magic.py` (trimmed): base
    /// has two `from IPython.testing import` lines, ours adds `time` and
    /// `threading` imports, theirs adds those too (at another spot) plus
    /// `signal` and `subprocess`. Git conflicts; the merge keeps each
    /// import once.
    #[test]
    fn ipython_repeated_from_key_fixture() {
        let base = include_str!("../../../tests/fixtures/py_imports_repeated_from_key/base.py");
        let ours = include_str!("../../../tests/fixtures/py_imports_repeated_from_key/ours.py");
        let theirs = include_str!("../../../tests/fixtures/py_imports_repeated_from_key/theirs.py");
        let want = include_str!("../../../tests/fixtures/py_imports_repeated_from_key/expected.py");
        assert!(!merge_lines(base, ours, theirs, &Labels::default()).is_clean());
        let r = merge("IPython/core/tests/test_magic.py", base, ours, theirs);
        assert_eq!(r.outcome, MergeOutcome::Clean(want.to_owned()));
        assert_eq!(r.strategy, MergeStrategy::Entity);
        assert_eq!(r.import_sets, 1);
        for line in ["from time import sleep\n", "from threading import Thread\n"] {
            assert_eq!(want.matches(line).count(), 1, "{line:?} kept once");
        }
    }
}
