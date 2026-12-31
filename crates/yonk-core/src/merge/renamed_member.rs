//! A member that one side renamed wherever the file uses it, while the other
//! side added code that uses the old name.
//!
//! ```csharp
//! void Select_related() => Check(e => e.Related);     // ours: e.Associate
//! void Select_related_int() => Check(e => e.Related.Int);  // theirs adds it
//! ```
//!
//! The type of `e` is in another file, so nothing here says that `Related` is
//! gone, and `unbound`, which looks for names that the file binds, finds
//! nothing. Git conflicts when the two edits touch, as they do when both are in
//! neighbouring methods. The entity merge sees two edits of two methods and
//! would be clean, so it has to look at the names.
//!
//! # The rule
//!
//! A member is a name behind a dot. Its use in the merge is a conflict when
//!
//! - base uses the member too, and one side doesn't have the name at all any
//!   more, in any role;
//! - that side wrote one new name in its place, unknown to base, behind the
//!   same receiver and in most of the places where base has the member; and
//! - git has a conflict there.
//!
//! The last part is because a side may move to another member of the same type
//! (`getRequest` to `getRequest2`) and the old one still works. In 21,894 files
//! that both sides changed, from the merges of six public projects, the rule
//! without it gave 19 conflicts where git is clean, and people had kept git's
//! text in 13. With it, it gave two, and people had kept the text in neither.
//!
//! A name of a module (`lib.old()` after `import * as lib`, a Go package) is
//! not a member here: `yonk check` follows the import and finds the use
//! (docs/ARCHITECTURE.md, "a rename against a new caller in another file").
//!
//! # What it doesn't see
//!
//! The same mistake where git is clean, a file that conflicts elsewhere (it
//! has no clean text to look at), a member the side also deleted uses of in
//! most places, and names in strings and comments.

use super::whole_conflict;
use crate::line::{self, diff_ranges, token_hunks};
use crate::parse::{parse_with_tree, Parsed};
use crate::Language;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use tree_sitter::Node;

/// A clean merge that got a conflict after all.
pub(super) struct Found {
    pub(super) text: String,
    pub(super) conflicts: usize,
    /// The names of the definitions with a use of the old name.
    pub(super) entities: HashSet<String>,
}

/// The clean merge `merged` of `texts` (`[base, ours, theirs]`) with a conflict
/// around the lines that use a member under the name the other side took from
/// it; `None` when there are no such lines. `git` gives both resolutions of
/// git's conflicts, or `None` when git is clean.
pub(super) fn check(
    lang: Language,
    texts: [&str; 3],
    parses: [&Parsed; 3],
    merged: &str,
    opts: &line::MergeOptions,
    git: impl FnOnce() -> Option<[String; 2]>,
) -> Option<Found> {
    let [base, ours, theirs] = texts;
    // Most merges stop here, before any tree is walked.
    let [had, has] = [base, merged].map(dotted);
    let gone = [ours, theirs].map(|side| {
        let left = dotted(side);
        let lost = had
            .iter()
            .filter(|n| has.contains(*n) && !left.contains(*n));
        lost.copied().collect::<HashSet<&str>>()
    });
    if gone.iter().all(HashSet::is_empty) {
        return None;
    }
    let before = leaves(parses[0].tree.root_node(), base);
    let names = [0, 1].map(|side| match gone[side].is_empty() {
        true => HashSet::new(),
        false => {
            let after = leaves(parses[side + 1].tree.root_node(), texts[side + 1]);
            renamed(&before, &after, &gone[side])
        }
    });
    if names.iter().all(HashSet::is_empty) {
        return None;
    }
    let git = git()?;
    let tree = parse_with_tree(lang, merged).ok()?;
    let after = leaves(tree.tree.root_node(), merged);
    let rows: Vec<&str> = merged.split_inclusive('\n').collect();
    // Git settled a line that both resolutions of its conflicts have.
    let count = |text: &str, row: &str| text.split_inclusive('\n').filter(|l| *l == row).count();
    let contested = |row: &str| git.iter().any(|pick| count(pick, row) < count(merged, row));
    let mut entities = HashSet::new();
    let mut blocks: Vec<Block> = Vec::new();
    for (side, names) in names.iter().enumerate() {
        let used: Vec<&Leaf> = after
            .iter()
            .filter(|l| l.member && names.contains(l.text))
            .filter(|l| rows.get(l.line).is_some_and(|row| contested(row)))
            .collect();
        if used.is_empty() {
            continue;
        }
        let text = texts[side + 1];
        let to_base = diff_ranges(base, text, opts.diff_algorithm);
        for (from, to) in diff_ranges(text, merged, opts.diff_algorithm) {
            let mut inside = used.iter().filter(|l| to.contains(&l.line)).peekable();
            if inside.peek().is_none() {
                continue;
            }
            for l in inside {
                let around = tree.entities.iter().filter(|e| e.span.contains(&l.at));
                entities.extend(around.map(|e| e.name.clone()));
            }
            blocks.push(Block {
                by_ours: side == 0,
                renamer: lines(text, &from),
                was: lines(base, &before_edit(&to_base, &from)),
                at: to,
            });
        }
    }
    if blocks.is_empty() {
        return None;
    }
    blocks.sort_by_key(|b| b.at.start);
    let mut out = String::with_capacity(merged.len() + 256 * blocks.len());
    let (mut from, mut conflicts) = (0, 0);
    for b in &blocks {
        // Both sides renamed a member that the other uses, on the same lines.
        if b.at.start < from {
            continue;
        }
        out.push_str(lines(merged, &(from..b.at.start)));
        from = b.at.end;
        conflicts += 1;
        let user = lines(merged, &b.at);
        let (ours, theirs) = match b.by_ours {
            true => (b.renamer, user),
            false => (user, b.renamer),
        };
        whole_conflict(&mut out, opts, b.was, ours, theirs);
    }
    out.push_str(lines(merged, &(from..rows.len())));
    Some(Found {
        text: out,
        conflicts,
        entities,
    })
}

