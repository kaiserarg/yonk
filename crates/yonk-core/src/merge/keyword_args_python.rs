//! One Python call whose keyword arguments both sides edited, on touching
//! lines (bead yonk-cw5k9.42):
//!
//! ```python
//! entry.data = Data(
//!     coordinator=coordinator,
//!     # theirs adds `settings=settings,` here
//!     device=device,  # ours changes this value, and adds `area=area,` after it
//! )
//! ```
//!
//! [`merge`] merges the arguments by name and leaves the rest of the unit to
//! the line merge, which must then be clean. On any doubt the answer is
//! `None`, and the unit stays a conflict:
//!
//! - both sides changed, removed or added the same argument, or reordered
//!   them, or a positional argument differs;
//! - the list holds a `*args`, a `**kwargs` or a comment, changed or not;
//! - a new value, or the expression called, uses a name that the other side
//!   touched anywhere in the file, or moved out of a block the call is in
//!   (see [`Side::touched`]);
//! - either side changed what makes a class of the file what it is, as a call
//!   can depend on a class that it doesn't name (see [`Classes`]);
//! - the order in which new calls run would be a guess;
//! - it isn't certain which call of one side is which of the other.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use tree_sitter::{Node, Tree};

use super::beside_statement::only;
use super::line;
use super::list_removals::{fits, parse};
use crate::parse::{named_children, parse_entities_many};
use crate::{EntityKind, Language};

/// Merge the unit `texts` (`[base, ours, theirs]`) of `files`, whose line
/// merge conflicts.
pub(super) fn merge(
    texts: [&str; 3],
    kind: EntityKind,
    opts: &line::MergeOptions,
    lang: Language,
    files: [&str; 3],
) -> Option<String> {
    if lang != Language::Python || !matches!(kind, EntityKind::Function | EntityKind::Method) {
        return None;
    }
    let trees = [
        parse(lang, texts[0])?,
        parse(lang, texts[1])?,
        parse(lang, texts[2])?,
    ];
    let calls = [
        Calls::read(&trees[0], texts[0])?,
        Calls::read(&trees[1], texts[1])?,
        Calls::read(&trees[2], texts[2])?,
    ];
    calls[0].all.iter().find_map(|base| {
        let versions = [
            calls[0].only(base)?,
            calls[1].only(base)?,
            calls[2].only(base)?,
        ];
        merge_call(texts, versions, opts, lang, files)
    })
}

/// The unit with the arguments of one call, `calls` in the three versions,
/// merged by name.
fn merge_call(
    texts: [&str; 3],
    calls: [&Call; 3],
    opts: &line::MergeOptions,
    lang: Language,
    files: [&str; 3],
) -> Option<String> {
    let [b, o, t] = calls;
    if b.text == o.text || b.text == t.text {
        return None;
    }
    let base = Args::read(b, texts[0])?;
    let ours = Args::read(o, texts[1])?;
    let theirs = Args::read(t, texts[2])?;
    let args = by_name(&base, &ours, &theirs)?;
    names_are_safe(texts, calls, [&base, &ours, &theirs], opts, lang, files)?;

    let list = [
        "(",
        base.lead,
        &args.join(&format!(",{}", base.lead)),
        base.tail,
        ")",
    ]
    .concat();
    let with_list = |text: &str, call: &Call| {
        let at = call.list.byte_range();
        Some([text.get(..at.start)?, &list, text.get(at.end..)?].concat())
    };
    let m = super::line_merge(
        &with_list(texts[0], b)?,
        &with_list(texts[1], o)?,
        &with_list(texts[2], t)?,
        opts,
    );
    if !m.is_clean() {
        return None;
    }
    // Read it again: the call must hold exactly the arguments meant.
    let tree = parse(lang, &m.text)?;
    let found = Calls::read(&tree, &m.text)?;
    let call = found.only(b)?;
    // A new value must still see the names its own side gave it.
    let result = Side::new(&m.text, &tree, call.list.byte_range())?;
    for (text, call, side) in [(texts[1], o, &ours), (texts[2], t, &theirs)] {
        let tree = parse(lang, text)?;
        let touched = Side::new(text, &tree, call.list.byte_range())?.touched(&result, opts)?;
        for arg in side.new_since(&base) {
            if !names_in(arg.node, text)?.is_disjoint(&touched) {
                return None;
            }
        }
    }
    let got = Args::read(call, &m.text)?;
    let got = got
        .positional
        .iter()
        .chain(got.named.iter().map(|a| &a.text));
    (got.eq(args.iter()) && fits(lang, files[0], texts[0], &m.text)).then_some(m.text)
}

