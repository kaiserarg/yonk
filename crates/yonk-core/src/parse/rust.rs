//! Rust language pack.
//!
//! Entities, by top-level item:
//!
//! | Item | Kind | Name |
//! | --- | --- | --- |
//! | `fn`, `macro_rules!` | `Function` | `f`, `m` |
//! | `struct`, `enum`, `union`, `type`, `mod m;` | `Type` | the declared name |
//! | `const`, `static` | `Constant` | the declared name |
//! | `use`, `extern crate` | `Import` | adjacent ones fold into one block |
//! | `impl` | `Class` | `Type` or `Trait for Type` (generic arguments kept) |
//! | `trait` | `Class` | the trait name |
//! | `mod m { ... }` | `Class` | the module name |
//!
//! `impl`, `trait` and inline `mod` blocks are split into members (see
//! [`member_name`]), named `Owner.member` like every pack: `Foo.new`,
//! `Display for Foo.fmt`, `tests.it_works`. So two agents adding methods to
//! one `impl`, or tests to one `mod tests`, merge cleanly.
//!
//! Top-level enums, structs and unions are split the same way into their
//! variants or named fields (`Cmd.Merge`, `Options.field diff3`), and a top-level
//! function into the arms of its one dispatch `match` (`run.Cmd::Merge`,
//! see [`dispatch_arms`]); their header keeps its `Type` or `Function`
//! kind. So two agents that each add a subcommand (a `Cmd` variant and its
//! arm) merge cleanly. A named field is keyed `field <name>`, never by its
//! bare name, so a field and its getter (`Foo.field len` in `struct Foo`,
//! `Foo.len` in `impl Foo`) are two keys rather than a duplicate `Foo.len`,
//! whose `#n` numbering would send any change to them to the line merge. A method of an `impl` splits the same way, one level
//! deeper: its header is the `Method` `Foo.run` and its arms are
//! `Foo.run.Cmd::Merge`. A split is all or nothing: any member that is not on
//! lines of its own, a repeated name, or an arm that is not a plain
//! `Path::Variant` pattern (a guard, `|`, `_`, a binding) leaves the item
//! whole. The merge engine never reorders such members: if a side moves
//! them, git's line merge decides. Doc comments
//! (`///`, `/** */`), plain comments and `#[attributes]` directly above an
//! item belong to it; inner docs (`//!`) and inner attributes (`#![...]`)
//! never do. Top-level macro invocations (`thread_local! { ... }`) and
//! `extern "C"` blocks are left between entities.

use super::{field_text, named_children, text, Item, LanguagePack};
use crate::EntityKind;
use tree_sitter::Node;

pub(super) const PACKS: &[&dyn LanguagePack] = &[&Rust];

/// `.rs`.
struct Rust;

impl LanguagePack for Rust {
    fn name(&self) -> &'static str {
        "rust"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["rs"]
    }
    fn grammar(&self) -> tree_sitter::Language {
        tree_sitter_rust::LANGUAGE.into()
    }
    fn collect(&self, root: Node, src: &str, items: &mut Vec<Item>) {
        collect(root, src, items);
    }
    /// `impl`, `trait` and `mod` members nest inside their block.
    fn nests_members(&self) -> bool {
        true
    }
    /// `const _: () = ...;` (compile-time assertions) may repeat.
    fn may_repeat(&self, name: &str) -> bool {
        name == "_"
    }
    fn is_identifier(&self, kind: &str) -> bool {
        matches!(
            kind,
            "identifier" | "field_identifier" | "type_identifier" | "shorthand_field_identifier"
        )
    }
}