/// Lines of the merge that become a conflict.
struct Block<'a> {
    at: Range<usize>,
    /// Ours renamed the member, theirs uses it.
    by_ours: bool,
    /// The lines of the side that renamed it, and of base.
    renamer: &'a str,
    was: &'a str,
}

/// The members among `gone` that a side renamed, by its tokens (`after`) and
/// those of base (`before`).
fn renamed<'a>(before: &[Leaf<'a>], after: &[Leaf], gone: &HashSet<&str>) -> HashSet<&'a str> {
    let [known, left] = [before, after].map(|v| {
        let names = v.iter().filter(|l| l.name).map(|l| l.text);
        names.collect::<HashSet<_>>()
    });
    let [was, is] = [before, after].map(|v| v.iter().map(|l| l.text).collect::<Vec<_>>());
    // The new names, and in how many places.
    let mut to: HashMap<&'a str, (HashSet<&str>, usize)> = HashMap::new();
    for (a, b) in token_hunks(&was, &is) {
        if a.len() != 1 || b.len() != 1 {
            continue;
        }
        let (old, new) = (&before[a.start], &after[b.start]);
        if old.member
            && new.member
            && gone.contains(old.text)
            && !left.contains(old.text)
            && receiver(before, a.start) == receiver(after, b.start)
        {
            let (names, places) = to.entry(old.text).or_default();
            names.insert(new.text);
            *places += 1;
        }
    }
    to.retain(|old, (new, places)| {
        let uses = before.iter().filter(|l| l.member && l.text == *old).count();
        new.len() == 1 && new.iter().all(|n| !known.contains(n)) && *places * 2 > uses
    });
    to.into_keys().collect()
}

/// The token before the dot of the member `v[i]`.
fn receiver<'a>(v: &[Leaf<'a>], i: usize) -> Option<&'a str> {
    v.get(i.checked_sub(2)?).map(|l| l.text)
}

/// One token of a file, comments left out.
struct Leaf<'a> {
    text: &'a str,
    at: usize,
    line: usize,
    /// An identifier of any sort.
    name: bool,
    /// A name behind a dot, outside imports.
    member: bool,
}