/// A call in an expression or `return` statement.
struct Call<'t, 'a> {
    /// Its argument list, and the text of that.
    list: Node<'t>,
    text: &'a str,
    /// The column its statement starts at, and that statement's text before
    /// and after the list: what tells it from other calls.
    column: usize,
    before: &'a str,
    after: &'a str,
}

impl Call<'_, '_> {
    /// Cheap to hash, unlike the texts.
    fn size(&self) -> (usize, usize, usize) {
        (self.column, self.before.len(), self.after.len())
    }

    fn is(&self, other: &Call) -> bool {
        self.size() == other.size() && self.before == other.before && self.after == other.after
    }
}

struct Calls<'t, 'a> {
    all: Vec<Call<'t, 'a>>,
    by_size: HashMap<(usize, usize, usize), Vec<usize>>,
}

impl<'t, 'a> Calls<'t, 'a> {
    fn read(tree: &'t Tree, src: &'a str) -> Option<Self> {
        let mut all = Vec::new();
        // Each node with the statement it is in, if that is one we read.
        let mut work = vec![(tree.root_node(), None::<Node>)];
        while let Some((node, statement)) = work.pop() {
            let kind = node.kind();
            let statement = match kind {
                "expression_statement" | "return_statement" => Some(node),
                _ => statement,
            };
            if let ("call", Some(statement)) = (kind, statement) {
                let list = node.child_by_field_name("arguments")?;
                if list.kind() == "argument_list" {
                    all.push(Call {
                        list,
                        text: src.get(list.byte_range())?,
                        column: statement.start_position().column,
                        before: src.get(statement.start_byte()..list.start_byte())?,
                        after: src.get(list.end_byte()..statement.end_byte())?,
                    });
                }
            }
            work.extend(named_children(node).into_iter().map(|n| (n, statement)));
        }
        let mut by_size = HashMap::new();
        for (i, call) in all.iter().enumerate() {
            by_size.entry(call.size()).or_insert_with(Vec::new).push(i);
        }
        Some(Self { all, by_size })
    }

    /// The one call here that is `call`, of any version.
    fn only(&self, call: &Call) -> Option<&Call<'t, 'a>> {
        let same_size = self.by_size.get(&call.size())?;
        let mut found = same_size
            .iter()
            .filter_map(|&i| self.all.get(i))
            .filter(|c| c.is(call));
        let one = found.next()?;
        found.next().is_none().then_some(one)
    }
}

/// The arguments of a call, each on lines of its own.
struct Args<'t, 'a> {
    /// The whitespace before each argument, and the text after the last.
    lead: &'a str,
    tail: &'a str,
    positional: Vec<&'a str>,
    named: Vec<Arg<'t, 'a>>,
}

struct Arg<'t, 'a> {
    name: &'a str,
    /// All of it: `name=value`.
    text: &'a str,
    node: Node<'t>,
    value: &'a str,
}

