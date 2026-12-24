//! Part of check 5, [`FindingKind::MissingField`]: one side adds a required
//! member to a TypeScript interface, the other adds a class (or an
//! `implements` clause) that lacks it. Git merges both clean, but the class no
//! longer implements the interface (bead yonk-gnoo9).
//!
//! The class, the interface and all their bases must be top-level declarations
//! of one file: an imported name is unknown, even when the merge has its file.
//! So is a name declared twice (merged declarations), an index signature and a
//! computed key. Anything unknown gives no finding, since the merge driver
//! turns a clean merge with such a finding into a conflict.

use super::{
    plain_string, walk, FileAnalysis, Finding, FindingKind, MergeSide, BASE, MERGED, OURS, THEIRS,
};
use crate::Language;
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use tree_sitter::{Node, Tree};

/// Members every object has, so no class lacks them.
const OBJECT_MEMBERS: [&str; 7] = [
    "constructor",
    "hasOwnProperty",
    "isPrototypeOf",
    "propertyIsEnumerable",
    "toLocaleString",
    "toString",
    "valueOf",
];

/// Run this check over the analyzed files (see [`super::run`]).
pub(super) fn run(files: &[FileAnalysis], _opaque: &[&str], out: &mut Vec<Finding>) {
    for f in files {
        check_file(f, out);
    }
}

fn check_file(f: &FileAnalysis, out: &mut Vec<Finding>) {
    let text = f.src[MERGED];
    if !matches!(f.lang, Language::TypeScript | Language::Tsx)
        || !text.contains("implements")
        || !text.contains("interface")
        || text.contains("@ts-nocheck")
        || [BASE, OURS, THEIRS].iter().any(|&v| f.src[v] == text)
    {
        return;
    }
    let [Some(base), Some(ours), Some(theirs), Some(tree)] =
        [BASE, OURS, THEIRS, MERGED].map(|v| f.trees[v].as_deref())
    else {
        return;
    };
    let merged = Decls::new(tree, text);
    let candidates = candidates(&merged, tree);
    if candidates.is_empty() {
        return;
    }
    let base = Decls::new(base, f.src[BASE]);
    let ours = Decls::new(ours, f.src[OURS]);
    let theirs = Decls::new(theirs, f.src[THEIRS]);
    let inputs = [&base, &ours, &theirs];
    for Candidate {
        class,
        iface,
        lacks,
    } in candidates
    {
        if inputs.iter().any(|v| v.broken_elsewhere(iface, &merged)) {
            continue;
        }
        let [Some(in_base), Some(in_ours), Some(in_theirs)] = inputs.map(|v| v.required(iface))
        else {
            continue;
        };
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let (added, other) = match side {
                MergeSide::Ours => (&in_ours, &in_theirs),
                MergeSide::Theirs => (&in_theirs, &in_ours),
            };
            let members: Vec<&str> = lacks
                .iter()
                .copied()
                .filter(|m| requires(added, m) && !requires(other, m) && !requires(&in_base, m))
                .filter(|m| {
                    inputs
                        .iter()
                        .all(|v| v.lacks(class, iface, m) == Some(false))
                })
                .collect();
            if members.is_empty() {
                continue;
            }
            out.push(Finding {
                path: f.path.map(str::to_string),
                kind: FindingKind::MissingField,
                symbol: iface.to_string(),
                side: Some(side),
                message: message(class, iface, side, &members),
            });
        }
    }
}

fn requires(of: &BTreeMap<&str, bool>, member: &str) -> bool {
    of.get(member) == Some(&true)
}

fn message(class: &str, iface: &str, side: MergeSide, members: &[&str]) -> String {
    let (noun, it) = match members {
        [_] => ("member", "it"),
        _ => ("members", "them"),
    };
    let names: Vec<String> = members.iter().map(|m| format!("`{m}`")).collect();
    format!(
        "{} added required {noun} {} to `{iface}`, but class `{class}`, which implements it, \
         lacks {it} in the merge",
        side.name(),
        names.join(", ")
    )
}

/// A class of the merge that lacks required members of an interface it
/// implements.
struct Candidate<'s> {
    class: &'s str,
    iface: &'s str,
    lacks: Vec<&'s str>,
}

