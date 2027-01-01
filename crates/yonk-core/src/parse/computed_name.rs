//! The names of TypeScript and JavaScript members computed in brackets:
//! `[KEY]`, `[ KEY ]`, `[(KEY)]`, `[KEY /* c */]`, `[KEY!]` and `[KEY as any]`
//! are one name, and so are `['k']`, `["k"]` and `` [`k`] ``, `[A.b]` and `[A['b']]`,
//! and `[A[0]]`, `[A[0n]]` and `[A['0']]`, and `` [`a${b}`] `` and `` [`a${ b }`] ``.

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

/// The value that `key`, a key of a `Map`, surely is, as its sort and what
/// tells it from others of that sort: unlike for a property, `1`, `1n` and
/// `'1'` are three keys. `1` and `0x1` are one, and so are `'k'` and `` `k` ``,
/// and `-0` and `0`. A string or a number whose value isn't surely known,
/// such as `010`, is only the same as one written the same way. `None` for what
/// is no literal.
pub(crate) fn literal_key<'a>(key: Node, src: &'a str) -> Option<(&'static str, Cow<'a, str>)> {
    let key = bare(key);
    let number = match key.kind() {
        "unary_expression" => bare(key.child_by_field_name("argument")?),
        _ => key,
    };
    let (known, as_written) = match number.kind() {
        "number" if text(number, src).ends_with('n') => ("bigint", "bigint as written"),
        "number" => ("number", "number as written"),
        // `-'1'` is no string.
        _ if number != key => return None,
        "string" => ("string", "string as written"),
        "template_string" => return Some(("string", string_value(key, src)?)),
        kind if is_constant(kind) => ("constant", "constant"),
        _ => return None,
    };
    if let Some(name) = literal_name(key, src) {
        return Some((known, name));
    }
    // `1e21` and `1E21`: the value counts here, not how JavaScript prints it.
    if let Some(value) = (number == key).then(|| decimal(text(key, src))).flatten() {
        return Some((known, Cow::Owned(value.to_string())));
    }
    Some((as_written, Cow::Borrowed(text(key, src))))
}

/// The code of `key`, a key of a `Map`, in one spelling, as [`canonical_name`]
/// has it for a name: `(A['b'])` is `A.b`. `None` for what is no expression,
/// such as `...a`, and for one that gives another value each time it runs: an
/// object, a function, a class or a regex, which are only the same as
/// themselves, and `i++`. A call may do so too, but isn't sure to.
pub(crate) fn expression_key<'a>(key: Node, src: &'a str) -> Option<Cow<'a, str>> {
    let key = bare(key);
    let another_each_time = matches!(
        key.kind(),
        "object"
            | "array"
            | "arrow_function"
            | "function_expression"
            | "generator_function"
            | "class"
            | "new_expression"
            | "regex"
            | "jsx_element"
            | "jsx_self_closing_element"
            | "update_expression"
            | "augmented_assignment_expression"
    );
    if another_each_time || !key.is_named() || key.kind() == "spread_element" {
        return None;
    }
    if key.has_error() || key.kind() == "identifier" {
        return Some(Cow::Borrowed(text(key, src)));
    }
    Some(Cow::Owned(tokens(key, src)))
}

