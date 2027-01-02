//! A member of a class, namespace, module or `if` block that one side deleted
//! and the other moved. So too a field, method or variant of a struct,
//! interface, enum or type literal, and a line of a Go `const ( ... )`.
//!
//! ```java
//! class A {
//!     void m() {}             // ours deletes this line,
//!                             // theirs moves it below the static block
//!     static { go(); }
//! }
//! ```
//!
//! Git's line merge takes the moved copy of a one-line member for an addition,
//! and is clean with it: the delete is lost. Past code without a name the
//! member counts as unmoved, so `delete_against_move` in `merge.rs`
//! can't tell. The moved copy may be edited too: then its name tells that it is
//! the deleted member. For the top level of a file, the parent module does.
//! Code in functions isn't looked at.
//!
//! Nor may a member, or a statement at the top level, be there twice because
//! both sides moved it: see [`twice`].

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::hash::{DefaultHasher, Hash, Hasher};

use tree_sitter::{Node, Tree};

use super::{code_line, twice, Sources};
use crate::merge::doubled_members_ecma::{one_name, NameOf};
use crate::parse::{expression_key, is_ecma, parse_with_tree, unescape, Parsed};
use crate::Language;

/// Nodes whose named children are members.
const BODIES: &[&str] = &[
    "annotation_type_body",
    "block",
    "class_body",
    "declaration_list",
    "enum_body",
    "enum_body_declarations",
    "enum_member_declaration_list",
    "enum_variant_list",
    "field_declaration_list",
    "interface_body",
    "object_type",
    "statement_block",
    // Go has no node for the lines in these parentheses or braces.
    "const_declaration",
    "interface_type",
    "type_declaration",
    "var_spec_list",
];

/// Nodes that can have a body in them, or another of these. No function is
/// one, so a body below them is never a function's.
const HOLDERS: &[&str] = &[
    // Types, namespaces and modules.
    "abstract_class_declaration",
    "annotation_type_declaration",
    "class",
    "class_declaration",
    "class_definition",
    "enum_declaration",
    "enum_item",
    "enum_variant",
    "foreign_mod_item",
    "impl_item",
    "interface_declaration",
    "internal_module",
    "mod_item",
    "module",
    "namespace_declaration",
    "record_declaration",
    "struct_declaration",
    "struct_item",
    "trait_item",
    "type_alias",
    "type_alias_declaration",
    "type_spec",
    "union_item",
    // A type written out in another: `x: { a: number }[]`, `x []struct{ a int }`.
    "array_type",
    "field_declaration",
    "generic_type",
    "intersection_type",
    "map_type",
    "parenthesized_type",
    "pointer_type",
    "property_signature",
    "readonly_type",
    "slice_type",
    "struct_type",
    "type_annotation",
    "type_arguments",
    "union_type",
    // Statements with blocks.
    "catch_clause",
    "elif_clause",
    "else_clause",
    "except_clause",
    "finally_clause",
    "for_in_statement",
    "for_statement",
    "if_statement",
    "try_statement",
    "while_statement",
    "with_statement",
    // What stands around a type or a namespace.
    "ambient_declaration",
    "assignment_expression",
    "decorated_definition",
    "export_statement",
    "expression_statement",
    "field_definition",
    "lexical_declaration",
    "public_field_definition",
    "var_declaration",
    "var_spec",
    "variable_declaration",
    "variable_declarator",
];

/// Children of a body that are no members of their own: an attribute goes with
/// the code below it, and imports merge as a set.
const NO_MEMBERS: &[&str] = &[
    "attribute_item",
    "decorator",
    "enum_body_declarations",
    "future_import_statement",
    "import_declaration",
    "import_from_statement",
    "import_statement",
    "inner_attribute_item",
    "pass_statement",
    "use_declaration",
    "using_directive",
];

/// A member: where it stands, and its text.
struct Member<'s> {
    /// The names and headers of the blocks around it, hashed. 0 is the file itself.
    scope: u64,
    text: &'s str,
    /// None for a statement that declares and sets nothing, and for a name
    /// that may be spelled in another way.
    name: Option<Name<'s>>,
}