impl<'t, 'a> Args<'t, 'a> {
    fn read(call: &Call<'t, '_>, src: &'a str) -> Option<Self> {
        let list = call.list;
        let blank = |s: &str| s.bytes().all(|b| b.is_ascii_whitespace());
        let mut at = list.start_byte() + 1;
        let mut lead = None;
        let (mut positional, mut named) = (Vec::new(), Vec::<Arg>::new());
        for node in named_children(list) {
            let gap = src.get(at..node.start_byte())?;
            match lead {
                None if blank(gap) && gap.contains('\n') => lead = Some(gap),
                Some(lead) if gap.strip_prefix(',') == Some(lead) => {}
                _ => return None,
            }
            at = node.end_byte();
            let text = src.get(node.byte_range())?;
            if node.kind() == "keyword_argument" {
                let name = src.get(node.child_by_field_name("name")?.byte_range())?;
                let value = src.get(node.child_by_field_name("value")?.byte_range())?;
                if named.iter().any(|a| a.name == name) {
                    return None;
                }
                named.push(Arg {
                    name,
                    text,
                    node,
                    value,
                });
            } else if named.is_empty() {
                positional.push(text);
            } else {
                return None;
            }
        }
        // Anywhere in the list, not only at its top.
        let unclear = [
            "comment",
            "list_splat",
            "dictionary_splat",
            "named_expression",
            "await",
            "yield",
        ];
        if holds(list, &unclear) {
            return None;
        }
        let tail = src.get(at..list.end_byte().checked_sub(1)?)?;
        blank(tail.strip_prefix(',').unwrap_or(tail)).then_some(Self {
            lead: lead?,
            tail,
            positional,
            named,
        })
    }

    fn get(&self, name: &str) -> Option<&Arg<'t, 'a>> {
        self.named.iter().find(|a| a.name == name)
    }

    /// The arguments that `base` has not, or has with another value.
    fn new_since<'s>(&'s self, base: &'s Args) -> impl Iterator<Item = &'s Arg<'t, 'a>> {
        self.named
            .iter()
            .filter(|a| base.get(a.name).map_or(true, |b| b.text != a.text))
    }

    /// The arguments added to `base`, by how many of base's named arguments
    /// come before them. `None` when those it kept are in another order.
    fn added(&self, base: &Args) -> Option<Vec<(usize, &'a str)>> {
        let mut after = 0;
        let mut added = Vec::new();
        for arg in &self.named {
            match base.named.iter().position(|b| b.name == arg.name) {
                Some(i) if i >= after => after = i + 1,
                Some(_) => return None,
                None => added.push((after, arg.text)),
            }
        }
        Some(added)
    }
}

/// Whether a node of one of these `kinds` is in `node`.
fn holds(node: Node, kinds: &[&str]) -> bool {
    let mut work = vec![node];
    while let Some(node) = work.pop() {
        if kinds.contains(&node.kind()) {
            return true;
        }
        work.extend(named_children(node));
    }
    false
}

/// The text of every argument of the merged call, in order. A new argument
/// follows the one it follows on its own side; ours come first.
fn by_name<'a>(
    base: &Args<'_, 'a>,
    ours: &Args<'_, 'a>,
    theirs: &Args<'_, 'a>,
) -> Option<Vec<&'a str>> {
    for side in [ours, theirs] {
        if (side.lead, side.tail) != (base.lead, base.tail) || side.positional != base.positional {
            return None;
        }
    }
    let added = [ours.added(base)?, theirs.added(base)?];
    // The same value under two names is likely one argument meant twice.
    for a in ours.new_since(base) {
        for b in theirs.new_since(base) {
            if a.name == b.name || a.value == b.value {
                return None;
            }
        }
    }
    // Which of two new calls runs first would be a guess.
    let runs = |side: &Args| side.new_since(base).any(|a| holds(a.node, &["call"]));
    let (ours_runs, theirs_runs) = (runs(ours), runs(theirs));
    if ours_runs && theirs_runs {
        return None;
    }
    let mut args = base.positional.clone();
    for i in 0..=base.named.len() {
        for side in &added {
            args.extend(
                side.iter()
                    .filter(|(after, _)| *after == i)
                    .map(|(_, a)| *a),
            );
        }
        let Some(was) = base.named.get(i) else {
            continue;
        };
        let now = [ours, theirs].map(|side| side.get(was.name).map(|a| a.text));
        let kept = match now {
            [o, t] if o == Some(was.text) => t,
            [o, t] if t == Some(was.text) => o,
            _ => return None,
        };
        args.extend(kept);
    }
    Some(args)
}

