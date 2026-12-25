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
//! This is also the only place that is handed the whole files for every kind
//! of unit, so it passes the units that are no imports on to the rules that
//! need them.

use super::beside_statement::{self, join_regions};
use super::{line, list_removals, mentions};
use crate::parse::{parse_entities_many, parse_with_tree};
use crate::{EntityKind, Language};
use std::collections::{HashMap, HashSet};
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
    let (b, o, t) = (base.meanings(), ours.meanings(), theirs.meanings());
    let want: HashSet<Meaning> = b
        .iter()
        .filter(|m| o.contains(m) && t.contains(m))
        .chain(o.difference(&b))
        .chain(t.difference(&b))
        .copied()
        .collect();
    (Block::read(lang, &text)?.meanings() == want).then_some(text)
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
                "import_statement" => Some(Stmt::read(node, text)?),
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
}

/// One `import ... from '...'` statement.
struct Stmt<'a> {
    range: Range<usize>,
    /// Where the module path is, without its quotes.
    path_at: Range<usize>,
    path: &'a str,
    /// `import type ...`.
    typed: bool,
    /// Sorted, never empty.
    bindings: Vec<Binding<'a>>,
}

impl<'a> Stmt<'a> {
    /// `None` for every form this module does not know to be safe.
    fn read(node: Node, src: &'a str) -> Option<Self> {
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
struct Meaning<'a> {
    local: &'a str,
    path: &'a str,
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
            }),
            "namespace_import" => {
                for n in children(child) {
                    match n.kind() {
                        "*" | "as" => {}
                        "identifier" => out.push(Binding {
                            local: text(n)?,
                            imported: "*",
                            typed: false,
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
                "import_statement" => stmts.push(Stmt::read(node, text)?),
                "comment" => {}
                _ => return None,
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
