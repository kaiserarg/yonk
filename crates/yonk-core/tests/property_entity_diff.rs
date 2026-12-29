//! The entity diff (`yonk diff`) accounts for every changed line, lists every
//! changed definition once and points at real text.
//!
//! `lists_every_change` edits a small model of a file and compares the diff
//! with what the model says changed; `accounts_for_any_input` and
//! `unified_applies` also take broken text and raw bytes.
use proptest::{
    prelude::*,
    sample::Index,
    test_runner::{Config, RngSeed},
};
use std::collections::BTreeMap;
use std::path::Path;
use yonk_core::entity_diff::{diff_file, line_counts, unified, DeltaKind, Fallback, FileDiff};
use yonk_core::parse::parse_entities;
use yonk_core::{EntityKind, Language};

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

// --- The model ---

#[derive(Debug, Clone, Copy, PartialEq)]
enum Lang {
    Ts,
    Py,
    Go,
}
use Lang::*;

impl Lang {
    fn path(self) -> &'static str {
        match self {
            Ts => "src/a.ts",
            Py => "src/a.py",
            Go => "a.go",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Kind {
    Fn,
    Class,
    /// A class member in TS and Python, a top-level method in Go.
    Method,
    /// A call or comment between definitions: not an entity.
    Loose,
}

/// One definition. Ids are unique in a pair of versions and every body line
/// holds its id, so unrelated definitions never look like a rename.
#[derive(Debug, Clone)]
struct Def {
    id: usize,
    kind: Kind,
    /// Edited body line and its version; version 0 is the original.
    body: (usize, u8),
    sig: u8,
    renamed: bool,
    kids: Vec<Def>,
}

impl Def {
    fn new(id: usize, kind: Kind) -> Self {
        Def {
            id,
            kind,
            body: (0, 0),
            sig: 0,
            renamed: false,
            kids: Vec::new(),
        }
    }

    fn name(&self, lang: Lang) -> String {
        let prefix = match (self.kind, lang) {
            (Kind::Class, _) => "K",
            (Kind::Method, Go) => "M",
            (Kind::Method, _) => "m",
            (_, Go) => "F",
            _ => "f",
        };
        format!("{prefix}{}{}", self.id, if self.renamed { "r" } else { "" })
    }

    /// The definition's own entity text: a class only up to its first member.
    fn own_text(&self, lang: Lang) -> String {
        let (id, sig, name) = (self.id, self.sig, self.name(lang));
        let ver = self.body.1;
        let head = match (self.kind, lang) {
            (Kind::Loose, Ts) => return format!("setup({id}, {ver});\n"),
            (Kind::Loose, Py) => return format!("setup({id}, {ver})\n"),
            (Kind::Loose, Go) => return format!("// loose {id} {ver}\n"),
            // The base is unique: a deleted and an added header must differ.
            (Kind::Class, Ts) => return format!("class {name} extends Base{id}v{sig} {{\n\n"),
            (Kind::Class, Py) => return format!("class {name}(Base{id}v{sig}):\n\n"),
            (Kind::Class, Go) => return format!("type {name} struct{{ a{id}v{sig} int }}\n"),
            (Kind::Fn, Ts) => format!("function {name}(p{sig}: number) {{\n"),
            (Kind::Method, Ts) => format!("  {name}(p{sig}: number) {{\n"),
            (Kind::Fn, Py) => format!("def {name}(p{sig}):\n"),
            (Kind::Method, Py) => format!("    def {name}(self, p{sig}):\n"),
            (Kind::Fn, Go) => format!("func {name}(p{sig} int) {{\n"),
            (Kind::Method, Go) => format!("func (r *T{id}) {name}(p{sig} int) {{\n"),
        };
        let member = self.kind == Kind::Method && lang != Go;
        let (indent, close) = match (lang, member) {
            (Ts, false) => ("  ", "}\n"),
            (Ts, true) => ("    ", "  }\n"),
            (Py, false) => ("    ", ""),
            (Py, true) => ("        ", ""),
            (Go, _) => ("\t", "}\n"),
        };
        let end = if lang == Ts { ";" } else { "" };
        let body: String = (0..6)
            .map(|j| {
                let v = if j == self.body.0 { ver } else { 0 };
                format!("{indent}step({id}, {j}, {v}, \"é✓\"){end}\n")
            })
            .collect();
        head + &body + close
    }
}

/// An entity the model expects: its kind, qualified name and exact text.
#[derive(Debug, Clone, PartialEq)]
struct Item {
    id: usize,
    kind: EntityKind,
    name: String,
    text: String,
}

#[derive(Debug, Clone)]
struct Model {
    lang: Lang,
    crlf: bool,
    defs: Vec<Def>,
}

impl Model {
    fn eol(&self, text: String) -> String {
        if self.crlf {
            text.replace('\n', "\r\n")
        } else {
            text
        }
    }

    /// A blank line on both sides of every item, so that no comment attaches
    /// to the definition after it.
    fn render(&self) -> String {
        let mut s = String::from(if self.lang == Go { "package p\n\n" } else { "" });
        for d in &self.defs {
            s += &d.own_text(self.lang);
            for k in &d.kids {
                s += &k.own_text(self.lang);
                s.push('\n');
            }
            if d.kind == Kind::Class && self.lang == Ts {
                s += "}\n";
            }
            s.push('\n');
        }
        self.eol(s)
    }

    /// The entities in file order.
    fn flatten(&self) -> Vec<Item> {
        let mut out = Vec::new();
        for d in self.defs.iter().filter(|d| d.kind != Kind::Loose) {
            let name = d.name(self.lang);
            let item = |d: &Def, kind, name| Item {
                id: d.id,
                kind,
                name,
                text: self.eol(d.own_text(self.lang)),
            };
            out.push(match d.kind {
                Kind::Method => item(d, EntityKind::Method, format!("T{}.{name}", d.id)),
                Kind::Class if self.lang == Go => item(d, EntityKind::Type, name.clone()),
                Kind::Class => item(d, EntityKind::Class, name.clone()),
                _ => item(d, EntityKind::Function, name.clone()),
            });
            for k in &d.kids {
                let member = format!("{name}.{}", k.name(self.lang));
                out.push(item(k, EntityKind::Method, member));
            }
        }
        out
    }

    /// The version of each loose line.
    fn loose(&self) -> BTreeMap<usize, u8> {
        let loose = self.defs.iter().filter(|d| d.kind == Kind::Loose);
        loose.map(|d| (d.id, d.body.1)).collect()
    }

    fn make(&self, kind: Kind, members: usize, next: &mut usize) -> Def {
        let mut fresh = |kind| {
            *next += 1;
            Def::new(*next, kind)
        };
        let nests = self.lang != Go;
        let mut d = fresh(match kind {
            Kind::Method if nests => Kind::Fn,
            k => k,
        });
        // Never an empty class: without members its header is all of it.
        if kind == Kind::Class && nests {
            d.kids = (0..members).map(|_| fresh(Kind::Method)).collect();
        }
        d
    }

    fn apply(&mut self, op: &Op, next: &mut usize) {
        if let Op::Add(at, kind, members) = op {
            let classes = self.defs.iter_mut().filter(|d| !d.kids.is_empty());
            let classes: Vec<_> = classes.collect();
            if *kind == Kind::Method && !classes.is_empty() {
                let n = classes.len();
                let kids = &mut classes.into_iter().nth(at.index(n)).unwrap().kids;
                *next += 1;
                kids.insert(at.index(kids.len() + 1), Def::new(*next, Kind::Method));
            } else {
                let def = self.make(*kind, *members, next);
                self.defs.insert(at.index(self.defs.len() + 1), def);
            }
            return;
        }
        if let Op::Replace(at, members) = op {
            if !self.defs.is_empty() {
                let i = at.index(self.defs.len());
                self.defs[i] = self.make(self.defs[i].kind, *members, next);
            }
            return;
        }
        // Every (list, position): `None` is the top level, `Some` a class.
        let mut all: Vec<(Option<usize>, usize)> = Vec::new();
        for (i, d) in self.defs.iter().enumerate() {
            all.push((None, i));
            all.extend((0..d.kids.len()).map(|k| (Some(i), k)));
        }
        let (Op::Edit(at, ..) | Op::Sig(at) | Op::Rename(at) | Op::Delete(at) | Op::Move(at, _)) =
            op
        else {
            return;
        };
        if all.is_empty() {
            return;
        }
        let (class, i) = all[at.index(all.len())];
        let list = match class {
            None => &mut self.defs,
            Some(c) => &mut self.defs[c].kids,
        };
        let d = &mut list[i];
        let edited = d.sig > 0 || d.body.1 > 0;
        match op {
            // An edit or a rename, never both: together they may fall below
            // the rename threshold, and then a delete and an add is right.
            Op::Edit(_, line) if !d.renamed => {
                if d.kind == Kind::Class {
                    d.sig += 1;
                } else {
                    d.body = (*line, d.body.1 + 1);
                }
            }
            Op::Sig(_) if !d.renamed && d.kind != Kind::Loose => d.sig += 1,
            Op::Rename(_) if !edited && d.kind != Kind::Loose => d.renamed = true,
            Op::Delete(_) if class.is_none() || list.len() > 1 => {
                list.remove(i);
            }
            Op::Move(_, to) => {
                let d = list.remove(i);
                list.insert(to.index(list.len() + 1), d);
            }
            _ => {}
        }
    }
}

#[derive(Debug, Clone)]
enum Op {
    /// Edit a body line (a class: its header; a loose line: its version).
    Edit(Index, usize),
    Sig(Index),
    Rename(Index),
    Delete(Index),
    Move(Index, Index),
    Add(Index, Kind, usize),
    /// Delete a top-level item and add another of its kind in its place: the
    /// file diff then aligns lines (`}`) of two unrelated definitions.
    Replace(Index, usize),
}

fn lang() -> impl Strategy<Value = Lang> {
    prop_oneof![Just(Ts), Just(Py), Just(Go)]
}

fn kind() -> impl Strategy<Value = Kind> {
    prop_oneof![
        Just(Kind::Fn),
        Just(Kind::Class),
        Just(Kind::Method),
        Just(Kind::Loose)
    ]
}

fn op() -> impl Strategy<Value = Op> {
    let at = any::<Index>;
    prop_oneof![
        (at(), 0usize..6).prop_map(|(i, l)| Op::Edit(i, l)),
        at().prop_map(Op::Sig),
        at().prop_map(Op::Rename),
        at().prop_map(Op::Delete),
        (at(), at()).prop_map(|(i, to)| Op::Move(i, to)),
        (at(), kind(), 1usize..4).prop_map(|(i, k, m)| Op::Add(i, k, m)),
        (at(), 1usize..4).prop_map(|(i, m)| Op::Replace(i, m)),
    ]
}

/// An old version and an edited one.
fn versions() -> impl Strategy<Value = (Model, Model)> {
    (
        lang(),
        any::<bool>(),
        prop::collection::vec((kind(), 1usize..4), 1..=6),
        prop::collection::vec(op(), 0..=5),
    )
        .prop_map(|(lang, crlf, kinds, ops)| {
            let mut next = 0;
            let mut old = Model {
                lang,
                crlf,
                defs: Vec::new(),
            };
            for (kind, members) in kinds {
                let def = old.make(kind, members, &mut next);
                old.defs.push(def);
            }
            let mut new = old.clone();
            for op in &ops {
                new.apply(op, &mut next);
            }
            (old, new)
        })
}

// --- Broken input ---

#[derive(Debug, Clone)]
enum Damage {
    None,
    Truncate(Index),
    Cut(Index, Index),
    Insert(Index, Vec<u8>),
    /// Repeat a run of lines: duplicate names, usually still valid code.
    RepeatLines(Index, Index),
    ChopNewline,
}

fn damage(mut bytes: Vec<u8>, how: &Damage) -> Vec<u8> {
    let n = bytes.len() + 1;
    match how {
        Damage::None => {}
        Damage::Truncate(at) => bytes.truncate(at.index(n)),
        Damage::Cut(a, b) => {
            let (a, b) = (a.index(n), b.index(n));
            bytes.drain(a.min(b)..a.max(b));
        }
        Damage::Insert(at, extra) => {
            let at = at.index(n);
            bytes.splice(at..at, extra.iter().copied());
        }
        Damage::RepeatLines(a, b) => {
            let mut lines: Vec<&[u8]> = bytes.split_inclusive(|&b| b == b'\n').collect();
            let (a, b) = (a.index(lines.len() + 1), b.index(lines.len() + 1));
            let run = lines[a.min(b)..a.max(b)].to_vec();
            lines.splice(a.max(b)..a.max(b), run);
            bytes = lines.concat();
        }
        Damage::ChopNewline => {
            while matches!(bytes.last(), Some(b'\n' | b'\r')) {
                bytes.pop();
            }
        }
    }
    bytes
}

fn any_damage() -> impl Strategy<Value = Damage> {
    let at = any::<Index>;
    prop_oneof![
        2 => Just(Damage::None),
        1 => at().prop_map(Damage::Truncate),
        1 => (at(), at()).prop_map(|(a, b)| Damage::Cut(a, b)),
        1 => (at(), prop::collection::vec(any::<u8>(), 1..6)).prop_map(|(i, x)| Damage::Insert(i, x)),
        1 => (at(), at()).prop_map(|(a, b)| Damage::RepeatLines(a, b)),
        1 => Just(Damage::ChopNewline),
    ]
}

fn soup() -> impl Strategy<Value = String> {
    let token = prop::sample::select(vec![
        "{",
        "}",
        "(",
        ")",
        "def ",
        "class ",
        "function ",
        "func ",
        "f",
        "K",
        ":",
        "\n",
        "\r\n",
        "    ",
        "é",
        "\\",
        "'",
        "/*",
        "*/",
        "//",
        "#",
        ";",
        "=",
        "1",
    ]);
    prop::collection::vec(token, 0..40).prop_map(|t| t.concat())
}

/// A file name and two versions of it: mostly damaged model text, else noise.
fn any_input() -> impl Strategy<Value = (&'static str, Option<Vec<u8>>, Option<Vec<u8>>)> {
    let noise = || {
        prop_oneof![
            2 => soup().prop_map(|s| Some(s.into_bytes())),
            1 => prop::collection::vec(any::<u8>(), 0..60).prop_map(Some),
            1 => Just(None),
        ]
    };
    let paths = prop::sample::select(vec!["a.ts", "a.tsx", "a.py", "a.go", "a.txt", "LICENSE"]);
    let model = (versions(), any_damage(), any_damage()).prop_map(|((old, new), x, y)| {
        (
            old.lang.path(),
            Some(damage(old.render().into_bytes(), &x)),
            Some(damage(new.render().into_bytes(), &y)),
        )
    });
    prop_oneof![
        4 => model,
        1 => (paths.clone(), noise(), noise()),
        // Model text under any name, against noise.
        1 => (paths, versions(), noise())
            .prop_map(|(p, (old, _), n)| (p, Some(old.render().into_bytes()), n)),
    ]
}

// --- Checks ---

/// The bare name in a qualified one: `K1.m2#2` and `if x/m2` are `m2`.
fn segment(name: &str) -> &str {
    let name = match name.rsplit_once('#') {
        Some((head, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => head,
        _ => name,
    };
    name.rsplit(['.', '/']).next().unwrap_or(name)
}

type Row = (DeltaKind, EntityKind, String, Option<String>);

/// Every delta but the moves, sorted; duplicates stay.
fn rows(d: &FileDiff) -> Vec<Row> {
    let listed = d.entities.iter().filter(|e| e.change != DeltaKind::Moved);
    let mut rows: Vec<Row> = listed
        .map(|e| (e.change, e.kind, e.name.clone(), e.from.clone()))
        .collect();
    rows.sort_by_key(|r| format!("{r:?}"));
    rows
}

/// The deltas with their counts as seen from the other direction (`flip`) or
/// as they are. Moves are left out: which of two swapped definitions moved is
/// a tie that may break differently.
fn both_ways(d: &FileDiff, flip: bool) -> Vec<String> {
    let listed = d.entities.iter().filter(|e| e.change != DeltaKind::Moved);
    let mut out: Vec<String> = listed
        .map(|e| {
            let (mut change, mut counts) = (e.change, (e.added, e.removed));
            let mut names = (e.from.as_ref().unwrap_or(&e.name), &e.name);
            let mut spans = (&e.old, &e.new);
            if flip {
                change = match change {
                    DeltaKind::Added => DeltaKind::Deleted,
                    DeltaKind::Deleted => DeltaKind::Added,
                    same => same,
                };
                counts = (counts.1, counts.0);
                names = (names.1, names.0);
                spans = (spans.1, spans.0);
            }
            format!("{change:?} {names:?} {counts:?} {spans:?}")
        })
        .collect();
    out.sort();
    out
}

/// Apply a unified diff whose headers count from `old_line` / `new_line`.
fn apply(old: &str, patch: &str, old_line: usize, new_line: usize) -> Result<String, String> {
    let old: Vec<&str> = old.split_inclusive('\n').collect();
    let mut out: Vec<String> = Vec::new();
    let mut at = 0; // next old line to copy
    let mut lines = patch.split_inclusive('\n').peekable();
    while let Some(head) = lines.next() {
        let nums: Vec<usize> = head
            .strip_prefix("@@ -")
            .and_then(|h| h.strip_suffix(" @@\n"))
            .ok_or_else(|| format!("not a hunk header: {head:?}"))?
            .split([',', ' ', '+'])
            .filter(|n| !n.is_empty())
            .map(|n| n.parse().map_err(|e| format!("{head:?}: {e}")))
            .collect::<Result<_, _>>()?;
        let [a, mut a_left, b, mut b_left] = nums[..] else {
            return Err(format!("bad hunk header: {head:?}"));
        };
        // The first line's index even for an empty range, unlike git.
        let start = a.checked_sub(old_line).ok_or("old start too low")?;
        let copied = old
            .get(at..start)
            .ok_or("hunks overlap or run past the end")?;
        out.extend(copied.iter().map(|l| l.to_string()));
        at = start;
        if b.checked_sub(new_line) != Some(out.len()) {
            return Err(format!("{head:?}: new start is not {}", out.len()));
        }
        while a_left + b_left > 0 {
            let line = lines.next().ok_or("hunk too short")?;
            let (sign, body) = line.split_at_checked(1).ok_or("empty line")?;
            let mut body = body.to_string();
            if lines.next_if(|l| l.starts_with("\\ No newline")).is_some() {
                body.pop();
            }
            if sign != "+" {
                if old.get(at) != Some(&body.as_str()) {
                    return Err(format!("old line {at} is not {body:?}"));
                }
                at += 1;
                a_left = a_left.checked_sub(1).ok_or("too many old lines")?;
            }
            if sign != "-" {
                out.push(body);
                b_left = b_left.checked_sub(1).ok_or("too many new lines")?;
            }
        }
    }
    out.extend(old[at..].iter().map(|l| l.to_string()));
    Ok(out.concat())
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn lists_every_change((old, new) in versions()) {
        let (a, b) = (old.render(), new.render());
        let path = old.lang.path();
        let d = diff_file(path, Some(a.as_bytes()), Some(b.as_bytes()));
        prop_assert_eq!(&d.fallback, &None);

        let (was, now) = (old.flatten(), new.flatten());
        let pos = |v: &[Item], id| v.iter().position(|i| i.id == id);
        // Definitions in both versions, as (old, new) positions.
        let paired: Vec<(usize, usize)> = was
            .iter()
            .enumerate()
            .filter_map(|(i, o)| Some((i, pos(&now, o.id)?)))
            .collect();

        let mut want: Vec<Row> = Vec::new();
        for o in was.iter().filter(|o| pos(&now, o.id).is_none()) {
            want.push((DeltaKind::Deleted, o.kind, o.name.clone(), None));
        }
        for n in now.iter().filter(|n| pos(&was, n.id).is_none()) {
            want.push((DeltaKind::Added, n.kind, n.name.clone(), None));
        }
        for &(i, j) in &paired {
            let (o, n) = (&was[i], &now[j]);
            if o.name != n.name {
                want.push((DeltaKind::Renamed, n.kind, n.name.clone(), Some(o.name.clone())));
            } else if o.text != n.text {
                want.push((DeltaKind::Modified, n.kind, n.name.clone(), None));
            }
        }
        want.sort_by_key(|r| format!("{r:?}"));
        prop_assert_eq!(rows(&d), want);

        // Moves: each one is real, and without them the rest is in order.
        let mut moved = Vec::new();
        for e in d.entities.iter().filter(|e| e.change == DeltaKind::Moved) {
            let pair = paired.iter().find(|&&(_, j)| now[j].name == e.name);
            let &(i, j) = pair.expect("a moved entity is in both versions");
            prop_assert_eq!(&was[i], &now[j]);
            prop_assert!(
                paired.iter().any(|&(x, y)| (x < i) != (y < j) && x != i),
                "{} did not move", e.name
            );
            prop_assert!(!moved.contains(&i), "{} is listed twice", e.name);
            moved.push(i);
        }
        let still: Vec<usize> = paired
            .iter()
            .filter(|&&(i, j)| was[i] == now[j] && !moved.contains(&i))
            .map(|&(_, j)| j)
            .collect();
        prop_assert!(still.windows(2).all(|w| w[0] < w[1]), "an unlisted move: {:?}", d);

        // Spans hold exactly the definition, and the counts are its own.
        for e in &d.entities {
            let old_name = e.from.as_ref().unwrap_or(&e.name);
            let mut texts = ["", ""];
            for (k, (src, items, name, span)) in
                [(&a, &was, old_name, &e.old), (&b, &now, &e.name, &e.new)].into_iter().enumerate()
            {
                let absent = [DeltaKind::Added, DeltaKind::Deleted][k];
                prop_assert_eq!(span.is_none(), e.change == absent);
                let Some(span) = span else { continue };
                let item = items.iter().find(|i| &i.name == name).expect("a real name");
                texts[k] = src.get(span.clone()).expect("span on char boundaries");
                prop_assert_eq!(texts[k], &item.text);
                prop_assert!(texts[k].contains(segment(name)));
            }
            prop_assert_eq!((e.added, e.removed), line_counts(texts[0], texts[1]));
        }

        // An edit between definitions shows even when none of them changed.
        let (la, lb) = (old.loose(), new.loose());
        if lb.iter().any(|(id, v)| la.get(id) != Some(v)) {
            prop_assert!(d.other_added > 0, "hidden loose line: {:?}", d);
        }
        if la.iter().any(|(id, v)| lb.get(id) != Some(v)) {
            prop_assert!(d.other_removed > 0, "hidden loose line: {:?}", d);
        }

        let r = diff_file(path, Some(b.as_bytes()), Some(a.as_bytes()));
        prop_assert_eq!(both_ways(&r, true), both_ways(&d, false));
        prop_assert_eq!((r.added, r.removed), (d.removed, d.added));
        prop_assert_eq!((r.other_added, r.other_removed), (d.other_removed, d.other_added));
    }

    #[test]
    fn accounts_for_any_input((path, old, new) in any_input()) {
        let (old, new) = (old.as_deref(), new.as_deref());
        let d = diff_file(path, old, new);
        let r = diff_file(path, new, old);
        prop_assert_eq!((r.added, r.removed), (d.removed, d.added));

        for side in [old, new] {
            let same = diff_file(path, side, side);
            prop_assert!(same.entities.is_empty(), "{:?}", same);
            prop_assert_eq!((same.added, same.removed), (0, 0));
            prop_assert_eq!((same.other_added, same.other_removed), (0, 0));
        }

        let text = |b: Option<&[u8]>| {
            let s = String::from_utf8(b.unwrap_or_default().to_vec()).ok()?;
            (!s.contains('\0')).then_some(s)
        };
        let (Some(a), Some(b)) = (text(old), text(new)) else {
            prop_assert_eq!(&d.fallback, &Some(Fallback::Binary));
            prop_assert_eq!((d.added, d.removed), (0, 0));
            prop_assert!(d.entities.is_empty());
            return Ok(());
        };
        prop_assert_eq!((d.added, d.removed), line_counts(&a, &b));
        let lines = |s: &str| s.split_inclusive('\n').count() as i64;
        prop_assert_eq!(d.added as i64 - d.removed as i64, lines(&b) - lines(&a));

        let lang = Language::from_path(Path::new(path));
        prop_assert_eq!(d.language, lang);
        let Some(lang) = lang else {
            prop_assert_eq!(&d.fallback, &Some(Fallback::Unsupported));
            prop_assert!(d.entities.is_empty());
            return Ok(());
        };
        if parse_entities(lang, &a).is_err() || parse_entities(lang, &b).is_err() {
            prop_assert!(matches!(d.fallback, Some(Fallback::Unparsed(_))), "{:?}", d.fallback);
            prop_assert!(d.entities.is_empty());
            return Ok(());
        }
        prop_assert_eq!(&d.fallback, &None);

        // Every changed line is in an entity or in `other_*`.
        let (mut added, mut removed) = (d.other_added, d.other_removed);
        prop_assert!(added <= d.added && removed <= d.removed, "{:?}", d);
        for e in &d.entities {
            added += e.added;
            removed += e.removed;
        }
        prop_assert!(added >= d.added && removed >= d.removed, "{:?}", d);
        prop_assert!(a == b || !d.entities.is_empty() || added + removed > 0, "{:?}", d);

        for e in &d.entities {
            let old_name = e.from.as_ref().unwrap_or(&e.name);
            for (src, name, span) in [(&a, old_name, &e.old), (&b, &e.name, &e.new)] {
                let Some(span) = span else { continue };
                let text = src.get(span.clone());
                prop_assert!(text.is_some(), "{:?} is not a span of {:?}", span, src);
                if matches!(e.kind, EntityKind::Function | EntityKind::Class | EntityKind::Method) {
                    prop_assert!(text.unwrap().contains(segment(name)), "{} not in {:?}", name, text);
                }
            }
        }
    }

    #[test]
    fn unified_applies(
        (_, old, new) in any_input(),
        context in 0usize..=4,
        old_line in 1usize..50,
        new_line in 1usize..50,
    ) {
        let text = |b: Option<Vec<u8>>| String::from_utf8_lossy(&b.unwrap_or_default()).into_owned();
        let (a, b) = (text(old), text(new));
        let patch = unified(&a, &b, old_line, new_line, context);
        prop_assert_eq!(patch.is_empty(), a == b);
        prop_assert_eq!(apply(&a, &patch, old_line, new_line), Ok(b.clone()), "{}", patch);

        let signed = |c| patch.split_inclusive('\n').filter(|l| l.starts_with(c)).count();
        prop_assert_eq!((signed('+'), signed('-')), line_counts(&a, &b));
        prop_assert_eq!(unified(&a, &a, old_line, new_line, context), "");
    }
}