/// `Some` when no new argument of one side uses a name the other side
/// touched, neither side touched a name in the expression called, and the
/// call stayed where it was.
fn names_are_safe(
    texts: [&str; 3],
    calls: [&Call; 3],
    args: [&Args; 3],
    opts: &line::MergeOptions,
    lang: Language,
    files: [&str; 3],
) -> Option<()> {
    let f = calls[0].list.parent()?.child_by_field_name("function")?;
    if !matches!(f.kind(), "identifier" | "attribute") {
        return None;
    }
    // With what it is called on: `c` in `c.make(...)`.
    let callee = names_in(f, texts[0])?;

    let trees = [
        parse(lang, files[0])?,
        parse(lang, files[1])?,
        parse(lang, files[2])?,
    ];
    let version = |i: usize| {
        let (file, text) = (*files.get(i)?, *texts.get(i)?);
        let (unit, list) = (only(file, text)?.start, calls.get(i)?.list.byte_range());
        Side::new(file, trees.get(i)?, unit + list.start..unit + list.end)
    };
    let versions = [version(0)?, version(1)?, version(2)?];
    let [_, ours, theirs] = &versions;
    let changed = changed_entities(lang, files)?;
    let touched = [
        versions[0].touched(ours, opts)?,
        versions[0].touched(theirs, opts)?,
    ];
    let is_touched = |side: usize, name: &str| {
        touched.get(side).map_or(true, |t| t.contains(name))
            || changed.get(side).map_or(true, |c| c.contains(name))
    };
    if callee.iter().any(|n| is_touched(0, n) || is_touched(1, n)) {
        return None;
    }
    let classes = [versions[0].classes()?, ours.classes()?, theirs.classes()?];
    if classes[0].parts != classes[1].parts || classes[0].parts != classes[2].parts {
        return None;
    }
    let mut heads = classes[0].names.iter();
    if heads.any(|n| is_touched(0, n) || is_touched(1, n)) {
        return None;
    }
    let mut used = [HashSet::new(), HashSet::new()];
    let mut runs = false;
    for (i, used) in used.iter_mut().enumerate() {
        let side = args.get(i + 1)?;
        for arg in side.new_since(args[0]) {
            runs |= holds(arg.node, &["call"]);
            used.extend(names_in(arg.node, texts.get(i + 1)?)?);
        }
        if used.iter().any(|name| is_touched(1 - i, name)) {
            return None;
        }
        // What it took away.
        for arg in args[0].new_since(side) {
            runs |= holds(arg.node, &["call"]);
            used.extend(names_in(arg.node, texts[0])?);
        }
    }
    // A call that one side added or took away could change what the other
    // side's value reads.
    (!runs || used[0].is_disjoint(&used[1])).then_some(())
}

/// Every name in `node`, as [`name_of`] tells them.
fn names_in<'a>(node: Node, src: &'a str) -> Option<HashSet<&'a str>> {
    let mut names = HashSet::new();
    let mut work = vec![node];
    while let Some(node) = work.pop() {
        work.extend(named_children(node));
        names.extend(name_of(node, src)?);
    }
    Some(names)
}

/// The name that `node` is: an identifier, or a string that is just a name,
/// since a key can be read as `x["key"]`. `None` when it can't be compared:
/// Python takes some different letters for the same.
fn name_of<'a>(node: Node, src: &'a str) -> Option<Option<&'a str>> {
    let string = node.kind() == "string_content";
    if !string && node.kind() != "identifier" {
        return Some(None);
    }
    let text = src.get(node.byte_range())?;
    if !string && !text.is_ascii() {
        return None;
    }
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '_';
    Some(Some(text).filter(|t| t.chars().all(plain)))
}

/// Stands for a star import among the names of [`Side::names_by_scope`].
const STAR: &str = "*";

