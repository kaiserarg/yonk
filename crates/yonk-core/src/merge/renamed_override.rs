//! Overrides that one side renamed by one word, after the base class did, while
//! the other side added an override that has the old word.
//!
//! ```csharp
//! public override Task Select_associate() => base.Select_associate();  // ours: was `related`
//! public override Task Select_unmapped_related() => base.Select_unmapped_related();  // theirs
//! ```
//!
//! The base class is in another file. [`renamed_member`](super::renamed_member)
//! finds a use of an old name. Here the name is new, and only the word in it is
//! old, so this looks at the words.
//!
//! # The rule
//!
//! An inherited name is the name of a method or property marked as an override
//! (`override`, `@Override`), or one behind `base.` or `super.`. One that a side
//! added is in doubt when
//!
//! - it has a word that base has in at least two inherited names; and
//! - the other side has at least two of those names, and more than half, with one
//!   and the same new text in place of that word, and nothing else in them
//!   changed. People miss a few: the merge of EF Core that this is from left 2
//!   of 14 as they were.
//!
//! The caller asks for a conflict of git there too: the base class may well
//! have the added name, as nothing in this file tells.
//!
//! # What it doesn't see
//!
//! One renamed override alone, and a rename of two words to one.

use crate::Language;
use std::collections::HashMap;
use tree_sitter::Node;

/// The inherited names of a file, each with the bytes where it stands.
pub(super) struct Inherited<'a>(HashMap<&'a str, Vec<usize>>);

impl<'a> Inherited<'a> {
    /// Whether `src` may have any: most files stop here.
    pub(super) fn possible(lang: Language, src: &str) -> bool {
        match lang.name() {
            "csharp" => src.contains("override") || src.contains("base."),
            "java" => src.contains("@Override") || src.contains("super."),
            "python" => src.contains("super()") || src.contains("override"),
            "javascript" | "typescript" | "tsx" => {
                src.contains("super.") || src.contains("override ")
            }
            _ => false,
        }
    }

    pub(super) fn of(root: Node, src: &'a str) -> Self {
        let mut out: HashMap<&str, Vec<usize>> = HashMap::new();
        let mut stack = vec![root];
        while let Some(node) = stack.pop() {
            if let Some(name) = name_of(node, src) {
                let text = src.get(name.byte_range()).unwrap_or("");
                out.entry(text).or_default().push(name.start_byte());
            }
            stack.extend(node.named_children(&mut node.walk()));
        }
        Self(out)
    }

    /// The bytes where the names `names` stand.
    pub(super) fn places(&self, names: &[&str]) -> Vec<usize> {
        let at = names.iter().filter_map(|n| self.0.get(n));
        at.flatten().copied().collect()
    }
}

/// The names that the side `adder` added under a word that `renamer` replaced
/// in most of the names of `base`.
pub(super) fn outdated<'a>(
    base: &Inherited,
    renamer: &Inherited,
    adder: &Inherited<'a>,
) -> Vec<&'a str> {
    let known = |name: &&str| base.0.contains_key(name) || renamer.0.contains_key(name);
    let added: Vec<&str> = adder.0.keys().copied().filter(|n| !known(n)).collect();
    if added.is_empty() || base.0.keys().all(|n| renamer.0.contains_key(n)) {
        return Vec::new();
    }
    let [was, is] = [base, renamer].map(|v| v.0.keys().map(|n| words(n)).collect::<Vec<_>>());
    // Whether each word asked for so far was replaced.
    let mut replaced: HashMap<String, bool> = HashMap::new();
    let mut old = |word: String| {
        let judge = || {
            let has = |name: &&Vec<String>| name.contains(&word);
            let before: Vec<_> = was.iter().filter(has).collect();
            if before.len() < 2 {
                return false;
            }
            let mut to: HashMap<&[String], usize> = HashMap::new();
            for name in before.iter().filter(|n| !is.contains(n)) {
                // By chance two names can fit; each text counts once a name.
                let mut fits: Vec<_> = is.iter().filter_map(|n| instead(name, n, &word)).collect();
                fits.sort_unstable();
                fits.dedup();
                for text in fits {
                    *to.entry(text).or_default() += 1;
                }
            }
            to.values().any(|&n| n >= 2 && n * 2 > before.len())
        };
        if let Some(known) = replaced.get(&word) {
            return *known;
        }
        let found = judge();
        replaced.insert(word, found);
        found
    };
    let mut out = added;
    out.retain(|name| words(name).into_iter().any(&mut old));
    out
}

