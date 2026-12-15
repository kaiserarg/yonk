//! Java language pack: packages, imports, classes, interfaces, enums,
//! records, annotation types, and their members (methods, constructors,
//! fields, enum constants, nested types). The members of a nested type are
//! entities too (`Outer.Inner.member`).
//!
//! Members are `Class.member`. Overloads share a name and are numbered
//! `#2`, `#3` in source order by the tiler, like any repeated key. Javadoc
//! and comments directly above a declaration belong to it; annotations are
//! part of the declaration's `modifiers` node, so they come along anyway.

use super::{
    field_text, leading_start_with, named_children, owns_lines, push_class_with, Item,
    LanguagePack,
};
use crate::EntityKind;
use tree_sitter::Node;

pub(super) const PACKS: &[&dyn LanguagePack] = &[&Java];

/// `.java`.
struct Java;

impl LanguagePack for Java {
    fn name(&self) -> &'static str {
        "java"
    }
    fn extensions(&self) -> &'static [&'static str] {
        &["java"]
    }
    fn grammar(&self) -> tree_sitter::Language {
        tree_sitter_java::LANGUAGE.into()
    }
    fn collect(&self, root: Node, src: &str, items: &mut Vec<Item>) {
        collect(root, src, items);
    }
    /// A nested class's members may move, like a top-level class's.
    fn orders_deep_members(&self) -> bool {
        false
    }
}

/// Java's comment node kinds: they attach to the declaration below them.
fn is_comment(kind: &str) -> bool {
    matches!(kind, "line_comment" | "block_comment")
}

/// Collect the top-level entities of a `program` node.
fn collect(root: Node, src: &str, items: &mut Vec<Item>) {
    let children = named_children(root);
    for (i, node) in children.iter().enumerate() {
        let start = leading_start_with(&children, i, src, is_comment);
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
            "package_declaration" => push(EntityKind::Constant, "package"),
            "module_declaration" => push(EntityKind::Constant, "module"),
            "import_declaration" => push(EntityKind::Import, "import"),
            kind if is_type_declaration(kind) => {
                let Some(name) = field_text(*node, "name", src) else {
                    continue;
                };
                push_type(items, name, start, end, *node, src);
            }
            _ => {}
        }
    }
}

fn is_type_declaration(kind: &str) -> bool {
    matches!(
        kind,
        "class_declaration"
            | "interface_declaration"
            | "enum_declaration"
            | "record_declaration"
            | "annotation_type_declaration"
    )
}

/// Split a type declaration into a `Class` header (up to its first member)
/// and one `Method` entity per member, members' leading Java comments
/// attached to them.
///
/// A nested type (`static class Inner`, an inner enum, interface or record)
/// is split once more, like a Rust method split into its match's arms: a
/// `Method` header `Outer.Inner` up to its first member, then one `Method`
/// per member named `Outer.Inner.member`. So two agents changing or adding
/// different members of a nested class merge cleanly. Types nested deeper
/// stay whole, as members of the nested type; a nested type without
/// members, or whose members don't each own their lines, stays one entity.
/// An empty one (only whitespace between `{` and a `}` on a later line)
/// ends before its closer line, like a header with members, so a side
/// that empties it or fills it from empty merges with the other side's
/// member changes (`merge::units` gives that closer to `$end:Outer.Inner`,
/// as it does after a last member). The merge checks every member of a file with
/// such members of members against a parse of its result (see
/// `validate::members_kept`), so a member that lands in the wrong type
/// falls back to the line merge.
fn push_type(items: &mut Vec<Item>, class: &str, start: usize, end: usize, decl: Node, src: &str) {
    let members = body_members(decl);
    let first = items.len() + 1;
    push_class_with(items, class, start, end, &members, src, member_name, is_comment);
    // The members that became entities, in the order they were pushed.
    let named: Vec<Node> = members
        .iter()
        .filter(|m| member_name(**m, src).is_some())
        .copied()
        .collect();
    // Back to front, so the earlier members' indices stay valid.
    for (k, m) in named.iter().enumerate().rev() {
        if !is_type_declaration(m.kind()) {
            continue;
        }
        let inner = body_members(*m);
        let at = first + k;
        if !splits_by_lines(&inner, src) {
            // An empty nested type ends before its closer, as its header
            // does when it has members, so emptying it or filling it from
            // empty on one side lines up with the other side's units.
            if let (Some(cut), Some(item)) = (empty_body_closer(*m, src), items.get_mut(at)) {
                if item.start < cut {
                    item.end = cut;
                }
            }
            continue;
        }
        let Some(item) = items.get(at) else {
            continue;
        };
        let (name, s, e) = (item.name.clone(), item.start, item.end);
        let mut split = Vec::with_capacity(inner.len() + 1);
        push_class_with(&mut split, &name, s, e, &inner, src, member_name, is_comment);
        if let Some(header) = split.first_mut() {
            header.kind = EntityKind::Method;
        }
        items.splice(at..=at, split);
    }
}

