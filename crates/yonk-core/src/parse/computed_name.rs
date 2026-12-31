//! The names of TypeScript and JavaScript members computed in brackets:
//! `[KEY]`, `[ KEY ]`, `[(KEY)]`, `[KEY /* c */]`, `[KEY!]` and `[KEY as any]`
//! are one name, and so are `['k']`, `["k"]` and `` [`k`] ``, `[A.b]` and `[A['b']]`,
//! and `[A[0]]`, `[A[0n]]` and `[A['0']]`.

use super::{named_children, text};
use std::borrow::Cow;
use tree_sitter::Node;

/// `name`, the node of a member's name, as it is written, but a computed one
/// without what doesn't change it: spacing, comments, the way a string is
/// quoted, the way a property is read ([`index_name`]), and parentheses and
/// type assertions around the whole expression or around a plain one
/// ([`is_plain`]). `[ (A as any) /* c */ ['b'] ]` is `[A.b]`.
pub(crate) fn canonical_name<'a>(name: Node, src: &'a str) -> Cow<'a, str> {
    let written = text(name, src);
    let Some(expression) = computed_expression(name) else {
        return Cow::Borrowed(written);
    };
    // Most names are `[KEY]` or `[A.b]`.
    let simple = |b: u8| in_word(char::from(b)) || matches!(b, b'.' | b'[' | b']');
    // `[A[0x1]]` is `[A[1]]`, and `[A[null]]` is `[A.null]`.
    let literal_read = || {
        written.split('[').skip(2).any(|index| {
            index.starts_with(|c: char| c.is_ascii_digit() || c == '.')
                || index.split_once(']').is_some_and(|(i, _)| is_constant(i))
        })
    };
    if name.has_error() || written.bytes().all(simple) && !literal_read() {
        return Cow::Borrowed(written);
    }
    Cow::Owned(format!("[{}]", tokens(expression, src)))
}

/// The property that `name`, the name of a member or the key of an object
/// literal, surely stands for: `k`, `'k'`, `["k"]` and `\u006b` are `k`, and
/// `0`, `0n`, `0x0` and `['0']` are `0`. `None` for any other name.
pub(crate) fn known_name<'a>(name: Node, src: &'a str) -> Option<Cow<'a, str>> {
    match name.kind() {
        "property_identifier" | "shorthand_property_identifier" => unescape(text(name, src)),
        "computed_property_name" => literal_name(computed_expression(name)?, src),
        _ => literal_name(name, src),
    }
}

/// The expression of a computed name, out of the parentheses, the comments and
/// the type assertions around it. `None` for a name that is not computed.
pub(crate) fn computed_expression(name: Node) -> Option<Node> {
    if name.kind() != "computed_property_name" {
        return None;
    }
    only_child(name).map(bare)
}

/// `node` out of all the parentheses and type assertions around it.
fn bare(mut node: Node) -> Node {
    while let Some(inner) = unwrapped(node).or_else(|| asserted(node)) {
        node = inner;
    }
    node
}

/// What `node` asserts the type of, if it is `a!`, `a as T`, `a satisfies T` or
/// `<T>a`: none of them does anything when the code runs.
fn asserted(node: Node) -> Option<Node> {
    let mut operands = named_children(node);
    operands.retain(|c| c.kind() != "comment");
    match node.kind() {
        "non_null_expression" | "as_expression" | "satisfies_expression" => {
            operands.first().copied()
        }
        "type_assertion" => operands.last().copied(),
        _ => None,
    }
}

/// What `node` holds, if it is a pair of parentheses.
fn unwrapped(node: Node) -> Option<Node> {
    (node.kind() == "parenthesized_expression").then(|| only_child(node))?
}

/// The one named child of `node` that is not a comment.
fn only_child(node: Node) -> Option<Node> {
    let mut children = named_children(node);
    children.retain(|c| c.kind() != "comment");
    match children.as_slice() {
        [one] => Some(*one),
        _ => None,
    }
}