/// A name, the same however it is spelled, and for a member of a TypeScript or
/// JavaScript type what it is of.
type Name<'s> = (Option<NameOf>, Cow<'s, str>);

/// Whether `merged`, a clean text, has a member that stood once in base and
/// that one side deleted or edited while the other kept it once. Counted in
/// the member's own block, and in the whole file: there the block may have got
/// another name, or the member another block. A member that the other side
/// edited is found by its name, in its own block only: elsewhere the same name
/// says little. So too for one that stands in a block more often than the
/// sides allow ([`twice`]), at the top level as well.
pub(super) fn came_back(
    lang: Language,
    src: Sources,
    parses: [&Parsed; 3],
    merged: &str,
    lines: &twice::Lines,
) -> bool {
    let [base, ours, theirs] = parses;
    let now = [
        members(lang, &ours.tree, src.ours),
        members(lang, &theirs.tree, src.theirs),
    ];
    let same = now.each_ref().map(|v| {
        let places = v.iter().map(|m| (m.scope, m.text));
        places.collect::<HashSet<_>>()
    });
    let was = members(lang, &base.tree, src.base);
    if stands_twice(lang, [&was, &now[0], &now[1]], merged, lines) {
        return true;
    }
    let renewed = edited_and_deleted(&was, &now);
    if !renewed.is_empty() {
        let Ok(result) = parse_with_tree(lang, merged) else {
            return false;
        };
        let result = members(lang, &result.tree, merged);
        let result = names(&result);
        if renewed.iter().any(|at| result.contains_key(at)) {
            return true;
        }
    }
    let mut gone: Vec<(u64, String)> = was
        .iter()
        .filter(|m| m.scope != 0 && same.iter().any(|s| !s.contains(&(m.scope, m.text))))
        .map(|m| (m.scope, words(m.text)))
        .collect();
    if gone.is_empty() {
        return false;
    }
    // An edited method is gone too, but its old text is seldom in the result:
    // the rest, with its parse, runs for few merges only.
    let text = words(merged);
    gone.retain(|(_, s)| text.contains(s.as_str()));
    if gone.is_empty() {
        return false;
    }
    let [was, ours, theirs] = [&was, &now[0], &now[1]].map(|v| counts(v));
    let deleted: Vec<(Option<u64>, String)> = gone
        .into_iter()
        .flat_map(|(scope, s)| [(Some(scope), s.clone()), (None, s)])
        .filter(|at| {
            let count = |m: &Counts| m.get(at).copied().unwrap_or(0);
            let deleter = match (count(&was), count(&ours), count(&theirs)) {
                (1, 0, 1) => src.ours,
                (1, 1, 0) => src.theirs,
                _ => return false,
            };
            // `members` doesn't look everywhere: a side that seems to have
            // deleted it from the file may have it in a function.
            at.0.is_some() || !words(deleter).contains(at.1.as_str())
        })
        .collect();
    if deleted.is_empty() {
        return false;
    }
    let Ok(result) = parse_with_tree(lang, merged) else {
        return false;
    };
    let result = counts(&members(lang, &result.tree, merged));
    deleted.iter().any(|at| result.contains_key(at))
}

/// Whether `merged` has a member or a top-level statement in its block more
/// often than `versions` (base, ours and theirs) allow.
fn stands_twice(
    lang: Language,
    versions: [&[Member]; 3],
    merged: &str,
    lines: &twice::Lines,
) -> bool {
    if lines.is_empty() {
        return false;
    }
    let suspects: HashSet<(u64, String)> = versions[0]
        .iter()
        .filter(|m| lines.has(m.text))
        .map(|m| (m.scope, words(m.text)))
        .collect();
    if suspects.is_empty() {
        return false;
    }
    let count = |members: &[Member]| {
        let mut n = HashMap::new();
        for m in members {
            let at = (m.scope, words(m.text));
            if suspects.contains(&at) {
                *n.entry(at).or_default() += 1;
            }
        }
        n
    };
    let versions = versions.map(count);
    let most = twice::most(versions.each_ref());
    !most.is_empty()
        && parse_with_tree(lang, merged).is_ok_and(|result| {
            let result = count(&members(lang, &result.tree, merged));
            twice::exceeds(&result, &most)
        })
}

