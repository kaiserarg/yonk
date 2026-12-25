//! Lists where the two sides changed different items on touching lines (bead
//! yonk-cw5k9.25). Whether such a merge is right depends on the rest of the
//! file, so [`with_files`] gets the three whole files, from `import_edits`:
//!
//! - A name one side removes from a parameter list can be one that the other
//!   side starts to pass in another unit.
//! - New lines can use a component or a function of the same file whose props
//!   or parameters the other side removed, renamed or made required. Even
//!   `<Undo />` and `isOff()`, which pass nothing, can break that way.
//!
//! [`independent`] refuses both. Two shapes merge:
//!
//! - both sides only removed items of one list, and different ones;
//! - in Python, one side made `NAME = [...]` a call `NAME = f(...)` of a
//!   function that takes any number of arguments, with the same strings in it,
//!   and the other side added strings.
//!
//! [`merge`] sees one unit only and declines every case. The cases that must
//! stay conflicts are in `tests/list_removals.rs` and `tests/touching_edits.rs`.

use std::collections::{HashMap, HashSet};
use std::ops::Range;

use tree_sitter::{Node, Tree};

use super::beside_statement::{join_regions, only};
use super::line;
use crate::parse::{named_children, parse_entities_many, parse_with_tree};
use crate::{EntityKind, Language};

pub(super) fn merge(
    _texts: [&str; 3],
    _kind: EntityKind,
    _opts: &line::MergeOptions,
    _lang: Language,
) -> Option<String> {
    None
}

/// Merge the unit `texts` (`[base, ours, theirs]`) of `files`, whose line
/// merge conflicts.
pub(super) fn with_files(
    texts: [&str; 3],
    opts: &line::MergeOptions,
    lang: Language,
    files: [&str; 3],
) -> Option<String> {
    if !matches!(
        lang,
        Language::TypeScript | Language::Tsx | Language::JavaScript | Language::Python
    ) {
        return None;
    }
    both_removed(texts, opts, lang, files).or_else(|| new_bracket(texts, opts, lang, files))
}

/// `src`'s tree, when it has no syntax error.
pub(super) fn parse(lang: Language, src: &str) -> Option<Tree> {
    let tree = parse_with_tree(lang, src).ok()?.tree;
    (!tree.root_node().has_error()).then_some(tree)
}

/// Whether `file` still parses with `merged` in place of its unit `unit`.
pub(super) fn fits(lang: Language, file: &str, unit: &str, merged: &str) -> bool {
    only(file, unit).is_some_and(|at| {
        let text = [&file[..at.start], merged, &file[at.end..]].concat();
        parse(lang, &text).is_some()
    })
}

/// The nodes whose children are the items of a list. Without enums, where an
/// item's value can depend on those before it.
const LISTS: &[&str] = &[
    // TypeScript and JavaScript
    "object_type",
    "interface_body",
    "formal_parameters",
    "object_pattern",
    "arguments",
    "array",
    "object",
    // Python
    "parameters",
    "argument_list",
    "list",
    "dictionary",
];

/// Both sides only removed items, and different ones, of one list.
fn both_removed(
    texts: [&str; 3],
    opts: &line::MergeOptions,
    lang: Language,
    files: [&str; 3],
) -> Option<String> {
    let mut tree = None;
    let merged = join_regions(texts, opts, |[base, ours, theirs]| {
        let lines: Vec<&str> = base.split_inclusive('\n').collect();
        let gone = [removed(&lines, ours)?, removed(&lines, theirs)?];
        let both = lines.iter().zip(&gone[0]).zip(&gone[1]);
        if both.clone().any(|((_, a), b)| *a && *b) {
            return None;
        }
        let tree = match &mut tree {
            Some(tree) => tree,
            none => none.insert(parse(lang, files[0])?),
        };
        // The base lines in the base file.
        let at = only(files[0], texts[0])?.start + only(texts[0], base)?.start;
        whole_items(tree, files[0], at, &lines, &gone)?;
        Some(
            both.filter(|((_, a), b)| !**a && !**b)
                .map(|((l, _), _)| *l)
                .collect(),
        )
    })?;
    (fits(lang, files[0], texts[0], &merged) && independent(lang, files, None, opts)?)
        .then_some(merged)
}

