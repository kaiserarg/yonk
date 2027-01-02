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
//! - that side wrote a new name in its place, unknown to base, the same one in
//!   most of the places where base has the member, behind the same receiver; and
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
//! # Names in strings
//!
//! A query in a string has members too: the columns `[r].[Related]`,
//! `c["Related"]`, `` `related` `` and `r.related`. They follow the same rule,
//! apart from the names in code: a side can rename the property and keep the
//! column. In a string "in any role" is any word of any string, and in no code. A column
//! without quotes counts only behind the same table, since nothing else tells
//! `u.name` from `config.name`, and not at the end of a longer path: a test that
//! patches `"app.utils.cache.datetime"` names a module. A whole literal (`x["key"]` in code) is not a
//! column.
//!
//! # Overrides
//!
//! An added override has a name of its own, so [`super::renamed_override`] looks
//! at the words in it. The last part of the rule holds for it too.
//!
//! # Arguments
//!
//! A side can also replace a string that it gives to a function of the file, and
//! the other side add a call with the old one: [`super::outdated_argument`]. Git
//! has to conflict there as well.
//!
//! # Signatures
//!
//! A side can also keep a method's name and change its signature, and the other
//! side add a call the old way. When no name is outdated, [`changed_signature`]
//! looks for that, with the same conflicts of git.
//!
//! # What it doesn't see
//!
//! The same mistake where git is clean ([`outdated_uses`] finds it for `yonk
//! check`, which asks for a review), a file that conflicts elsewhere (it
//! has no clean text to look at), a member the side also deleted uses of in
//! most places, a column without quotes (`r.related`) whose name the side still
//! has behind a dot in code, other words in strings, and comments.

use super::outdated_argument;
use super::renamed_override::{outdated, Inherited};
use super::whole_conflict;
use crate::line::{self, diff_ranges, token_hunks};
use crate::parse::{parse_with_tree, Parsed};
use crate::Language;
use std::cell::LazyCell;
use std::collections::{HashMap, HashSet};
use std::ops::{Deref, Range};
use tree_sitter::{Node, Tree};

mod changed_signature;

/// A clean merge that got a conflict after all.
pub(super) struct Found {
    pub(super) text: String,
    pub(super) conflicts: usize,
    /// The names of the definitions with a use of the old name.
    pub(super) entities: HashSet<String>,
}

/// The clean merge `merged` of `texts` (`[base, ours, theirs]`) with a conflict
/// around the lines that use what the other side renamed, or else around the
/// calls of a method as it was ([`changed_signature`]); `None` when there are
/// no such lines. `git` gives both resolutions of git's conflicts, or `None`
/// when git is clean.
pub(super) fn check(
    lang: Language,
    texts: [&str; 3],
    parses: [&Parsed; 3],
    merged: &str,
    opts: &line::MergeOptions,
    git: impl FnOnce() -> Option<[String; 2]>,
) -> Option<Found> {
    // Both rules ask, and git merges once at most.
    let git = LazyCell::new(git);
    let git = || git.as_ref();
    old_names(lang, texts, parses, merged, opts, git)
        .or_else(|| changed_signature::check(lang, texts, parses, merged, opts, git))
}

/// The conflict around the lines that use a member, an override or an argument
/// under the name the other side took from it.
fn old_names<'g>(
    lang: Language,
    texts: [&str; 3],
    parses: [&Parsed; 3],
    merged: &str,
    opts: &line::MergeOptions,
    git: impl FnOnce() -> Option<&'g [String; 2]>,
) -> Option<Found> {
    let [base, ours, theirs] = texts;
    // Most merges stop here, before any tree is walked.
    let [had, has] = [base, merged].map(Words::of);
    let gone = [ours, theirs].map(|side| had.lost(&Words::of(side), &has));
    let overrides = outdated_overrides(lang, texts, parses);
    let roots = parses.map(|p| p.tree.root_node());
    let arguments = outdated_argument::outdated(roots, texts);
    let others = overrides.iter().any(|v| !v.is_empty()) || arguments.iter().any(|v| !v.is_empty());
    if gone.iter().all(Words::is_empty) && !others {
        return None;
    }
    let before = match gone.iter().all(Words::is_empty) {
        true => Vec::new(),
        false => leaves(parses[0].tree.root_node(), base),
    };
    let names = [0, 1].map(|side| match gone[side].is_empty() {
        true => HashMap::new(),
        false => {
            let after = leaves(parses[side + 1].tree.root_node(), texts[side + 1]);
            renamed(&before, &after, &gone[side])
        }
    });
    if names.iter().all(HashMap::is_empty) && !others {
        return None;
    }
    let git = git()?;
    let tree = parse_with_tree(lang, merged).ok()?;
    let after = leaves(tree.tree.root_node(), merged);
    let root = tree.tree.root_node();
    let places = [0, 1].map(|side| {
        let mut places = match overrides[side].is_empty() {
            true => Vec::new(),
            false => Inherited::of(root, merged).places(&overrides[side]),
        };
        if !arguments[side].is_empty() {
            places.extend(outdated_argument::places(root, merged, &arguments[side]));
        }
        places
    });
    let uses = [0, 1].map(|side| {
        let used = after.iter().filter(|l| {
            l.member
                .is_some_and(|m| names[side].contains_key(&(m, l.text)))
                || places[side].contains(&l.at)
        });
        used.map(|l| (l.line, l.at)).collect()
    });
    conflicts_around(texts, merged, &tree, opts, git, uses)
}

