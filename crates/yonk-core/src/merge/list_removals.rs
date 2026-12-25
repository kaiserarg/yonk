//! A JSX child that one side put under a condition, next to a child that the
//! other side added.
//!
//! ```tsx
//! {edit(id)}             // base
//!
//! <Undo />               // one side: more children, and a condition
//! {!compact && edit(id)}
//!
//! {edit(id)}             // the other side: one more child
//! <History />
//! ```
//!
//! The line merge sees two edits that touch. The child is still there, on the
//! line nearest to the new one, so the order is known: the first side's
//! children, then the other side's (or the other way round for one added
//! above).
//!
//! Only that shape merges. The child is one `{E}` on lines of its own, `E` is
//! in both sides as often as in base, and its neighbours and its parent's
//! opening tag are the same in all versions. A comment or text among the
//! changed lines, or anything else that is not understood, is declined. So is:
//!
//! - an element, a call or a text both sides add, also when only one of them
//!   puts it under a condition (see [`Version::things`]);
//! - elements both sides add with the same tag name or the same `key`,
//!   whatever else they hold (see [`Version::added_tags`]). A moved element is
//!   not an added one;
//! - a name in one side's new lines that the other side removed, renamed or
//!   declared anew in this unit (see [`names_hold`]). Constants, imports and
//!   types from outside the unit are checked on the merged file, as for every
//!   merge. Props, parameters, object keys and enum members are not: they can
//!   be declared anywhere in the file, and this rule sees one unit, so it
//!   can't tell whether the other side removed one. Hence the next points;
//! - a property read or a call with arguments in one side's new lines, unless
//!   the other side has the same one, of the same thing (see [`reads_hold`]);
//! - an attribute, a spread or children that one side's new lines give to a
//!   component, unless the other side gives the same component the same (see
//!   [`props_hold`]);
//! - an object or an array in one side's new lines that is not part of such a
//!   call or attribute: it can be passed on from there;
//! - a name in one side's new lines that base declares, or has as a property,
//!   on a line the other side changed (see [`Version::names_on`]);
//! - a merged unit that declares a name twice in one scope, also when a side
//!   already did (see [`Version::declares_twice`]).
//!
//! Names one side removes from a list (a destructured parameter and its type)
//! are not merged here. Whether the other side starts to use such a name can
//! only be read from the whole files, and this rule is given one unit.

use super::line;
use crate::parse::{named_children, parse_with_tree};
use crate::{EntityKind, Language};
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use tree_sitter::{Node, Tree};

pub(super) fn merge(
    texts: [&str; 3],
    kind: EntityKind,
    opts: &line::MergeOptions,
    lang: Language,
) -> Option<String> {
    if kind != EntityKind::Function
        || !matches!(lang, Language::Tsx | Language::JavaScript)
        || texts.iter().any(|t| t.contains('\r'))
    {
        return None;
    }
    let [b, o, t] = texts;
    if above(b) != above(o) || above(b) != above(t) {
        return None;
    }
    // Before anything is parsed: some hunks must touch the way the rule needs.
    let ours = line::diff_ranges(b, o, opts.diff_algorithm);
    let theirs = line::diff_ranges(b, t, opts.diff_algorithm);
    let as_is = pairs(&ours, &theirs);
    let swapped = pairs(&theirs, &ours);
    if as_is.is_none() && swapped.is_none() {
        return None;
    }
    let [b, o, t] = [
        Version::new(lang, b)?,
        Version::new(lang, o)?,
        Version::new(lang, t)?,
    ];
    let try_role = |rewriter, adder, found: Option<Vec<Pair>>| {
        let found = found?;
        found
            .iter()
            .all(|pair| ordered(&b, rewriter, adder, pair).is_some())
            .then_some(())
    };
    // The text is the same whichever side has which role.
    try_role(&o, &t, as_is).or_else(|| try_role(&t, &o, swapped))?;
    let sides = [(&o, &*ours), (&t, &*theirs)];
    let [ours_new, theirs_new] = [o.inside(&ours)?, t.inside(&theirs)?];
    if !o.things(&ours_new)?.is_disjoint(&t.things(&theirs_new)?) {
        return None;
    }
    let [ours_added, theirs_added] = [o.added_tags(&b)?, t.added_tags(&b)?];
    if !ours_added.is_disjoint(&theirs_added) {
        return None;
    }
    if o.uses_any(&ours_new, &b.names_on(&theirs)?)?
        || t.uses_any(&theirs_new, &b.names_on(&ours)?)?
    {
        return None;
    }
    let (text, moved) = apply(&b, sides)?;
    let merged = Version::new(lang, &text)?;
    if merged.declares_twice()? {
        return None;
    }
    let hold = names_hold(&b, &o, &t, &merged, &ours_new, &moved[0])?
        && names_hold(&b, &t, &o, &merged, &theirs_new, &moved[1])?
        && reads_hold(&b, &o, &t, &ours)?
        && reads_hold(&b, &t, &o, &theirs)?
        && props_hold(&b, &o, &t, &ours)?
        && props_hold(&b, &t, &o, &theirs)?;
    hold.then_some(text)
}

/// The lines of base and what one side made of them.
type Hunk = (Range<usize>, Range<usize>);

/// A rewrite and an insertion that touch.
struct Pair {
    rewrite: Hunk,
    insertion: Hunk,
}

/// The hunks of `rewriter` and `adder` that touch: `None` unless there are
/// some, each is in one pair only, and each pair is a rewrite with a pure
/// insertion right before or after it.
fn pairs(rewriter: &[Hunk], adder: &[Hunk]) -> Option<Vec<Pair>> {
    let mut found = Vec::new();
    let mut used = HashSet::new();
    for r in rewriter {
        let touching = adder
            .iter()
            .enumerate()
            .filter(|(_, a)| r.0.start <= a.0.end && a.0.start <= r.0.end);
        for (n, (j, a)) in touching.enumerate() {
            let beside = a.0.start == r.0.start || a.0.start == r.0.end;
            let fits = a.0.is_empty() && beside && !r.0.is_empty() && !r.1.is_empty();
            if n > 0 || !fits || !used.insert(j) {
                return None;
            }
            found.push(Pair {
                rewrite: (*r).clone(),
                insertion: (*a).clone(),
            });
        }
    }
    (!found.is_empty()).then_some(found)
}