/// The words that `new` has wherever `old` has `word`, if that is the only
/// difference.
fn instead<'a>(old: &[String], new: &'a [String], word: &str) -> Option<&'a [String]> {
    let first = old.iter().position(|w| w == word)?;
    let count = old.iter().filter(|w| *w == word).count();
    let kept = old.len() - count;
    let len = new.len().checked_sub(kept)? / count;
    if len == 0 || kept + len * count != new.len() {
        return None;
    }
    let text = new.get(first..first + len)?;
    let mut rest = new;
    for w in old {
        let part = if w == word {
            text
        } else {
            std::slice::from_ref(w)
        };
        rest = rest.strip_prefix(part)?;
    }
    Some(text)
}

/// The words of a name, in lower case: `Select_requiredRelated` has three.
fn words(name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut word = String::new();
    let mut chars = name.chars().peekable();
    let mut last = ' ';
    while let Some(c) = chars.next() {
        // `getURL`, `URLPath`
        let lower_next = chars.peek().is_some_and(|n| n.is_lowercase());
        let starts = c.is_uppercase() && (!last.is_uppercase() || lower_next);
        if (starts || !c.is_alphanumeric()) && !word.is_empty() {
            out.push(std::mem::take(&mut word));
        }
        if c.is_alphanumeric() {
            word.extend(c.to_lowercase());
        }
        last = c;
    }
    if !word.is_empty() {
        out.push(word);
    }
    out
}

/// The inherited name that `node` declares or uses.
fn name_of<'t>(node: Node<'t>, src: &str) -> Option<Node<'t>> {
    let text = |n: Node| src.get(n.byte_range()).unwrap_or("");
    let field = |name| node.child_by_field_name(name);
    let name = match node.kind() {
        // C#, TypeScript, Python, Java.
        "member_access_expression" => {
            field("name").filter(|_| field("expression").is_some_and(|o| text(o) == "base"))
        }
        "member_expression" => {
            field("property").filter(|_| field("object").is_some_and(|o| o.kind() == "super"))
        }
        "attribute" => {
            let object = field("object").filter(|o| o.kind() == "call");
            let function = object.and_then(|o| o.child_by_field_name("function"));
            field("attribute").filter(|_| function.is_some_and(|f| text(f) == "super"))
        }
        "method_invocation" => {
            field("name").filter(|_| field("object").is_some_and(|o| o.kind() == "super"))
        }
        "method_declaration"
        | "property_declaration"
        | "method_definition"
        | "public_field_definition" => field("name").filter(|_| {
            let mut cursor = node.walk();
            let found = node.children(&mut cursor).any(|c| match c.kind() {
                "modifier" => text(c) == "override",
                "override_modifier" => true,
                "modifiers" => c
                    .named_children(&mut c.walk())
                    .any(|m| text(m) == "@Override"),
                _ => false,
            });
            found
        }),
        "decorated_definition" => {
            let mut cursor = node.walk();
            let marked = node
                .children(&mut cursor)
                .filter(|c| c.kind() == "decorator")
                .any(|d| matches!(text(d).trim(), "@override" | "@typing.override"));
            let function =
                field("definition").filter(|d| marked && d.kind() == "function_definition");
            function.and_then(|f| f.child_by_field_name("name"))
        }
        _ => None,
    }?;
    // `base.Select<T>()`
    match name.kind() {
        "generic_name" => name.named_child(0),
        _ => Some(name),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_have_words() {
        for (name, want) in [
            ("Select_requiredRelated", "select required related"),
            ("getURLPath", "get url path"),
            ("__init__", "init"),
            ("utf8Name", "utf8 name"),
            ("ÜberÄnderung", "über änderung"),
            ("_", ""),
        ] {
            assert_eq!(words(name).join(" "), want, "{name}");
        }
    }

    #[test]
    fn one_word_replaced() {
        for (old, new, want) in [
            ("related", "associate", Some("associate")),
            ("selectRelated", "selectLinkedItem", Some("linked item")),
            ("related_to_related", "item_to_item", Some("item")),
            ("related_to_related", "item_to_thing", None),
            ("selectRelated", "select", None),
            ("selectRelated", "pickItem", None),
            ("related_related", "a_b_c", None),
        ] {
            let [old, new] = [old, new].map(words);
            let got = instead(&old, &new, "related").map(|w| w.join(" "));
            assert_eq!(got.as_deref(), want, "{old:?} {new:?}");
        }
    }
}