/// Collect the top-level entities of a `source_file` node.
fn collect(root: Node, src: &str, items: &mut Vec<Item>) {
    let children = named_children(root);
    for (i, node) in children.iter().enumerate() {
        let start = leading_start(&children, i, src);
        let end = node.end_byte();
        let mut push = |kind, name: &str| {
            items.push(Item {
                kind,
                name: name.to_string(),
                start,
                end,
            })
        };
        match node.kind() {
            "use_declaration" | "extern_crate_declaration" => push(EntityKind::Import, "use"),
            "impl_item" | "trait_item" | "mod_item" => {
                let body = node.child_by_field_name("body");
                let Some(name) = block_name(*node, src) else {
                    continue;
                };
                let split_fns = node.kind() == "impl_item";
                match body {
                    Some(body) => push_block(items, &name, start, end, body, src, split_fns),
                    // `mod m;`: a module declaration, one line each, so
                    // parallel additions to `lib.rs` merge cleanly.
                    None => push(EntityKind::Type, &name),
                }
            }
            kind => {
                let Some((kind, name)) = item(*node, kind, src) else {
                    continue;
                };
                let members = match node.kind() {
                    "struct_item" | "enum_item" | "union_item" => fields(*node, src),
                    "function_item" => dispatch_arms(*node, src),
                    _ => None,
                };
                match members {
                    Some(members) => push_members(items, kind, name, start, end, &members, src),
                    None => push(kind, name),
                }
            }
        }
    }
}

/// A member of a container: its name and byte range, its annotations
/// (doc comments, attributes) and trailing `,` or `;` included.
type Member = (String, usize, usize);

/// The variants of an `enum`, or the named fields of a `struct` or `union`,
/// keyed by name (a field as `field <name>`, apart from a same-named method
/// in an `impl` of the type), so two agents adding a different variant or
/// field merge cleanly. `None` (the item stays whole) unless every member owns its
/// lines and every name is unique: a one-line `enum E { A, B }` or a tuple
/// struct is not split.
fn fields(node: Node, src: &str) -> Option<Vec<Member>> {
    let body = node.child_by_field_name("body")?;
    let want = match body.kind() {
        "enum_variant_list" => "enum_variant",
        "field_declaration_list" => "field_declaration",
        _ => return None,
    };
    let children = named_children(body);
    let mut out = Vec::with_capacity(children.len());
    for (i, child) in children.iter().enumerate() {
        if child.kind() != want {
            if is_annotation(*child, src) {
                continue;
            }
            return None;
        }
        let name = field_text(*child, "name", src)?;
        let key = if want == "field_declaration" {
            format!("field {name}")
        } else {
            name.to_string()
        };
        out.push(member(&children, i, key, src)?);
    }
    distinct(out)
}

/// The arms of the one dispatch `match` in a function's body, keyed by
/// their enum path (`Cmd::Merge`), so two agents each adding a subcommand
/// and its arm merge cleanly. The `match` must be a statement or the tail
/// expression of the body, and every arm a plain `Path::Variant`,
/// `Path::Variant(..)` or `Path::Variant { .. }` pattern with no guard and
/// no `|`, each path used once and each arm on lines of its own. Anything
/// else, or more than one such `match`, leaves the function whole.
fn dispatch_arms(func: Node, src: &str) -> Option<Vec<Member>> {
    let body = func.child_by_field_name("body")?;
    let mut found = None;
    for stmt in named_children(body) {
        let expr = match stmt.kind() {
            "expression_statement" => stmt.named_child(0),
            _ => Some(stmt),
        };
        let Some(m) = expr.filter(|e| e.kind() == "match_expression") else {
            continue;
        };
        if let Some(arms) = keyed_arms(m, src) {
            if found.is_some() {
                return None;
            }
            found = Some(arms);
        }
    }
    found
}

/// The arms of `m`, if every one is keyed by an enum path (see
/// [`dispatch_arms`]).
fn keyed_arms(m: Node, src: &str) -> Option<Vec<Member>> {
    let block = m.child_by_field_name("body")?;
    let children = named_children(block);
    let mut out = Vec::with_capacity(children.len());
    for (i, arm) in children.iter().enumerate() {
        if arm.kind() != "match_arm" {
            if is_annotation(*arm, src) {
                continue;
            }
            return None;
        }
        let pattern = arm.child_by_field_name("pattern")?;
        if pattern.child_by_field_name("condition").is_some() || pattern.named_child_count() != 1 {
            return None;
        }
        let key = variant_path(pattern.named_child(0)?, src)?;
        out.push(member(&children, i, key, src)?);
    }
    distinct(out)
}