/// `merged` with a conflict around each of `uses`, the lines and bytes where
/// its text can't go with what ours (the first list) or theirs did; `None`
/// when git settled them all. `git` has both resolutions of git's conflicts.
fn conflicts_around(
    texts: [&str; 3],
    merged: &str,
    tree: &Parsed,
    opts: &line::MergeOptions,
    git: &[String; 2],
    uses: [Vec<(usize, usize)>; 2],
) -> Option<Found> {
    let base = texts[0];
    let rows: Vec<&str> = merged.split_inclusive('\n').collect();
    // Git settled a line that both resolutions of its conflicts have.
    let count = |text: &str, row: &str| text.split_inclusive('\n').filter(|l| *l == row).count();
    let contested = |row: &str| git.iter().any(|pick| count(pick, row) < count(merged, row));
    let mut entities = HashSet::new();
    let mut blocks: Vec<Block> = Vec::new();
    for (side, uses) in uses.iter().enumerate() {
        let used: Vec<(usize, usize)> = uses
            .iter()
            .copied()
            .filter(|(line, _)| rows.get(*line).is_some_and(|row| contested(row)))
            .collect();
        if used.is_empty() {
            continue;
        }
        let text = texts[side + 1];
        let to_base = diff_ranges(base, text, opts.diff_algorithm);
        for (from, to) in diff_ranges(text, merged, opts.diff_algorithm) {
            let mut inside = used.iter().filter(|u| to.contains(&u.0)).peekable();
            if inside.peek().is_none() {
                continue;
            }
            for (_, at) in inside {
                let around = tree.entities.iter().filter(|e| e.span.contains(at));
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

/// Uses in a merge of a member that one side renamed all over the file.
pub(crate) struct OutdatedUses<'a> {
    /// Ours renamed the member, theirs uses it.
    pub(crate) by_ours: bool,
    pub(crate) old: &'a str,
    pub(crate) new: &'a str,
    pub(crate) uses: usize,
}

/// The uses in `merged` of members that one side renamed, by the rule of this
/// module but for its last part: git may be clean. `texts` is `[base, ours,
/// theirs, merged]`, and `tree` gives the syntax tree of each. Nothing for a
/// rename that the merge dropped.
pub(crate) fn outdated_uses<'a, T: Deref<Target = Tree>>(
    texts: [&'a str; 4],
    tree: impl Fn(usize) -> Option<T>,
) -> Vec<OutdatedUses<'a>> {
    let [base, ours, theirs, merged] = texts;
    if ours == base || theirs == base || ours == theirs {
        return Vec::new();
    }
    // Most merges stop here, before any tree is walked.
    let [had, has] = [base, merged].map(Words::of);
    let gone = [ours, theirs].map(|side| had.lost(&Words::of(side), &has));
    if gone.iter().all(Words::is_empty) {
        return Vec::new();
    }
    let leaves = |v: usize| Some(leaves(tree(v)?.root_node(), texts[v]));
    let (Some(before), Some(result)) = (leaves(0), leaves(3)) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (side, gone) in gone.iter().enumerate().filter(|(_, g)| !g.is_empty()) {
        let Some(after) = leaves(side + 1) else {
            continue;
        };
        for ((member, old), new) in renamed(&before, &after, gone) {
            let count = |name: &str| {
                let same = |l: &&Leaf| l.member == Some(member) && l.text == name;
                result.iter().filter(same).count()
            };
            let uses = count(old);
            if uses > 0 && count(new) > 0 {
                out.push(OutdatedUses {
                    by_ours: side == 0,
                    old,
                    new,
                    uses,
                });
            }
        }
    }
    out
}

/// For each side, the overrides that the other side added under a word that
/// this side replaced in its own ([`renamed_override`](super::renamed_override)).
fn outdated_overrides<'a>(
    lang: Language,
    texts: [&'a str; 3],
    parses: [&Parsed; 3],
) -> [Vec<&'a str>; 2] {
    if !texts.iter().all(|src| Inherited::possible(lang, src)) {
        return [Vec::new(), Vec::new()];
    }
    let of = |i: usize| Inherited::of(parses[i].tree.root_node(), texts[i]);
    let [base, ours, theirs] = [of(0), of(1), of(2)];
    [
        outdated(&base, &ours, &theirs),
        outdated(&base, &theirs, &ours),
    ]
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

/// The members among `gone` that a side renamed, each with its new name, by the
/// side's tokens (`after`) and those of base (`before`).
fn renamed<'a, 'b>(
    before: &[Leaf<'a>],
    after: &[Leaf<'b>],
    gone: &Words,
) -> HashMap<(Member<'a>, &'a str), &'b str> {
    // The names in code, and the words in strings.
    let [known, left] = [before, after].map(|v| {
        let pick = |strings: bool| {
            let names = v.iter().filter(|l| if strings { l.word } else { l.name });
            names.map(|l| l.text).collect::<HashSet<_>>()
        };
        [pick(false), pick(true)]
    });
    let [was, is] = [before, after].map(|v| v.iter().map(|l| l.text).collect::<Vec<_>>());
    // The new names, each with its number of places.
    let mut to: HashMap<(Member<'a>, &'a str), HashMap<&'b str, usize>> = HashMap::new();
    for (a, b) in token_hunks(&was, &is) {
        if a.len() != 1 || b.len() != 1 {
            continue;
        }
        let (old, new) = (&before[a.start], &after[b.start]);
        let Some(member) = old.member.filter(|m| new.member == Some(*m)) else {
            continue;
        };
        if gone.has(member, old.text)
            && !left[member.in_string() as usize].contains(old.text)
            && receiver(before, a.start) == receiver(after, b.start)
        {
            let names = to.entry((member, old.text)).or_default();
            *names.entry(new.text).or_default() += 1;
        }
    }
    let name = |((member, old), new): (_, HashMap<&'b str, usize>)| {
        let same = |l: &&Leaf| l.member == Some(member) && l.text == old;
        let uses = before.iter().filter(same).count();
        let known = &known[member.in_string() as usize];
        // One name in most places. In a list that the side also reordered, the
        // diff pairs some of the names wrong.
        let (new, _) = new
            .into_iter()
            .find(|(n, places)| places * 2 > uses && !known.contains(n))?;
        Some(((member, old), new))
    };
    to.into_iter().filter_map(name).collect()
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
    /// A word of a string.
    word: bool,
    member: Option<Member<'a>>,
}

/// What makes a name a member.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Member<'a> {
    /// It is behind a dot in code, outside imports.
    Code,
    /// It is in quotes or brackets inside a string.
    Quoted,
    /// It is behind the only dot of a name inside a string, and this is before
    /// the dot.
    Column(&'a str),
}

impl Member<'_> {
    fn in_string(self) -> bool {
        self != Member::Code
    }
}

fn leaves<'a>(root: Node, src: &'a str) -> Vec<Leaf<'a>> {
    let mut out: Vec<Leaf> = Vec::new();
    let mut modules: HashSet<&str> = HashSet::new();
    let mut stack = vec![(root, false, None)];
    while let Some((node, import, string)) = stack.pop() {
        if let Some(end) = string {
            string_leaves(node, end, src, &mut out);
            continue;
        }
        let kind = node.kind();
        if kind.contains("comment") {
            continue;
        }
        modules.extend(module_names(node, src));
        // Python's `"a" f"{b}"` has its strings as children.
        if node.is_named() && kind.contains("string") && kind != "concatenated_string" {
            let from = stack.len();
            stack.extend(string_parts(node).map(|(n, end)| (n, import, end)));
            stack[from..].reverse();
            continue;
        }
        if node.child_count() > 0 {
            let import = import
                || kind.starts_with("import_")
                || matches!(
                    kind,
                    "using_directive" | "package_declaration" | "package_clause"
                );
            let from = stack.len();
            stack.extend(node.children(&mut node.walk()).map(|c| (c, import, None)));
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
            word: false,
            member: (name && dot && !import).then_some(Member::Code),
        });
    }
    if !modules.is_empty() {
        for i in 2..out.len() {
            // `lib.x`, not `this.lib.x`; Python's `import a.b` gives `a.b.x`.
            let own = !matches!(i.checked_sub(3).map(|i| out[i].text), Some("." | "?."));
            let path = own || modules.contains(out[i.saturating_sub(4)].text);
            let code = out[i].member == Some(Member::Code);
            if code && path && modules.contains(out[i - 2].text) {
                out[i].member = None;
            }
        }
    }
    out
}

