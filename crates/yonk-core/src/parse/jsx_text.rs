//! A second try for TSX and JSX files that tree-sitter rejects only because
//! of a bare `&` in JSX text (`<p>Models & prices</p>`), which TypeScript and
//! Babel accept (bead yonk-cw5k9.52).
//!
//! The file is parsed once more from a copy of the same length in which those
//! `&` are a plain letter. The copy never leaves this module: only the tree's
//! byte ranges are used, and all text is read from the original source.

use super::{bounded_parse, with_parser, Grammar};
use crate::Language;
use tree_sitter::{Node, Tree};

/// The tree of `src` without errors, if a bare `&` in JSX text is all that is
/// wrong with it. `failed` is the tree with errors from the first parse. At
/// most one more parse, and none if no such `&` is at an error.
pub(super) fn reparse(lang: Language, grammar: Grammar, failed: &Tree, src: &str) -> Option<Tree> {
    if !matches!(lang, Language::Tsx | Language::JavaScript) {
        return None;
    }
    let masked = bare_ampersands(failed.root_node(), src.as_bytes());
    if masked.is_empty() {
        return None;
    }
    let mut copy = src.as_bytes().to_vec();
    for &i in &masked {
        *copy.get_mut(i)? = b'x';
    }
    let copy = String::from_utf8(copy).ok()?;
    let tree = with_parser(lang, grammar, |parser| bounded_parse(parser, &copy))
        .ok()?
        .ok()?;
    let root = tree.root_node();
    let in_text = |&i: &usize| {
        root.descendant_for_byte_range(i, i + 1)
            .is_some_and(|n| n.kind() == "jsx_text")
    };
    (!root.has_error() && masked.iter().all(in_text)).then_some(tree)
}

/// Offsets of the bare `&` that may be JSX text at an error, in order.
///
/// After one, tree-sitter often reads the rest of the text as code, so the
/// tree alone doesn't show every `&` of that text (`a & b & c`). JSX text ends
/// only at `<` or `{`, though, so all of the stretch around an `&` at an error
/// is taken. A wrong guess is harmless: [`reparse`] then rejects its tree.
fn bare_ampersands(root: Node, src: &[u8]) -> Vec<usize> {
    let mut found = Vec::new();
    // End of the last stretch looked at: each is scanned once.
    let mut done = 0;
    for at in ampersands_at_errors(root, src) {
        if at < done {
            continue;
        }
        let Some((start, end)) = text_around(src, at, done) else {
            continue;
        };
        done = end;
        // Text follows a tag or `{...}`, and is followed by one.
        let opens = start.checked_sub(1).and_then(|i| src.get(i));
        if matches!(opens, Some(b'>' | b'}')) && matches!(src.get(end), Some(b'<' | b'{')) {
            found.extend((start..end).filter(|&i| is_bare(src, i)));
        }
    }
    found
}

/// Offsets of the `&` that start a token right under a node with an error, or
/// that an ERROR node skipped, in order, and of those in a closing tag misread
/// as a regex. Strings, comments and expressions without an error are left out.
fn ampersands_at_errors(root: Node, src: &[u8]) -> Vec<usize> {
    let mut found = Vec::new();
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        let mut from = node.start_byte();
        let mut cursor = node.walk();
        // `None` stands for the end of the node.
        for child in node.children(&mut cursor).map(Some).chain([None]) {
            let to = child.map_or(node.end_byte(), |c| c.start_byte());
            if node.is_error() {
                found.extend((from..to).filter(|&i| src.get(i) == Some(&b'&')));
            }
            let Some(child) = child else { continue };
            from = child.end_byte();
            if child.kind() == "regex" && to.checked_sub(1).and_then(|i| src.get(i)) == Some(&b'<')
            {
                // No regex: a closing tag and what follows it, `</b> & </p>`.
                found.extend(child.byte_range().filter(|&i| src.get(i) == Some(&b'&')));
            } else if child.child_count() > 0 || child.is_error() {
                stack.push(child);
            } else if node.has_error() && src.get(to) == Some(&b'&') {
                found.push(to);
            }
        }
    }
    found.sort_unstable();
    found
}