/// The enum path a pattern matches, whitespace removed: `Cmd::Merge` for
/// `Cmd::Merge`, `Cmd::Merge(args)` and `Cmd::Merge { .. }`. `None` for any
/// other pattern (a binding, a literal, `_`, an or-pattern, a plain
/// `Variant` brought in by `use`).
fn variant_path(pattern: Node, src: &str) -> Option<String> {
    let path = match pattern.kind() {
        "scoped_identifier" => pattern,
        "tuple_struct_pattern" | "struct_pattern" => pattern.child_by_field_name("type")?,
        _ => return None,
    };
    if !matches!(path.kind(), "scoped_identifier" | "scoped_type_identifier") {
        return None;
    }
    let key: String = text(path, src).split_whitespace().collect();
    // `.` separates owner and member, `#` marks duplicates: a path has
    // neither, but never let one into a name.
    (!key.contains(['.', '#'])).then_some(key)
}

/// `children[idx]` as a member named `name`, if it owns its lines: it
/// starts a line (after its annotations) and only whitespace follows its
/// trailing `,` or `;` on its last line.
fn member(children: &[Node], idx: usize, name: String, src: &str) -> Option<Member> {
    let bytes = src.as_bytes();
    let node = children.get(idx)?;
    let start = leading_start(children, idx, src);
    let mut end = node.end_byte();
    let mut e = end;
    while matches!(bytes.get(e), Some(b' ' | b'\t')) {
        e += 1;
    }
    if matches!(bytes.get(e), Some(b',' | b';')) {
        end = e + 1;
    }
    let rest = bytes.get(end..)?;
    let owns = starts_line(bytes, start)
        && rest
            .iter()
            .take_while(|&&b| b != b'\n')
            .all(u8::is_ascii_whitespace);
    owns.then_some((name, start, end))
}

/// `members`, if there is at least one and no two share a name.
fn distinct(members: Vec<Member>) -> Option<Vec<Member>> {
    let mut seen = std::collections::HashSet::with_capacity(members.len());
    let unique = members.iter().all(|(n, _, _)| seen.insert(n.as_str()));
    (unique && !members.is_empty()).then_some(members)
}

/// The kind and name of a simple item (no members), if it is an entity.
fn item<'a>(node: Node, kind: &str, src: &'a str) -> Option<(EntityKind, &'a str)> {
    let kind = match kind {
        "function_item" | "function_signature_item" | "macro_definition" => EntityKind::Function,
        "struct_item" | "enum_item" | "union_item" | "type_item" => EntityKind::Type,
        "const_item" | "static_item" => EntityKind::Constant,
        _ => return None,
    };
    Some((kind, field_text(node, "name", src)?))
}

/// The name of an `impl`, `trait` or `mod` block: `Foo<T>`, `Display for
/// Foo<T>`, `!Send for Foo`, the trait name, the module name. Whitespace is
/// collapsed so reformatting a header keeps its identity.
fn block_name(node: Node, src: &str) -> Option<String> {
    if node.kind() != "impl_item" {
        return field_text(node, "name", src).map(str::to_string);
    }
    let ty = squash(field_text(node, "type", src)?);
    let Some(tr) = node.child_by_field_name("trait") else {
        return Some(ty);
    };
    let mut cursor = node.walk();
    let negative = node
        .children(&mut cursor)
        .take_while(|c| c.id() != tr.id())
        .any(|c| c.kind() == "!");
    let neg = if negative { "!" } else { "" };
    Some(format!("{neg}{} for {ty}", squash(text(tr, src))))
}