/// What the classes of a file are, apart from their ordinary methods, which
/// are compared by name.
///
/// `cls(...)`, `self.fill(...)`, `super().fill(...)`, `Small(...)` for a
/// `class Small(Shop)`, or a call on any object can all depend on the bases or
/// the constructor of a class that the call doesn't name. Which one can't be
/// told, so none of them may differ.
struct Classes<'a> {
    /// In the order of the file: each class's decorators and class line, and
    /// each statement and `__method__` in its body.
    parts: Vec<&'a str>,
    /// The names in the decorators and class lines, except the names of the
    /// classes themselves.
    names: HashSet<&'a str>,
}

/// One version of the file, or of the unit.
struct Side<'t, 'a> {
    src: &'a str,
    /// The call's argument list.
    list: Range<usize>,
    /// The nodes the call's statement is in, from the whole tree inwards.
    around: Vec<Node<'t>>,
}

impl<'t, 'a> Side<'t, 'a> {
    fn new(src: &'a str, tree: &'t Tree, list: Range<usize>) -> Option<Self> {
        let mut around = Vec::new();
        let mut node = tree.root_node();
        while !matches!(node.kind(), "expression_statement" | "return_statement") {
            around.push(node);
            node = named_children(node)
                .into_iter()
                .find(|n| n.start_byte() <= list.start && list.end <= n.end_byte())?;
        }
        Some(Self { src, list, around })
    }