/// The stretch around `at` without any of `<>{}`, not looking before `from`.
fn text_around(src: &[u8], at: usize, from: usize) -> Option<(usize, usize)> {
    let ends = |b: &u8| matches!(b, b'<' | b'>' | b'{' | b'}');
    let before = src.get(from..at)?;
    let start = before.iter().rposition(ends).map_or(from, |i| from + i + 1);
    let after = src.get(at..)?;
    let end = after.iter().position(ends).map_or(src.len(), |i| at + i);
    Some((start, end))
}

/// Whether `src[at]` is an `&` that starts no character reference, as the
/// grammars define one:
/// `&(#([xX][0-9a-fA-F]{1,6}|[0-9]{1,5})|[A-Za-z]{1,30});`.
fn is_bare(src: &[u8], at: usize) -> bool {
    if src.get(at) != Some(&b'&') {
        return false;
    }
    let rest = src.get(at + 1..).unwrap_or_default();
    let (digits, allowed, max): (&[u8], fn(&u8) -> bool, usize) = match rest {
        [b'#', b'x' | b'X', hex @ ..] => (hex, u8::is_ascii_hexdigit, 6),
        [b'#', decimal @ ..] => (decimal, u8::is_ascii_digit, 5),
        name => (name, u8::is_ascii_alphabetic, 30),
    };
    let len = digits
        .iter()
        .take(max + 1)
        .take_while(|b| allowed(b))
        .count();
    !((1..=max).contains(&len) && digits.get(len) == Some(&b';'))
}

#[cfg(test)]
mod tests {
    use super::super::{parse_entities, ParseError, CACHED_PARSES};
    use super::*;

    const LANGS: [Language; 2] = [Language::Tsx, Language::JavaScript];

    fn component(name: &str, body: &str) -> String {
        format!("export function {name}() {{\n  return <p>{body}</p>;\n}}\n")
    }

    /// Entities as (name, text), and how many parses they took.
    fn parse(lang: Language, src: &str) -> (Result<Vec<(String, String)>, ParseError>, usize) {
        let before = CACHED_PARSES.with(|n| n.get());
        let got = parse_entities(lang, src).map(|entities| {
            let own = |e: &crate::Entity| (e.name.clone(), src[e.span.clone()].to_string());
            entities.iter().map(own).collect()
        });
        (got, CACHED_PARSES.with(|n| n.get()) - before)
    }

    #[test]
    fn a_character_reference_is_not_bare() {
        for (text, bare) in [
            ("&amp;", false),
            ("&#38;", false),
            ("&#x26;", false),
            ("&#X10FFFF;", false),
            ("& ", true),
            ("&", true),
            ("&&", true),
            ("&D", true),
            ("&nbsp", true),
            ("&nbsp ;", true),
            ("&;", true),
            ("&#;", true),
            ("&#x;", true),
            ("&#xZZ;", true),
            ("&#123456;", true),
            ("&#x1234567;", true),
            ("&frac12;", true),
            ("&é;", true),
            ("amp;", false),
        ] {
            assert_eq!(is_bare(text.as_bytes(), 0), bare, "{text}");
        }
        assert!(!is_bare(b"&amp;", 9));
        let name = |n: usize| format!("&{};", "a".repeat(n));
        assert!(!is_bare(name(30).as_bytes(), 0));
        assert!(is_bare(name(31).as_bytes(), 0));
    }

    #[test]
    fn a_file_that_parses_is_parsed_once() {
        for body in [
            "text",
            "a &amp; b &#38; c &#x26; d",
            "{a & b}",
            "{a && b}",
            "{a && <b>{c & d}</b>}",
        ] {
            let src = format!("const n = a & b && c;\n{}", component("A", body));
            for lang in LANGS {
                let (got, parses) = parse(lang, &src);
                assert!(got.is_ok(), "{lang:?} {body}: {got:?}");
                assert_eq!(parses, 1, "{lang:?} {body}");
            }
        }
    }