/// Whether a nested type's members can be entities of their own: it has
/// at least one, and each owns its lines (with its leading comments), so
/// tiling never splits a line between members or between a member and the
/// type's header or closer. A one-line `enum Kind { A, B }` or enum
/// constants ending in `,` stay whole.
fn splits_by_lines(members: &[Node], src: &str) -> bool {
    let mut any = false;
    for (i, m) in members.iter().enumerate() {
        if member_name(*m, src).is_none() {
            continue;
        }
        any = true;
        let start = leading_start_with(members, i, src, is_comment);
        if !owns_lines(src, start, m.end_byte()) {
            return false;
        }
    }
    any
}

/// Where the closer line of a type whose body holds nothing but
/// whitespace (`{`, then `}` on a later line) starts: the header of an
/// empty nested type ends there.
fn empty_body_closer(decl: Node, src: &str) -> Option<usize> {
    let body = decl.child_by_field_name("body")?;
    if body.named_child_count() > 0 {
        return None;
    }
    let text = src.get(body.byte_range())?;
    let inner = text.strip_prefix('{')?.strip_suffix('}')?;
    if !inner.contains('\n') || !inner.bytes().all(|b| b.is_ascii_whitespace()) {
        return None;
    }
    let nl = inner.rfind('\n')?;
    Some(body.start_byte() + 1 + nl + 1)
}

/// The body's named children; an enum's members after its constants
/// (`enum_body_declarations`) are flattened in, in source order.
fn body_members(decl: Node) -> Vec<Node> {
    let Some(body) = decl.child_by_field_name("body") else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for child in named_children(body) {
        if child.kind() == "enum_body_declarations" {
            out.extend(named_children(child));
        } else {
            out.push(child);
        }
    }
    out
}