    /// The names on lines that `side` deleted from `self` or inserted, outside
    /// the call's list. `None` when they can't be told, or when `side` moved
    /// the call.
    ///
    /// Each block the call is in is compared with the same one of `side`, not
    /// only the whole file. A new `def` line between `x = 1` and the call
    /// takes `x` away from it, though the line `x = 1` is still in the file.
    ///
    /// Nor is it only the lines that differ: an `if` that became a `def`
    /// takes what its block sets away too. So a name also counts when the
    /// blocks it is in are not the same in both, see [`Side::names_by_scope`].
    fn touched(&self, side: &Side<'_, 'a>, opts: &line::MergeOptions) -> Option<HashSet<&'a str>> {
        if self.around.len() != side.around.len() {
            return None;
        }
        let mut names = HashSet::new();
        for (&was, &now) in self.around.iter().zip(&side.around) {
            if was.kind() != now.kind() {
                return None;
            }
            self.touched_in(was, side, now, opts, &mut names)?;
        }
        // One map of ids, so that they mean the same in both.
        let mut ids = HashMap::new();
        let was = self.names_by_scope(&mut ids)?;
        let now = side.names_by_scope(&mut ids)?;
        names.extend(
            was.iter()
                .filter(|(n, s)| now.get(*n) != Some(s))
                .map(|(n, _)| *n),
        );
        names.extend(now.keys().filter(|n| !was.contains_key(*n)));
        // A star import that moved to another block: it could stand for any
        // name.
        if names.contains(STAR) {
            return None;
        }
        Some(names)
    }

    /// For each name outside the call's list, the block each use of it is in,
    /// in the order of the file. `ids` numbers the blocks, by the block around
    /// them and the statement they belong to: its kind and its head, or only
    /// the name of a function or class. The head of a statement that the call
    /// is in may differ, as its block is still the one the call is in.
    fn names_by_scope(
        &self,
        ids: &mut HashMap<(usize, &'static str, &'a str), usize>,
    ) -> Option<HashMap<&'a str, Vec<usize>>> {
        let mut names = HashMap::<_, Vec<usize>>::new();
        let mut work = vec![(*self.around.first()?, 0)];
        while let Some((node, scope)) = work.pop() {
            if node.byte_range() == self.list {
                continue;
            }
            if let Some(name) = name_of(node, self.src)? {
                names.entry(name).or_default().push(scope);
            }
            if node.kind() == "wildcard_import" {
                names.entry(STAR).or_default().push(scope);
            }
            let children = named_children(node);
            let mut inner = scope;
            if let Some(body) = children.iter().find(|&&n| is_body(n)) {
                let head = if is_definition(node) {
                    self.src
                        .get(node.child_by_field_name("name")?.byte_range())?
                } else if self.is_around(node) {
                    ""
                } else {
                    self.src.get(node.start_byte()..body.start_byte())?.trim()
                };
                let next = ids.len() + 1;
                inner = *ids.entry((scope, node.kind(), head)).or_insert(next);
            }
            work.extend(
                children
                    .into_iter()
                    .rev()
                    .map(|n| (n, if is_body(n) { inner } else { scope })),
            );
        }
        Some(names)
    }

    /// What the classes of the file are, see [`Classes`].
    fn classes(&self) -> Option<Classes<'a>> {
        let mut classes = Classes {
            parts: Vec::new(),
            names: HashSet::new(),
        };
        let mut around = HashSet::new();
        let mut work = vec![*self.around.first()?];
        while let Some(node) = work.pop() {
            work.extend(named_children(node).into_iter().rev());
            if node.kind() != "class_definition" {
                continue;
            }
            let body = node.child_by_field_name("body")?;
            let name = node.child_by_field_name("name")?;
            // Its decorators are in the node around it.
            let whole = node
                .parent()
                .filter(|p| p.kind() == "decorated_definition")
                .unwrap_or(node);
            classes
                .parts
                .push(self.src.get(whole.start_byte()..body.start_byte())?);
            for part in named_children(whole)
                .into_iter()
                .chain(named_children(node))
            {
                if part != node && part != name && !is_body(part) {
                    classes.names.extend(names_in(part, self.src)?);
                }
            }
            if self.is_around(node) {
                around.extend(name_of(name, self.src)?);
            }
            for part in named_children(body) {
                let def = match part.kind() {
                    "decorated_definition" => part.child_by_field_name("definition")?,
                    _ => part,
                };
                let mut end = part.end_byte();
                match def.kind() {
                    // It has its own turn.
                    "class_definition" | "comment" => continue,
                    "function_definition" => {
                        let name = self
                            .src
                            .get(def.child_by_field_name("name")?.byte_range())?;
                        if !(name.starts_with("__") && name.ends_with("__")) {
                            continue;
                        }
                        // Both sides changed the one that the call is in.
                        if self.is_around(def) {
                            end = def.child_by_field_name("body")?.start_byte();
                        }
                    }
                    _ => {}
                }
                classes.parts.push(self.src.get(part.start_byte()..end)?);
            }
        }
        // The call's own class always differs, and `parts` has what counts.
        classes.names.retain(|n| !around.contains(n));
        Some(classes)
    }

    /// Whether the call is in `node`.
    fn is_around(&self, node: Node) -> bool {
        node.start_byte() <= self.list.start && self.list.end <= node.end_byte()
    }

    /// Adds the names on lines that differ between `was`, a node of `self`,
    /// and `now`, one of `side`.
    fn touched_in(
        &self,
        was: Node,
        side: &Side<'_, 'a>,
        now: Node,
        opts: &line::MergeOptions,
        names: &mut HashSet<&'a str>,
    ) -> Option<()> {
        let (old, new) = (
            self.src.get(was.byte_range())?,
            side.src.get(now.byte_range())?,
        );
        let hunks = line::diff_ranges(old, new, opts.diff_algorithm);
        // The line with the `(` is one the diff pairs up.
        let (old_row, new_row) = (self.row_in(was)?, side.row_in(now)?);
        let before = hunks.iter().take_while(|(a, _)| a.start <= old_row);
        let (a, b) = before.last().map_or((0, 0), |(a, b)| (a.end, b.end));
        if old_row < a || old_row - a + b != new_row {
            return None;
        }
        let (mut gone, mut new): (Vec<_>, Vec<_>) = hunks.into_iter().unzip();
        for (rows, node) in [(&mut gone, was), (&mut new, now)] {
            let first = node.start_position().row;
            rows.retain(|r| !r.is_empty());
            for r in rows {
                *r = r.start + first..r.end + first;
            }
        }
        self.names_on(was, &gone, names)?;
        side.names_on(now, &new, names)
    }

    /// The row of `node` that the call's list starts on.
    fn row_in(&self, node: Node) -> Option<usize> {
        let before = self.src.get(node.start_byte()..self.list.start)?;
        Some(before.matches('\n').count())
    }

    /// Adds the names of `top` on `rows`, sorted and not empty. A statement
    /// that is partly on them counts whole, as `x = f(` can be on the line
    /// above, and so does the head of a `for`, a `with` or the like. A function
    /// or class adds its own name when any of it is on them, or, when the call
    /// is in it, its signature or a decorator.
    fn names_on(
        &self,
        top: Node,
        rows: &[Range<usize>],
        names: &mut HashSet<&'a str>,
    ) -> Option<()> {
        let is_on = |node: Node| {
            let (first, last) = (node.start_position().row, node.end_position().row);
            let next = rows.partition_point(|r| r.end <= first);
            rows.get(next).is_some_and(|r| r.start <= last)
        };
        let mut work = vec![(top, false)];
        while let Some((node, whole)) = work.pop() {
            if node.byte_range() == self.list || !(whole || is_on(node)) {
                continue;
            }
            // It could stand for any name.
            if node.kind() == "wildcard_import" {
                return None;
            }
            names.extend(name_of(node, self.src)?);
            let children = named_children(node);
            let around = self.is_around(node);
            let definition = match node.kind() {
                "decorated_definition" => Some(node.child_by_field_name("definition")?),
                _ => is_definition(node).then_some(node),
            };
            if let Some(def) = definition {
                let own = |n: Node| n != def && !is_body(n);
                if !around || children.iter().any(|&n| own(n) && is_on(n)) {
                    names.extend(name_of(def.child_by_field_name("name")?, self.src)?);
                }
            }
            let head_on = if children.iter().any(|&n| is_body(n)) {
                // A signature or a class line is read line by line.
                !is_definition(node) && children.iter().any(|&n| !is_body(n) && is_on(n))
            } else {
                !around
                    && (node.kind().ends_with("_statement") || node.kind().ends_with("_parameter"))
            };
            work.extend(
                children
                    .into_iter()
                    .map(|n| (n, whole || (head_on && !is_body(n)))),
            );
        }
        Some(())
    }
}