/// The value of the decimal number `text`. `None` for a bigint, for another
/// radix and for a legacy octal such as `010`.
fn decimal(text: &str) -> Option<f64> {
    let mut start = text.chars();
    let legacy = start.next()? == '0' && start.next().is_some_and(|c| c.is_ascii_digit());
    if legacy || !text.starts_with(|c: char| c.is_ascii_digit() || c == '.') {
        return None;
    }
    text.replace('_', "").parse().ok()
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
pub(crate) fn bare(mut node: Node) -> Node {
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
    /// Part of a template: no space may be put beside it.
    Raw(&'a str),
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
    let mut after_raw = false;
    while let Some(step) = work.pop() {
        let (token, is_number) = match step {
            Step::Raw(part) => {
                out += part;
                after_raw = true;
                after_number = false;
                continue;
            }
            Step::Token(token) => (token, false),
            Step::Node(node) => match expand(node, src, &mut work) {
                Some(token) => (token, node.kind() == "number"),
                None => continue,
            },
        };
        let joins = |c: char| "+-*/%=!<>&|^?".contains(c);
        if let (Some(before), Some(next)) = (out.chars().next_back(), token.chars().next()) {
            if !after_raw
                && (in_word(before) && in_word(next)
                    || joins(before) && joins(next)
                    || after_number && next == '.')
            {
                out.push(' ');
            }
        }
        after_raw = false;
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
    if let Some(parts) = template_parts(node, src) {
        work.extend(parts.into_iter().rev());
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

/// The parts of `node`, a template with `${}`: its text as it is written, as
/// the spacing counts there, and the expressions, where it doesn't. `None` for
/// any other node.
fn template_parts<'t, 'a>(node: Node<'t>, src: &'a str) -> Option<Vec<Step<'t, 'a>>> {
    if node.kind() != "template_string" {
        return None;
    }
    let mut parts = Vec::new();
    let mut from = node.start_byte();
    for part in named_children(node) {
        if part.kind() != "template_substitution" {
            continue;
        }
        let expression = bare(only_child(part)?);
        parts.push(Step::Raw(src.get(from..part.start_byte())?));
        parts.push(Step::Raw("${"));
        parts.push(Step::Node(expression));
        parts.push(Step::Raw("}"));
        from = part.end_byte();
    }
    if parts.is_empty() {
        return None;
    }
    parts.push(Step::Raw(src.get(from..node.end_byte())?));
    Some(parts)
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
/// it. `None` for a legacy octal, for a bigint, and for a number over 128 bits
/// that isn't decimal.
pub(crate) fn number_name(text: &str) -> Option<Cow<'_, str>> {
    let digits = text.replace('_', "");
    let radix = match digits.get(..2) {
        Some("0x" | "0X") => Some(16),
        Some("0o" | "0O") => Some(8),
        Some("0b" | "0B") => Some(2),
        _ => None,
    };
    if let Some(radix) = radix {
        let value = u128::from_str_radix(digits.get(2..)?, radix).ok()?;
        // To the nearest float, as JavaScript reads it.
        return Some(Cow::Owned(printed(value as f64)));
    }
    let legacy = text
        .strip_prefix('0')
        .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_digit() || c == '_'));
    if legacy {
        return None;
    }
    // A bigint doesn't parse: it ends in `n`.
    Some(Cow::Owned(printed(digits.parse().ok()?)))
}

/// `value`, which is not negative, as JavaScript prints it: with an exponent
/// from 1e21 on and under 1e-6. Both languages write the fewest digits that
/// read as the same float.
fn printed(value: f64) -> String {
    if value.is_infinite() {
        return "Infinity".to_owned();
    }
    if value == 0.0 || (1e-6..1e21).contains(&value) {
        return value.to_string();
    }
    // Rust leaves out the `+`: `1e21`.
    let out = format!("{value:e}");
    if value < 1.0 {
        out
    } else {
        out.replace('e', "e+")
    }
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
            (
                "[`a${b}`]",
                &[
                    "[`a${b}`]",
                    "[`a${ b }`]",
                    "[`a${(b)}`]",
                    "[`a${b /* c */}`]",
                ],
            ),
            (
                "[`a  ${b+1}c${A.d}`]",
                &["[`a  ${b + 1}c${A['d']}`]", "[`a  ${ b+1 }c${ A.d }`]"],
            ),
            ("[`${`${b} `}`]", &["[`${ `${ b } ` }`]"]),
            ("[`${1}.${2}`]", &["[`${ 1 }.${ 2 }`]"]),
            ("[typeof`${b}`]", &["[typeof `${ b }`]"]),
            ("[f`a${b}`]", &["[f`a${ b }`]", "[ f `a${b}` ]"]),
            ("[`a${b}`+c]", &["[`a${ b }` + c]"]),
            (
                "[A[1e+21]]",
                &["[A[1e21]]", "[A['1e+21']]", "[A[1e+21]]", "[A[10e20]]"],
            ),
            ("[A['-1e+21']]", &["[A[-1e21]]"]),
            ("[A[1e-7]]", &["[A[1e-7]]", "[A['1e-7']]", "[A[.0000001]]"]),
            ("[A.Infinity]", &["[A[1e999]]"]),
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
            ("[`a${b}`]", "[`a ${b}`]"),
            ("[`a${b}`]", "[`a${b} `]"),
            ("[`a${b}`]", "[`a${c}`]"),
            ("[`a${b}`]", "[`a${'b'}`]"),
            ("[`a${b}`]", "['a${b}']"),
            ("[`${/a b/}`]", "[`${/ab/}`]"),
            ("[`${a}${b}`]", "[`${a}$ {b}`]"),
            ("[A[1e21]]", "[A['1e21']]"),
            ("[A[1e21]]", "[A[1e22]]"),
            ("[A[9007199254740993]]", "[A[9007199254740993n]]"),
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
            ("9007199254740992", Some("9007199254740992")),
            ("9007199254740993", Some("9007199254740992")),
            ("0x20000000000000", Some("9007199254740992")),
            ("0x20000000000001", Some("9007199254740992")),
            ("0x20000000000003", Some("9007199254740996")),
            (
                "0xffffffffffffffffffffffffffffff",
                Some("1.329227995784916e+36"),
            ),
            ("0xfffffffffffffffffffffffffffffffff", None),
            ("123456789012345678901", Some("123456789012345680000")),
            ("999999999999999999999", Some("1e+21")),
            ("1e20", Some("100000000000000000000")),
            ("1e21", Some("1e+21")),
            ("1E21", Some("1e+21")),
            ("10e20", Some("1e+21")),
            ("1e23", Some("1e+23")),
            ("1.25e30", Some("1.25e+30")),
            ("1.7976931348623157e308", Some("1.7976931348623157e+308")),
            ("5e-324", Some("5e-324")),
            ("0.00000015", Some("1.5e-7")),
            ("017", None),
            ("08", None),
            ("0_1", None),
            ("1n", None),
            ("0x1n", None),
            ("1e999", Some("Infinity")),
            ("1e-999", Some("0")),
            ("1e-7", Some("1e-7")),
        ] {
            assert_eq!(number_name(text).as_deref(), want, "{text}");
        }
    }
}