    /// `§` stands for each bare `&` in JSX text.
    #[test]
    fn a_bare_ampersand_takes_one_more_parse_and_keeps_the_text() {
        for body in [
            "Models § prices",
            "a § b § c",
            "a §§ b",
            "a §§§ b",
            "a §= b",
            "R§D",
            "§ first",
            "last §",
            "§",
            "a §nbsp b",
            "a §; b",
            "é § 漢",
            "\n    a § b\n    c § d\n  ",
            "Terms § Conditions § more words here § there",
            "a § b, c. d! (e) § f",
            "a § b: c § d",
            "a // b § c",
            "Don't § can't § won't",
            "a &amp; b § c &#38; d",
            "a § b {x & y} c § d",
            "a {x && y} § b",
            "a § <b>c § d</b> § e",
            "{x && <b>c § d</b>} § {/* & */ y}",
            "a § <b>c</b> § <i>d</i> § e",
            "{x.map((y) => <b key={y}>{y} § c</b>)} § <br /> § {x > y && z}",
        ] {
            // One in each of two functions, with code that uses `&` around them.
            let template = format!(
                "const n = a & b && c;\n{}\n{}run((s) => s.replace(/&/g, '&').replace(/</g, `&`)); // &\n",
                component("A", body),
                component("B", body)
            );
            let src = template.replace('§', "&");
            let plain = template.replace('§', "x");
            for lang in LANGS {
                let (got, parses) = parse(lang, &src);
                let got = got.unwrap_or_else(|e| panic!("{lang:?} {body}: {e}"));
                assert_eq!(parses, 2, "{lang:?} {body}");
                let text: String = got.iter().map(|(_, text)| text.as_str()).collect();
                assert_eq!(text, src, "{lang:?} {body}");
                // The same entities as with a letter there.
                let shape = |entities: Vec<(String, String)>| {
                    let own = |(name, text): (String, String)| (name, text.len());
                    entities.into_iter().map(own).collect::<Vec<_>>()
                };
                let (want, once) = parse(lang, &plain);
                assert_eq!(once, 1, "{plain}");
                assert_eq!(shape(got), shape(want.unwrap()), "{lang:?} {body}");
            }
        }
    }

    #[test]
    fn a_broken_file_stays_broken() {
        for (src, most) in [
            // No bare `&` in text: not even tried.
            ("function f() { return 1;\n".to_string(), 1),
            ("function f() { return a & ; }\n".to_string(), 1),
            ("const x = <p>{a & }</p>;\n".to_string(), 1),
            (component("A", "a <b> c"), 1),
            // With one, the rest is still broken.
            (component("A", "a & <b> c"), 2),
            (component("A", "a & b } c"), 2),
            (component("A", "a & b") + "function f() {\n", 2),
            (component("A", "a & b") + "const y = a & ;\n", 2),
            (component("A", "a & b") + "const y = a b;\n", 2),
            ("const x = <p>a &".to_string(), 2),
            ("&".to_string(), 1),
        ] {
            for lang in LANGS {
                let grammar = super::super::grammar_for(lang).unwrap();
                let first = with_parser(lang, grammar, |p| bounded_parse(p, &src));
                let offset = super::super::first_error(first.unwrap().unwrap().root_node());
                let (got, parses) = parse(lang, &src);
                match got {
                    Err(ParseError::Syntax { offset: at, .. }) => {
                        assert_eq!(Some(at), offset, "{lang:?} {src}");
                    }
                    other => panic!("{lang:?} {src}: {other:?}"),
                }
                assert!(parses <= most, "{lang:?} {src}: {parses} parses");
            }
        }
    }

    /// `.ts` has no JSX; its own fallback to the TSX grammar is as it was.
    #[test]
    fn typescript_files_are_not_retried() {
        let (got, parses) = parse(Language::TypeScript, &component("A", "a & b"));
        assert!(got.is_err());
        assert_eq!(parses, 2, "the TypeScript and TSX grammars, once each");
    }
}
