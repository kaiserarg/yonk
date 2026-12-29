//! 3-way merge of `go.mod`.
//!
//! The file is parsed into its directives (`module`, `go`, `toolchain`,
//! `godebug`, `require`, `tool`, `replace`, `exclude`, `retract`), single-line
//! or in blocks.
//! Comment lines directly above a directive or block entry belong to it; a
//! trailing `// ...` (such as `// indirect`) is part of its line. Each entry
//! has a key:
//!
//! - `module`, `go`, `toolchain`: the directive itself (one of each);
//! - `godebug`: the setting name (the part before `=` in `key=value`);
//! - `require`: the module path;
//! - `tool`: the package path;
//! - `replace`: the left side (`path` or `path version`);
//! - `exclude`: `path version`;
//! - `retract`: the version or `[low, high]` interval.
//!
//! Entries are merged as a keyed set, like `go.sum`: added on one side, kept;
//! changed on one side, the change is taken; removed on one side and
//! unchanged on the other, removed. When both sides change the same entry,
//! its parts (leading comments, arguments, trailing comment) merge
//! separately, so a version bump on one side and a new `// indirect` on the
//! other combine; the same part changed differently on both sides (two
//! different versions of one module, two different `go` versions) or a
//! change against a removal is a [`Structured::Conflict`].
//!
//! The result keeps our layout and inserts new entries where `go mod tidy`
//! puts them: in the block of the same directive (for `require`, the direct
//! or the `// indirect` block that matches), in sorted order (module path,
//! then semantic version); a directive missing from our file gets a new
//! section at its canonical place (`module`, `go`, `toolchain`, `godebug`,
//! `require`, `tool`, `replace`, `exclude`, `retract`). A `require` whose `// indirect` status
//! changed moves between the direct and indirect blocks when the file has
//! both. Layout-only edits on their side (reordering, blank lines) are not
//! carried over; their semantic edits are.
//!
//! Anything unexpected is [`Structured::Unsupported`], so the line merge runs
//! instead: an unknown directive (`ignore`, ...), a quoted token, a
//! `godebug` setting that is not a plain `key=value` (letters, digits, `_`,
//! `.`, `-`),
//! an invalid version, a key listed twice, a missing `module`, an unclosed
//! block, CRLF line endings, trailing whitespace, a missing final newline, a
//! stand-alone comment (one not attached to an entry) added on their side,
//! or a result that does not parse back to exactly the merged entries.

use super::go_sum::{compare_semver, valid_version};
use super::Structured;
use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

/// A `go.mod` directive, in canonical file order.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum Verb {
    Module,
    Go,
    Toolchain,
    Godebug,
    Require,
    Tool,
    Replace,
    Exclude,
    Retract,
}

impl Verb {
    fn parse(s: &str) -> Option<Verb> {
        Some(match s {
            "module" => Verb::Module,
            "go" => Verb::Go,
            "toolchain" => Verb::Toolchain,
            "godebug" => Verb::Godebug,
            "require" => Verb::Require,
            "tool" => Verb::Tool,
            "replace" => Verb::Replace,
            "exclude" => Verb::Exclude,
            "retract" => Verb::Retract,
            _ => return None,
        })
    }

    fn name(self) -> &'static str {
        match self {
            Verb::Module => "module",
            Verb::Go => "go",
            Verb::Toolchain => "toolchain",
            Verb::Godebug => "godebug",
            Verb::Require => "require",
            Verb::Tool => "tool",
            Verb::Replace => "replace",
            Verb::Exclude => "exclude",
            Verb::Retract => "retract",
        }
    }

    /// Whether the directive may appear in `verb ( ... )` block form.
    fn blockable(self) -> bool {
        !matches!(self, Verb::Module | Verb::Go | Verb::Toolchain)
    }
}

/// One directive or block entry.
#[derive(Debug)]
struct Entry<'a> {
    verb: Verb,
    key: String,
    /// The comment lines directly above, trimmed.
    lead: Vec<&'a str>,
    /// The arguments, single-spaced.
    main: String,
    /// The trailing `// ...` comment, or `""`.
    comment: &'a str,
    indirect: bool,
    /// The raw lines: the leading comments, then the entry line.
    lines: Vec<&'a str>,
}

impl Entry<'_> {
    fn parts(&self) -> (&[&str], &str, &str) {
        (&self.lead, &self.main, self.comment)
    }

    fn indent(&self) -> &str {
        let line = self.lines.last().copied().unwrap_or("");
        &line[..line.len() - line.trim_start().len()]
    }
}

#[derive(Debug)]
enum BlockItem<'a> {
    Raw(&'a str),
    Entry(Entry<'a>),
}

#[derive(Debug)]
enum Item<'a> {
    /// A blank line or a comment that belongs to no entry.
    Raw(&'a str),
    Single(Entry<'a>),
    Block {
        verb: Verb,
        header: &'a str,
        items: Vec<BlockItem<'a>>,
        close: &'a str,
    },
}

type Key<'e> = (Verb, &'e str);

/// The merged entry: each part points at the entry it was taken from.
#[derive(Clone, Copy)]
struct Out<'e, 'a> {
    lead: &'e Entry<'a>,
    main: &'e Entry<'a>,
    comment: &'e Entry<'a>,
}

impl<'e, 'a> Out<'e, 'a> {
    fn whole(e: &'e Entry<'a>) -> Self {
        Out {
            lead: e,
            main: e,
            comment: e,
        }
    }

    fn is(&self, e: &Entry<'_>) -> bool {
        let e = e as *const Entry<'_> as *const ();
        let p = |x: &Entry<'_>| std::ptr::eq(x as *const Entry<'_> as *const (), e);
        p(self.lead) && p(self.main) && p(self.comment)
    }
}