/// Whether `node` means the same in parentheses and out of them, wherever it
/// stands: a name, `this`, a string, a template, or a property of a plain
/// expression. A type assertion counts as what it holds, since it is left out.
/// `(a?.b).c` is not `a?.b.c`, and `new (f().g)()` is not `new f().g()`.
fn is_plain(mut node: Node, src: &str) -> bool {
    loop {
        node = match node.kind() {
            "identifier" | "this" | "string" | "template_string" => return true,
            "member_expression" if node.child(1).is_some_and(|dot| dot.kind() == ".") => {
                match node.child_by_field_name("object") {
                    Some(object) => object,
                    None => return false,
                }
            }
            "subscript_expression" if !is_optional(node) && index_name(node, src).is_some() => {
                match node.child_by_field_name("object") {
                    Some(object) => object,
                    None => return false,
                }
            }
            "parenthesized_expression" => match only_child(node) {
                Some(inner) => inner,
                None => return false,
            },
            _ => match asserted(node) {
                Some(inner) => inner,
                None => return false,
            },
        }
    }
}

/// Whether `text`, the source of a node or the kind of one, is a word that
/// stands for one value, and so for the property of the same name.
fn is_constant(text: &str) -> bool {
    matches!(text, "null" | "undefined" | "true" | "false")
}

/// The name of the property that `node`, `a['b']` or `a?.[0]`, reads, if it is
/// surely known ([`literal_name`]).
fn index_name<'a>(node: Node, src: &'a str) -> Option<Cow<'a, str>> {
    if node.kind() != "subscript_expression" {
        return None;
    }
    literal_name(bare(node.child_by_field_name("index")?), src)
}

/// The name of the property that `key` stands for in brackets, `a[key]` or
/// `{ [key]: 1 }`: a number, a bigint, `null`, `undefined`, `true` or `false`
/// is the string it prints as. `None` where that isn't surely known: a
/// variable, and the numbers without a [`number_name`] or a [`bigint_name`].
fn literal_name<'a>(key: Node, src: &'a str) -> Option<Cow<'a, str>> {
    match key.kind() {
        "number" => {
            let number = text(key, src);
            number_name(number).or_else(|| bigint_name(number).map(Cow::Owned))
        }
        kind if is_constant(kind) => Some(Cow::Borrowed(text(key, src))),
        "unary_expression" => {
            let operand = bare(key.child_by_field_name("argument")?);
            if operand.kind() != "number" {
                return None;
            }
            let operator = text(key.child_by_field_name("operator")?, src);
            let number = text(operand, src);
            let name = match number_name(number) {
                Some(name) => name,
                // `+1n` throws.
                None if operator == "-" => Cow::Owned(bigint_name(number)?),
                None => return None,
            };
            match operator {
                // `-0` prints as `0`.
                "-" if name != "0" => Some(Cow::Owned(format!("-{name}"))),
                "-" | "+" => Some(name),
                _ => None,
            }
        }
        _ => string_value(key, src),
    }
}

/// Whether the property `name` can stand after a dot: not `b-c`, `#b` or `0`.
fn is_word(name: &str) -> bool {
    name.chars().all(in_word) && name.chars().next().is_some_and(|c| !c.is_numeric())
}

/// The property `name` as it is written in brackets: `0` if a number prints as
/// it, else a string, as `'01'` and `'b-c'`.
fn index_token(name: Cow<str>) -> Cow<str> {
    let is_number = name.starts_with(|c: char| c.is_ascii_digit())
        && number_name(&name).as_ref() == Some(&name);
    if is_number {
        name
    } else {
        Cow::Owned(quoted(&name))
    }
}

/// Whether the property that `node` reads is read with `?.`.
fn is_optional(node: Node) -> bool {
    let mut cursor = node.walk();
    let found = node
        .children(&mut cursor)
        .any(|c| c.kind() == "optional_chain");
    found
}