/// Which of `lines` (all different) `side` lacks, when it has nothing else and
/// lacks at least one.
fn removed(lines: &[&str], side: &str) -> Option<Vec<bool>> {
    let mut seen = HashSet::new();
    if !lines.iter().all(|l| seen.insert(l.trim())) {
        return None;
    }
    let mut kept = side.split_inclusive('\n').peekable();
    let gone: Vec<bool> = lines
        .iter()
        .map(|l| kept.next_if(|k| k == l).is_none())
        .collect();
    (kept.next().is_none() && gone.contains(&true)).then_some(gone)
}

/// Checks that each run of lines one side removed is whole items of one list,
/// the same one for every run, and that an item stays in it. `lines` start at
/// `at` in `src`.
fn whole_items(
    tree: &Tree,
    src: &str,
    at: usize,
    lines: &[&str],
    gone: &[Vec<bool>; 2],
) -> Option<()> {
    let mut list: Option<Node> = None;
    let mut items = 0;
    for gone in gone {
        let (mut start, mut run) = (at, None::<Range<usize>>);
        // One more line, which nobody removed, ends the last run.
        let after = [("", &false)];
        for (l, gone) in lines.iter().copied().zip(gone).chain(after) {
            let end = start + l.len();
            if *gone {
                run = Some(run.map_or(start, |r| r.start)..end);
            } else if let Some(run) = run.take() {
                let (node, n) = items_in(tree, src, &run)?;
                if list.is_some_and(|l| l != node) {
                    return None;
                }
                list = Some(node);
                items += n;
            }
            start = end;
        }
    }
    let all = named_children(list?);
    // `def f(a, *, b)`: without `b` the `*` is an error.
    let marks = ["keyword_separator", "positional_separator"];
    let stays = all.iter().filter(|n| n.kind() != "comment").count() > items;
    (stays && !all.iter().any(|n| marks.contains(&n.kind()))).then_some(())
}

/// The list that `run` holds whole items of, and how many. No comments: they
/// can belong to an item that stays.
fn items_in<'t>(tree: &'t Tree, src: &str, run: &Range<usize>) -> Option<(Node<'t>, usize)> {
    let text = src.get(run.clone())?;
    let start = run.start + (text.len() - text.trim_start().len());
    let text = text.trim();
    let text = text.strip_suffix([',', ';']).unwrap_or(text);
    let end = start + text.len();
    let mut node = tree.root_node().descendant_for_byte_range(start, end)?;
    while start <= node.start_byte() || node.end_byte() <= end {
        node = node.parent()?;
    }
    if !LISTS.contains(&node.kind()) {
        return None;
    }
    let found: Vec<Node> = named_children(node)
        .into_iter()
        .filter(|n| n.start_byte() < end && start < n.end_byte())
        .collect();
    let whole = found.first()?.start_byte() == start && found.last()?.end_byte() == end;
    (whole && found.iter().all(|n| n.kind() != "comment")).then_some((node, found.len()))
}

