//! JSX attributes, next to the object literals of the same languages (bead
//! yonk-6eepw).
//!
//! ```tsx
//! <Foo
//!   size={1} // ours
//!   b={2}
//!   size={9} // theirs
//! />
//! ```
//!
//! TypeScript doesn't compile an element with one attribute twice; JavaScript
//! silently uses the last one. A `{...spread}` has no name: overriding an
//! attribute is how spreads are used. Values are not compared, as an equal one
//! doesn't compile either. A namespaced name is compared as written, so `a:b`
//! next to `a : b` is missed.

use super::{ecma, Entry, Key, Role, Rules};
use crate::parse::named_children;
use tree_sitter::Node;

pub(super) const RULES: Rules = Rules {
    // An element needs no brace: `<A z="1" z="2" />`.
    open: &['{', '<'],
    wraps: ecma::RULES.wraps,
    entries,
};

/// The attributes of one element, without those of elements inside it, or the
/// entries of an object literal.
fn entries<'a>(node: Node, src: &'a str) -> Option<Vec<Entry<'a>>> {
    if !matches!(
        node.kind(),
        "jsx_opening_element" | "jsx_self_closing_element"
    ) {
        return ecma::entries(node, src);
    }
    Some(
        named_children(node)
            .into_iter()
            .filter_map(|a| Some((attribute(a, src)?, Role::Value)))
            .collect(),
    )
}

/// The name of an attribute, or `None` for any other node, such as a spread.
fn attribute<'a>(node: Node, src: &'a str) -> Option<Key<'a>> {
    if node.kind() != "jsx_attribute" {
        return None;
    }
    let name = named_children(node)
        .into_iter()
        .find(|n| !matches!(n.kind(), "comment" | "html_comment"))?;
    matches!(name.kind(), "property_identifier" | "jsx_namespace_name")
        .then_some(("attribute", src.get(name.byte_range())?))
}

#[cfg(test)]
mod tests {
    use super::super::doubled;
    use crate::Language;

    const BOTH: [Language; 2] = [Language::Tsx, Language::JavaScript];

    /// Whether `merged` is refused when no input has a repeat.
    fn refused(lang: Language, merged: &str) -> bool {
        doubled(lang, ["f();"; 3], merged)
    }

    #[test]
    fn a_repeated_attribute_is_found() {
        for lang in BOTH {
            for text in [
                "x = <A z={1} z={2} />;",
                "x = <A z z={2} />;",
                "x = <A z z />;",
                "x = <A z={1} b={2} z={1} />;",
                "x = <A data-x={1} data-x={2} />;",
                "x = <A xlink:href=\"p\" xlink:href=\"q\" />;",
                "x = <A z={1} z={2}>text</A>;",
                "x = <a.B z={1} z={2} />;",
                "x = <A z={1} {...p} z={2} />;",
                "x = <A z /* one */ = {1} z={2} />;",
                "x = <A z=\"1\" z=\"2\" />;",
                "x = <><A z=\"1\" z=\"2\" /></>;",
                "x = <A icon={<B z={1} z={2} />} />;",
            ] {
                assert!(refused(lang, text), "{lang:?}: {text}");
            }
        }
        assert!(refused(Language::Tsx, "x = <A<T> z={1} z={2} />;"));
    }

    #[test]
    fn what_is_no_repeat_is_not_found() {
        for lang in BOTH {
            for text in [
                "x = <A {...z} {...z} />;",
                "x = <A z={1} {...z} />;",
                "x = <A z={1} Z={2} />;",
                "x = <A a:z=\"1\" b:z=\"2\" z=\"3\" />;",
                "x = <P><A z={1} /><A z={2} /></P>;",
                "x = <A z={1}><B z={2} /></A>;",
                "x = <A z={1} icon={<B z={9} />} />;",
                "x = <A z={1} {...{ z: 2 }} />;",
                "x = <A style={{ z: 1 }} z={2} />;",
                "x = <></>;",
            ] {
                assert!(!refused(lang, text), "{lang:?}: {text}");
            }
        }
    }

    #[test]
    fn units_parse_in_every_wrap() {
        for lang in BOTH {
            for text in [
                "function F() { return <A $ />; }\n",
                "  render() { return <A $ />; }\n",
                "  icon = <A $ />;\n",
                "}\n\nfunction F() { return <A $ />; }\n",
                "describe('x', () => {\n  const a = <A $ />;\n",
            ] {
                let [b, o, t, m] = ["b={2}", "z={1} b={2}", "b={2} z={9}", "z={1} b={2} z={9}"]
                    .map(|attributes| text.replace('$', attributes));
                assert!(doubled(lang, [&b, &o, &t], &m), "{lang:?}: {text}");
            }
        }
    }

    #[test]
    fn object_keys_are_still_found() {
        for lang in BOTH {
            assert!(refused(lang, "f({ n: 1, n: 2 });"), "{lang:?}");
            assert!(refused(lang, "x = <A s={{ n: 1, n: 2 }} />;"), "{lang:?}");
        }
    }

    #[test]
    fn what_cannot_be_read_is_not_judged() {
        for lang in BOTH {
            assert!(!refused(lang, "x = <A z={1} z={2} ;"), "{lang:?}");
            let twice = "x = <A z={1} z={2} />;";
            assert!(!doubled(lang, ["x = <A (", "x;", "x;"], twice), "{lang:?}");
        }
        assert!(!refused(Language::Go, "x = <A z={1} z={2} />;"));
    }

    #[test]
    fn repeats_of_the_inputs_are_explained() {
        let once = "x = <P><A z={1} /><A /></P>;";
        let one = "x = <P><A z={1} z={2} /><A /></P>;";
        let two = "x = <P><A z={1} z={2} /><A z={1} z={2} /></P>;";
        for lang in BOTH {
            assert!(!doubled(lang, [one; 3], one), "{lang:?}");
            assert!(!doubled(lang, [once, one, once], one), "{lang:?}");
            assert!(doubled(lang, [one; 3], two), "{lang:?}");
        }
    }
}