/// The members that stood once in their block in base, that one side deleted,
/// and that the other still has there once with another text.
fn edited_and_deleted<'m>(was: &'m [Member], now: &'m [Vec<Member>; 2]) -> Vec<Place<'m>> {
    let base = names(was);
    let [ours, theirs] = now.each_ref().map(|v| names(v));
    base.into_iter()
        .filter(|(at, text)| {
            let Some(text) = text.filter(|_| at.0 != 0) else {
                return false;
            };
            let edited = match (ours.get(at), theirs.get(at)) {
                (Some(Some(kept)), None) | (None, Some(Some(kept))) => *kept,
                _ => return false,
            };
            words(edited) != words(text)
        })
        .map(|(at, _)| at)
        .collect()
}

/// A block, and the name of a member in it.
type Place<'m> = (u64, &'m Name<'m>);

/// The text of each member that has a name; `None` when its block has more
/// than one of that name, such as overloads.
fn names<'m>(members: &'m [Member]) -> HashMap<Place<'m>, Option<&'m str>> {
    let mut found = HashMap::new();
    for m in members {
        if let Some(name) = &m.name {
            found
                .entry((m.scope, name))
                .and_modify(|text| *text = None)
                .or_insert(Some(m.text));
        }
    }
    found
}

/// The name that `member` declares or sets, the first if it has several.
fn name<'s>(lang: Language, member: Node, src: &'s str) -> Option<Name<'s>> {
    let is_ecma = is_ecma(lang);
    if let Some(name) = is_ecma.then(|| one_name(member, src)).flatten() {
        return name.map(|(of, name)| (Some(of), name));
    }
    let mut node = member;
    loop {
        if let Some(name) = node.child_by_field_name("name") {
            node = name;
            break;
        }
        node = match node.kind() {
            "assignment" | "assignment_expression" => {
                node = node.child_by_field_name("left")?;
                break;
            }
            "decorated_definition" => node.child_by_field_name("definition")?,
            "export_statement" => node.child_by_field_name("declaration")?,
            // Java's and C#'s fields: modifiers and a type stand before the name.
            "field_declaration"
            | "constant_declaration"
            | "event_field_declaration"
            | "variable_declaration"
            | "lexical_declaration" => {
                let mut cursor = node.walk();
                let next = node
                    .named_children(&mut cursor)
                    .find(|c| matches!(c.kind(), "variable_declaration" | "variable_declarator"));
                next?
            }
            "ambient_declaration" | "expression_statement" => node.named_child(0)?,
            _ => return None,
        };
    }
    let name = if is_ecma {
        match expression_key(node, src)? {
            escaped if escaped.contains('\\') => Cow::Owned(unescape(&escaped)?.into_owned()),
            name => name,
        }
    } else {
        plain_name(node, src)?
    };
    // Go's and Rust's `_` names nothing.
    (name != "_").then_some((None, name))
}

/// The name or the target `node` of any other language: `d["a"]` for
/// `d[ 'a' ]`, and `x` for Rust's `r#x` and C#'s `@x`. `None` if it has an
/// escape, a comment or a number such as `0x10`: it may be written in another
/// way.
fn plain_name<'s>(node: Node, src: &'s str) -> Option<Cow<'s, str>> {
    let text = src.get(node.byte_range())?;
    if node.named_child_count() == 0 {
        let bare = text.strip_prefix("r#").or(text.strip_prefix('@'));
        return (!text.contains('\\')).then_some(Cow::Borrowed(bare.unwrap_or(text)));
    }
    let mut name = String::with_capacity(text.len());
    // A stack of its own, as in `members`.
    let mut work = vec![node];
    while let Some(node) = work.pop() {
        let kind = node.kind();
        if kind.contains("comment") {
            return None;
        }
        // What a string holds has its spaces, and no node for its plain text.
        if node.child_count() == 0 || kind.ends_with("_content") {
            let text = src.get(node.byte_range())?;
            if text.contains('\\') {
                return None;
            }
            match kind {
                "integer" if text != "0" && !is_decimal(text) => return None,
                "float" => return None,
                "string_start" | "string_end" => name.push_str(&text.replace('\'', "\"")),
                _ => name.push_str(text),
            }
            // `a b` isn't `ab`.
            name.push('\0');
            continue;
        }
        let mut cursor = node.walk();
        let children: Vec<Node> = node.children(&mut cursor).collect();
        work.extend(children.into_iter().rev());
    }
    Some(Cow::Owned(name))
}