/// The end of the block above, which a unit can start with.
fn above(text: &str) -> &str {
    let rest = text.trim_start_matches(|c: char| c.is_whitespace() || "})];,".contains(c));
    text.get(..text.len() - rest.len()).unwrap_or_default()
}

/// The tree of a unit without what is [`above`] it, at the offsets of `text`.
fn parse(lang: Language, text: &str) -> Option<Tree> {
    let above = above(text).len();
    let code = " ".repeat(above) + text.get(above..)?;
    Some(parse_with_tree(lang, &code).ok()?.tree)
}

/// One version of the unit.
struct Version<'a> {
    text: &'a str,
    tree: Tree,
    /// The byte offset of each line, and of the end of the text.
    starts: Vec<usize>,
}

impl<'a> Version<'a> {
    fn new(lang: Language, text: &'a str) -> Option<Self> {
        let tree = parse(lang, text)?;
        let mut starts = vec![0];
        for line in text.split_inclusive('\n') {
            starts.push(starts.last()? + line.len());
        }
        Some(Version { text, tree, starts })
    }

    /// The text of `lines`.
    fn lines(&self, lines: &Range<usize>) -> Option<&'a str> {
        self.text.get(self.bytes(lines)?)
    }

    fn of(&self, node: Node) -> Option<&'a str> {
        self.text.get(node.byte_range())
    }

    /// The JSX children that fill `lines`: whole ones, with nothing else but
    /// white space, and no comment inside.
    fn children(&self, lines: &Range<usize>) -> Option<Children<'_>> {
        let text = self.lines(lines)?;
        let start = self.starts.get(lines.start)? + (text.len() - text.trim_start().len());
        let end = start + text.trim().len();
        if start == end {
            return None;
        }
        let mut node = self
            .tree
            .root_node()
            .descendant_for_byte_range(start, end)?;
        loop {
            if node.kind() == "jsx_element" {
                if let Some(found) = self.children_of(node, start..end) {
                    return Some(found);
                }
            }
            node = node.parent()?;
        }
    }

    fn children_of<'t>(&self, parent: Node<'t>, span: Range<usize>) -> Option<Children<'t>> {
        let open = parent.child_by_field_name("open_tag")?;
        let close = parent.child_by_field_name("close_tag")?;
        let mut all = Vec::new();
        for child in named_children(parent) {
            let blank = child.kind() == "jsx_text" && self.of(child)?.trim().is_empty();
            if !blank && child != open && child != close {
                all.push(child);
            }
        }
        let first = all.iter().position(|c| c.start_byte() == span.start)?;
        let last = all.iter().position(|c| c.end_byte() == span.end)?;
        let nodes = all.get(first..=last)?.to_vec();
        let plain = |n: &Node| {
            matches!(
                n.kind(),
                "jsx_element" | "jsx_self_closing_element" | "jsx_expression"
            ) && !has_comment(*n)
        };
        nodes.iter().all(plain).then(|| Children {
            open,
            before: first.checked_sub(1).and_then(|i| all.get(i)).copied(),
            after: all.get(last + 1).copied(),
            nodes,
        })
    }

    /// Where these children stand: the parent's opening tag and the children
    /// before and after them.
    fn place(&self, c: &Children) -> Option<[Option<&'a str>; 3]> {
        let text = |n: Option<Node>| match n {
            Some(n) => self.of(n).map(Some),
            None => Some(None),
        };
        Some([text(Some(c.open))?, text(c.before)?, text(c.after)?])
    }

    /// The bytes of `lines`.
    fn bytes(&self, lines: &Range<usize>) -> Option<Range<usize>> {
        Some(*self.starts.get(lines.start)?..*self.starts.get(lines.end)?)
    }

    /// The nodes that lie wholly in the new lines of `hunks`.
    fn inside(&self, hunks: &[Hunk]) -> Option<Vec<Node<'_>>> {
        let new: Option<Vec<_>> = hunks.iter().map(|h| self.bytes(&h.1)).collect();
        let new = new?;
        let mut found = Vec::new();
        let mut todo = vec![self.tree.root_node()];
        while let Some(node) = todo.pop() {
            let at = node.byte_range();
            if !new.iter().any(|r| r.start < at.end && at.start < r.end) {
                continue;
            }
            if new.iter().any(|r| r.start <= at.start && at.end <= r.end) {
                found.push(node);
            }
            todo.extend(named_children(node));
        }
        Some(found)
    }

    /// The nodes that lie at least partly in the new lines of `hunks`.
    fn touched(&self, hunks: &[Hunk]) -> Option<Vec<Node<'_>>> {
        let new: Option<Vec<_>> = hunks.iter().map(|h| self.bytes(&h.1)).collect();
        let new = new?;
        let mut found = self.nodes();
        found.retain(|n| {
            new.iter()
                .any(|r| r.start < n.end_byte() && n.start_byte() < r.end)
        });
        Some(found)
    }

    /// What `nodes` put on the page or call, white space aside: tags, texts,
    /// calls, and what a `{..}` child shows whatever its conditions are (for a
    /// call also the function alone, so other arguments don't tell two apart).
    fn things(&self, nodes: &[Node]) -> Option<HashSet<String>> {
        let mut found = HashSet::new();
        let mut add = |mark: &str, text: &str| {
            let text: String = text.split_whitespace().collect();
            if !text.is_empty() {
                found.insert(format!("{mark}{text}"));
            }
        };
        for node in nodes {
            match node.kind() {
                "jsx_self_closing_element" | "jsx_opening_element" => {
                    let text = self.of(*node)?.trim_start_matches('<');
                    add("<", text.trim_end_matches('>').trim_end_matches('/'));
                }
                "jsx_text" => add(">", self.of(*node)?),
                "call_expression" | "new_expression" => add("", self.of(*node)?),
                "jsx_expression" if node.parent().is_some_and(|p| p.kind() == "jsx_element") => {
                    for shown in shown(*node) {
                        add("", self.of(shown)?);
                        if let Some(function) = shown.child_by_field_name("function") {
                            add("()", self.of(function)?);
                        }
                    }
                }
                _ => {}
            }
        }
        Some(found)
    }

    /// The tag names and `key`s of the elements that this version has more
    /// often than `b`, anywhere in the unit and under any condition.
    fn added_tags(&self, b: &Version) -> Option<HashSet<String>> {
        let (was, now) = (b.tags()?, self.tags()?);
        let mut found = HashSet::new();
        for (text, nodes) in now {
            if nodes.len() <= was.get(&text).map_or(0, Vec::len) {
                continue;
            }
            // The same text, so the same name and key.
            let tag = nodes.first()?;
            // A fragment has no name.
            let Some(name) = tag.child_by_field_name("name") else {
                continue;
            };
            found.insert(format!("<{}", squeezed(self.of(name)?, "")));
            for attribute in named_children(*tag) {
                if attribute.kind() != "jsx_attribute" {
                    continue;
                }
                if let [name, value] = named_children(attribute)[..] {
                    if self.of(name)? == "key" {
                        let value = squeezed(self.of(value)?, "{}\"'`");
                        found.insert(format!("key {value}"));
                    }
                }
            }
        }
        Some(found)
    }

    /// The opening tags of all elements, by their text.
    fn tags(&self) -> Option<HashMap<String, Vec<Node<'_>>>> {
        let mut found: HashMap<_, Vec<_>> = HashMap::new();
        let mut todo = vec![self.tree.root_node()];
        while let Some(node) = todo.pop() {
            if matches!(
                node.kind(),
                "jsx_opening_element" | "jsx_self_closing_element"
            ) {
                let text = squeezed(self.of(node)?, "<>/");
                found.entry(text).or_default().push(node);
            }
            todo.extend(named_children(node));
        }
        Some(found)
    }

    /// The names that this version, base, declares or has as a property on
    /// the lines that `hunks` replace. The other side may have removed them,
    /// even where it adds the name again as something else.
    fn names_on(&self, hunks: &[Hunk]) -> Option<HashSet<&'a str>> {
        let old: Option<Vec<_>> = hunks.iter().map(|h| self.bytes(&h.0)).collect();
        let old = old?;
        // By the place of the name: its declaration can span more lines.
        let on = |n: &Node| {
            old.iter()
                .any(|r| r.start <= n.start_byte() && n.end_byte() <= r.end)
        };
        let mut found = HashSet::new();
        let mut todo = vec![self.tree.root_node()];
        while let Some(node) = todo.pop() {
            let parent = node.parent().map_or("", |p| p.kind());
            let property = match node.kind() {
                "property_identifier" => parent != "jsx_attribute",
                "shorthand_property_identifier" | "shorthand_property_identifier_pattern" => true,
                "string" => matches!(parent, "pair" | "pair_pattern" | "property_signature"),
                _ => false,
            };
            if property && on(&node) {
                found.insert(unquoted(self.of(node)?));
            }
            if let Some((_, names)) = declaration(node) {
                for name in names.into_iter().filter(on) {
                    found.insert(self.of(name)?);
                }
            }
            todo.extend(named_children(node));
        }
        Some(found)
    }

    /// Whether `nodes` use one of `names`, also as a string (`x['a']`,
    /// `'a' in x`, `has(x, 'a')`).
    fn uses_any(&self, nodes: &[Node], names: &HashSet<&str>) -> Option<bool> {
        for node in nodes {
            let quoted = matches!(node.kind(), "string" | "template_string");
            if (quoted || is_name(*node)) && names.contains(unquoted(self.of(*node)?)) {
                return Some(true);
            }
        }
        Some(false)
    }

    /// Whether a scope declares a name twice, a parameter and the body of its
    /// function being one scope, or a `var` has the name of any other
    /// declaration.
    fn declares_twice(&self) -> Option<bool> {
        let mut found = HashSet::new();
        // Whether a name is declared by a `var`.
        let mut by_var: HashMap<&str, bool> = HashMap::new();
        let mut todo = vec![self.tree.root_node()];
        while let Some(node) = todo.pop() {
            if let Some((scope, names)) = declaration(node) {
                let scope = match scope.parent() {
                    Some(p) if scope.kind() == "statement_block" && has_parameters(p) => p,
                    _ => scope,
                };
                let var = match node.kind() {
                    "variable_declarator" => node.parent()?.kind() == "variable_declaration",
                    "for_in_statement" => node.child_by_field_name("kind")?.kind() == "var",
                    _ => false,
                };
                for name in names {
                    let name = self.of(name)?;
                    let other = by_var.insert(name, var);
                    if !found.insert((scope.id(), name)) || other.is_some_and(|v| v || var) {
                        return Some(true);
                    }
                }
            }
            todo.extend(named_children(node));
        }
        Some(false)
    }

    /// How often each name stands in the code, as whatever kind of name.
    fn names(&self) -> Option<HashMap<&'a str, usize>> {
        let mut found = HashMap::new();
        let mut todo = vec![self.tree.root_node()];
        while let Some(node) = todo.pop() {
            if is_name(node) {
                *found.entry(self.of(node)?).or_insert(0) += 1;
            }
            todo.extend(named_children(node));
        }
        Some(found)
    }

    /// The names declared in the unit: for each scope (a node id) and name,
    /// where its first declaration starts.
    fn declared(&self) -> Option<Declared<'a>> {
        let mut found = Declared::new();
        let mut todo = vec![self.tree.root_node()];
        while let Some(node) = todo.pop() {
            if let Some((scope, names)) = declaration(node) {
                for name in names {
                    let first = found
                        .entry((scope.id(), self.of(name)?))
                        .or_insert(name.start_byte());
                    *first = name.start_byte().min(*first);
                }
            }
            todo.extend(named_children(node));
        }
        Some(found)
    }

    /// The declaration that the name `node` means: the kinds of the nodes from
    /// it up to the scope that declares it, and whether that is before it.
    /// `Some(None)` for a name from outside the unit.
    fn meaning(&self, node: Node, declared: &Declared) -> Option<Option<Meaning>> {
        let name = self.of(node)?;
        let mut path = Vec::new();
        let mut up = Some(node);
        while let Some(scope) = up {
            path.push(scope.kind());
            if let Some(at) = declared.get(&(scope.id(), name)) {
                return Some(Some((path, *at <= node.start_byte())));
            }
            up = scope.parent();
        }
        Some(None)
    }

    /// All nodes of the unit.
    fn nodes(&self) -> Vec<Node<'_>> {
        let mut found = vec![self.tree.root_node()];
        let mut at = 0;
        while let Some(node) = found.get(at).copied() {
            found.extend(named_children(node));
            at += 1;
        }
        found
    }

    /// Where the name `node` is declared: outside the unit, in its outermost
    /// function or beside that. `None` for a name of an inner scope, which can
    /// be another thing each time.
    fn level(&self, node: Node, declared: &Declared) -> Option<Level> {
        let name = self.of(node)?;
        let mut up = Some(node);
        while let Some(scope) = up {
            if declared.contains_key(&(scope.id(), name)) {
                if scope.kind() == "program" {
                    return Some(Level::Beside);
                }
                let function = match scope.kind() {
                    "statement_block" => scope.parent()?,
                    _ => scope,
                };
                let mut above = std::iter::successors(function.parent(), Node::parent);
                let outermost = is_function(function) && !above.any(is_function);
                return outermost.then_some(Level::Function);
            }
            up = scope.parent();
        }
        Some(Level::Outside)
    }

    /// A property read as its text and what its variables are. `None` if one
    /// is of an inner scope, or for `this`.
    fn read(&self, node: Node, declared: &Declared) -> Option<(&'a str, Vec<Level>)> {
        let mut levels = Vec::new();
        let mut todo = vec![node];
        while let Some(node) = todo.pop() {
            if matches!(node.kind(), "this" | "super") {
                return None;
            }
            if is_variable(node) {
                levels.push(self.level(node, declared)?);
            }
            todo.extend(named_children(node));
        }
        Some((self.of(node)?, levels))
    }

    /// The handler that `read` takes its event from: the tag and the text of
    /// the attribute, for `e.preventDefault` in `<Tag onClick={e => ..}>`.
    fn event_handler(&self, read: Node, declared: &Declared) -> Option<(&'a str, String)> {
        let event = read.child_by_field_name("object")?;
        let method = self.of(read.child_by_field_name("property")?)?;
        if event.kind() != "identifier" || !matches!(method, "preventDefault" | "stopPropagation") {
            return None;
        }
        let name = self.of(event)?;
        let function = std::iter::successors(event.parent(), Node::parent)
            .find(|scope| declared.contains_key(&(scope.id(), name)))?;
        let attribute = function.parent()?.parent()?;
        if function.kind() != "arrow_function" || attribute.kind() != "jsx_attribute" {
            return None;
        }
        self.attribute(attribute)
    }

    /// The tag that `attribute` is on, and its text without white space.
    fn attribute(&self, attribute: Node) -> Option<(&'a str, String)> {
        let tag = attribute.parent()?.child_by_field_name("name")?;
        Some((self.of(tag)?, squeezed(self.of(attribute)?, "")))
    }

    /// What `node` gives to a component. `None` when that can't be told: the
    /// component or something it gets is of an inner scope.
    fn given(&self, node: Node, declared: &Declared) -> Option<Given<'a>> {
        let element = node.parent()?;
        let tag = match node.kind() {
            "jsx_element" => node.child_by_field_name("open_tag")?,
            _ => element,
        };
        let tag = self.read(tag.child_by_field_name("name")?, declared)?;
        let what = match node.kind() {
            "jsx_element" => What::Children,
            "jsx_attribute" => {
                let name = self.of(*named_children(node).first()?)?;
                if is_shaped(node) {
                    let levels = self.outer_levels(node, declared)?;
                    What::Shaped(squeezed(self.of(node)?, ""), levels)
                } else {
                    What::Attribute(name)
                }
            }
            _ => {
                let levels = self.outer_levels(node, declared)?;
                What::Spread(squeezed(self.of(node)?, ""), levels)
            }
        };
        Some((tag, what))
    }

    /// The levels of the variables in `node` that it does not declare itself.
    fn outer_levels(&self, node: Node, declared: &Declared) -> Option<Vec<Level>> {
        let mut levels = Vec::new();
        let mut todo = vec![node];
        while let Some(at) = todo.pop() {
            todo.extend(named_children(at));
            if !is_variable(at) {
                continue;
            }
            let name = self.of(at)?;
            let own = std::iter::successors(Some(at), Node::parent)
                .take_while(|up| *up != node)
                .any(|up| declared.contains_key(&(up.id(), name)));
            if !own {
                levels.push(self.level(at, declared)?);
            }
        }
        Some(levels)
    }

    /// Whether the element `node` has any content but white space.
    fn has_content(&self, node: Node) -> Option<bool> {
        for child in named_children(node) {
            let blank = match child.kind() {
                "jsx_opening_element" | "jsx_closing_element" => true,
                "jsx_text" => self.of(child)?.trim().is_empty(),
                _ => false,
            };
            if !blank {
                return Some(true);
            }
        }
        Some(false)
    }

    /// What each name is declared as, wherever in the unit that is.
    fn declarations(&self) -> Option<HashMap<&'a str, Vec<Node<'_>>>> {
        let mut found: HashMap<_, Vec<_>> = HashMap::new();
        for node in self.nodes() {
            let Some((_, names)) = declaration(node) else {
                continue;
            };
            // Of a function without parentheses, only its parameter.
            let what = node.child_by_field_name("parameter").unwrap_or(node);
            for name in names {
                found.entry(self.of(name)?).or_default().push(what);
            }
        }
        Some(found)
    }

    /// The texts of all assignments, in order.
    fn assignments(&self) -> Option<Vec<&'a str>> {
        let nodes = self.nodes().into_iter();
        let kinds = |n: &Node| {
            matches!(
                n.kind(),
                "assignment_expression" | "augmented_assignment_expression" | "update_expression"
            )
        };
        let mut found: Vec<_> = nodes
            .filter(kinds)
            .map(|n| self.of(n))
            .collect::<Option<_>>()?;
        found.sort_unstable();
        Some(found)
    }
}