/// What [`tokens`] has yet to write.
enum Step<'t, 'a> {
    Node(Node<'t>),
    Token(Cow<'a, str>),
}

fn in_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// The tokens of `expression` in one spacing: a space only where two of them
/// could read as one.
fn tokens(expression: Node, src: &str) -> String {
    let mut out = String::new();
    let mut after_number = false;
    // By hand: an expression can be nested deeper than the stack.
    let mut work = vec![Step::Node(expression)];
    while let Some(step) = work.pop() {
        let (token, is_number) = match step {
            Step::Token(token) => (token, false),
            Step::Node(node) => match expand(node, src, &mut work) {
                Some(token) => (token, node.kind() == "number"),
                None => continue,
            },
        };
        let joins = |c: char| "+-*/%=!<>&|^?".contains(c);
        if let (Some(before), Some(next)) = (out.chars().next_back(), token.chars().next()) {
            if in_word(before) && in_word(next)
                || joins(before) && joins(next)
                || after_number && next == '.'
            {
                out.push(' ');
            }
        }
        after_number = is_number;
        out += &token;
    }
    out
}

/// The token that `node` is. `None` if it is none: what stands for it, if
/// anything, is then on `work`, the last part first.
fn expand<'t, 'a>(
    node: Node<'t>,
    src: &'a str,
    work: &mut Vec<Step<'t, 'a>>,
) -> Option<Cow<'a, str>> {
    if node.kind() == "comment" {
        return None;
    }
    if let Some(inner) = unwrapped(node).map(bare) {
        if is_plain(inner, src) {
            work.push(Step::Node(inner));
        } else {
            // One pair stays, and in it no assertion can bind otherwise.
            work.extend(
                node.child(node.child_count().saturating_sub(1) as _)
                    .map(Step::Node),
            );
            work.push(Step::Node(inner));
            work.extend(node.child(0).map(Step::Node));
        }
        return None;
    }
    // Without its type, `a < b as T * c` would be `a < (b * c)`: an operand
    // that is more than a name stays with it. `!` binds tighter than those.
    if let Some(inner) =
        asserted(node).filter(|inner| node.kind() == "non_null_expression" || is_plain(*inner, src))
    {
        work.push(Step::Node(inner));
        return None;
    }
    if let Some(key) = index_name(node, src) {
        // The last part first.
        if is_word(&key) {
            let dot = if is_optional(node) { "?." } else { "." };
            work.push(Step::Token(key));
            work.push(Step::Token(Cow::Borrowed(dot)));
        } else {
            let open = if is_optional(node) { "?.[" } else { "[" };
            work.push(Step::Token(Cow::Borrowed("]")));
            work.push(Step::Token(index_token(key)));
            work.push(Step::Token(Cow::Borrowed(open)));
        }
        work.extend(node.child_by_field_name("object").map(Step::Node));
        return None;
    }
    // In these the spacing can count.
    let as_written = matches!(
        node.kind(),
        "string"
            | "template_string"
            | "regex"
            | "statement_block"
            | "class_body"
            | "jsx_element"
            | "jsx_self_closing_element"
    );
    if !as_written && node.child_count() > 0 {
        let mut cursor = node.walk();
        let from = work.len();
        work.extend(node.children(&mut cursor).map(Step::Node));
        work[from..].reverse();
        return None;
    }
    // The tag of a template can read how it is written.
    let tagged = node.kind() == "template_string"
        && node.parent().is_some_and(|p| p.kind() == "call_expression");
    Some(match string_value(node, src).filter(|_| !tagged) {
        Some(value) => Cow::Owned(quoted(&value)),
        None => Cow::Borrowed(text(node, src)),
    })
}

/// What a string or a template without `${}` holds. `None` for any other node,
/// and where it isn't surely known ([`unescape`]).
pub(crate) fn string_value<'a>(node: Node, src: &'a str) -> Option<Cow<'a, str>> {
    let written = src.get(node.byte_range())?;
    match node.kind() {
        "string" => {}
        // A template reads a line's end `\r\n` as `\n`.
        "template_string"
            if !written.contains('\r')
                && !named_children(node)
                    .iter()
                    .any(|c| c.kind() == "template_substitution") => {}
        _ => return None,
    }
    unescape(written.get(1..written.len().checked_sub(1)?)?)
}