fn is_decimal(number: &str) -> bool {
    !number.starts_with('0') && number.bytes().all(|b| b.is_ascii_digit())
}

/// The members of every body in a file that isn't a function's, and the
/// top-level nodes.
fn members<'s>(lang: Language, tree: &Tree, src: &'s str) -> Vec<Member<'s>> {
    let is_ecma = is_ecma(lang);
    let mut found = Vec::new();
    // A stack of its own: an `else if` chain can be as deep as the file is long.
    let root = tree.root_node();
    let mut open = vec![(root, 0)];
    while let Some((node, mut scope)) = open.pop() {
        let is_body = node == root || BODIES.contains(&node.kind());
        let mut cursor = node.walk();
        let children: Vec<Node> = node.named_children(&mut cursor).collect();
        // A `{ ... } | { ... }` nests to the left: what stands before its last
        // block is the other blocks, and names nothing.
        let is_sum = matches!(node.kind(), "union_type" | "intersection_type");
        if !is_body && !is_sum {
            // What names the blocks in `node`, an `else` too: the name of a
            // class, which stays when a side changes what it extends, else
            // all that stands before the first block.
            let body = children.iter().find(|c| BODIES.contains(&c.kind()));
            let name = match (node.child_by_field_name("name"), body) {
                (Some(name), _) => Some(name.byte_range()),
                (None, Some(body)) => Some(node.start_byte()..body.start_byte()),
                (None, None) => None,
            };
            // `[ KEY ]: { ... }` holds the same members as `[KEY]: { ... }`.
            let known = is_ecma.then(|| one_name(node, src)).flatten().flatten();
            if let Some(known) = known {
                scope = hashed(&(scope, node.kind(), known));
            } else if let Some(name) = name.and_then(|n| src.get(n)) {
                scope = inside(scope, node, name);
            }
        }
        for child in children {
            let kind = child.kind();
            if is_body
                && !child.is_extra()
                && !kind.contains("comment")
                && !NO_MEMBERS.contains(&kind)
            {
                let text = src.get(child.byte_range()).unwrap_or("");
                if text.lines().any(|l| code_line(l).is_some()) {
                    let name = name(lang, child, src);
                    found.push(Member { scope, text, name });
                }
            }
            if is_body && BODIES.contains(&kind) {
                open.push((child, inside(scope, child, "")));
            } else if BODIES.contains(&kind) || HOLDERS.contains(&kind) {
                open.push((child, scope));
            }
        }
    }
    found
}

/// The scope of what stands in `node`, which has this name or header, in `scope`.
fn inside(scope: u64, node: Node, header: &str) -> u64 {
    hashed(&(scope, node.kind(), respaced(header)))
}

/// `header` with a space only between two words: `if(x)` for `if ( x )`.
fn respaced(header: &str) -> String {
    let in_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = String::with_capacity(header.len());
    for word in header.split_whitespace() {
        if out.ends_with(in_word) && word.starts_with(in_word) {
            out.push(' ');
        }
        out.push_str(word);
    }
    out
}

/// A scope: never 0, which is the file itself.
fn hashed(scope: &impl Hash) -> u64 {
    let mut hash = DefaultHasher::new();
    scope.hash(&mut hash);
    hash.finish().max(1)
}

/// How often each text occurs in a block, and in the whole file (`None`).
type Counts = HashMap<(Option<u64>, String), usize>;

/// Counts `members`, whatever their whitespace: one that a side only laid out
/// anew is not deleted.
fn counts(members: &[Member]) -> Counts {
    let mut n = HashMap::new();
    for m in members {
        let text = words(m.text);
        *n.entry((Some(m.scope), text.clone())).or_default() += 1;
        *n.entry((None, text)).or_default() += 1;
    }
    n
}

fn words(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}