/// See [`Version::level`].
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Level {
    Outside,
    Beside,
    Function,
}

/// A component (its name as [`Version::read`] gives it) and what it gets.
type Given<'a> = ((&'a str, Vec<Level>), What<'a>);

/// See [`Version::given`].
#[derive(PartialEq, Eq, Hash)]
enum What<'a> {
    Children,
    /// Only the name: any value that is not [`What::Shaped`] will do.
    Attribute(&'a str),
    /// An attribute whose value has keys, places or parameters: all of it.
    Shaped(String, Vec<Level>),
    Spread(String, Vec<Level>),
}

type Declared<'a> = HashMap<(usize, &'a str), usize>;
type Meaning = (Vec<&'static str>, bool);

/// A name that is read or declared, or that of a property.
fn is_name(node: Node) -> bool {
    is_variable(node)
        || matches!(
            node.kind(),
            "property_identifier" | "shorthand_property_identifier_pattern"
        )
}

/// A name that a scope can declare.
fn is_variable(node: Node) -> bool {
    matches!(
        node.kind(),
        "identifier" | "shorthand_property_identifier" | "type_identifier"
    )
}

/// The names that `node` itself declares, and the scope they belong to.
fn declaration(node: Node) -> Option<(Node, Vec<Node>)> {
    let parent = node.parent()?;
    let field = |name: &str| node.child_by_field_name(name);
    match node.kind() {
        "variable_declarator" => {
            let var = parent.kind() == "variable_declaration";
            Some((scope_of(node, var)?, bound(field("name")?)))
        }
        "for_in_statement" => {
            let var = field("kind")?.kind() == "var";
            let scope = if var { scope_of(node, true)? } else { node };
            Some((scope, bound(field("left")?)))
        }
        "formal_parameters" => Some((parent, bound(node))),
        "arrow_function" | "catch_clause" => Some((node, bound(field("parameter")?))),
        "type_parameter" => Some((parent.parent()?, vec![field("name")?])),
        "function_expression" | "generator_function" | "class" => {
            Some((node, vec![field("name")?]))
        }
        "function_declaration"
        | "generator_function_declaration"
        | "function_signature"
        | "class_declaration"
        | "abstract_class_declaration"
        | "enum_declaration"
        | "type_alias_declaration"
        | "interface_declaration" => Some((scope_of(node, false)?, vec![field("name")?])),
        _ => None,
    }
}

/// The scope a declaration at `node` belongs to: the whole function for `var`.
fn scope_of(node: Node, var: bool) -> Option<Node> {
    let mut up = node.parent()?;
    loop {
        let found = match up.kind() {
            "program" => true,
            // The body of a function, not of a loop or `catch`.
            "statement_block" if var => up.parent().is_some_and(is_function),
            "statement_block" | "for_statement" | "switch_body" | "class_static_block" => !var,
            _ => false,
        };
        if found {
            return Some(up);
        }
        up = up.parent()?;
    }
}

fn is_function(node: Node) -> bool {
    node.kind().contains("function") || node.kind() == "method_definition"
}

/// Whether what `node` binds itself is in one scope with its block.
fn has_parameters(node: Node) -> bool {
    is_function(node) || node.kind() == "catch_clause"
}

/// `text` without white space and the characters of `drop`.
fn squeezed(text: &str, drop: &str) -> String {
    text.chars()
        .filter(|c| !c.is_whitespace() && !drop.contains(*c))
        .collect()
}

/// A name without the quotes it can have as a key.
fn unquoted(text: &str) -> &str {
    text.trim_matches(['"', '\'', '`'])
}

/// The names that a pattern or a parameter list binds.
fn bound(pattern: Node) -> Vec<Node> {
    let mut names = Vec::new();
    let mut todo = vec![pattern];
    while let Some(node) = todo.pop() {
        match node.kind() {
            "identifier" | "shorthand_property_identifier_pattern" => names.push(node),
            "formal_parameters" | "object_pattern" | "array_pattern" | "rest_pattern" => {
                todo.extend(named_children(node));
            }
            "required_parameter" | "optional_parameter" => {
                todo.extend(node.child_by_field_name("pattern"));
            }
            "assignment_pattern" | "object_assignment_pattern" => {
                todo.extend(node.child_by_field_name("left"));
            }
            "pair_pattern" => todo.extend(node.child_by_field_name("value")),
            _ => {}
        }
    }
    names
}

/// What a `{..}` child can show, without the conditions.
fn shown(child: Node) -> Vec<Node> {
    let mut found = Vec::new();
    let mut todo = named_children(child);
    while let Some(node) = todo.pop() {
        let field = |name: &str| node.child_by_field_name(name);
        match node.kind() {
            "parenthesized_expression" => todo.extend(named_children(node)),
            "ternary_expression" => {
                todo.extend(field("consequence"));
                todo.extend(field("alternative"));
            }
            "binary_expression" => match field("operator").map(|o| o.kind()) {
                Some("&&") => todo.extend(field("right")),
                Some("||" | "??") => {
                    todo.extend(field("left"));
                    todo.extend(field("right"));
                }
                _ => found.push(node),
            },
            "null" | "undefined" | "true" | "false" => {}
            _ => found.push(node),
        }
    }
    found
}

/// Whether every name in the new lines of `side` (`new`, put at `moved` in
/// the merged text) still means what it means there: the other side keeps the
/// name as often as base has it, and the declaration it leads to is the same.
fn names_hold(
    b: &Version,
    side: &Version,
    other: &Version,
    merged: &Version,
    new: &[Node],
    moved: &[Moved],
) -> Option<bool> {
    let (was, now) = (b.names()?, other.names()?);
    let (declared, declared_merged) = (side.declared()?, merged.declared()?);
    let count = |of: &HashMap<&str, usize>, name: &str| of.get(name).copied().unwrap_or(0);
    for node in new.iter().filter(|n| is_name(**n)) {
        let name = side.of(*node)?;
        if count(&now, name) < count(&was, name) {
            return Some(false);
        }
        if !is_variable(*node) {
            continue;
        }
        let at = node.byte_range();
        let (from, to) = moved
            .iter()
            .find(|(from, _)| from.start <= at.start && at.end <= from.end)?;
        let start = to + (at.start - from.start);
        let same = merged
            .tree
            .root_node()
            .descendant_for_byte_range(start, start + at.len())?;
        if same.kind() != node.kind()
            || merged.of(same)? != name
            || merged.meaning(same, &declared_merged)? != side.meaning(*node, &declared)?
        {
            return Some(false);
        }
    }
    Some(true)
}

/// Whether every property that the new lines of `side` read is still there: the
/// other side reads the same one from the same thing, so it did not remove it
/// (or its own code is broken already). A key that a pattern takes out of an
/// object is a read too. A call with arguments is held to the same: the other
/// side can have removed a parameter.
fn reads_hold(b: &Version, side: &Version, other: &Version, hunks: &[Hunk]) -> Option<bool> {
    let nodes = side.touched(hunks)?;
    // A key taken out of an object that this unit can't show.
    if nodes.iter().any(|n| is_key_of_pattern(*n)) {
        return Some(false);
    }
    let reads: Vec<_> = nodes
        .iter()
        .copied()
        .filter(|n| is_property_read(*n) || passes_arguments(*n))
        .collect();
    let used = |n: &&Node| is_variable(**n);
    let variables: Vec<_> = nodes.iter().filter(used).copied().collect();

    let (declared, declared_other) = (side.declared()?, other.declared()?);
    let theirs = other.nodes();
    let taken = taken_out(side)?;
    for name in &variables {
        // Declared by a pattern: the other side must use the name as well.
        if taken.contains(side.of(*name)?) {
            let level = side.level(*name, &declared);
            let same = |n: &Node| {
                is_variable(*n)
                    && other.of(*n) == side.of(*name)
                    && other.level(*n, &declared_other) == level
                    && !is_bound(*n)
            };
            if level.is_none() || !theirs.iter().any(same) {
                return Some(false);
            }
        }
    }
    if reads.is_empty() {
        return Some(true);
    }

    let kept: HashSet<_> = theirs
        .iter()
        .filter(|n| (is_property_read(**n) && !is_written(**n)) || passes_arguments(**n))
        .filter_map(|n| other.read(*n, &declared_other))
        .collect();
    let handlers: HashSet<_> = theirs
        .iter()
        .filter(|n| n.kind() == "jsx_attribute")
        .filter_map(|n| other.attribute(*n))
        .collect();
    let mut from = Vec::new();
    for node in reads {
        match side.read(node, &declared) {
            Some(read) if kept.contains(&read) => from.push(node),
            _ => match side.event_handler(node, &declared) {
                Some(handler) if handlers.contains(&handler) => {}
                _ => return Some(false),
            },
        }
    }
    same_origins(b, side, from)
}

/// Whether every component still takes what the new lines of `side` give it:
/// the other side gives the same component the same, so it did not remove that
/// prop (or its own code is broken already). An object or an array must be
/// part of something that is compared whole.
fn props_hold(b: &Version, side: &Version, other: &Version, hunks: &[Hunk]) -> Option<bool> {
    let nodes = side.touched(hunks)?;
    let mut gives = Vec::new();
    for node in &nodes {
        match node.kind() {
            "object" | "array" if !is_compared(side, *node)? => return Some(false),
            // A function as children: what it is called with is not known.
            "jsx_element"
                if named_children(*node)
                    .into_iter()
                    .filter(|c| c.kind() == "jsx_expression")
                    .flat_map(shown)
                    .any(|f| parameters(f).is_some_and(|p| nodes.contains(&p))) =>
            {
                return Some(false);
            }
            _ => {}
        }
        if gives_to_component(side, *node)? {
            gives.push(*node);
        }
    }
    if gives.is_empty() {
        return Some(true);
    }
    let (declared, declared_other) = (side.declared()?, other.declared()?);
    let mut kept = HashSet::new();
    for node in other.nodes() {
        if gives_to_component(other, node)? {
            kept.extend(other.given(node, &declared_other));
        }
    }
    let mut from = Vec::new();
    for node in gives {
        let given = side.given(node, &declared)?;
        if !kept.contains(&given) {
            return Some(false);
        }
        let tag = match node.kind() {
            "jsx_element" => node.child_by_field_name("open_tag")?,
            _ => node.parent()?,
        };
        from.push(tag.child_by_field_name("name")?);
        if matches!(given.1, What::Shaped(..) | What::Spread(..)) {
            from.push(node);
        }
    }
    same_origins(b, side, from)
}

/// Whether `node` is an attribute, a spread or an element with content, of a
/// component. A tag like `<p>` takes everything, and `key` is no prop.
fn gives_to_component(v: &Version, node: Node) -> Option<bool> {
    let tag = match node.kind() {
        "jsx_element" if v.has_content(node)? => node.child_by_field_name("open_tag")?,
        "jsx_attribute" | "jsx_expression" => match node.parent() {
            Some(p) if is_tag(p) => p,
            _ => return Some(false),
        },
        _ => return Some(false),
    };
    // A fragment has no name.
    let Some(name) = tag.child_by_field_name("name") else {
        return Some(false);
    };
    if name.kind() == "identifier" && v.of(name)?.starts_with(|c: char| c.is_ascii_lowercase()) {
        return Some(false);
    }
    let key = node.kind() == "jsx_attribute" && v.of(*named_children(node).first()?)? == "key";
    Some(!key)
}

fn is_tag(node: Node) -> bool {
    matches!(
        node.kind(),
        "jsx_opening_element" | "jsx_self_closing_element"
    )
}

/// Whether the object or array `node` is part of a call with arguments or of
/// an attribute or a spread of a component, which are compared whole.
fn is_compared(v: &Version, node: Node) -> Option<bool> {
    for up in std::iter::successors(node.parent(), Node::parent) {
        let attribute = matches!(up.kind(), "jsx_attribute" | "jsx_expression");
        if passes_arguments(up) || (attribute && gives_to_component(v, up)?) {
            return Some(true);
        }
    }
    Some(false)
}

/// Whether the value of an attribute holds an object, an array or a function
/// with parameters.
fn is_shaped(attribute: Node) -> bool {
    let mut todo = vec![attribute];
    while let Some(node) = todo.pop() {
        if matches!(node.kind(), "object" | "array") || parameters(node).is_some() {
            return true;
        }
        todo.extend(named_children(node));
    }
    false
}

/// The parameters of a function that has any.
fn parameters(function: Node) -> Option<Node> {
    if !is_function(function) {
        return None;
    }
    function.child_by_field_name("parameter").or_else(|| {
        function
            .child_by_field_name("parameters")
            .filter(|p| !named_children(*p).is_empty())
    })
}

/// A call or a `new` with arguments, or a template string with a tag.
fn passes_arguments(node: Node) -> bool {
    matches!(node.kind(), "call_expression" | "new_expression")
        && node
            .child_by_field_name("arguments")
            .is_some_and(|a| a.kind() == "template_string" || !named_children(a).is_empty())
}

/// Whether the variables in `nodes` of `side` come from what they come from in
/// base: the same declarations, also of the variables in those.
fn same_origins<'s>(b: &Version, side: &'s Version, nodes: Vec<Node<'s>>) -> Option<bool> {
    if b.assignments()? != side.assignments()? {
        return Some(false);
    }
    let (was, now) = (b.declarations()?, side.declarations()?);
    let mut seen = HashSet::new();
    let mut todo = nodes;
    while let Some(node) = todo.pop() {
        todo.extend(named_children(node));
        if !is_variable(node) || !seen.insert(side.of(node)?) {
            continue;
        }
        let name = side.of(node)?;
        let (was, now) = (was.get(name), now.get(name));
        let was: Vec<_> = was.into_iter().flatten().map(|n| b.of(*n)).collect();
        let texts: Vec<_> = now.into_iter().flatten().map(|n| side.of(*n)).collect();
        if was != texts {
            return Some(false);
        }
        todo.extend(now.into_iter().flatten());
    }
    Some(true)
}