/// `value` as a string in single quotes.
fn quoted(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for c in value.chars() {
        match c {
            '\'' | '\\' => out.extend(['\\', c]),
            c if c.is_control() => out.extend(c.escape_unicode()),
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

/// `text`, the inside of a string or an identifier, with its escapes read.
/// `None` for an escape that is malformed or a legacy octal, and for a lone
/// surrogate.
pub(crate) fn unescape(text: &str) -> Option<Cow<'_, str>> {
    if !text.contains('\\') {
        return Some(Cow::Borrowed(text));
    }
    // UTF-16, as in JavaScript: two escapes can make one character.
    let mut units: Vec<u16> = Vec::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\\' {
            units.extend_from_slice(c.encode_utf16(&mut [0; 2]));
            continue;
        }
        let code = match chars.next()? {
            'n' => 0xA,
            't' => 0x9,
            'r' => 0xD,
            'b' => 0x8,
            'v' => 0xB,
            'f' => 0xC,
            '0' if !chars.peek().is_some_and(char::is_ascii_digit) => 0,
            '0'..='9' => return None,
            // A line continuation stands for nothing.
            '\r' => {
                chars.next_if_eq(&'\n');
                continue;
            }
            '\n' | '\u{2028}' | '\u{2029}' => continue,
            'x' => hex(&mut chars, 2)?,
            'u' if chars.next_if_eq(&'{').is_some() => {
                let mut code = chars.next()?.to_digit(16)?;
                loop {
                    match chars.next()? {
                        '}' => break code,
                        digit => code = code * 16 + digit.to_digit(16)?,
                    }
                    if code > 0x10_FFFF {
                        return None;
                    }
                }
            }
            'u' => hex(&mut chars, 4)?,
            other => u32::from(other),
        };
        match u16::try_from(code) {
            // Can be half of a surrogate pair.
            Ok(unit) => units.push(unit),
            Err(_) => units.extend_from_slice(char::from_u32(code)?.encode_utf16(&mut [0; 2])),
        }
    }
    String::from_utf16(&units).ok().map(Cow::Owned)
}

/// The value of the next `len` characters, all hex digits.
fn hex(chars: &mut impl Iterator<Item = char>, len: usize) -> Option<u32> {
    (0..len).try_fold(0, |code, _| Some(code * 16 + chars.next()?.to_digit(16)?))
}

/// The name that the bigint `text`, as `10n` or `0xAn`, stands for: all its
/// digits. `None` for a number that is no bigint, and for one over 128 bits.
fn bigint_name(text: &str) -> Option<String> {
    let digits = text.strip_suffix('n')?.replace('_', "");
    let (radix, digits) = match digits.get(..2) {
        Some("0x" | "0X") => (16, digits.get(2..)?),
        Some("0o" | "0O") => (8, digits.get(2..)?),
        Some("0b" | "0B") => (2, digits.get(2..)?),
        // `01n` is no number at all.
        _ if digits.len() > 1 && digits.starts_with('0') => return None,
        _ => (10, digits.as_str()),
    };
    let value = u128::from_str_radix(digits, radix).ok()?;
    Some(value.to_string())
}