/// Merge three versions of a `go.mod` file. See the module docs.
pub fn merge(base: &str, ours: &str, theirs: &str) -> Structured {
    let (Some(b), Some(o), Some(t)) = (parse(base), parse(ours), parse(theirs)) else {
        return Structured::Unsupported;
    };
    let (Some(bm), Some(om), Some(tm)) = (index(&b), index(&o), index(&t)) else {
        return Structured::Unsupported;
    };
    if ours == theirs || base == theirs {
        return Structured::Clean(ours.to_owned());
    }
    if base == ours {
        return Structured::Clean(theirs.to_owned());
    }
    // Stand-alone comments are not keyed: their side may only keep ours or base's.
    let (br, or, tr) = (raw_comments(&b), raw_comments(&o), raw_comments(&t));
    if tr != br && tr != or {
        return Structured::Unsupported;
    }

    let mut merged: HashMap<Key<'_>, Option<Out<'_, '_>>> =
        HashMap::with_capacity(om.len() + tm.len() / 8);
    // In file order (ours, then keys only theirs has), so a conflict names
    // the same entry every run.
    let keys = entries(&o)
        .chain(entries(&t).filter(|e| !om.contains_key(&(e.verb, e.key.as_str()))))
        .map(|e| (e.verb, e.key.as_str()));
    for k in keys {
        match merge_entry(
            bm.get(&k).copied(),
            om.get(&k).copied(),
            tm.get(&k).copied(),
        ) {
            Some(v) => {
                merged.insert(k, v);
            }
            None if k.1.is_empty() => return Structured::conflict_on(k.0.name()),
            None => return Structured::conflict_on(k.1),
        }
    }
    let Some(text) = render(&o, &merged, ours.len() + theirs.len() / 4) else {
        return Structured::Unsupported;
    };
    if !round_trips(&text, &merged) {
        return Structured::Unsupported;
    }
    Structured::Clean(text)
}

/// 3-way merge of one entry: `None` on a conflict, `Some(None)` if removed.
fn merge_entry<'e, 'a>(
    b: Option<&'e Entry<'a>>,
    o: Option<&'e Entry<'a>>,
    t: Option<&'e Entry<'a>>,
) -> Option<Option<Out<'e, 'a>>> {
    fn pick<T: PartialEq>(b: Option<T>, o: T, t: T) -> Option<bool> {
        let (o, t) = (Some(o), Some(t));
        if o == t || t == b {
            Some(true)
        } else if o == b {
            Some(false)
        } else {
            None
        }
    }
    match (o, t) {
        (Some(o), Some(t)) => {
            let side = |ours: bool| if ours { o } else { t };
            Some(Some(Out {
                lead: side(pick(
                    b.map(|e| e.lead.as_slice()),
                    &o.lead[..],
                    &t.lead[..],
                )?),
                main: side(pick(b.map(|e| e.main.as_str()), &o.main, &t.main)?),
                comment: side(pick(b.map(|e| e.comment), o.comment, t.comment)?),
            }))
        }
        _ => {
            let (bp, op, tp) = (
                b.map(Entry::parts),
                o.map(Entry::parts),
                t.map(Entry::parts),
            );
            if op == tp || tp == bp {
                Some(o.map(Out::whole))
            } else if op == bp {
                Some(t.map(Out::whole))
            } else {
                None
            }
        }
    }
}

/// Split a `go.mod` into items; `None` unless every line is understood.
fn parse(text: &str) -> Option<Vec<Item<'_>>> {
    if text.contains(['\r', '"', '`']) {
        return None;
    }
    let body = text.strip_suffix('\n')?;
    let mut items = Vec::with_capacity(body.len() / 40 + 1);
    let mut pending: Vec<&str> = Vec::new();
    let mut lines = body.split('\n');
    while let Some(raw) = lines.next() {
        let t = raw.trim();
        if t.len() != raw.trim_end().len() {
            return None; // indented top-level line
        }
        if !plain(raw) {
            return None;
        }
        if t.is_empty() {
            items.extend(pending.drain(..).map(Item::Raw));
            items.push(Item::Raw(raw));
            continue;
        }
        if t.starts_with("//") {
            pending.push(raw);
            continue;
        }
        let (code, comment) = split_comment(t);
        let mut toks = code.split_whitespace();
        let verb = Verb::parse(toks.next()?)?;
        let args: Vec<&str> = toks.collect();
        if args == ["("] {
            if !comment.is_empty() || !verb.blockable() {
                return None;
            }
            items.extend(pending.drain(..).map(Item::Raw));
            let mut block = Vec::new();
            let close = loop {
                let raw = lines.next()?;
                let t = raw.trim();
                if !plain(raw) {
                    return None;
                }
                if t == ")" {
                    block.extend(pending.drain(..).map(BlockItem::Raw));
                    break raw;
                }
                if t.is_empty() {
                    block.extend(pending.drain(..).map(BlockItem::Raw));
                    block.push(BlockItem::Raw(raw));
                } else if t.starts_with("//") {
                    pending.push(raw);
                } else {
                    let (code, comment) = split_comment(t);
                    let args: Vec<&str> = code.split_whitespace().collect();
                    let lead = std::mem::take(&mut pending);
                    block.push(BlockItem::Entry(entry(verb, &args, comment, lead, raw)?));
                }
            };
            items.push(Item::Block {
                verb,
                header: raw,
                items: block,
                close,
            });
        } else {
            let lead = std::mem::take(&mut pending);
            items.push(Item::Single(entry(verb, &args, comment, lead, raw)?));
        }
    }
    items.extend(pending.drain(..).map(Item::Raw));
    Some(items)
}