/// The names that a `const {a} = ..` of `v` takes out of an object. Not those
/// of a parameter: its type or its callers say what it has.
fn taken_out<'a>(v: &Version<'a>) -> Option<HashSet<&'a str>> {
    let mut found = HashSet::new();
    for node in v.nodes() {
        let pattern = match node.kind() {
            "variable_declarator" => node.child_by_field_name("name")?,
            "for_in_statement" => node.child_by_field_name("left")?,
            _ => continue,
        };
        for name in bound(pattern) {
            let mut up = std::iter::successors(name.parent(), Node::parent);
            if up
                .by_ref()
                .take_while(|n| *n != node)
                .any(|n| n.kind() == "object_pattern")
            {
                found.insert(v.of(name)?);
            }
        }
    }
    Some(found)
}

/// Whether `node` is the name in a pattern, not a use of it.
fn is_bound(node: Node) -> bool {
    node.parent().is_some_and(|p| {
        let is = |field: &str| p.child_by_field_name(field) == Some(node);
        match p.kind() {
            "pair_pattern" => is("value"),
            "assignment_pattern" | "object_assignment_pattern" => is("left"),
            "variable_declarator" => is("name"),
            "array_pattern" | "rest_pattern" => true,
            _ => false,
        }
    })
}

fn is_key_of_pattern(node: Node) -> bool {
    matches!(
        node.kind(),
        "pair_pattern" | "shorthand_property_identifier_pattern"
    )
}