/// The name that the number `text` stands for: its value, as JavaScript prints
/// it. `None` where Rust might print another, for a legacy octal and for a
/// bigint.
pub(crate) fn number_name(text: &str) -> Option<Cow<'_, str>> {
    /// 2^53 - 1: every integer up to it has a float of its own.
    const MAX_SAFE: u64 = (1 << 53) - 1;
    let digits = text.replace('_', "");
    let radix = match digits.get(..2) {
        Some("0x" | "0X") => Some(16),
        Some("0o" | "0O") => Some(8),
        Some("0b" | "0B") => Some(2),
        _ => None,
    };
    if let Some(radix) = radix {
        let value = u64::from_str_radix(digits.get(2..)?, radix).ok()?;
        return (value <= MAX_SAFE).then(|| Cow::Owned(value.to_string()));
    }
    let legacy = text
        .strip_prefix('0')
        .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit() || c == '_'));
    if legacy {
        return None;
    }
    // A bigint doesn't parse: it ends in `n`.
    let value: f64 = digits.parse().ok()?;
    // JavaScript prints numbers outside this range with an exponent, or with
    // digits that need more care.
    (value == 0.0 || (1e-6..=MAX_SAFE as f64).contains(&value))
        .then(|| Cow::Owned(value.to_string()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse_with_tree;
    use crate::Language;

    /// The canonical name of the one member of a class.
    fn canonical(lang: Language, name: &str) -> String {
        let src = format!("class C {{\n  {name} = 1;\n}}\n");
        let parsed = parse_with_tree(lang, &src).unwrap();
        let mut work = vec![parsed.tree.root_node()];
        while let Some(node) = work.pop() {
            if node.kind() == "computed_property_name" {
                return canonical_name(node, &src).into_owned();
            }
            work.extend(named_children(node));
        }
        panic!("no computed name in {src}");
    }

    #[test]
    fn one_name_has_one_spelling() {
        for (want, spellings) in [
            ("[KEY]", &["[KEY]", "[ KEY ]", "[(KEY)]", "[((KEY))]"][..]),
            (
                "[KEY]",
                &["[/* a.b/c# */ KEY]", "[KEY // c\n  ]", "[\n    KEY\n  ]"],
            ),
            ("[KEY]", &["[( /* c */ KEY )]"]),
            (
                "[A.b]",
                &["[A.b]", "[(A.b)]", "[A /*c*/ .b]", "[(A).b]", "[ A\n.b ]"],
            ),
            ("[A.b.c]", &["[(A.b).c]", "[((A).b).c]"]),
            ("['a  b']", &["['a  b']", "[ 'a  b' ]", "[('a  b')]"]),
            ("[f(a,b)]", &["[f(a, b)]", "[f( a,b )]", "[(f)(a, b)]"]),
            ("[a+b]", &["[a + b]", "[a+b]", "[(a + b)]"]),
            ("[typeof a]", &["[typeof a]", "[typeof (a)]", "[typeof(a)]"]),
            ("[`a  ${b}`]", &["[ `a  ${b}` ]", "[(`a  ${b}`)]"]),
            (
                "['k']",
                &["['k']", "[\"k\"]", "[`k`]", "['\\x6b']", "[(`k`)]"],
            ),
            (
                "[A.b]",
                &["[A['b']]", "[A[\"b\"]]", "[A[`b`]]", "[A[('\\x62')]]"],
            ),
            (
                "[A.b.c]",
                &["[A['b'].c]", "[A.b['c']]", "[(A['b']).c]", "[A['b']['c']]"],
            ),
            ("[a?.b]", &["[a?.b]", "[a?.['b']]", "[a /*c*/ ?.[ 'b' ]]"]),
            ("[(a?.b).c]", &["[(a?.['b']).c]", "[(a?.['b'])['c']]"]),
            ("[A['b-c']]", &["[A['b-c']]", "[A[\"b-c\"]]"]),
            (
                "[A[0]]",
                &[
                    "[A[0]]",
                    "[A['0']]",
                    "[A[`0`]]",
                    "[A[ 0 ]]",
                    "[A[(0)]]",
                    "[A[0x0]]",
                    "[A[0.0]]",
                    "[A[.0]]",
                    "[A[-0]]",
                    "[(A)[0]]",
                    "[(A['0'])]",
                ],
            ),
            (
                "[A[10]]",
                &["[A[1_0]]", "[A[1e1]]", "[A[+10]]", "[A['1\\x30']]"],
            ),
            ("[A[1.5]]", &["[A[1.50]]", "[A['1.5']]", "[A[15e-1]]"]),
            ("[A['-1']]", &["[A[-1]]", "[A[- 1]]", "[A[-(0x1)]]"]),
            ("[a?.[0]]", &["[a?.[0]]", "[a?.['0']]"]),
            ("[A[0].b]", &["[A['0'].b]", "[(A[0]).b]", "[A[0]['b']]"]),
            ("[A[0][1]]", &["[A['0'][1]]", "[(A[0])['1']]"]),
            ("[A.b[0]]", &["[A['b']['0']]"]),
            (
                "[A[10]]",
                &["[A[10n]]", "[A[1_0n]]", "[A[0xAn]]", "[A[0b1010n]]"],
            ),
            ("[A[0]]", &["[A[0n]]", "[A[-0n]]", "[A[ (0n) ]]"]),
            ("[A['-1']]", &["[A[-1n]]", "[A[-(0x1n)]]"]),
            (
                "[A['9007199254740993']]",
                &["[A[9007199254740993n]]", "[A[0x20000000000001n]]"],
            ),
            ("[a?.[0]]", &["[a?.[0n]]"]),
            (
                "[A.null]",
                &["[A.null]", "[A[null]]", "[A['null']]", "[A[ (null) ]]"],
            ),
            ("[a?.null]", &["[a?.[null]]"]),
            ("[A.null.b]", &["[A[null].b]", "[(A[null]).b]"]),
            ("[A.true]", &["[A[true]]", "[A['true']]"]),
            ("[A.false]", &["[A[false]]", "[A['false']]"]),
            ("[A.undefined]", &["[A[undefined]]", "[A['undefined']]"]),
            ("[f().b]", &["[f()['b']]"]),
            ("[1 .b]", &["[1 .b]", "[1['b']]"]),
            ("['it\\'s']", &["['it\\'s']", "[\"it's\"]", "[`it's`]"]),
            ("['a\\u{a}b']", &["['a\\nb']", "[`a\nb`]"]),
            ("[f`k`]", &["[f`k`]", "[ f `k` ]"]),
        ] {
            for name in spellings {
                for lang in [Language::TypeScript, Language::Tsx, Language::JavaScript] {
                    assert_eq!(canonical(lang, name), want, "{lang:?} {name}");
                }
            }
        }
    }

    #[test]
    fn a_type_assertion_is_not_in_the_name() {
        for (want, spellings) in [
            (
                "[KEY]",
                &[
                    "[KEY!]",
                    "[KEY!!]",
                    "[KEY as any]",
                    "[KEY /* c */ as any]",
                    "[KEY as unknown as 'k']",
                    "[KEY satisfies string]",
                    "[(KEY as any)!]",
                ][..],
            ),
            (
                "[A.b]",
                &["[A.b!]", "[A!.b]", "[(A as any).b]", "[(A.b as any)]"],
            ),
            ("['k']", &["['k' as const]", "[`k` as const]"]),
            ("[f(a).b]", &["[f(a)!.b]", "[f(a!).b]", "[f(a as any).b]"]),
            ("[(a+b)*c]", &["[(a + b as any) * c]", "[((a + b)!) * c]"]),
            ("[(a?.b).c]", &["[(a?.b)!.c]", "[(a?.b as any).c]"]),
        ] {
            for name in spellings {
                for lang in [Language::TypeScript, Language::Tsx] {
                    assert_eq!(canonical(lang, name), want, "{lang:?} {name}");
                }
            }
        }
        // In TSX this is an element.
        for (want, name) in [("[KEY]", "[<any>KEY]"), ("[A.b]", "[(<any>A).b]")] {
            assert_eq!(canonical(Language::TypeScript, name), want, "{name}");
        }
    }

    #[test]
    fn other_names_stay_apart() {
        for (one, other) in [
            ("[A['b']]", "[A['c']]"),
            ("[A.b]", "[A[b]]"),
            ("[A.b]", "[a.b]"),
            ("[A.b]", "[A?.['b']]"),
            ("[A.b.c]", "[A['b.c']]"),
            ("[(a?.['b']).c]", "[a?.['b'].c]"),
            ("[A['1b']]", "[A.b]"),
            ("[A['']]", "[A]"),
            ("[A[0]]", "[A['1']]"),
            ("[A[0]]", "[A?.[0]]"),
            ("[A[0]]", "[A['-0']]"),
            ("[A[0]]", "[A['00']]"),
            ("[A[1]]", "[A['1.0']]"),
            ("[A[1]]", "[A['+1']]"),
            ("[A[1]]", "[A[-1]]"),
            ("[A[1]]", "[A[~1]]"),
            ("[A[10]]", "[A['1_0']]"),
            ("[A[10]]", "[A['1e1']]"),
            ("[A[8]]", "[A[010]]"),
            ("[A[1n]]", "[A['1n']]"),
            ("[A[1n]]", "[A[-1n]]"),
            // This one throws.
            ("[A[1n]]", "[A[+1n]]"),
            ("[A[~1n]]", "[A[1n]]"),
            ("[A[null]]", "[A[undefined]]"),
            ("[A[null]]", "[A[nil]]"),
            ("[A[null]]", "[A?.[null]]"),
            ("[A[null]]", "[null]"),
            ("[A[0]]", "[A[-null]]"),
            ("[A[true]]", "[A[!true]]"),
            ("[(a?.[0]).c]", "[a?.[0].c]"),
            ("[A[0]]", "[[0]]"),
            ("[A[n]]", "[A['n']]"),
            ("[A['b']]", "[A[b]]"),
            ("['a\\\\x62']", "['a\\x62']"),
            ("['\\1']", "['\\\\1']"),
            ("[`${k}`]", "['${k}']"),
            ("[f`\\x6b`]", "[f`k`]"),
            ("[f`k`]", "[f('k')]"),
            ("[KEY as any]", "[OTHER as any]"),
            ("[!KEY]", "[KEY!]"),
            ("[(a < b as any) * c]", "[a < b * c]"),
            ("[(a?.b).c]", "[a?.b.c]"),
            ("[new (f().g)()]", "[new f().g()]"),
            ("[(a + b) * c]", "[a + b * c]"),
            ("[a + +b]", "[a++ + b]"),
            ("[a - -b]", "[a-- - b]"),
            ("['a b']", "['ab']"),
            ("[`a b`]", "[`ab`]"),
            ("[/a b/]", "[/ab/]"),
            ("[typeof a]", "[typeofa]"),
            ("[A.b]", "[A.c]"),
            ("[A]", "['A']"),
        ] {
            let of = |name| canonical(Language::TypeScript, name);
            assert_ne!(of(one), of(other), "{one} {other}");
        }
    }

    #[test]
    fn a_deep_expression_is_read() {
        let deep = format!("[{}KEY{}]", "(".repeat(300), ")".repeat(300));
        assert_eq!(canonical(Language::TypeScript, &deep), "[KEY]");
    }

    #[test]
    fn numbers_are_read() {
        for (text, want) in [
            ("0", Some("0")),
            ("0.0", Some("0")),
            ("1", Some("1")),
            ("1.", Some("1")),
            ("1.50", Some("1.5")),
            (".5", Some("0.5")),
            ("0.1", Some("0.1")),
            ("1e3", Some("1000")),
            ("1E+3", Some("1000")),
            ("1e-6", Some("0.000001")),
            ("1_000", Some("1000")),
            ("0xFf", Some("255")),
            ("0XF_F", Some("255")),
            ("0o17", Some("15")),
            ("0B11", Some("3")),
            ("9007199254740991", Some("9007199254740991")),
            ("0x1fffffffffffff", Some("9007199254740991")),
            ("9007199254740992", None),
            ("0x20000000000000", None),
            ("0xffffffffffffffffffffffffffffff", None),
            ("017", None),
            ("08", None),
            ("0_1", None),
            ("1n", None),
            ("0x1n", None),
            ("1e999", None),
            ("1e-7", None),
        ] {
            assert_eq!(number_name(text).as_deref(), want, "{text}");
        }
    }
}