fn leaves<'a>(root: Node, src: &'a str) -> Vec<Leaf<'a>> {
    let mut out: Vec<Leaf> = Vec::new();
    let mut modules: HashSet<&str> = HashSet::new();
    let mut stack = vec![(root, false)];
    while let Some((node, import)) = stack.pop() {
        let kind = node.kind();
        if kind.contains("comment") {
            continue;
        }
        modules.extend(module_names(node, src));
        if node.child_count() > 0 {
            let import = import
                || kind.starts_with("import_")
                || matches!(
                    kind,
                    "using_directive" | "package_declaration" | "package_clause"
                );
            let from = stack.len();
            stack.extend(node.children(&mut node.walk()).map(|c| (c, import)));
            stack[from..].reverse();
            continue;
        }
        let text = src.get(node.byte_range()).unwrap_or("");
        if text.trim().is_empty() {
            continue;
        }
        let name = node.is_named() && kind.contains("identifier");
        let dot = out.last().is_some_and(|l| matches!(l.text, "." | "?."));
        out.push(Leaf {
            text,
            at: node.start_byte(),
            line: node.start_position().row,
            name,
            member: name && dot && !import,
        });
    }
    if !modules.is_empty() {
        for i in 2..out.len() {
            // `lib.x`, not `this.lib.x`; Python's `import a.b` gives `a.b.x`.
            let own = !matches!(i.checked_sub(3).map(|i| out[i].text), Some("." | "?."));
            let path = own || modules.contains(out[i.saturating_sub(4)].text);
            if out[i].member && path && modules.contains(out[i - 2].text) {
                out[i].member = false;
            }
        }
    }
    out
}

/// The names that `node`, if it is an import of whole modules, gives them:
/// `import * as lib`, `lib = require("lib")`, Python's `import lib`, or an
/// import of a Go package.
fn module_names<'a>(node: Node, src: &'a str) -> Vec<&'a str> {
    let text = |n: Node| src.get(n.byte_range()).unwrap_or("");
    let field = |name| node.child_by_field_name(name);
    match node.kind() {
        "namespace_import" => node.named_child(0).map(text).into_iter().collect(),
        "variable_declarator" => {
            let call = field("value").filter(|v| v.kind() == "call_expression");
            let function = call.and_then(|c| c.child_by_field_name("function"));
            let module = function.is_some_and(|f| text(f) == "require");
            let name = field("name").filter(|n| module && n.kind() == "identifier");
            name.map(text).into_iter().collect()
        }
        "import_statement" => {
            // Python's: `import a.b, c as d`. The names in TypeScript's are in
            // a clause.
            let mut cursor = node.walk();
            let names = node.children_by_field_name("name", &mut cursor);
            names
                .map(|n| text(n.child_by_field_name("alias").unwrap_or(n)))
                .flat_map(|n| n.split('.'))
                .collect()
        }
        "import_spec" => match (field("name"), field("path")) {
            (Some(name), _) => vec![text(name)],
            // The package's name is one of these, as a rule the last.
            (None, Some(path)) => text(path).trim_matches(['"', '`']).split('/').collect(),
            _ => Vec::new(),
        },
        _ => Vec::new(),
    }
}

/// The words right behind a dot, comments and strings included.
fn dotted(src: &str) -> HashSet<&str> {
    let word = |c: char| c.is_alphanumeric() || c == '_' || c == '$' || c == '#';
    src.match_indices('.')
        .filter_map(|(at, _)| {
            let rest = src[at + 1..].trim_start();
            let end = rest.find(|c| !word(c)).unwrap_or(rest.len());
            (end > 0).then(|| &rest[..end])
        })
        .collect()
}

/// The lines of base that became the lines `at` of a side, given the hunks
/// from base to that side. An edit that `at` only touches in part counts whole.
fn before_edit(hunks: &[(Range<usize>, Range<usize>)], at: &Range<usize>) -> Range<usize> {
    let (mut start, mut end) = (at.start, at.end);
    // How far the lines behind the hunks passed so far moved.
    let back = |line: usize, was: &Range<usize>, is: &Range<usize>| line - is.end + was.end;
    for (was, is) in hunks {
        if is.end <= at.start {
            start = back(at.start, was, is);
        } else if is.start <= at.start {
            start = was.start;
        }
        if is.end <= at.end {
            end = back(at.end, was, is);
        } else if is.start < at.end {
            end = was.end;
        }
    }
    start..end.max(start)
}

/// The lines `at` of `src`, as far as it has them.
fn lines<'a>(src: &'a str, at: &Range<usize>) -> &'a str {
    let offset = |line: usize| match line {
        0 => 0,
        n => src
            .match_indices('\n')
            .nth(n - 1)
            .map_or(src.len(), |(i, _)| i + 1),
    };
    &src[offset(at.start)..offset(at.end)]
}