/// `a.b`, `a['b']`, `'b' in a`, and the same in a type or a tag.
fn is_property_read(node: Node) -> bool {
    match node.kind() {
        "member_expression"
        | "subscript_expression"
        | "nested_identifier"
        | "nested_type_identifier"
        | "lookup_type" => true,
        "binary_expression" => node
            .child_by_field_name("operator")
            .is_some_and(|o| o.kind() == "in"),
        _ => false,
    }
}

/// Whether a property is set or deleted, not read.
fn is_written(node: Node) -> bool {
    node.parent().is_some_and(|p| match p.kind() {
        "assignment_expression" => p.child_by_field_name("left") == Some(node),
        "unary_expression" => p
            .child_by_field_name("operator")
            .is_some_and(|o| o.kind() == "delete"),
        _ => false,
    })
}

/// Some children of one JSX element, next to each other.
struct Children<'t> {
    open: Node<'t>,
    before: Option<Node<'t>>,
    nodes: Vec<Node<'t>>,
    after: Option<Node<'t>>,
}

fn has_comment(node: Node) -> bool {
    let mut todo = vec![node];
    while let Some(node) = todo.pop() {
        if matches!(node.kind(), "comment" | "html_comment") {
            return true;
        }
        todo.extend(named_children(node));
    }
    false
}