/// `NAME = [...]` in Python that one side made `NAME = f(...)` while the other
/// added strings to it.
fn new_bracket(
    texts: [&str; 3],
    opts: &line::MergeOptions,
    lang: Language,
    files: [&str; 3],
) -> Option<String> {
    if lang != Language::Python {
        return None;
    }
    let [base, ours, theirs] = texts.map(|t| Assigned::read(lang, t));
    let (base, ours, theirs) = (base?, ours?, theirs?);
    let (wrapper, adder, wrapped) = match (ours.callee, theirs.callee) {
        (Some(f), None) => (&ours, &theirs, (f, files[1])),
        (None, Some(f)) => (&theirs, &ours, (f, files[2])),
        _ => return None,
    };
    if base.callee.is_some()
        || wrapper.items != base.items
        || wrapper.inner != base.inner
        || (wrapper.name, wrapper.after) != (base.name, base.after)
        || (adder.before, adder.after) != (base.before, base.after)
        || wrapper.before.trim_start().strip_suffix(wrapped.0) != Some(base.before.trim_start())
    {
        return None;
    }
    // New strings on new lines, and nothing else.
    let mut rest = adder.items.iter().peekable();
    let kept = base.items.iter().all(|b| rest.by_ref().any(|a| a == b));
    let mut lines = adder.inner.split_inclusive('\n');
    let in_place = base
        .inner
        .split_inclusive('\n')
        .all(|b| lines.by_ref().any(|a| a == b));
    let unique: HashSet<&str> = adder.items.iter().copied().collect();
    if !kept || !in_place || unique.len() != adder.items.len() {
        return None;
    }
    if !takes_any(&parse(lang, wrapped.1)?, wrapped.1, wrapped.0)? {
        return None;
    }
    let merged = [wrapper.before, "(", adder.inner, ")", wrapper.after].concat();
    // The wrapping side's own lines name it; the other only made it longer.
    (fits(lang, files[0], texts[0], &merged) && independent(lang, files, Some(base.name), opts)?)
        .then_some(merged)
}

/// `NAME = [strings]` or `NAME = f(strings)`, alone in its text.
struct Assigned<'a> {
    name: &'a str,
    callee: Option<&'a str>,
    /// The text up to the opening bracket, between the two, and after.
    before: &'a str,
    inner: &'a str,
    after: &'a str,
    items: Vec<&'a str>,
}

impl<'a> Assigned<'a> {
    fn read(lang: Language, src: &'a str) -> Option<Self> {
        let tree = parse(lang, src)?;
        let mut found = named_children(tree.root_node());
        found.retain(|n| n.kind() != "comment");
        let [statement] = found[..] else {
            return None;
        };
        let [assignment] = named_children(statement)[..] else {
            return None;
        };
        if assignment.kind() != "assignment" || assignment.child_by_field_name("type").is_some() {
            return None;
        }
        let text = |n: Node| src.get(n.byte_range());
        let left = assignment.child_by_field_name("left")?;
        let right = assignment.child_by_field_name("right")?;
        let (callee, list) = match right.kind() {
            "list" => (None, right),
            "call" => {
                let f = right.child_by_field_name("function")?;
                (f.kind() == "identifier").then_some(())?;
                (Some(text(f)?), right.child_by_field_name("arguments")?)
            }
            _ => return None,
        };
        // Not `f(x for x in y)`.
        if left.kind() != "identifier" || !matches!(list.kind(), "list" | "argument_list") {
            return None;
        }
        let items = named_children(list)
            .into_iter()
            .map(|n| {
                let plain = n.kind() == "string"
                    && named_children(n)
                        .iter()
                        .all(|p| p.kind() != "interpolation");
                plain.then(|| text(n))?
            })
            .collect::<Option<_>>()?;
        let (start, end) = (list.start_byte(), list.end_byte());
        Some(Self {
            name: text(left)?,
            callee,
            before: src.get(..start)?,
            inner: src.get(start + 1..end.checked_sub(1)?)?,
            after: src.get(end..)?,
            items,
        })
    }
}

/// Whether `f` is a top-level `def f(*args)` without other parameters or a
/// decorator, and the file only calls it otherwise.
fn takes_any(tree: &Tree, src: &str, f: &str) -> Option<bool> {
    let mut defined = 0;
    let mut work = vec![tree.root_node()];
    while let Some(node) = work.pop() {
        work.extend(named_children(node));
        if node.kind() != "identifier" || src.get(node.byte_range())? != f {
            continue;
        }
        let parent = node.parent()?;
        match parent.kind() {
            "call" if parent.child_by_field_name("function") == Some(node) => {}
            "function_definition" if parent.child_by_field_name("name") == Some(node) => {
                let [only] = named_children(parent.child_by_field_name("parameters")?)[..] else {
                    return Some(false);
                };
                let splat = match only.kind() {
                    "typed_parameter" => *named_children(only).first()?,
                    _ => only,
                };
                if splat.kind() != "list_splat_pattern" || parent.parent()?.kind() != "module" {
                    return Some(false);
                }
                defined += 1;
            }
            _ => return Some(false),
        }
    }
    Some(defined == 1)
}