/// The text of the string `node` between the code in it, each part as its
/// first node and the byte behind it, and that code, as a node without one.
fn string_parts(node: Node) -> impl Iterator<Item = (Node, Option<usize>)> {
    let code = |n: &Node| matches!(n.kind(), "interpolation" | "template_substitution");
    let mut parts: Vec<(Node, Option<usize>)> = Vec::new();
    let mut cursor = node.walk();
    if !node.children(&mut cursor).any(|c| code(&c)) {
        parts.push((node, Some(node.end_byte())));
        return parts.into_iter();
    }
    for child in node.children(&mut cursor) {
        match parts.last_mut() {
            _ if code(&child) => parts.push((child, None)),
            Some((_, Some(end))) => *end = child.end_byte(),
            _ => parts.push((child, Some(child.end_byte()))),
        }
    }
    parts.into_iter()
}

/// Adds the words and the other characters of a string to `out`, from the
/// start of `node` to the byte `end`.
fn string_leaves<'a>(node: Node, end: usize, src: &'a str, out: &mut Vec<Leaf<'a>>) {
    let text = src.get(node.start_byte()..end).unwrap_or("");
    let first = out.len();
    let mut line = node.start_position().row;
    let mut at = 0;
    while let Some(c) = text[at..].chars().next() {
        let rest = &text[at..];
        let end = rest.find(|c| !in_word(c)).unwrap_or(rest.len());
        let len = end.max(c.len_utf8());
        if c == '\n' {
            line += 1;
        } else if !c.is_whitespace() {
            out.push(Leaf {
                text: &rest[..len],
                at: node.start_byte() + at,
                line,
                name: false,
                word: end > 0,
                member: None,
            });
        }
        at += len;
    }
    // The string's own quotes, as in `@"name"` and `"""name"""`, make no column.
    let quote = |c: char| matches!(c, '"' | '\'' | '`');
    let prefix = text.trim_start_matches(|c: char| in_word(c) || c == '@');
    let body = match prefix.starts_with(quote) {
        true => node.start_byte() + text.len() - prefix.trim_start_matches(quote).len(),
        false => node.start_byte(),
    };
    for i in first + 1..out.len() {
        if out[i - 1].at < body {
            continue;
        }
        let starts = |c: char| !c.is_ascii_digit();
        if !out[i].word || !out[i].text.starts_with(starts) {
            continue;
        }
        let (open, next) = (out[i - 1].text, out.get(i + 1));
        // In `\"name\"` a backslash is before the second quote.
        let close = match next.map(|l| l.text) {
            Some("\\") => out.get(i + 2).map(|l| l.text),
            text => text,
        };
        out[i].member = match (open, close) {
            ("[", Some("]")) | ("\"", Some("\"")) | ("`", Some("`")) => Some(Member::Quoted),
            (".", _) if i > first + 1 && out[i - 2].word => {
                let path = i > first + 2 && out[i - 3].text == ".";
                (!path).then_some(Member::Column(out[i - 2].text))
            }
            _ => None,
        };
    }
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