/// `Some` when `pair` is a child put under a condition and children added
/// beside it, so that the order of the two is known.
fn ordered(b: &Version, rewriter: &Version, adder: &Version, pair: &Pair) -> Option<()> {
    let (rewrite, insertion) = (&pair.rewrite, &pair.insertion);
    let was = b.children(&rewrite.0)?;
    let now = rewriter.children(&rewrite.1)?;
    let added = adder.children(&insertion.1)?;
    let [child] = was.nodes[..] else { return None };
    let expression = sole_expression(child)?;
    let e = b.of(expression)?;

    // `E` stays, once, and nobody uses it anywhere else.
    let count = |v: &Version| v.text.matches(e).count();
    if b.text.matches(b.of(child)?).count() != 1
        || count(rewriter) != count(b)
        || count(adder) != count(b)
        || rewriter.lines(&rewrite.1)?.matches(e).count() != 1
        || adder.lines(&insertion.1)?.contains(e)
    {
        return None;
    }

    // The child nearest to the insertion is `{condition && E}`.
    let below = insertion.0.start == rewrite.0.end;
    let nearest = if below {
        now.nodes.last()
    } else {
        now.nodes.first()
    };
    let guarded = sole_expression(*nearest?)?;
    let operator = guarded.child_by_field_name("operator")?;
    if guarded.kind() != "binary_expression"
        || rewriter.of(operator)? != "&&"
        || rewriter.of(guarded.child_by_field_name("right")?)? != e
    {
        return None;
    }

    // All three versions mean the same place. The adder still has the child
    // on one side of what it added, and base's neighbour on the other.
    let place = b.place(&was)?;
    let [open, before, after] = adder.place(&added)?;
    let same = if below {
        [open, after] == [place[0], place[2]] && before == Some(b.of(child)?)
    } else {
        [open, before] == [place[0], place[1]] && after == Some(b.of(child)?)
    };
    if !same || rewriter.place(&now)? != place {
        return None;
    }
    Some(())
}