/// Whether neither side's new lines use a name that the other side touched,
/// anywhere in the file: one on a line it inserted or deleted, or an entity
/// it changed, whose name need not be on such a line. `grown` is an entity
/// that may be used in spite of its change. `None` when a file doesn't parse.
pub(super) fn independent(
    lang: Language,
    files: [&str; 3],
    grown: Option<&str>,
    opts: &line::MergeOptions,
) -> Option<bool> {
    // One kind of line ending in all three.
    let ends = files.map(|f| (f.matches("\r\n").count(), f.matches('\n').count()));
    if !(ends.iter().all(|e| e.0 == 0) || ends.iter().all(|e| e.0 == e.1)) {
        return Some(false);
    }
    let [base, ours, theirs] = files;
    let base_names = Names::read(lang, base)?;
    let [old, new_ours, new_theirs] = parse_entities_many(lang, files);
    let old = old.ok()?;
    let mut sides = Vec::with_capacity(2);
    for (side, entities) in [(ours, new_ours), (theirs, new_theirs)] {
        let (mut gone, mut new) = (Vec::new(), Vec::new());
        for (a, b) in line::diff_ranges(base, side, opts.diff_algorithm) {
            gone.push(a);
            new.push(b);
        }
        let names = Names::read(lang, side)?;
        let new = names.on(&new);
        let mut touched = base_names.on(&gone);
        touched.extend(&new);
        let mut changed = HashSet::new();
        let mut was = HashMap::new();
        for e in &old {
            was.entry(e.key())
                .or_insert_with(Vec::new)
                .push(base.get(e.span.clone())?);
        }
        let mut now = HashMap::new();
        let entities = entities.ok()?;
        for e in &entities {
            now.entry(e.key())
                .or_insert_with(Vec::new)
                .push(side.get(e.span.clone())?);
        }
        let loose = [EntityKind::Interstitial, EntityKind::Import];
        for key in was.keys().chain(now.keys()) {
            if !loose.contains(&key.0) && was.get(key) != now.get(key) {
                // `Class.method`: the parts are names of their own.
                let parts = key
                    .1
                    .split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'));
                changed.extend(parts.filter(|p| Some(*p) != grown).map(str::to_owned));
            }
        }
        sides.push((new, touched, changed));
    }
    let clash = [(0, 1), (1, 0)].iter().any(|(user, other)| {
        let (_, touched, changed) = &sides[*other];
        let mut new = sides[*user].0.iter();
        new.any(|n| touched.contains(n) || changed.contains(*n))
    });
    Some(!clash)
}

/// Every name in a file, with its line. Also strings that are just a name: a
/// key can be read as `x['key']`.
struct Names<'a>(Vec<(usize, &'a str)>);

impl<'a> Names<'a> {
    fn read(lang: Language, src: &'a str) -> Option<Self> {
        let tree = parse(lang, src)?;
        let mut out = Vec::new();
        let mut work = vec![tree.root_node()];
        while let Some(node) = work.pop() {
            work.extend(named_children(node));
            let kind = node.kind();
            let string = matches!(kind, "string_fragment" | "string_content");
            if !string && !kind.contains("identifier") {
                continue;
            }
            let text = src.get(node.byte_range())?;
            // `\u0061` is `a`.
            if !string && text.contains('\\') {
                return None;
            }
            if text
                .chars()
                .all(|c| c.is_alphanumeric() || c == '_' || c == '$')
            {
                out.push((node.start_position().row, text));
            }
        }
        out.sort_unstable();
        Some(Self(out))
    }

    /// The names on `lines`, ranges of line numbers.
    fn on(&self, lines: &[Range<usize>]) -> HashSet<&'a str> {
        let on = |r: &Range<usize>| {
            let at = |row| self.0.partition_point(|n| n.0 < row);
            &self.0[at(r.start)..at(r.end)]
        };
        lines.iter().flat_map(on).map(|n| n.1).collect()
    }
}