fn in_word(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '$' | '#')
}

/// The words of a text that can be members, comments included.
struct Words<'a> {
    /// Right behind a dot.
    dotted: HashSet<&'a str>,
    /// Right behind a quote or a bracket.
    quoted: HashSet<&'a str>,
}

impl<'a> Words<'a> {
    fn of(src: &'a str) -> Self {
        let mut dotted = HashSet::new();
        let mut quoted = HashSet::new();
        for (at, open) in src.match_indices(['.', '[', '"', '`']) {
            let rest = src[at + 1..].trim_start();
            let end = rest.find(|c| !in_word(c)).unwrap_or(rest.len());
            if end > 0 {
                match open {
                    "." => dotted.insert(&rest[..end]),
                    _ => quoted.insert(&rest[..end]),
                };
            }
        }
        Self { dotted, quoted }
    }

    /// Those that `side` no longer has and the merge does.
    fn lost(&self, side: &Self, merged: &Self) -> Self {
        let lost = |had: &HashSet<&'a str>, left: &HashSet<&str>, has: &HashSet<&str>| {
            let lost = had
                .iter()
                .filter(|n| has.contains(*n) && !left.contains(*n));
            lost.copied().collect()
        };
        Self {
            dotted: lost(&self.dotted, &side.dotted, &merged.dotted),
            quoted: lost(&self.quoted, &side.quoted, &merged.quoted),
        }
    }

    fn is_empty(&self) -> bool {
        self.dotted.is_empty() && self.quoted.is_empty()
    }

    fn has(&self, member: Member, name: &str) -> bool {
        match member {
            Member::Quoted => self.quoted.contains(name),
            Member::Code | Member::Column(_) => self.dotted.contains(name),
        }
    }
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