/// `E` of a child `{E}`.
fn sole_expression(child: Node) -> Option<Node> {
    if child.kind() != "jsx_expression" {
        return None;
    }
    match named_children(child)[..] {
        [e] if e.kind() != "spread_element" => Some(e),
        _ => None,
    }
}

/// The bytes of a hunk's new lines, and where they start in the merged text.
type Moved = (Range<usize>, usize);

/// Base with the hunks of both sides, and where each side's went. An insertion
/// goes before a rewrite that starts at the same line. `None` if two hunks
/// overlap.
fn apply(b: &Version, sides: [(&Version, &[Hunk]); 2]) -> Option<(String, [Vec<Moved>; 2])> {
    let mut hunks: Vec<(usize, &Hunk)> = Vec::new();
    for (i, (_, of_side)) in sides.iter().enumerate() {
        hunks.extend(of_side.iter().map(|h| (i, h)));
    }
    hunks.sort_by_key(|(_, h)| (h.0.start, h.0.end));
    let mut out = String::with_capacity(sides[0].0.text.len() + sides[1].0.text.len());
    let mut moved = [Vec::new(), Vec::new()];
    let mut at = 0;
    for (i, (from, to)) in hunks {
        if from.start < at {
            return None;
        }
        out.push_str(b.lines(&(at..from.start))?);
        let (side, _) = sides.get(i)?;
        moved.get_mut(i)?.push((side.bytes(to)?, out.len()));
        out.push_str(side.lines(to)?);
        at = from.end;
    }
    out.push_str(b.lines(&(at..b.starts.len() - 1))?);
    Some((out, moved))
}