/// No trailing whitespace and no whitespace-only lines.
fn plain(raw: &str) -> bool {
    raw.trim_end().len() == raw.len()
}

/// `(code, "// comment")`, both trimmed.
fn split_comment(t: &str) -> (&str, &str) {
    match t.find("//") {
        Some(i) => (t[..i].trim_end(), t[i..].trim_end()),
        None => (t, ""),
    }
}

/// Validate one directive's arguments and build its entry.
fn entry<'a>(
    verb: Verb,
    args: &[&'a str],
    comment: &'a str,
    lead_raw: Vec<&'a str>,
    raw: &'a str,
) -> Option<Entry<'a>> {
    let key = match (verb, args) {
        (Verb::Module, [path]) if path_ok(path) => String::new(),
        (Verb::Go, [v]) if v.starts_with(|c: char| c.is_ascii_digit()) && token_ok(v) => {
            String::new()
        }
        (Verb::Toolchain, [v]) if (v.starts_with("go") || *v == "default") && token_ok(v) => {
            String::new()
        }
        (Verb::Godebug, [kv]) => {
            let (k, v) = kv.split_once('=')?;
            if !(godebug_token(k) && godebug_token(v)) {
                return None;
            }
            k.to_owned()
        }
        (Verb::Require, [path, v]) if path_ok(path) && valid_version(v) => (*path).to_owned(),
        (Verb::Tool, [path]) if path_ok(path) => (*path).to_owned(),
        (Verb::Exclude, [path, v]) if path_ok(path) && valid_version(v) => format!("{path} {v}"),
        (Verb::Replace, _) => {
            let arrow = args.iter().position(|a| *a == "=>")?;
            let (left, right) = (&args[..arrow], &args[arrow + 1..]);
            let ok_left = match left {
                [p] => path_ok(p),
                [p, v] => path_ok(p) && valid_version(v),
                _ => false,
            };
            let ok_right = match right {
                [p] => path_ok(p),
                [p, v] => path_ok(p) && valid_version(v),
                _ => false,
            };
            if !(ok_left && ok_right) {
                return None;
            }
            left.join(" ")
        }
        (Verb::Retract, [v]) if valid_version(v) => (*v).to_owned(),
        (Verb::Retract, [lo, hi])
            if lo
                .strip_prefix('[')
                .is_some_and(|l| l.strip_suffix(',').is_some_and(valid_version))
                && hi.strip_suffix(']').is_some_and(valid_version) =>
        {
            args.join(" ")
        }
        _ => return None,
    };
    let note = comment.strip_prefix("//").unwrap_or("").trim();
    let mut lines = lead_raw.clone();
    lines.push(raw);
    Some(Entry {
        verb,
        key,
        lead: lead_raw.iter().map(|l| l.trim()).collect(),
        main: args.join(" "),
        comment,
        indirect: note == "indirect" || note.starts_with("indirect;"),
        lines,
    })
}

fn token_ok(s: &str) -> bool {
    !s.is_empty() && !s.contains(['(', ')', '[', ']', ',', '='])
}

/// A `godebug` key or value: letters, digits, `_`, `.` and `-` only.
fn godebug_token(s: &str) -> bool {
    !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

fn path_ok(s: &str) -> bool {
    token_ok(s) && !s.starts_with("//")
}

/// Every entry by key; `None` on a duplicate key or without a `module`.
fn index<'e, 'a>(items: &'e [Item<'a>]) -> Option<HashMap<Key<'e>, &'e Entry<'a>>> {
    let mut map = HashMap::with_capacity(items.len());
    for e in entries(items) {
        if map.insert((e.verb, e.key.as_str()), e).is_some() {
            return None;
        }
    }
    map.contains_key(&(Verb::Module, "")).then_some(map)
}

fn entries<'e, 'a>(items: &'e [Item<'a>]) -> impl Iterator<Item = &'e Entry<'a>> {
    items
        .iter()
        .flat_map(|it| -> Box<dyn Iterator<Item = &'e Entry<'a>> + 'e> {
            match it {
                Item::Raw(_) => Box::new(std::iter::empty()),
                Item::Single(e) => Box::new(std::iter::once(e)),
                Item::Block { items, .. } => Box::new(items.iter().filter_map(|b| match b {
                    BlockItem::Entry(e) => Some(e),
                    BlockItem::Raw(_) => None,
                })),
            }
        })
}

/// The comment lines that belong to no entry, in order.
fn raw_comments<'a>(items: &[Item<'a>]) -> Vec<&'a str> {
    let mut out = Vec::new();
    for it in items {
        match it {
            Item::Raw(l) if !l.is_empty() => out.push(l.trim()),
            Item::Block { items, .. } => out.extend(items.iter().filter_map(|b| match b {
                BlockItem::Raw(l) if !l.trim().is_empty() => Some(l.trim()),
                _ => None,
            })),
            _ => {}
        }
    }
    out
}