/// `s` with every whitespace run turned into one space.
fn squash(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The name of a member of an `impl`, `trait` or `mod` body that becomes its
/// own entity, if it is one. In an `impl` or `trait`: functions, associated
/// consts and types. In a `mod`: every item, kept whole; nested blocks are
/// prefixed (`impl Foo`, `trait T`, `mod m`) and `use` declarations are named
/// by their path (`use super::*`) so they never clash with the item they
/// import or with each other.
fn member_name(member: Node, src: &str) -> Option<String> {
    let kind = member.kind();
    if let Some((_, name)) = item(member, kind, src) {
        return Some(name.to_string());
    }
    match kind {
        "associated_type" => field_text(member, "name", src).map(str::to_string),
        "impl_item" => block_name(member, src).map(|n| format!("impl {n}")),
        "trait_item" => block_name(member, src).map(|n| format!("trait {n}")),
        "mod_item" => block_name(member, src).map(|n| format!("mod {n}")),
        "use_declaration" | "extern_crate_declaration" => {
            let t = squash(text(member, src));
            let t = t.strip_suffix(';').unwrap_or(&t).trim_end();
            // `.` separates owner and member; never put one in a name.
            Some(t.replace('.', "_"))
        }
        _ => None,
    }
}

/// Split a block into a `Class` header entity, one `Method` per member and
/// interstitials for the rest (like `push_class`, but with Rust's comments
/// and attributes attached to the members).
///
/// With `split_fns` (an `impl` block), a method whose body holds one
/// dispatch `match` (see [`dispatch_arms`]) is split once more: a `Method`
/// header `Owner.f` up to its first arm, then one `Method` per arm named
/// `Owner.f.Path::Variant`. So two agents each adding an arm to a method's
/// match merge cleanly. Not when `owner` holds a `.` (a const generic
/// argument), which would make the three levels ambiguous.
fn push_block(
    items: &mut Vec<Item>,
    owner: &str,
    start: usize,
    end: usize,
    body: Node,
    src: &str,
    split_fns: bool,
) {
    let children = named_children(body);
    let split_fns = split_fns && !owner.contains(['.', '#']);
    let mut members: Vec<Member> = Vec::with_capacity(children.len());
    let mut arms: Vec<(usize, Vec<Member>)> = Vec::new();
    for (i, m) in children.iter().enumerate() {
        let Some(name) = member_name(*m, src) else {
            continue;
        };
        if split_fns && m.kind() == "function_item" {
            if let Some(found) = dispatch_arms(*m, src) {
                arms.push((members.len(), found));
            }
        }
        members.push((name, leading_start(&children, i, src), m.end_byte()));
    }
    let first = items.len() + 1;
    push_members(items, EntityKind::Class, owner, start, end, &members, src);
    // Back to front, so the earlier members' indices stay valid.
    for (k, found) in arms.into_iter().rev() {
        let Some((name, m_start, m_end)) = members.get(k) else {
            continue;
        };
        let mut split = Vec::with_capacity(found.len() + 1);
        let method = format!("{owner}.{name}");
        push_members(
            &mut split,
            EntityKind::Method,
            &method,
            *m_start,
            *m_end,
            &found,
            src,
        );
        let at = first + k;
        if items.get(at).is_some_and(|it| it.name == method) {
            items.splice(at..=at, split);
        }
    }
}

/// Push a header entity of `kind` named `owner` spanning `start..end`, then
/// one `Method` per member named `owner.member`. The header ends where the
/// first member's line starts; the code after the last member (closing
/// braces) is left to the interstitials.
fn push_members(
    items: &mut Vec<Item>,
    kind: EntityKind,
    owner: &str,
    start: usize,
    end: usize,
    members: &[Member],
    src: &str,
) {
    let bytes = src.as_bytes();
    let header_end = members
        .first()
        .map_or(end, |(_, s, _)| line_start(bytes, *s).max(start));
    items.push(Item {
        kind,
        name: owner.to_string(),
        start,
        end: header_end,
    });
    for (name, m_start, m_end) in members {
        items.push(Item {
            kind: EntityKind::Method,
            name: format!("{owner}.{name}"),
            start: *m_start,
            end: *m_end,
        });
    }
}

/// Whether `node` annotates the item after it: an outer doc comment, a plain
/// comment or an outer attribute. Inner docs (`//!`, `/*!`) and inner
/// attributes (`#![...]`) describe the enclosing module instead.
fn is_annotation(node: Node, src: &str) -> bool {
    match node.kind() {
        "attribute_item" => true,
        "line_comment" | "block_comment" => {
            let t = text(node, src);
            !(t.starts_with("//!") || t.starts_with("/*!"))
        }
        _ => false,
    }
}

/// Start of `children[idx]` extended back over the comments and attributes
/// that annotate it: a run of annotations, each starting its own line, with
/// no blank line between them and the item. (tree-sitter-rust ends a doc
/// line comment after its newline and a plain one before it, so the newline
/// a comment swallowed counts too.)
fn leading_start(children: &[Node], idx: usize, src: &str) -> usize {
    let bytes = src.as_bytes();
    let Some(node) = children.get(idx) else {
        return 0;
    };
    let mut start = node.start_byte();
    for prev in children[..idx].iter().rev() {
        if !is_annotation(*prev, src) {
            break;
        }
        let Some(gap) = bytes.get(prev.end_byte()..start) else {
            break;
        };
        let swallowed = usize::from(text(*prev, src).ends_with('\n'));
        let newlines = gap.iter().filter(|&&b| b == b'\n').count() + swallowed;
        if !gap.iter().all(u8::is_ascii_whitespace) || newlines > 1 {
            break;
        }
        // A comment trailing code on the same line belongs to that code.
        if !starts_line(bytes, prev.start_byte()) {
            break;
        }
        start = prev.start_byte();
    }
    start
}

/// Whether only spaces or tabs precede `pos` on its line.
fn starts_line(bytes: &[u8], pos: usize) -> bool {
    bytes[..pos.min(bytes.len())]
        .iter()
        .rev()
        .take_while(|&&b| b != b'\n')
        .all(|&b| b == b' ' || b == b'\t')
}

/// `pos` moved back over the indentation before it, if only indentation
/// precedes it on its line.
fn line_start(bytes: &[u8], pos: usize) -> usize {
    if !starts_line(bytes, pos) {
        return pos;
    }
    let mut s = pos.min(bytes.len());
    while s > 0 && matches!(bytes[s - 1], b' ' | b'\t') {
        s -= 1;
    }
    s
}

#[cfg(test)]
#[path = "rust_members_tests.rs"]
mod members_tests;

#[cfg(test)]
#[path = "rust_impl_arms_tests.rs"]
mod impl_arms_tests;

#[cfg(test)]
mod tests {
    use super::super::conformance::{
        assert_conflicts, assert_entity_merge, assert_rejects, assert_tiles, named,
    };
    use super::super::parse_entities;
    use crate::checks::check;
    use crate::line::{merge_lines, Labels};
    use crate::merge::{
        merge_files_report, FallbackReason, MergeOptions, MergeOutcome, MergeStrategy, Rejection,
    };
    use crate::EntityKind::{self, Class, Constant, Function, Import, Method, Type};
    use crate::Language;
    use std::path::{Path, PathBuf};

    const SAMPLE: &str = include_str!("fixtures/sample.rs");

    fn rust() -> Language {
        Language::from_name("rust").expect("the rust pack is registered")
    }

    /// The text of entity `(kind, name)` in `src`.
    fn span(src: &str, kind: EntityKind, name: &str) -> String {
        let e = assert_tiles(rust(), src)
            .into_iter()
            .find(|e| e.kind == kind && e.name == name)
            .unwrap_or_else(|| panic!("no {kind:?} {name}"));
        src[e.span].to_string()
    }

    #[test]
    fn detected_by_extension() {
        assert_eq!(Language::from_path(Path::new("src/lib.rs")), Some(rust()));
        assert_eq!(Language::from_path(Path::new("MAIN.RS")), Some(rust()));
        assert_eq!(rust().name(), "rust");
        assert!(rust().nests_members());
        assert!(rust().may_repeat("_"));
        assert!(!rust().may_repeat("main"));
    }

    #[test]
    fn sample_entities() {
        let want: &[(EntityKind, &str)] = &[
            (Import, "use"),
            (Type, "parse"),
            (Type, "helpers"),
            (Constant, "MAX"),
            (Constant, "GREETING"),
            (Constant, "_"),
            (Type, "Point"),
            (Method, "Point.field x"),
            (Method, "Point.field y"),
            (Type, "Shape"),
            (Method, "Shape.Circle"),
            (Method, "Shape.Square"),
            (Type, "Bits"),
            (Method, "Bits.field i"),
            (Method, "Bits.field f"),
            (Type, "Map"),
            (Function, "build"),
            (Function, "square"),
            (Class, "Point<T>"),
            (Method, "Point<T>.new"),
            (Method, "Point<T>.ORIGIN_NAME"),
            (Method, "Point<T>.swap"),
            (Class, "fmt::Display for Point<T>"),
            (Method, "fmt::Display for Point<T>.fmt"),
            (Class, "Send for Bits"),
            (Class, "Area"),
            (Method, "Area.Unit"),
            (Method, "Area.SIDES"),
            (Method, "Area.area"),
            (Method, "Area.double"),
            (Class, "tests"),
            (Method, "tests.use super::*"),
            (Method, "tests.builds"),
            (Method, "tests.Fixture"),
            (Method, "tests.impl Fixture"),
        ];
        let want: Vec<_> = want.iter().map(|(k, n)| (*k, n.to_string())).collect();
        assert_eq!(named(rust(), SAMPLE), want);
    }

    #[test]
    fn docs_comments_and_attributes_belong_to_their_item() {
        let cases: &[(EntityKind, &str, &str)] = &[
            (Constant, "MAX", "/// Largest size.\npub const"),
            (Type, "helpers", "#[cfg(test)]\nmod helpers;"),
            (Type, "Point", "/// A point.\n#[derive(Debug, Clone)]\npub struct"),
            (Function, "build", "/// Builds things.\npub fn build"),
            (Method, "Point<T>.new", "    /// Makes a point.\n    #[must_use]\n    pub fn new"),
            (Class, "tests", "#[cfg(test)]\nmod tests {"),
            (Method, "tests.builds", "    #[test]\n    fn builds"),
        ];
        for (kind, name, prefix) in cases {
            let text = span(SAMPLE, *kind, name);
            assert!(text.starts_with(prefix), "{name}: {text:?}");
        }
        // Inner docs, inner attributes and a comment cut off by a blank line
        // annotate nothing.
        let first = span(SAMPLE, Import, "use");
        assert!(first.starts_with("use std::collections"), "{first:?}");
        assert!(!span(SAMPLE, Function, "build").contains("Loose comment"));
        // An impl header runs to its first member; trait impls keep the
        // trait path, negative and unsafe impls their marker.
        assert_eq!(
            span(SAMPLE, Class, "Point<T>"),
            "impl<T: Copy> Point<T> {\n"
        );
        let src = "struct A;\nimpl !Sync for A {}\nimpl<T>\n    From<T>\n    for A {}\n";
        let names: Vec<_> = named(rust(), src).into_iter().map(|(_, n)| n).collect();
        assert_eq!(names, ["A", "!Sync for A", "From<T> for A"]);
    }

    #[test]
    fn plain_and_doc_comments_attach_alike() {
        // tree-sitter-rust ends a `///` comment after its newline and a `//`
        // one before it; both attach directly above, neither across a blank.
        for c in ["// plain", "/// doc", "/* block */", "/** doc */"] {
            let near = format!("fn a() {{}}\n{c}\nfn b() {{}}\n");
            assert!(span(&near, Function, "b").starts_with(c), "{c}");
            let far = format!("fn a() {{}}\n{c}\n\nfn b() {{}}\n");
            assert!(span(&far, Function, "b").starts_with("fn b"), "{c}");
        }
        // A comment trailing code stays with that code.
        let src = "fn a() {} // about a\nfn b() {}\n";
        assert_eq!(span(src, Function, "b"), "fn b() {}\n");
    }

    #[test]
    fn tiles_edge_cases() {
        for src in [
            "",
            "fn f() {}",
            "fn f() {}\r\nfn g() {}\r\n",
            "// only a comment\n",
            "//! inner doc\n",
            "impl A { fn a() {} fn b() {} }",
            "mod m { fn a() {} }\nmod n {}\n",
            "trait T {}\nimpl T for () {}\n",
            "fn f() {}\nfn f() {}\n",
            SAMPLE,
        ] {
            assert_tiles(rust(), src);
        }
        // Every prefix of the sample that still parses tiles too.
        for (i, _) in SAMPLE.match_indices('\n') {
            let prefix = &SAMPLE[..=i];
            if parse_entities(rust(), prefix).is_ok() {
                assert_tiles(rust(), prefix);
            }
        }
    }

    #[test]
    fn syntax_errors_are_rejected() {
        for src in [
            "fn f( {}\n",
            "struct S { a: }\n",
            "impl A { fn a() }\n",
            "fn f() { let x = ; }\n",
            "mod m {\n",
        ] {
            assert_rejects(rust(), src);
        }
    }

    #[test]
    fn same_name_members_of_two_impls_stay_apart() {
        let src = "impl A { fn new() {} }\nimpl B { fn new() {} }\nimpl A { fn other() {} }\n";
        let names: Vec<_> = named(rust(), src).into_iter().map(|(_, n)| n).collect();
        assert_eq!(names, ["A", "A.new", "B", "B.new", "A#2", "A.other"]);
    }

    #[test]
    fn rename_and_new_call_is_flagged() {
        let dir = fixtures().join("rs_rename_and_call");
        let [b, o, t, m] = ["base", "ours", "theirs", "resolved"].map(|f| read(&dir, f));
        let found = check(rust(), &b, &o, &t, &m);
        assert!(
            found.iter().any(|f| f.symbol == "load"),
            "{found:?}"
        );
    }

    /// Dogfood: every Rust file of the workspace parses and tiles, and two
    /// functions added after its imports, or two tests added at the end of its
    /// `mod tests`, by both sides merge cleanly.
    ///
    /// The parse wall-clock cap is off (only the tick limits apply), so the
    /// result doesn't depend on machine load: on a busy machine the clock
    /// cancelled the parse of the 350 KB `merge.rs` and the merge took the
    /// line fallback, which conflicts here (bead yonk-6q53).
    #[test]
    fn workspace_sources_parse_and_tile() {
        crate::parse::without_parse_clock(workspace_sources_parse_and_tile_body);
    }

    fn workspace_sources_parse_and_tile_body() {
        let root = crate::test_support::manifest_dir().join("../..");
        let mut stack = vec![root.join("crates")];
        let (mut files, mut merged, mut tested) = (0, 0, 0);
        while let Some(dir) = stack.pop() {
            for entry in std::fs::read_dir(&dir).expect("read dir").filter_map(Result::ok) {
                let p = entry.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|e| e == "rs") {
                    let src = std::fs::read_to_string(&p).expect("read source");
                    let entities = assert_tiles(rust(), &src);
                    assert!(
                        entities.iter().any(|e| e.kind != EntityKind::Interstitial)
                            || src.trim().is_empty(),
                        "{}: no entities",
                        p.display()
                    );
                    // Both sides add a function after the imports, right
                    // before the first item that follows them (after any
                    // stand-alone section comment, which the merge keeps
                    // with the imports: see the follow-up on such comments).
                    let first_import = entities.iter().position(|e| e.kind == Import);
                    if let Some(i) = first_import {
                        let next_item = entities[i..]
                            .iter()
                            .find(|e| !matches!(e.kind, Import | EntityKind::Interstitial));
                        let (at, o, t) = match next_item {
                            Some(e) => (
                                e.span.start,
                                "fn yonk_ours() {}\n\n",
                                "fn yonk_theirs() {}\n\n",
                            ),
                            None => (
                                entities[i].span.end,
                                "\nfn yonk_ours() {}\n",
                                "\nfn yonk_theirs() {}\n",
                            ),
                        };
                        let (head, tail) = src.split_at(at);
                        let ours = format!("{head}{o}{tail}");
                        let theirs = format!("{head}{t}{tail}");
                        let want = format!("{head}{o}{t}{tail}");
                        assert_entity_merge("dogfood.rs", &src, &ours, &theirs, &want);
                        merged += 1;
                    }
                    // Both sides add a test at the end of `mod tests`.
                    let last_test = entities
                        .iter()
                        .rev()
                        .find(|e| e.kind == Method && e.name.starts_with("tests."))
                        .map(|e| e.span.end);
                    if let Some(at) = last_test {
                        let (head, tail) = src.split_at(at);
                        let o = "\n    #[test]\n    fn yonk_ours() {}\n";
                        let t = "\n    #[test]\n    fn yonk_theirs() {}\n";
                        let ours = format!("{head}{o}{tail}");
                        let theirs = format!("{head}{t}{tail}");
                        let want = format!("{head}{o}{t}{tail}");
                        assert_entity_merge("dogfood.rs", &src, &ours, &theirs, &want);
                        tested += 1;
                    }
                    files += 1;
                }
            }
        }
        assert!(
            files > 20 && merged > 10 && tested > 10,
            "only {files} files, {merged} merged, {tested} tested"
        );
    }

    fn fixtures() -> PathBuf {
        crate::test_support::manifest_dir().join("../../tests/fixtures")
    }

    fn read(dir: &Path, name: &str) -> String {
        let p = dir.join(format!("{name}.rs"));
        std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
    }

    /// Every Rust case of the corpus (`tests/fixtures/rs_*`) goes through the
    /// merge driver's entry point. The corpus test (`tests/fixtures.rs`)
    /// checks the outcome too; this adds the Rust-only markers: `expect_conflict` (must conflict),
    /// `expect_fallback` (a syntax error sends it to the line merge),
    /// `line_conflicts` (a plain line merge conflicts, so the clean entity
    /// merge is a real win), `expect_finding` (`<label> <symbol>` lines the
    /// semantic checks must report on the result).
    #[test]
    fn merge_fixtures() {
        let mut dirs: Vec<_> = std::fs::read_dir(fixtures())
            .expect("fixture dir")
            .filter_map(Result::ok)
            .map(|e| e.path())
            .filter(|p| p.is_dir() && p.join("base.rs").exists())
            .collect();
        dirs.sort();
        assert!(dirs.len() >= 10, "fixtures missing: {dirs:?}");
        for dir in dirs {
            let case = dir.file_name().and_then(|n| n.to_str()).unwrap_or("?");
            let has = |m: &str| dir.join(m).exists();
            let [b, o, t] = ["base", "ours", "theirs"].map(|f| read(&dir, f));
            let path = format!("{case}.rs");
            if has("line_conflicts") {
                let lm = merge_lines(&b, &o, &t, &Labels::default());
                assert!(!lm.is_clean(), "{case}: a line merge is already clean");
            }
            if has("expect_conflict") {
                assert_conflicts(&path, &b, &o, &t);
                continue;
            }
            let want = read(&dir, "expected");
            if has("expect_fallback") {
                assert!(parse_entities(rust(), &o).is_err(), "{case}");
                let r = merge_files_report(Path::new(&path), &b, &o, &t, &MergeOptions::default())
                    .unwrap_or_else(|e| panic!("{case}: {e}"));
                assert_eq!(
                    r.strategy,
                    MergeStrategy::Line(FallbackReason::ParseError),
                    "{case}"
                );
                assert_eq!(r.outcome.text(), want, "{case}");
                assert_eq!(r.outcome.conflicts(), 0, "{case}");
            } else if has("expect_findings") {
                // A clean merge with a broken reference (a call to a name one
                // side renamed) is never trusted: validation rejects it and
                // git's line merge, clean here, is returned instead.
                let r = merge_files_report(Path::new(&path), &b, &o, &t, &MergeOptions::default())
                    .unwrap_or_else(|e| panic!("{case}: {e}"));
                assert_eq!(
                    r.strategy,
                    MergeStrategy::Line(FallbackReason::InvalidResult(
                        Rejection::UnresolvedName
                    )),
                    "{case}"
                );
                assert_eq!(r.outcome, MergeOutcome::Clean(want.clone()), "{case}");
            } else {
                assert_entity_merge(&path, &b, &o, &t, &want);
            }
            if let Ok(spec) = std::fs::read_to_string(dir.join("expect_finding")) {
                let found = check(rust(), &b, &o, &t, &want);
                for line in spec.lines().filter(|l| !l.trim().is_empty()) {
                    let hit = found
                        .iter()
                        .any(|f| format!("{} {}", f.kind.label(), f.symbol) == line.trim());
                    assert!(hit, "{case}: no `{line}` in {found:?}");
                }
            }
        }
    }
}