#[cfg(test)]
mod tests {
    use super::*;

    const LANGS: [Language; 3] = [Language::Tsx, Language::JavaScript, Language::TypeScript];

    fn asked(lang: Language, kind: EntityKind, texts: [&str; 3]) -> Option<String> {
        merge(texts, kind, &line::MergeOptions::default(), lang)
    }

    fn unit(children: &str) -> String {
        format!("function F() {{\n  return (\n    <p>\n{children}    </p>\n  );\n}}\n")
    }

    #[test]
    fn only_a_jsx_function_with_plain_line_ends_is_asked_about() {
        let [b, o, t] = [
            "      {e()}\n",
            "      {c && e()}\n",
            "      {e()}\n      <N />\n",
        ]
        .map(unit);
        let texts = [&*b, &*o, &*t];
        let want = unit("      {c && e()}\n      <N />\n");
        for lang in [Language::Tsx, Language::JavaScript] {
            let got = asked(lang, EntityKind::Function, texts);
            assert_eq!(got.as_deref(), Some(&*want), "{lang:?}");
            assert_eq!(asked(lang, EntityKind::Constant, texts), None, "{lang:?}");
        }
        assert_eq!(asked(Language::Python, EntityKind::Function, texts), None);
        let crlf = texts.map(|t| t.replace('\n', "\r\n"));
        let crlf = [&*crlf[0], &*crlf[1], &*crlf[2]];
        assert_eq!(asked(Language::Tsx, EntityKind::Function, crlf), None);
    }

    #[test]
    fn a_unit_can_start_with_the_end_of_the_block_above() {
        let [b, o, t, want] = [
            "      {e()}\n",
            "      {c && e()}\n",
            "      {e()}\n      <N />\n",
            "      {c && e()}\n      <N />\n",
        ]
        .map(|c| format!("}};\n\n{}", unit(c)));
        let got = asked(Language::Tsx, EntityKind::Function, [&b, &o, &t]);
        assert_eq!(got, Some(want));
        // One side changed that end too.
        let o = o.replacen("};", "}", 1);
        let got = asked(Language::Tsx, EntityKind::Function, [&b, &o, &t]);
        assert_eq!(got, None);
    }

    #[test]
    fn odd_input_is_declined_without_a_panic() {
        let good = unit("      {e()}\n");
        let cut = good.trim_end();
        let odd = [
            "",
            "\n",
            "{",
            "}",
            "<p>\n{e()}\n",
            "é\n",
            "function F() { return <p>{e()}</p>; }",
            cut,
            &good,
        ];
        for lang in LANGS {
            for b in odd {
                for o in odd {
                    for t in odd {
                        assert_eq!(asked(lang, EntityKind::Function, [b, o, t]), None);
                    }
                }
            }
        }
    }

    #[test]
    fn a_text_without_a_final_newline_keeps_its_end() {
        let [b, o, t] = [
            "      {e()}\n",
            "      {c && e()}\n",
            "      <N />\n      {e()}\n",
        ]
        .map(|c| unit(c).trim_end().to_owned());
        let want = unit("      <N />\n      {c && e()}\n");
        let got = asked(Language::Tsx, EntityKind::Function, [&b, &o, &t]);
        assert_eq!(got.as_deref(), Some(want.trim_end()));
    }
}