/// Go's order within a directive: path bytewise, then semantic version.
fn key_cmp(a: &str, b: &str) -> Ordering {
    let (mut x, mut y) = (a.split(' '), b.split(' '));
    let first = x.next().cmp(&y.next());
    if first != Ordering::Equal {
        return first;
    }
    loop {
        match (x.next(), y.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(u), Some(w)) => {
                let c = if valid_version(u) && valid_version(w) {
                    compare_semver(u, w).then_with(|| u.cmp(w))
                } else {
                    u.cmp(w)
                };
                if c != Ordering::Equal {
                    return c;
                }
            }
        }
    }
}

/// How a `require` block's entries are marked.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Direct,
    Indirect,
    Mixed,
}

/// Our file with the merged entries: ours in place, new ones inserted.
fn render<'e, 'a>(
    o: &'e [Item<'a>],
    merged: &HashMap<Key<'e>, Option<Out<'e, 'a>>>,
    cap: usize,
) -> Option<String> {
    // Classify our require blocks.
    let mut classes: HashMap<usize, Class> = HashMap::new();
    let mut home: HashMap<&str, Class> = HashMap::new();
    for (i, it) in o.iter().enumerate() {
        if let Item::Block {
            verb: Verb::Require,
            items,
            ..
        } = it
        {
            let es: Vec<&Entry<'_>> = items
                .iter()
                .filter_map(|b| match b {
                    BlockItem::Entry(e) => Some(e),
                    BlockItem::Raw(_) => None,
                })
                .collect();
            let class = if !es.is_empty() && es.iter().all(|e| e.indirect) {
                Class::Indirect
            } else if es.iter().all(|e| !e.indirect) {
                Class::Direct
            } else {
                Class::Mixed
            };
            classes.insert(i, class);
            for e in es {
                home.insert(e.key.as_str(), class);
            }
        }
    }
    let split = classes.values().any(|c| *c == Class::Direct)
        && classes.values().any(|c| *c == Class::Indirect);

    // Entries that are new, or move between direct and indirect blocks.
    let ours: HashSet<Key<'_>> = entries(o).map(|e| (e.verb, e.key.as_str())).collect();
    let mut moved: HashSet<Key<'_>> = HashSet::new();
    let mut pending: Vec<(Key<'e>, Out<'e, 'a>)> = Vec::new();
    for (k, v) in merged {
        let Some(m) = v else { continue };
        if ours.contains(k) {
            let moves = split
                && k.0 == Verb::Require
                && match home.get(k.1) {
                    Some(Class::Direct) => m.comment.indirect,
                    Some(Class::Indirect) => !m.comment.indirect,
                    _ => false,
                };
            if !moves {
                continue;
            }
            moved.insert(*k);
        }
        pending.push((*k, *m));
    }
    pending.sort_by(|a, b| a.0 .0.cmp(&b.0 .0).then_with(|| key_cmp(a.0 .1, b.0 .1)));

    // Where each goes: an item of ours, or a new section after an item.
    let mut targets: HashMap<usize, Vec<(Key<'e>, Out<'e, 'a>)>> = HashMap::new();
    let mut sections: HashMap<usize, Vec<(Verb, Vec<Out<'e, 'a>>)>> = HashMap::new();
    for (k, m) in pending {
        if let Some(i) = target(o, k.0, m.comment.indirect, &classes) {
            targets.entry(i).or_default().push((k, m));
            continue;
        }
        let at = o
            .iter()
            .enumerate()
            .filter(|(_, it)| item_verb(it).is_some_and(|v| v < k.0))
            .map(|(i, _)| i)
            .next_back()?;
        let list = sections.entry(at).or_default();
        match list.last_mut() {
            Some((v, outs)) if *v == k.0 => outs.push(m),
            _ => list.push((k.0, vec![m])),
        }
    }

    let live = |e: &Entry<'_>| -> Option<Out<'e, 'a>> {
        let k = (e.verb, e.key.as_str());
        if moved.contains(&k) {
            return None;
        }
        merged.get(&k).copied().flatten()
    };

    let mut out: Vec<Cow<'_, str>> = Vec::with_capacity(o.len() + 16);
    let mut skip_blank = false;
    for (i, it) in o.iter().enumerate() {
        let next_blank = !matches!(o.get(i + 1), Some(n) if !matches!(n, Item::Raw("")));
        let start = out.len();
        let mine = targets.remove(&i).unwrap_or_default();
        match it {
            Item::Raw(l) => {
                if !(skip_blank && l.is_empty()) {
                    out.push(Cow::Borrowed(l));
                }
                skip_blank = false;
            }
            Item::Single(e) => {
                skip_blank = false;
                if let Some(m) = live(e) {
                    emit(&mut out, &m, "", Some(e.verb), Some(e));
                }
                for (_, m) in &mine {
                    emit(&mut out, m, "", Some(e.verb), None);
                }
                if out.len() == start {
                    skip_blank = dropped(&mut out, next_blank);
                }
            }
            Item::Block {
                header,
                items,
                close,
                ..
            } => {
                skip_blank = false;
                out.push(Cow::Borrowed(header));
                let es = items.iter().filter_map(|b| match b {
                    BlockItem::Entry(e) => Some(e),
                    BlockItem::Raw(_) => None,
                });
                let indent = es.clone().next().map_or("\t", |e| e.indent());
                let sorted = es
                    .clone()
                    .zip(es.skip(1))
                    .all(|(a, b)| key_cmp(&a.key, &b.key) != Ordering::Greater);
                let mut extra = mine.iter().peekable();
                let mut n = 0usize;
                let mut comments = false;
                for b in items {
                    match b {
                        BlockItem::Raw(l) => {
                            comments |= !l.trim().is_empty();
                            out.push(Cow::Borrowed(l));
                        }
                        BlockItem::Entry(e) => {
                            while let Some((_, m)) = extra
                                .next_if(|(k, _)| sorted && key_cmp(k.1, &e.key) == Ordering::Less)
                            {
                                emit(&mut out, m, indent, None, None);
                                n += 1;
                            }
                            if let Some(m) = live(e) {
                                emit(&mut out, &m, indent, None, Some(e));
                                n += 1;
                            }
                        }
                    }
                }
                for (_, m) in extra {
                    emit(&mut out, m, indent, None, None);
                    n += 1;
                }
                if n == 0 && !comments {
                    out.truncate(start);
                    skip_blank = dropped(&mut out, next_blank);
                } else {
                    out.push(Cow::Borrowed(close));
                }
            }
        }
        for (verb, outs) in sections.remove(&i).unwrap_or_default() {
            out.push(Cow::Borrowed(""));
            if outs.len() == 1 || !verb.blockable() {
                for m in &outs {
                    emit(&mut out, m, "", Some(verb), None);
                }
            } else {
                out.push(Cow::Owned(format!("{} (", verb.name())));
                for m in &outs {
                    emit(&mut out, m, "\t", None, None);
                }
                out.push(Cow::Borrowed(")"));
            }
        }
    }
    if !targets.is_empty() {
        return None;
    }
    let mut text = String::with_capacity(cap);
    for l in &out {
        text.push_str(l);
        text.push('\n');
    }
    Some(text)
}

fn item_verb(it: &Item<'_>) -> Option<Verb> {
    match it {
        Item::Raw(_) => None,
        Item::Single(e) => Some(e.verb),
        Item::Block { verb, .. } => Some(*verb),
    }
}

/// The item of ours a new entry goes into: a block of its directive (for
/// `require`, preferably one whose direct/indirect marking matches), else
/// after a single-line directive of the same kind; `None` if there is none.
fn target(
    o: &[Item<'_>],
    verb: Verb,
    indirect: bool,
    classes: &HashMap<usize, Class>,
) -> Option<usize> {
    let mut best: Option<(u8, usize)> = None;
    for (i, it) in o.iter().enumerate() {
        let score = match it {
            Item::Block { verb: v, .. } if *v == verb => {
                if verb != Verb::Require {
                    4
                } else {
                    match (classes.get(&i), indirect) {
                        (Some(Class::Direct), false) | (Some(Class::Indirect), true) => 4,
                        (Some(Class::Mixed), _) => 2,
                        _ => 1,
                    }
                }
            }
            Item::Single(e) if e.verb == verb => {
                if verb != Verb::Require || e.indirect == indirect {
                    3
                } else {
                    0
                }
            }
            _ => continue,
        };
        if best.map_or(true, |(s, _)| score >= s) {
            best = Some((score, i));
        }
    }
    best.map(|(_, i)| i)
}

/// A whole directive or block was dropped: drop the blank line before it
/// when a blank line (or the end of the file) follows. Returns whether the
/// next blank line must be skipped instead (nothing written yet).
fn dropped(out: &mut Vec<Cow<'_, str>>, next_blank: bool) -> bool {
    if !next_blank {
        return false;
    }
    match out.last() {
        Some(l) if l.is_empty() => {
            out.pop();
            false
        }
        Some(_) => false,
        None => true,
    }
}

/// Write one merged entry: our raw lines when it is our entry unchanged,
/// otherwise rebuilt with `indent` (and the directive name for a single line).
fn emit<'s>(
    out: &mut Vec<Cow<'s, str>>,
    m: &Out<'_, 's>,
    indent: &str,
    single: Option<Verb>,
    ours: Option<&Entry<'s>>,
) {
    if let Some(e) = ours {
        if m.is(e) {
            out.extend(e.lines.iter().map(|l| Cow::Borrowed(*l)));
            return;
        }
    }
    for c in &m.lead.lead {
        out.push(Cow::Owned(format!("{indent}{c}")));
    }
    let mut s = String::with_capacity(indent.len() + m.main.main.len() + 24);
    s.push_str(indent);
    if let Some(v) = single {
        s.push_str(v.name());
        s.push(' ');
    }
    s.push_str(&m.main.main);
    if !m.comment.comment.is_empty() {
        s.push(' ');
        s.push_str(m.comment.comment);
    }
    out.push(Cow::Owned(s));
}

/// The written file parses back to exactly the merged entries.
fn round_trips(text: &str, merged: &HashMap<Key<'_>, Option<Out<'_, '_>>>) -> bool {
    let Some(items) = parse(text) else {
        return false;
    };
    let Some(map) = index(&items) else {
        return false;
    };
    let want = merged.values().filter(|v| v.is_some()).count();
    map.len() == want
        && merged.iter().all(|(k, v)| match (v, map.get(k)) {
            (None, None) => true,
            (Some(m), Some(e)) => {
                e.lead == m.lead.lead && e.main == m.main.main && e.comment == m.comment.comment
            }
            _ => false,
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "\
module example.com/app

go 1.21

require (
\tgithub.com/a/x v1.0.0
\tgithub.com/c/z v0.1.0
)

require (
\tgithub.com/i/one v1.0.0 // indirect
\tgithub.com/i/two v1.0.0 // indirect
)
";

    fn edit(pairs: &[(&str, &str)]) -> String {
        let mut s = BASE.to_owned();
        for (from, to) in pairs {
            assert!(s.contains(from), "{from}");
            s = s.replacen(from, to, 1);
        }
        s
    }

    #[test]
    fn go_mod_merges_by_module() {
        const ADD_B: (&str, &str) = (
            "\tgithub.com/c/z v0.1.0\n",
            "\tgithub.com/b/y v1.2.0\n\tgithub.com/c/z v0.1.0\n",
        );
        const ADD_D: (&str, &str) = (
            "\tgithub.com/c/z v0.1.0\n",
            "\tgithub.com/c/z v0.1.0\n\tgithub.com/d/w v2.0.0+incompatible\n",
        );
        const BUMP_A: (&str, &str) = ("github.com/a/x v1.0.0", "github.com/a/x v1.1.0");
        const BUMP_A2: (&str, &str) = ("github.com/a/x v1.0.0", "github.com/a/x v1.2.0");
        const BUMP_C: (&str, &str) = ("github.com/c/z v0.1.0", "github.com/c/z v0.2.0");
        const DROP_C: (&str, &str) = ("\tgithub.com/c/z v0.1.0\n", "");
        const ADD_I3: (&str, &str) = (
            "\tgithub.com/i/two v1.0.0 // indirect\n",
            "\tgithub.com/i/three v0.0.0-20240101000000-abcdef123456 // indirect\n\tgithub.com/i/two v1.0.0 // indirect\n",
        );
        const BUMP_I2: (&str, &str) = ("i/two v1.0.0", "i/two v1.1.0");
        const GO_22: (&str, &str) = ("go 1.21", "go 1.22");
        const GO_23: (&str, &str) = ("go 1.21", "go 1.23");
        // theirs makes i/two a direct dependency (moves it to the direct block).
        let i2_direct = edit(&[
            ("\tgithub.com/i/two v1.0.0 // indirect\n", ""),
            (
                "\tgithub.com/c/z v0.1.0\n",
                "\tgithub.com/c/z v0.1.0\n\tgithub.com/i/two v1.0.0\n",
            ),
        ]);
        type Case<'a> = (&'a str, String, String, Option<String>);
        let cases: Vec<Case<'_>> = vec![
            (
                "add/add",
                edit(&[ADD_B]),
                edit(&[ADD_D]),
                Some(edit(&[ADD_B, ADD_D])),
            ),
            (
                "add/bump",
                edit(&[ADD_B]),
                edit(&[BUMP_A]),
                Some(edit(&[ADD_B, BUMP_A])),
            ),
            (
                "bump/bump-same",
                edit(&[BUMP_A, ADD_B]),
                edit(&[BUMP_A]),
                Some(edit(&[BUMP_A, ADD_B])),
            ),
            ("bump/bump-different", edit(&[BUMP_A]), edit(&[BUMP_A2]), None),
            (
                "bump/bump-different with other edits",
                edit(&[BUMP_A, ADD_B]),
                edit(&[BUMP_A2, ADD_D]),
                None,
            ),
            ("remove/bump", edit(&[DROP_C]), edit(&[BUMP_C]), None),
            (
                "remove/unchanged",
                edit(&[DROP_C]),
                edit(&[BUMP_A]),
                Some(edit(&[DROP_C, BUMP_A])),
            ),
            (
                "add/add same module, different versions",
                edit(&[ADD_B]),
                edit(&[("\tgithub.com/c/z v0.1.0\n", "\tgithub.com/b/y v1.3.0\n\tgithub.com/c/z v0.1.0\n")]),
                None,
            ),
            (
                "// indirect: new indirect and new direct go to their blocks",
                edit(&[ADD_I3]),
                edit(&[ADD_D]),
                Some(edit(&[ADD_I3, ADD_D])),
            ),
            (
                "// indirect dropped on one side, bumped on the other",
                edit(&[BUMP_I2]),
                i2_direct.clone(),
                Some(i2_direct.replace("i/two v1.0.0", "i/two v1.1.0")),
            ),
            (
                "// indirect added on both sides to different modules",
                edit(&[ADD_I3]),
                edit(&[(
                    "\tgithub.com/i/one v1.0.0 // indirect\n",
                    "\tgithub.com/i/one v1.0.0 // indirect\n\tgithub.com/i/onf v1.0.0 // indirect\n",
                )]),
                Some(edit(&[
                    ADD_I3,
                    (
                        "\tgithub.com/i/one v1.0.0 // indirect\n",
                        "\tgithub.com/i/one v1.0.0 // indirect\n\tgithub.com/i/onf v1.0.0 // indirect\n",
                    ),
                ])),
            ),
            ("go/go different", edit(&[GO_22]), edit(&[GO_23]), None),
            (
                "go bump and an added module",
                edit(&[GO_22]),
                edit(&[ADD_B]),
                Some(edit(&[GO_22, ADD_B])),
            ),
            (
                "toolchain added on one side",
                edit(&[ADD_B]),
                edit(&[("go 1.21\n", "go 1.21\n\ntoolchain go1.21.5\n")]),
                Some(edit(&[ADD_B, ("go 1.21\n", "go 1.21\n\ntoolchain go1.21.5\n")])),
            ),
            (
                "replace added on each side",
                format!("{}\nreplace github.com/a/x => ../x\n", edit(&[ADD_B])),
                format!("{}\nreplace github.com/c/z v0.1.0 => github.com/fork/z v0.1.1\n", BASE),
                Some(format!(
                    "{}\nreplace github.com/a/x => ../x\nreplace github.com/c/z v0.1.0 => github.com/fork/z v0.1.1\n",
                    edit(&[ADD_B])
                )),
            ),
            (
                "same replace, different targets",
                format!("{BASE}\nreplace github.com/a/x => ../x\n"),
                format!("{BASE}\nreplace github.com/a/x => ../y\n"),
                None,
            ),
            (
                "exclude and retract added",
                format!("{BASE}\nexclude github.com/a/x v0.9.0\n"),
                format!("{}\n// Broken build.\nretract v1.0.1\n", edit(&[BUMP_A])),
                Some(format!(
                    "{}\nexclude github.com/a/x v0.9.0\n\n// Broken build.\nretract v1.0.1\n",
                    edit(&[BUMP_A])
                )),
            ),
        ];
        for (name, ours, theirs, want) in &cases {
            let got = merge(BASE, ours, theirs);
            let swapped = merge(BASE, theirs, ours);
            match want {
                Some(w) => {
                    assert_eq!(got, Structured::Clean(w.clone()), "{name}\n{got:?}");
                    assert!(matches!(swapped, Structured::Clean(_)), "{name} swapped");
                }
                None => {
                    assert!(got.is_conflict(), "{name}");
                    assert!(swapped.is_conflict(), "{name} swapped");
                }
            }
        }
    }

    #[test]
    fn one_sided_changes_are_taken_verbatim() {
        let ours = edit(&[(
            "go 1.21\n",
            "go 1.21\n\n// The toolchain.\ntoolchain go1.22.0\n",
        )]);
        assert_eq!(merge(BASE, &ours, BASE), Structured::Clean(ours.clone()));
        assert_eq!(merge(BASE, BASE, &ours), Structured::Clean(ours.clone()));
        assert_eq!(merge(BASE, &ours, &ours), Structured::Clean(ours));
    }

    #[test]
    fn removed_directives_take_their_blank_line() {
        let base = "module m\n\ngo 1.21\n\nrequire a.b/c v1.0.0\n\nreplace a.b/c => ../c\n";
        let ours = "module m\n\ngo 1.21\n\nreplace a.b/c => ../c\n";
        let theirs = "module m\n\ngo 1.22\n\nrequire a.b/c v1.0.0\n\nreplace a.b/c => ../c\n";
        let want = "module m\n\ngo 1.22\n\nreplace a.b/c => ../c\n";
        assert_eq!(merge(base, ours, theirs), Structured::Clean(want.into()));
        // A block emptied on one side goes too.
        let base = "module m\n\ngo 1.21\n\nexclude (\n\ta.b/c v1.0.0\n)\n";
        let ours = "module m\n\ngo 1.21\n\nexclude (\n)\n";
        let theirs = "module m\n\ngo 1.22\n\nexclude (\n\ta.b/c v1.0.0\n)\n";
        let want = "module m\n\ngo 1.22\n";
        assert_eq!(merge(base, ours, theirs), Structured::Clean(want.into()));
    }

    #[test]
    fn single_line_requires_get_siblings() {
        let base = "module m\n\ngo 1.21\n\nrequire a.b/c v1.0.0\n";
        let ours = "module m\n\ngo 1.21\n\nrequire a.b/c v1.1.0\n";
        let theirs =
            "module m\n\ngo 1.21\n\nrequire a.b/c v1.0.0\n\nrequire a.b/d v1.0.0 // indirect\n";
        // a.b/d has no indirect block or line in ours: it follows the only
        // require there is, as another single line.
        let want =
            "module m\n\ngo 1.21\n\nrequire a.b/c v1.1.0\nrequire a.b/d v1.0.0 // indirect\n";
        assert_eq!(merge(base, ours, theirs), Structured::Clean(want.into()));
    }

    #[test]
    fn go_mod_unparseable_falls_back() {
        let malformed = [
            "module example.com/app\n\nrequire (\n\tgithub.com/a/x\n)\n", // no version
            "module example.com/app\n\nrequire (\n\tgithub.com/a/x v1.0.0\n", // unclosed
            "module example.com/app\n\nrequire github.com/a/x 1.0.0\n",   // no v
            "module example.com/app\n\nignore ./node_modules\n",          // unknown directive
            "module example.com/app\n\ngodebug default\n",                // godebug without =
            "module example.com/app\n\ngodebug =1\n",                     // godebug without key
            "module example.com/app\n\ngodebug a=b=c\n",                  // godebug odd value
            "module example.com/app\n\ngodebug (\n\tx=1\n\tx=2\n)\n",      // godebug key twice
            "module example.com/app\n\ntool\n",                           // tool without path
            "module example.com/app\n\ntool a/b c/d\n",                   // tool, two paths
            "module example.com/app\n\nrequire \"github.com/a/x\" v1.0.0\n", // quoted
            "module example.com/app\r\n",                                 // CRLF
            "module example.com/app",                                     // no final newline
            "go 1.21\n",                                                  // no module
            "module example.com/app\n\nrequire (\n\tgithub.com/a/x v1.0.0\n\tgithub.com/a/x v1.1.0\n)\n", // duplicate
            "module example.com/app \n",                                  // trailing space
            "module example.com/app\n\ngo (\n\t1.21\n)\n",                // go block
            "module example.com/app\n\nreplace github.com/a/x ../x\n",    // no =>
            "module example.com/app\n\nrequire ( // deps\n)\n",           // comment on header
        ];
        for bad in malformed {
            for (b, o, t) in [(BASE, bad, BASE), (BASE, BASE, bad), (bad, BASE, BASE)] {
                assert_eq!(merge(b, o, t), Structured::Unsupported, "{bad:?}");
            }
            // The driver falls back to the line merge instead of crashing.
            let r = crate::merge::merge_files_report(
                std::path::Path::new("go.mod"),
                BASE,
                bad,
                &edit(&[("go 1.21", "go 1.22")]),
                &crate::merge::MergeOptions::default(),
            );
            assert!(r.is_ok(), "{bad:?}");
        }
        // Their stand-alone comment can't be placed: line merge.
        let ours = edit(&[("go 1.21", "go 1.22")]);
        let theirs = edit(&[("go 1.21\n", "go 1.21\n\n// A note.\n")]);
        assert_eq!(merge(BASE, &ours, &theirs), Structured::Unsupported);
    }

    #[test]
    fn godebug_and_tool_merge_by_key() {
        let base = "module m\n\ngo 1.24\n\nrequire a.b/c v1.0.0\n";
        type Case<'a> = (&'a str, &'a str, &'a str, &'a str, Option<&'a str>);
        let cases: [Case<'_>; 7] = [
            (
                "new godebug and tool sections go to their canonical places",
                base,
                "module m\n\ngo 1.24\n\nrequire a.b/c v1.1.0\n",
                "module m\n\ngo 1.24\n\ngodebug default=go1.21\n\nrequire a.b/c v1.0.0\n\ntool a.b/c/cmd/gen\n\nreplace a.b/c => ../c\n",
                Some("module m\n\ngo 1.24\n\ngodebug default=go1.21\n\nrequire a.b/c v1.1.0\n\ntool a.b/c/cmd/gen\n\nreplace a.b/c => ../c\n"),
            ),
            (
                "single-line tools added on each side",
                "module m\n\ngo 1.24\n\ntool a.b/x\n",
                "module m\n\ngo 1.24\n\ntool a.b/w\ntool a.b/x\n",
                "module m\n\ngo 1.24\n\ntool a.b/x\ntool a.b/y\n",
                Some("module m\n\ngo 1.24\n\ntool a.b/w\ntool a.b/x\ntool a.b/y\n"),
            ),
            (
                "tool removed on one side, another added on the other",
                "module m\n\ngo 1.24\n\ntool (\n\ta.b/x\n\ta.b/y\n)\n",
                "module m\n\ngo 1.24\n\ntool (\n\ta.b/y\n)\n",
                "module m\n\ngo 1.24\n\ntool (\n\ta.b/x\n\ta.b/y\n\ta.b/z\n)\n",
                Some("module m\n\ngo 1.24\n\ntool (\n\ta.b/y\n\ta.b/z\n)\n"),
            ),
            (
                "godebug value changed on one side, a setting added on the other",
                "module m\n\ngo 1.24\n\ngodebug (\n\tpanicnil=1\n)\n",
                "module m\n\ngo 1.24\n\ngodebug (\n\tpanicnil=0\n)\n",
                "module m\n\ngo 1.24\n\ngodebug (\n\thttp2client=0\n\tpanicnil=1\n)\n",
                Some("module m\n\ngo 1.24\n\ngodebug (\n\thttp2client=0\n\tpanicnil=0\n)\n"),
            ),
            (
                "same godebug key, different values",
                "module m\n\ngo 1.24\n\ngodebug panicnil=1\n",
                "module m\n\ngo 1.24\n\ngodebug panicnil=0\n",
                "module m\n\ngo 1.24\n\ngodebug panicnil=2\n",
                None,
            ),
            (
                "same godebug key added with different values",
                base,
                "module m\n\ngo 1.24\n\ngodebug panicnil=0\n\nrequire a.b/c v1.0.0\n",
                "module m\n\ngo 1.24\n\ngodebug panicnil=1\n\nrequire a.b/c v1.0.0\n",
                None,
            ),
            (
                "tool removed on one side, its comment changed on the other",
                "module m\n\ngo 1.24\n\ntool a.b/x\n",
                "module m\n\ngo 1.24\n",
                "module m\n\ngo 1.24\n\ntool a.b/x // codegen\n",
                None,
            ),
        ];
        for (name, b, o, t, want) in cases {
            let got = merge(b, o, t);
            let swapped = merge(b, t, o);
            match want {
                Some(w) => {
                    assert_eq!(got, Structured::Clean(w.to_owned()), "{name}");
                    assert!(matches!(swapped, Structured::Clean(_)), "{name} swapped");
                }
                None => {
                    assert!(got.is_conflict(), "{name}");
                    assert!(swapped.is_conflict(), "{name} swapped");
                }
            }
        }
    }

    #[test]
    fn keys_sort_like_go() {
        assert_eq!(key_cmp("a/b v1.10.0", "a/b v1.9.0"), Ordering::Greater);
        assert_eq!(key_cmp("a/b", "a/b v1.0.0"), Ordering::Less);
        assert_eq!(key_cmp("a/b", "a/c"), Ordering::Less);
        assert_eq!(key_cmp("a/b-c", "a/b/c"), Ordering::Less);
    }
}