/// The candidates among the top-level classes of `tree`, in source order.
fn candidates<'s>(merged: &Decls<'_, 's>, tree: &Tree) -> Vec<Candidate<'s>> {
    let mut out = Vec::new();
    let root = tree.root_node();
    let mut cursor = root.walk();
    for statement in root.named_children(&mut cursor) {
        let node = match statement.kind() {
            "export_statement" => match statement.child_by_field_name("declaration") {
                Some(node) => node,
                None => continue,
            },
            _ => statement,
        };
        if node.kind() != "class_declaration" {
            continue;
        }
        let Some(class) = merged.name(node) else {
            continue;
        };
        let mut ifaces = merged.implemented(node);
        let mut seen = HashSet::new();
        ifaces.retain(|name| seen.insert(*name));
        if ifaces.is_empty() || silenced(statement, node, merged.src) {
            continue;
        }
        // Unknown when `class` is declared twice.
        let Some(members) = merged.members(class) else {
            continue;
        };
        for iface in ifaces {
            let Some(required) = merged.required(iface) else {
                continue;
            };
            let lacks: Vec<&str> = required
                .into_iter()
                .filter(|(m, required)| {
                    *required && !members.contains(m) && !OBJECT_MEMBERS.contains(m)
                })
                .map(|(m, _)| m)
                .collect();
            if !lacks.is_empty() {
                out.push(Candidate {
                    class,
                    iface,
                    lacks,
                });
            }
        }
    }
    out
}

/// Whether a comment right above `statement`, or in it before the body of
/// `class`, turns off type errors.
fn silenced(statement: Node, class: Node, src: &str) -> bool {
    let mut first = statement;
    while let Some(comment) = first.prev_sibling().filter(|n| is_comment(*n)) {
        first = comment;
    }
    let end = class
        .child_by_field_name("body")
        .map_or(class.end_byte(), |body| body.start_byte());
    src.get(first.start_byte()..end).map_or(true, |head| {
        head.contains("@ts-ignore") || head.contains("@ts-expect-error")
    })
}

fn is_comment(node: Node) -> bool {
    matches!(node.kind(), "comment" | "html_comment")
}

fn has_child(node: Node, kinds: &[&str]) -> bool {
    let mut cursor = node.walk();
    let found = node
        .children(&mut cursor)
        .any(|c| kinds.contains(&c.kind()));
    found
}

fn child<'t>(node: Node<'t>, kind: &str) -> Option<Node<'t>> {
    let mut cursor = node.walk();
    let found = node.children(&mut cursor).find(|c| c.kind() == kind);
    found
}

/// The named children of `node` that are no comments.
fn children(node: Node) -> Vec<Node> {
    let mut cursor = node.walk();
    node.named_children(&mut cursor)
        .filter(|n| !is_comment(*n))
        .collect()
}

/// The interfaces and classes one version of a file declares, by name.
struct Decls<'t, 's> {
    src: &'s str,
    /// `None`: declared more than once, or not a plain top-level declaration.
    by_name: HashMap<&'s str, Option<Node<'t>>>,
}

impl<'t, 's> Decls<'t, 's> {
    fn new(tree: &'t Tree, src: &'s str) -> Self {
        let mut decls = Decls {
            src,
            by_name: HashMap::new(),
        };
        walk(tree, |node| {
            if !matches!(
                node.kind(),
                "interface_declaration" | "class_declaration" | "abstract_class_declaration"
            ) {
                return;
            }
            let Some(name) = decls.name(node) else {
                return;
            };
            let mut parent = node.parent();
            if parent.is_some_and(|p| p.kind() == "export_statement") {
                parent = parent.and_then(|p| p.parent());
            }
            let top = parent.is_some_and(|p| p.kind() == "program");
            decls
                .by_name
                .entry(name)
                .and_modify(|known| *known = None)
                .or_insert(top.then_some(node));
        });
        decls
    }