fn is_definition(node: Node) -> bool {
    matches!(node.kind(), "function_definition" | "class_definition")
}

/// Whether `node`, in a compound statement, is a block of it or a clause that
/// has its own.
fn is_body(node: Node) -> bool {
    matches!(
        node.kind(),
        "block"
            | "elif_clause"
            | "else_clause"
            | "except_clause"
            | "except_group_clause"
            | "finally_clause"
            | "case_clause"
    )
}

/// The names of the entities that ours and theirs changed, whose own line can
/// be as it was. `Class.method` is two names.
fn changed_entities(lang: Language, files: [&str; 3]) -> Option<[HashSet<String>; 2]> {
    let [base, ours, theirs] = parse_entities_many(lang, files);
    let base = base.ok()?;
    let mut out = [HashSet::new(), HashSet::new()];
    for (changed, (src, side)) in out.iter_mut().zip([(files[1], ours), (files[2], theirs)]) {
        let side = side.ok()?;
        let mut texts = HashMap::<_, [Vec<&str>; 2]>::new();
        for (i, src, entities) in [(0, files[0], &base), (1, src, &side)] {
            for e in entities {
                if !matches!(e.kind, EntityKind::Interstitial | EntityKind::Import) {
                    let both = texts.entry(e.key()).or_default();
                    both.get_mut(i)?.push(src.get(e.span.clone())?);
                }
            }
        }
        for (key, [was, now]) in texts {
            if was != now {
                let parts = key.1.split(|c: char| !(c.is_alphanumeric() || c == '_'));
                changed.extend(parts.map(str::to_owned));
            }
        }
    }
    Some(out)
}