/// The name of a type-body node that becomes its own entity, if it is one.
fn member_name(member: Node, src: &str) -> Option<String> {
    match member.kind() {
        "method_declaration"
        | "constructor_declaration"
        | "compact_constructor_declaration"
        | "annotation_type_element_declaration"
        | "enum_constant" => field_text(member, "name", src).map(str::to_string),
        kind if is_type_declaration(kind) => field_text(member, "name", src).map(str::to_string),
        // `int a = 1, b;` is named by its first declarator.
        "field_declaration" | "constant_declaration" => member
            .child_by_field_name("declarator")
            .and_then(|d| field_text(d, "name", src))
            .map(str::to_string),
        // Initializer blocks, stray `;` and comments stay in the gaps.
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::super::conformance::{
        assert_conflicts, assert_entity_merge, assert_rejects, assert_tiles, named,
    };
    use crate::checks::{check, FindingKind};
    use crate::line::{merge_lines, Labels};
    use crate::merge::{merge_files_report, FallbackReason, MergeOptions, MergeStrategy};
    use crate::stats::language_name;
    use crate::EntityKind::{Class, Constant, Import, Method};
    use crate::Language;
    use std::path::{Path, PathBuf};

    fn java() -> Language {
        Language::from_name("java").expect("the java pack is registered")
    }

    fn fixtures() -> PathBuf {
        crate::test_support::manifest_dir().join("../../tests/fixtures")
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()))
    }

    fn sample() -> String {
        read(&fixtures().join("java_sample.java"))
    }

    #[test]
    fn detected_by_extension() {
        let cases: &[(&str, Option<Language>)] = &[
            ("Main.java", Some(java())),
            ("src/main/java/a/B.JAVA", Some(java())),
            ("Main.class", None),
            ("java", None),
        ];
        for (path, want) in cases {
            assert_eq!(Language::from_path(Path::new(path)), *want, "{path}");
        }
        assert_eq!(java().name(), "java");
        assert_eq!(language_name(Some(java())), "java");
        assert!(Language::all().any(|l| l == java()));
    }

    #[test]
    fn sample_parses_into_entities_that_tile() {
        let src = sample();
        let want = [
            (Constant, "package"),
            (Import, "import"),
            (Class, "Shapes"),
            (Method, "Shapes.PI"),
            (Method, "Shapes.count"),
            (Method, "Shapes.Shapes"),
            (Method, "Shapes.area"),
            (Method, "Shapes.area#2"),
            (Method, "Shapes.Kind"),
            (Method, "Shapes.Point"),
            (Method, "Shapes.Point.x"),
            (Method, "Shapes.compareTo"),
            (Class, "Color"),
            (Method, "Color.RED"),
            (Method, "Color.GREEN"),
            (Method, "Color.hex"),
            (Method, "Color.Color"),
            (Method, "Color.hex#2"),
            (Class, "Shape"),
            (Method, "Shape.SIDES"),
            (Method, "Shape.area"),
            (Method, "Shape.name"),
            (Class, "Pair"),
            (Method, "Pair.Pair"),
            (Method, "Pair.swap"),
            (Class, "Marker"),
            (Method, "Marker.value"),
        ];
        let want: Vec<_> = want.iter().map(|(k, n)| (*k, n.to_string())).collect();
        assert_eq!(named(java(), &src), want);

        let entities = assert_tiles(java(), &src);
        let body = |name: &str| {
            let e = entities
                .iter()
                .find(|e| e.name == name)
                .unwrap_or_else(|| panic!("{name}"));
            &src[e.span.clone()]
        };
        // Javadoc and annotations stay with their declaration.
        assert!(body("Shapes").starts_with("/**\n * Geometry helpers.\n */\n@Deprecated\n"));
        assert!(body("Shapes.area").starts_with("    /** Area of a circle. */\n    @Override"));
        assert!(body("Shapes.count").starts_with("    // Instances created.\n"));
        // The static initializer is not an entity: it stays in a gap.
        assert!(!entities
            .iter()
            .any(|e| e.kind != crate::EntityKind::Interstitial && src[e.span.clone()].contains("static {")));
    }

    #[test]
    fn edge_cases_tile() {
        for src in [
            "",
            "class A {}",
            "// only a comment\n",
            "/* block */\n// line\n",
            "class A {\r\n  void f() {}\r\n}\r\n",
            "package a;\nimport b.C;\nclass A { int x; }",
            "enum E { A, B; }\n",
            "interface I {}\n@interface Ann {}\n",
            "record R(int x) {}\n",
            "class A { static { } { } ; }\n",
            "module m { requires java.base; }\n",
        ] {
            assert_tiles(java(), src);
        }
    }

    #[test]
    fn syntax_errors_fall_back_to_lines() {
        for bad in [
            "class A { void f( { } }\n",
            "class A {\n",
            "public static void main() {}\nclass {\n",
        ] {
            assert_rejects(java(), bad);
        }
        let base = "class A {\n    void f() {}\n}\n";
        let ours = "class A {\n    void f( {}\n}\n";
        let theirs = "class A {\n    void f() {}\n\n    void g() {}\n}\n";
        let r = merge_files_report(
            Path::new("A.java"),
            base,
            ours,
            theirs,
            &MergeOptions::default(),
        )
        .expect("merge");
        assert_eq!(
            r.strategy,
            MergeStrategy::Line(FallbackReason::ParseError)
        );
    }

    /// The merge-driver fixtures under `tests/fixtures/java_<case>/` (also run
    /// by the shared corpus test): each has `base`, `ours` and `theirs`, plus
    /// `expected.java` when the merge must come out clean, or an
    /// `expect_conflict` marker when it must conflict.
    const CASES: &[(&str, bool)] = &[
        ("java_disjoint_edits", true),
        ("java_parallel_methods", true),
        ("java_same_method", false),
        ("java_rename_and_call", true),
        ("java_duplicate_add_same", true),
        ("java_duplicate_add_different", false),
        ("java_nested_adjacent_adds", true),
        ("java_nested_same_member", false),
        ("java_nested_emptied", true),
    ];

    #[test]
    fn merge_driver_fixtures() {
        let root = fixtures();
        let on_disk = std::fs::read_dir(&root)
            .expect("fixture dir")
            .filter_map(Result::ok)
            .filter(|e| e.path().is_dir() && e.file_name().to_string_lossy().starts_with("java_"))
            .count();
        assert_eq!(on_disk, CASES.len(), "every fixture dir is listed in CASES");
        for (case, clean) in CASES {
            let dir = root.join(case);
            let base = read(&dir.join("base.java"));
            let ours = read(&dir.join("ours.java"));
            let theirs = read(&dir.join("theirs.java"));
            let path = format!("{case}/Main.java");
            let expected = dir.join("expected.java");
            assert_eq!(expected.exists(), *clean, "{case}: expected.java");
            assert_eq!(dir.join("expect_conflict").exists(), !*clean, "{case}: expect_conflict");
            if *clean {
                assert_entity_merge(&path, &base, &ours, &theirs, &read(&expected));
            } else {
                assert_conflicts(&path, &base, &ours, &theirs);
            }
        }
    }

    #[test]
    fn line_merge_conflicts_on_the_clean_fixtures() {
        // Proves the clean fixtures test the entity merge, not git's.
        for case in [
            "java_parallel_methods",
            "java_rename_and_call",
            "java_nested_adjacent_adds",
            "java_nested_emptied",
        ] {
            let dir = fixtures().join(case);
            let r = merge_lines(
                &read(&dir.join("base.java")),
                &read(&dir.join("ours.java")),
                &read(&dir.join("theirs.java")),
                &Labels::default(),
            );
            assert!(!r.is_clean(), "{case}: line merge was clean");
        }
    }

    #[test]
    fn parallel_members_merge_where_lines_conflict() {
        let base = "class A {\n    int x;\n}\n";
        let ours = "class A {\n    int x;\n\n    void b() {}\n}\n";
        let theirs = "class A {\n    int x;\n\n    void c() {}\n}\n";
        assert!(!merge_lines(base, ours, theirs, &Labels::default()).is_clean());
        let want = "class A {\n    int x;\n\n    void b() {}\n\n    void c() {}\n}\n";
        assert_entity_merge("A.java", base, ours, theirs, want);
    }

    const NESTED: &str = "class A {\n    int x;\n\n    static class B {\n        int f() { return 1; }\n\n        int g() { return 2; }\n    }\n}\n";

    #[test]
    fn nested_type_members_are_entities() {
        let entities = assert_tiles(java(), NESTED);
        let names: Vec<_> = named(java(), NESTED);
        let want = [
            (Class, "A"),
            (Method, "A.x"),
            (Method, "A.B"),
            (Method, "A.B.f"),
            (Method, "A.B.g"),
        ];
        let want: Vec<_> = want.iter().map(|(k, n)| (*k, n.to_string())).collect();
        assert_eq!(names, want);
        let body = |name: &str| {
            let e = entities.iter().find(|e| e.name == name).expect(name);
            &NESTED[e.span.clone()]
        };
        assert_eq!(body("A.B"), "    static class B {\n");
        assert_eq!(body("A.B.g"), "        int g() { return 2; }\n");
        // Types nested deeper stay whole; so do nested types whose members
        // share lines, and nested types without members.
        for (src, whole) in [
            (
                "class A {\n    static class B {\n        static class C {\n            void f() {}\n        }\n    }\n}\n",
                "A.B.C",
            ),
            ("class A {\n    enum Kind { ROUND, SQUARE }\n}\n", "A.Kind"),
            (
                "class A {\n    static class B {\n        int a; int b;\n    }\n}\n",
                "A.B",
            ),
            ("class A {\n    static class B {\n    }\n}\n", "A.B"),
        ] {
            assert_tiles(java(), src);
            let names = named(java(), src);
            assert_eq!(names.last().map(|(_, n)| n.as_str()), Some(whole), "{src}");
            assert!(
                !names.iter().any(|(_, n)| n.starts_with(&format!("{whole}."))),
                "{src}: {names:?}"
            );
        }
    }

    #[test]
    fn nested_type_members_merge_like_top_level_ones() {
        let cases = [
            // Different methods of the nested class edited.
            (
                NESTED.replace("return 1;", "return 10;"),
                NESTED.replace("return 2;", "return 20;"),
                NESTED.replace("return 1;", "return 10;").replace("return 2;", "return 20;"),
            ),
            // A member added at the end of the nested class, and one at the
            // end of the outer class: each stays in its own class.
            (
                NESTED.replace("    }\n}\n", "    }\n\n    void h() {}\n}\n"),
                NESTED.replace("return 2; }\n", "return 2; }\n\n        int z() { return 3; }\n"),
                NESTED
                    .replace("    }\n}\n", "    }\n\n    void h() {}\n}\n")
                    .replace("return 2; }\n", "return 2; }\n\n        int z() { return 3; }\n"),
            ),
            // A member moved within the nested class, another edited.
            (
                "class A {\n    int x;\n\n    static class B {\n        int g() { return 2; }\n\n        int f() { return 1; }\n    }\n}\n".to_string(),
                NESTED.replace("return 2;", "return 20;"),
                "class A {\n    int x;\n\n    static class B {\n        int g() { return 20; }\n\n        int f() { return 1; }\n    }\n}\n".to_string(),
            ),
        ];
        for (ours, theirs, want) in cases {
            assert_entity_merge("A.java", NESTED, &ours, &theirs, &want);
            assert_entity_merge("A.java", NESTED, &theirs, &ours, &want);
        }
    }

    #[test]
    fn nested_type_member_edited_on_both_sides_conflicts() {
        let cases = [
            (
                NESTED.replace("return 1;", "return 10;"),
                NESTED.replace("return 1;", "return 11;"),
            ),
            // Deleted on one side, edited on the other.
            (
                NESTED.replace("        int f() { return 1; }\n\n", ""),
                NESTED.replace("return 1;", "return 11;"),
            ),
            // The same new member, different bodies.
            (
                NESTED.replace("return 2; }\n", "return 2; }\n\n        int z() { return 3; }\n"),
                NESTED.replace("return 2; }\n", "return 2; }\n\n        int z() { return 4; }\n"),
            ),
        ];
        for (ours, theirs) in cases {
            assert_conflicts("A.java", NESTED, &ours, &theirs);
        }
    }

    /// `class A { int x; static class B { <b_body> } <after> }`, one
    /// declaration per line.
    fn nested_with(b_body: &str, after: &str) -> String {
        format!("class A {{\n    int x;\n\n    static class B {{\n{b_body}    }}\n{after}}}\n")
    }

    #[test]
    fn empty_nested_type_header_stops_before_its_closer() {
        for (src, header) in [
            (nested_with("", ""), "    static class B {\n"),
            (nested_with("\n", "\n    void h() {}\n"), "    static class B {\n\n"),
            (
                "class A {\n    // Kinds.\n    enum K {\n    }\n}\n".to_string(),
                "    // Kinds.\n    enum K {\n",
            ),
            (
                "class A {\n    record R(int x) {\n    }\n}\n".to_string(),
                "    record R(int x) {\n",
            ),
        ] {
            let entities = assert_tiles(java(), &src);
            let name = if src.contains("class B") {
                "A.B"
            } else if src.contains("enum K") {
                "A.K"
            } else {
                "A.R"
            };
            let e = entities.iter().find(|e| e.name == name).expect(name);
            assert_eq!(&src[e.span.clone()], header, "{src}");
        }
        // Kept whole, closer included: one line, or a body holding a
        // comment or a stray `;`.
        for (src, whole) in [
            ("class A {\n    static class B {}\n}\n", "    static class B {}\n"),
            (
                "class A {\n    static class B {\n        // later\n    }\n}\n",
                "    static class B {\n        // later\n    }\n",
            ),
            (
                "class A {\n    static class B {\n        ;\n    }\n}\n",
                "    static class B {\n        ;\n    }\n",
            ),
        ] {
            let entities = assert_tiles(java(), src);
            let e = entities.iter().find(|e| e.name == "A.B").expect("A.B");
            assert_eq!(&src[e.span.clone()], whole, "{src}");
        }
    }

    #[test]
    fn emptying_a_nested_type_merges_with_member_changes() {
        let f = "        int f() { return 1; }\n";
        let g = "        int g() { return 2; }\n";
        let h = "        int h() { return 3; }\n";
        let base = nested_with(&format!("{f}\n{g}"), "");
        let cases = [
            // Ours deletes every member of B; theirs adds one at its end.
            (
                nested_with("", ""),
                nested_with(&format!("{f}\n{g}\n{h}"), ""),
                nested_with(h, ""),
            ),
            // ... or adds one at the end of A, after B.
            (
                nested_with("", ""),
                nested_with(&format!("{f}\n{g}"), "\n    void z() {}\n"),
                nested_with("", "\n    void z() {}\n"),
            ),
        ];
        for (ours, theirs, want) in &cases {
            assert_entity_merge("A.java", &base, ours, theirs, want);
            assert_entity_merge("A.java", &base, theirs, ours, want);
        }
        // Filled from empty on one side, a member added to A on the other.
        let empty = nested_with("", "");
        let ours = nested_with(h, "");
        let theirs = nested_with("", "\n    void z() {}\n");
        let want = nested_with(h, "\n    void z() {}\n");
        assert_entity_merge("A.java", &empty, &ours, &theirs, &want);
        assert_entity_merge("A.java", &empty, &theirs, &ours, &want);
        // Filled from empty on both sides with different members.
        let theirs = nested_with(f, "");
        let r = merge_files_report(
            Path::new("A.java"),
            &empty,
            &ours,
            &theirs,
            &MergeOptions::default(),
        )
        .expect("merge");
        let text = r.outcome.text();
        assert!(r.outcome.conflicts() == 0, "{text}");
        assert!(text.contains(h) && text.contains(f), "{text}");
        assert!(text.ends_with("    }\n}\n"), "{text}");
    }

    #[test]
    fn emptying_a_nested_type_conflicts_with_editing_its_member() {
        let base = nested_with("        int f() { return 1; }\n", "");
        let ours = nested_with("", "");
        let theirs = nested_with("        int f() { return 10; }\n", "");
        assert_conflicts("A.java", &base, &ours, &theirs);
        assert_conflicts("A.java", &base, &theirs, &ours);
    }

    #[test]
    fn both_sides_editing_one_member_conflicts() {
        let cases = [
            // A method body.
            (
                "class A {\n    int f() { return 1; }\n}\n",
                "class A {\n    int f() { return 2; }\n}\n",
                "class A {\n    int f() { return 3; }\n}\n",
            ),
            // A field initializer.
            (
                "class A {\n    int x = 1;\n}\n",
                "class A {\n    int x = 2;\n}\n",
                "class A {\n    int x = 3;\n}\n",
            ),
            // An annotation on the same method.
            (
                "class A {\n    void f() {}\n}\n",
                "class A {\n    @Deprecated\n    void f() {}\n}\n",
                "class A {\n    @Override\n    void f() {}\n}\n",
            ),
        ];
        for (base, ours, theirs) in cases {
            assert_conflicts("A.java", base, ours, theirs);
        }
    }

    #[test]
    fn overload_inserted_above_an_edited_method_loses_nothing() {
        // Ours inserts an overload above `f(int)`, shifting `A.f` to `A.f#2`;
        // theirs edits `f(int)`. A clean result must keep both changes.
        let base = "class A {\n    int f(int x) { return x; }\n}\n";
        let ours = "class A {\n    int f(String s) { return 0; }\n\n    int f(int x) { return x; }\n}\n";
        let theirs = "class A {\n    int f(int x) { return x + 1; }\n}\n";
        let r = merge_files_report(
            Path::new("A.java"),
            base,
            ours,
            theirs,
            &MergeOptions::default(),
        )
        .expect("merge");
        if let crate::merge::MergeOutcome::Clean(text) = &r.outcome {
            assert!(text.contains("int f(String s)"), "{text}");
            assert!(text.contains("return x + 1;"), "{text}");
            assert!(!text.contains("return x; }"), "{text}");
        }
    }

    #[test]
    fn checks_flag_a_call_to_a_renamed_method() {
        let base = "class A {\n    int total() { return 1; }\n}\n";
        let ours = "class A {\n    int sum() { return 1; }\n}\n";
        let theirs =
            "class A {\n    int total() { return 1; }\n\n    int twice() { return total() * 2; }\n}\n";
        let merged =
            "class A {\n    int sum() { return 1; }\n\n    int twice() { return total() * 2; }\n}\n";
        let found = check(java(), base, ours, theirs, merged);
        assert!(
            found
                .iter()
                .any(|f| f.kind == FindingKind::BrokenReference && f.symbol == "total"),
            "{found:?}"
        );
    }

    /// `push_class_with` attaches a member's leading comments by the pack's
    /// own node kinds; `push_class`'s default kinds (`comment`, `decorator`)
    /// don't match Java's, so there they stay in the gap.
    #[test]
    fn push_class_with_uses_the_packs_comment_kinds() {
        use super::super::{push_class, push_class_with, Item};
        let src = "class A {\n    // line\n    /* block */\n    void f() {}\n}\n";
        let mut parser = tree_sitter::Parser::new();
        parser
            .set_language(&tree_sitter_java::LANGUAGE.into())
            .expect("java grammar");
        let tree = parser.parse(src, None).expect("parse");
        let decl = tree.root_node().named_child(0).expect("class");
        let members = super::body_members(decl);
        let run = |with_java: bool| {
            let mut items: Vec<Item> = Vec::new();
            let (start, end) = (decl.start_byte(), decl.end_byte());
            if with_java {
                push_class_with(
                    &mut items, "A", start, end, &members, src, super::member_name,
                    super::is_comment,
                );
            } else {
                push_class(&mut items, "A", start, end, &members, src, super::member_name);
            }
            let names: Vec<_> = items.iter().map(|i| (i.kind, i.name.clone())).collect();
            assert_eq!(names, [(Class, "A".to_string()), (Method, "A.f".to_string())]);
            let m = &items[1];
            src[m.start..m.end].to_string()
        };
        assert_eq!(run(true), "// line\n    /* block */\n    void f() {}");
        assert_eq!(run(false), "void f() {}");
    }

    #[test]
    fn member_comments_of_both_kinds_attach() {
        let src = "class A {\n    /* block */\n    // line\n    int x;\n\n    // gone\n\n    void f() {}\n}\n";
        let entities = assert_tiles(java(), src);
        let body = |name: &str| {
            let e = entities.iter().find(|e| e.name == name).expect(name);
            &src[e.span.clone()]
        };
        assert_eq!(body("A.x"), "    /* block */\n    // line\n    int x;\n");
        // A blank line detaches a comment: it stays in the gap.
        assert_eq!(body("A.f"), "    void f() {}\n");
    }
}