    fn text(&self, node: Node) -> Option<&'s str> {
        self.src.get(node.byte_range())
    }

    fn name(&self, node: Node) -> Option<&'s str> {
        self.text(node.child_by_field_name("name")?)
    }

    /// The declaration of `name` when it is known and an interface.
    fn interface(&self, name: &str) -> Option<Node<'t>> {
        let node = (*self.by_name.get(name)?)?;
        (node.kind() == "interface_declaration").then_some(node)
    }

    /// The declaration of `name` when it is known and a class.
    fn class(&self, name: &str) -> Option<Node<'t>> {
        let node = (*self.by_name.get(name)?)?;
        (node.kind() != "interface_declaration").then_some(node)
    }

    /// The name of the type `node`, `I` or `I<T>`: `None` for any other type.
    fn type_name(&self, node: Node) -> Option<&'s str> {
        let node = match node.kind() {
            "generic_type" => node.child_by_field_name("name")?,
            _ => node,
        };
        (node.kind() == "type_identifier").then(|| self.text(node))?
    }

    /// The names `class` lists after `implements`, without the unreadable ones.
    fn implemented(&self, class: Node) -> Vec<&'s str> {
        let clause = child(class, "class_heritage").and_then(|h| child(h, "implements_clause"));
        clause
            .map(|clause| {
                children(clause)
                    .into_iter()
                    .filter_map(|n| self.type_name(n))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The key of the member `node`: `None` when it is computed, a number or
    /// written with an escape.
    fn key(&self, node: Node) -> Option<&'s str> {
        let name = node.child_by_field_name("name")?;
        match name.kind() {
            "property_identifier" | "private_property_identifier" => {
                self.text(name).filter(|t| !t.contains('\\'))
            }
            _ => plain_string(name, self.src),
        }
    }

    /// The members of interface `name` and its bases, each with whether it is
    /// required. `None` when any of them is unknown.
    fn required(&self, name: &'s str) -> Option<BTreeMap<&'s str, bool>> {
        let mut out = BTreeMap::new();
        let mut seen = HashSet::from([name]);
        let mut queue = VecDeque::from([name]);
        while let Some(name) = queue.pop_front() {
            let node = self.interface(name)?;
            for member in children(node.child_by_field_name("body")?) {
                if !matches!(member.kind(), "property_signature" | "method_signature") {
                    return None;
                }
                // The nearest interface comes first and wins.
                out.entry(self.key(member)?)
                    .or_insert(!has_child(member, &["?"]));
            }
            if let Some(clause) = child(node, "extends_type_clause") {
                for base in children(clause) {
                    let base = self.type_name(base)?;
                    if seen.insert(base) {
                        queue.push_back(base);
                    }
                }
            }
        }
        Some(out)
    }

    /// The instance members of class `name` and its bases. `None` when any of
    /// them is unknown.
    fn members(&self, name: &str) -> Option<HashSet<&'s str>> {
        let mut out = HashSet::new();
        let mut seen = HashSet::new();
        let mut class = self.class(name)?;
        while seen.insert(class.id()) {
            for member in children(class.child_by_field_name("body")?) {
                match member.kind() {
                    "decorator" | "class_static_block" => continue,
                    "method_definition"
                    | "method_signature"
                    | "abstract_method_signature"
                    | "public_field_definition" => {}
                    _ => return None,
                }
                if has_child(member, &["static"]) {
                    continue;
                }
                let key = self.key(member)?;
                out.insert(key);
                if key == "constructor" {
                    self.parameter_properties(member, &mut out)?;
                }
            }
            let Some(clause) =
                child(class, "class_heritage").and_then(|h| child(h, "extends_clause"))
            else {
                return Some(out);
            };
            let base = clause.child_by_field_name("value")?;
            if base.kind() != "identifier" {
                return None;
            }
            class = self.class(self.text(base)?)?;
        }
        // The bases form a cycle.
        None
    }

    /// Add the fields `constructor` declares in its parameters.
    fn parameter_properties(&self, constructor: Node, out: &mut HashSet<&'s str>) -> Option<()> {
        // A field named `constructor` has no parameters.
        let Some(parameters) = constructor.child_by_field_name("parameters") else {
            return Some(());
        };
        let modifiers = ["accessibility_modifier", "override_modifier", "readonly"];
        for parameter in children(parameters) {
            if has_child(parameter, &modifiers) {
                let pattern = parameter.child_by_field_name("pattern")?;
                if pattern.kind() != "identifier" {
                    return None;
                }
                out.insert(self.text(pattern)?);
            }
        }
        Some(())
    }

    /// Whether `class` implements `iface` here but lacks its required
    /// `member`. `None` when that is unknown.
    fn lacks(&self, class: &str, iface: &'s str, member: &str) -> Option<bool> {
        let Some(known) = self.by_name.get(class) else {
            return Some(false);
        };
        if !self.implemented((*known)?).contains(&iface) {
            return Some(false);
        }
        let required = requires(&self.required(iface)?, member);
        Some(required && !self.members(class)?.contains(member))
    }

    /// Whether a class that implements `iface` here, but whose name is gone
    /// from `merged`, lacks a member or is unknown. The other side may have
    /// renamed it, so the merge would not have caused the problem.
    fn broken_elsewhere(&self, iface: &'s str, merged: &Decls) -> bool {
        self.by_name
            .iter()
            .filter(|(name, _)| !merged.by_name.contains_key(*name))
            .filter_map(|(name, node)| Some((*name, (*node)?)))
            .filter(|(_, node)| self.implemented(*node).contains(&iface))
            .any(|(name, _)| {
                let (Some(required), Some(members)) = (self.required(iface), self.members(name))
                else {
                    return true;
                };
                required
                    .iter()
                    .any(|(m, required)| *required && !members.contains(m))
            })
    }
}
