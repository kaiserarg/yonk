//! A TypeScript or JavaScript member's name as a user, a config file or an
//! older board spells it, against the one key the parser gives every spelling
//! of that name: `C."k"`, `C['k']` and `C.'k'` all mean `C.k`,
//! `C."a-b"` means `C.'a-b'`, and `C.[ KEY ]` means `C.[KEY]`.

use super::{ecma::bare_dotted, parse_entities};
use crate::{EntityKind, Language};
use std::borrow::Cow;
use std::path::Path;

/// Whether `lang` has the member names that [`member_key`] reads.
pub fn is_ecma(lang: Language) -> bool {
    [Language::TypeScript, Language::Tsx, Language::JavaScript].contains(&lang)
}

/// The key that the entity name `name` stands for in `lang`, when a member in
/// it is spelled another way than in the key. A name that is no such spelling
/// gives `None`. Try `name` itself first: a few keys, such as
/// `C.['constructor']`, are as the source writes them.
pub fn member_key(lang: Language, name: &str) -> Option<String> {
    if !is_ecma(lang) {
        return None;
    }
    let mut out = String::with_capacity(name.len());
    let mut rest = name;
    // `rest` is where a part of the name starts.
    loop {
        for accessor in ["get ", "set "] {
            if let Some(after) = rest.strip_prefix(accessor) {
                out.push_str(accessor);
                rest = after;
                break;
            }
        }
        if let Some(len) = literal_len(rest) {
            out.push_str(&written_key(&rest[..len])?);
            rest = &rest[len..];
        } else if let Some(len) = computed_len(rest) {
            let written = &rest[..len];
            match written_key(written).filter(|_| !is_simple(written)) {
                Some(key) => out.push_str(&key),
                None => out.push_str(written),
            }
            rest = &rest[len..];
        }
        // To the next part: after `.` or `/`, or at `['k']`.
        let next = rest.char_indices().find(|&(i, c)| {
            matches!(c, '.' | '/') || c == '[' && literal_len(&rest[i..]).is_some()
        });
        let Some((at, c)) = next else {
            out.push_str(rest);
            break;
        };
        out.push_str(&rest[..at]);
        if c == '[' {
            // At the very start there is no owner to divide it from.
            if !out.is_empty() {
                out.push('.');
            }
            rest = &rest[at..];
        } else {
            out.push(c);
            rest = &rest[at + 1..];
        }
    }
    (out != name).then_some(out)
}

/// The keys that `name`, no key itself, may stand for: [`member_key`], and
/// what an interface, an object type or an enum calls that member. There the
/// dots of a name are written `%2E`: `T.[A.b]` is `T.[A%2Eb]`, and `T.'x.y'`
/// is `T.x%2Ey`.
pub fn member_keys(lang: Language, name: &str) -> Vec<String> {
    if !is_ecma(lang) {
        return Vec::new();
    }
    let key = member_key(lang, name);
    let dotted = dotted_key(key.as_deref().unwrap_or(name));
    key.into_iter().chain(dotted).collect()
}

/// What an interface, an object type or an enum calls the member that `name`
/// spells `['constructor']`: `I.constructor`. A class keeps the spelling in the
/// key, because there `C.constructor` is the constructor: never take this key
/// for a class member.
pub fn type_constructor_key(lang: Language, name: &str) -> Option<String> {
    if !is_ecma(lang) {
        return None;
    }
    let key = member_key(lang, name).unwrap_or_else(|| name.to_owned());
    let last = split_member(&key).map_or(key.as_str(), |(_, last)| last);
    let (last, number) = last.split_at(without_number(last).len());
    let bare = without_accessor(last);
    if bare != "['constructor']" {
        return None;
    }
    let head = &key[..key.len() - number.len() - bare.len()];
    Some(format!("{head}constructor{number}"))
}

/// `key` with the dots in its last part's own name written `%2E`.
fn dotted_key(key: &str) -> Option<String> {
    let last = split_member(key).map_or(key, |(_, last)| last);
    let (last, number) = last.split_at(without_number(last).len());
    let bare = without_accessor(last);
    if !bare.contains('.') || !is_enclosed(bare) {
        return None;
    }
    let head = &key[..key.len() - number.len() - bare.len()];
    Some(format!(
        "{head}{}{number}",
        bare_dotted(bare.replace('.', "%2E"))
    ))
}

/// The key `key` of an interface's, object type's or enum's member as it is
/// shown: with the dots of its name for `%2E`. `None` for any other key, a
/// test's (`describe('%2Esend()')`) too.
pub fn shown_member(lang: Language, key: &str) -> Option<String> {
    if !key.contains("%2E") || !is_ecma(lang) {
        return None;
    }
    let (owner, last) = split_member(key)?;
    let bare = without_accessor(last);
    if !last.contains("%2E") || (bare.contains('(') && !bare.starts_with(['[', '\''])) {
        return None;
    }
    Some(format!("{owner}.{}", last.replace("%2E", ".")))
}

/// The entity name `key` of the file `path` as it is shown: [`shown_member`],
/// or as it is.
pub fn shown_name<'a>(path: &str, key: &'a str) -> Cow<'a, str> {
    if !key.contains("%2E") {
        return Cow::Borrowed(key);
    }
    Language::from_path(Path::new(path))
        .and_then(|lang| shown_member(lang, key))
        .map_or(Cow::Borrowed(key), Cow::Owned)
}

/// The owner and the last part of an entity name: `C` and `inc` of `C.inc`.
/// The dots in a name in quotes or brackets divide nothing: `C.[A.b]` is `C`
/// and `[A.b]`.
pub fn split_member(name: &str) -> Option<(&str, &str)> {
    let whole = without_number(name);
    if whole.ends_with(['\'', '"', ']']) {
        for (at, _) in whole.rmatch_indices('.') {
            if is_enclosed(without_accessor(&whole[at + 1..])) {
                return Some((&name[..at], &name[at + 1..]));
            }
        }
        if is_enclosed(without_accessor(whole)) {
            return None;
        }
    }
    name.rsplit_once('.')
}

/// Whether `part` is one name in quotes or in brackets.
fn is_enclosed(part: &str) -> bool {
    match part.chars().next() {
        Some('[') => computed_len(part) == Some(part.len()),
        Some(quote @ ('\'' | '"')) => part.len() > 1 && part.ends_with(quote),
        _ => false,
    }
}

/// `name` without the `#n` that numbers a repeated key.
pub(super) fn without_number(name: &str) -> &str {
    match name.rsplit_once('#') {
        Some((head, n)) if !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) => head,
        _ => name,
    }
}

pub(super) fn without_accessor(part: &str) -> &str {
    let accessor = ["get ", "set ", "field "].iter();
    let mut found = accessor.filter_map(|a| part.strip_prefix(a));
    found.next().unwrap_or(part)
}

/// The byte length of the string, number or `[...]` around one that `s` starts
/// with, if the part of the name ends there.
fn literal_len(s: &str) -> Option<usize> {
    let len = match s.as_bytes().first()? {
        b'[' => {
            let inner = literal(&s[1..])?;
            s[1 + inner..].starts_with(']').then_some(inner + 2)?
        }
        _ => literal(s)?,
    };
    ends_part(&s[len..]).then_some(len)
}

/// Whether a part of an entity name ends where `after` follows it.
fn ends_part(after: &str) -> bool {
    after.is_empty() || after.starts_with(['.', '/', '[', '#'])
}

/// The byte length of the computed name `[...]` that `s` starts with, if the
/// part of the name ends there. Brackets in strings and comments don't count.
fn computed_len(s: &str) -> Option<usize> {
    if !s.starts_with('[') {
        return None;
    }
    let mut depth = 0usize;
    let mut at = 0;
    while let Some(c) = s[at..].chars().next() {
        let rest = &s[at..];
        at += match c {
            '\'' | '"' | '`' => string_len(rest, c)?,
            '/' if rest.starts_with("/*") => rest.find("*/")? + 2,
            '/' if rest.starts_with("//") => rest.find('\n')?,
            _ => c.len_utf8(),
        };
        match c {
            '[' => depth += 1,
            ']' => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            return ends_part(&s[at..]).then_some(at);
        }
    }
    None
}

/// The byte length of the string in `quote`s that `s` starts with.
fn string_len(s: &str, quote: char) -> Option<usize> {
    let mut chars = s.char_indices().skip(1);
    while let Some((i, c)) = chars.next() {
        if c == '\\' {
            chars.next();
        } else if c == quote {
            return Some(i + 1);
        }
    }
    None
}

/// Whether the computed name `written` is surely its own key, as `[KEY]` and
/// `[A.b]` are.
fn is_simple(written: &str) -> bool {
    written
        .chars()
        .all(|c| c.is_alphanumeric() || "_$.[]".contains(c))
        && !written[1..].starts_with(|c: char| c.is_ascii_digit())
}

fn literal(s: &str) -> Option<usize> {
    match s.as_bytes().first()? {
        q @ (b'\'' | b'"') => {
            let quote = char::from(*q);
            Some(s[1..].find(quote)? + 2)
        }
        b'0'..=b'9' => Some(
            s.find(|c: char| !c.is_ascii_alphanumeric())
                .unwrap_or(s.len()),
        ),
        _ => None,
    }
}

/// The key of a class member whose name is written `written`, as the parser
/// gives it. `None` when that is no name.
pub(crate) fn written_key(written: &str) -> Option<String> {
    if !written.starts_with(['\'', '"', '[']) && !written.starts_with(|c: char| c.is_ascii_digit())
    {
        return None;
    }
    let src = format!("class C {{\n  {written}() {{}}\n}}\n");
    let found = parse_entities(Language::TypeScript, &src).ok()?;
    let mut members = found.iter().filter(|e| e.kind == EntityKind::Method);
    let key = members.next()?.name.strip_prefix("C.")?.to_string();
    members.next().is_none().then_some(key)
}

/// Whether the entity name `asked` means the entity keyed `key`, in a file
/// named `path`: the key itself, or another spelling of it.
pub fn names_key(path: &str, key: &str, asked: &str) -> bool {
    if key == asked || canonical(path, asked) == key {
        return true;
    }
    let Some(lang) = Language::from_path(Path::new(path)).filter(|_| key.contains("%2E")) else {
        return false;
    };
    shown_member(lang, key).as_deref() == Some(asked)
        || member_keys(lang, asked).iter().any(|k| k == key)
}

/// Whether two entity names of the file `path`, neither surely a key, mean one
/// entity.
pub fn same_name(path: &str, a: &str, b: &str) -> bool {
    a == b
        || canonical(path, a) == canonical(path, b)
        || names_key(path, a, b)
        || names_key(path, b, a)
}

/// `name` as its key ([`member_key`]), or as it is.
pub fn canonical<'a>(path: &str, name: &'a str) -> Cow<'a, str> {
    Language::from_path(Path::new(path))
        .and_then(|lang| member_key(lang, name))
        .map_or(Cow::Borrowed(name), Cow::Owned)
}

/// The other patterns that a glob on entity names (`*`, `?`) stands for in
/// TypeScript and JavaScript: with its members spelled as in the keys, and
/// for a wildcard in quotes also without them, as `'k*'` means both `k1` and
/// `'k-1'`.
pub fn member_patterns(pattern: &str) -> Vec<String> {
    let mut out: Vec<String> = member_key(Language::TypeScript, pattern)
        .into_iter()
        .collect();
    let keyed = out.first().map_or(pattern, String::as_str);
    let last = last_part(keyed);
    let inner = last.strip_prefix('\'').and_then(|l| l.strip_suffix('\''));
    if let Some(inner) = inner.filter(|i| i.contains(['*', '?'])) {
        let bare = format!("{}{inner}", &keyed[..keyed.len() - last.len()]);
        out.push(bare);
    }
    out
}

/// The last part of an entity name: `Counter.inc` -> `inc`,
/// `if TYPE_CHECKING/foo` -> `foo`, `C.'a.b'` -> `'a.b'`, `C.[A.b]` ->
/// `[A.b]`.
pub fn last_part(name: &str) -> &str {
    let whole = without_number(name);
    // A name in quotes or brackets may hold the characters that divide the
    // parts.
    if whole.ends_with(['\'', '"', ']']) {
        let starts = whole.rmatch_indices(['.', '/']).map(|(at, _)| at + 1);
        for start in starts.chain([0]) {
            if is_enclosed(without_accessor(&whole[start..])) {
                return &name[start..];
            }
        }
    }
    name.rsplit(['.', '/']).next().unwrap_or(name)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_spelling_gives_the_key() {
        for (name, key) in [
            ("C.'k'", "C.k"),
            ("C.\"k\"", "C.k"),
            ("C['k']", "C.k"),
            ("C.[\"k\"]", "C.k"),
            ("'k'", "k"),
            ("['k']", "k"),
            ("'k'#2", "k#2"),
            ("C['k']#2", "C.k#2"),
            ("C.get 'k'", "C.get k"),
            ("\"a#1\"", "'a#1'"),
            ("C[\"a.b\"]", "C.'a.b'"),
            ("C.\"a/b\"#2", "C.'a/b'#2"),
            ("C.\"it's\"", "C.'it's'"),
            ("C[1]", "C.1"),
            ("C.0x1", "C.1"),
            ("if (x)/C.'k'", "if (x)/C.k"),
            ("C.[ KEY ]", "C.[KEY]"),
            ("C.[ KEY ]#2", "C.[KEY]#2"),
            ("[ KEY ]", "[KEY]"),
            ("C.get [(KEY)]", "C.get [KEY]"),
            ("C.[KEY /* ] */]", "C.[KEY]"),
            ("C.[KEY as any]", "C.[KEY]"),
            ("C.[(A.b)]", "C.[A.b]"),
            ("C.[A[\"b\"]]", "C.[A.b]"),
            ("C.[A['b']]", "C.[A.b]"),
            ("C.[f(a, ']')]", "C.[f(a,']')]"),
            ("C.[ 'k' ]", "C.k"),
            ("C.[`k`]", "C.k"),
            ("C.['\\x6b']", "C.k"),
            ("C.[ \"constructor\" ]", "C.['constructor']"),
            ("N.[ KEY ].'k'", "N.[KEY].k"),
        ] {
            let got = member_key(Language::TypeScript, name);
            assert_eq!(got.as_deref(), Some(key), "{name}");
            assert_eq!(member_key(Language::Python, name), None, "{name}");
            // What it gives is a key: nothing more to do.
            assert_eq!(member_key(Language::TypeScript, key), None, "{key}");
        }
    }

    #[test]
    fn the_constructor_key_of_a_type() {
        for (name, key) in [
            ("I.['constructor']", Some("I.constructor")),
            ("I[\"constructor\"]", Some("I.constructor")),
            ("I.[ `constructor` ]", Some("I.constructor")),
            ("I['constructor']#2", Some("I.constructor#2")),
            ("I.get ['constructor']", Some("I.get constructor")),
            ("['constructor']", Some("constructor")),
            ("I.constructor", None),
            ("I.'constructor'", None),
            ("I.[constructor]", None),
            ("I['k']", None),
            ("['constructor'].k", None),
        ] {
            let got = type_constructor_key(Language::TypeScript, name);
            assert_eq!(got.as_deref(), key, "{name}");
            assert_eq!(type_constructor_key(Language::Python, name), None);
        }
    }

    #[test]
    fn any_other_name_stays() {
        for name in [
            "",
            "k",
            "C.k",
            "C.#k",
            "C.'a-b'",
            "C.['constructor']",
            "C.[k]",
            "C.[Symbol.iterator]",
            "C.[a+b]",
            "C.[ k",
            "C.[ 'k ]",
            "C.[ k ]x",
            "C.[]",
            "C.[key: string]",
            "C.'\\x6b'",
            "'",
            "C.'k",
            "C.'k'x",
            "C['k'",
            "[",
            "C.",
            "é.ж",
            "'é' 'k'",
        ] {
            assert_eq!(member_key(Language::JavaScript, name), None, "{name}");
        }
    }

    #[test]
    fn owners() {
        for (name, want) in [
            ("C.m", Some(("C", "m"))),
            ("A.B.m#2", Some(("A.B", "m#2"))),
            ("C.[A.b]", Some(("C", "[A.b]"))),
            ("C.[A.b]#2", Some(("C", "[A.b]#2"))),
            ("A.B.get [A.b.c]", Some(("A.B", "get [A.b.c]"))),
            ("C.[f(a, '].')]", Some(("C", "[f(a, '].')]"))),
            ("C.[a?.[b]]", Some(("C", "[a?.[b]]"))),
            ("N.[KEY].k", Some(("N.[KEY]", "k"))),
            ("C.'x.y'", Some(("C", "'x.y'"))),
            ("C.'it's.x'", Some(("C", "'it's.x'"))),
            ("C.'x.'", Some(("C", "'x.'"))),
            ("N.'a.b'.'c.d'", Some(("N.'a.b'", "'c.d'"))),
            ("[A.b]", None),
            ("'x.y'", None),
            ("f", None),
            // No member's name: at the last dot, as ever.
            ("x = 'a.b'", Some(("x = 'a", "b'"))),
            ("impl A for [b.c]", Some(("impl A for [b", "c]"))),
        ] {
            assert_eq!(split_member(name), want, "{name}");
        }
    }

    #[test]
    fn dotted_names_of_a_type() {
        let path = "a.ts";
        for (key, shown, asked) in [
            (
                "T.[A%2Eb]",
                "T.[A.b]",
                &["T.[ A.b ]", "T.[(A.b)]", "T.[A['b']]"][..],
            ),
            ("T.get [A%2Eb]", "T.get [A.b]", &["T.get [ A.b ]"]),
            ("T.[A%2Eb]#2", "T.[A.b]#2", &["T.[(A.b)]#2"]),
            (
                "T.x%2Ey",
                "T.x.y",
                &["T.'x.y'", "T.\"x.y\"", "T['x.y']", "T.['x.y']"],
            ),
        ] {
            let lang = Language::TypeScript;
            assert_eq!(shown_member(lang, key).as_deref(), Some(shown), "{key}");
            for asked in asked.iter().chain([&key, &shown]) {
                assert!(names_key(path, key, asked), "{key} {asked}");
                assert!(same_name(path, asked, key), "{key} {asked}");
                assert!(!names_key(path, "T.[A%2Ec]", asked), "{asked}");
            }
        }
        for key in [
            "C.[A.b]",
            "describe('%2Esend()')",
            "describe('a').it('%2Eb')",
        ] {
            assert_eq!(shown_member(Language::TypeScript, key), None, "{key}");
        }
        assert_eq!(shown_member(Language::Python, "T.x%2Ey"), None);
    }

    #[test]
    fn last_parts() {
        for (name, last) in [
            ("Counter.inc", "inc"),
            ("if TYPE_CHECKING/foo", "foo"),
            ("add", "add"),
            ("C.'a.b'", "'a.b'"),
            ("C.'a/b'#2", "'a/b'#2"),
            ("C.get 'a.b'", "get 'a.b'"),
            ("\"a.b\"", "\"a.b\""),
            ("C.'a#1'", "'a#1'"),
            ("'", "'"),
            ("x = 'a.b'", "b'"),
            ("C.'it's.x'", "'it's.x'"),
            ("C.[KEY]", "[KEY]"),
            ("C.[A.b]", "[A.b]"),
            ("[A.b]", "[A.b]"),
            ("[A.b]#2", "[A.b]#2"),
            ("C.[A.b]#2", "[A.b]#2"),
            ("C.get [A.b.c]", "get [A.b.c]"),
            ("I.[A%2Eb]", "[A%2Eb]"),
            ("N.[A.b].k", "k"),
            ("N.[A.b].[C.d]", "[C.d]"),
            ("if (x)/C.[A.b]", "[A.b]"),
            ("C.[a/b]", "[a/b]"),
            ("C.[f(a, '].')]", "[f(a, '].')]"),
            ("C.[a?.[b]]", "[a?.[b]]"),
            // No member's name: at the last dot, as ever.
            ("C.this[A.b]", "b]"),
            ("impl A for [b.c]", "c]"),
        ] {
            assert_eq!(last_part(name), last, "{name}");
        }
    }

    #[test]
    fn patterns() {
        for (pattern, want) in [
            ("C.*", &[][..]),
            ("C.[*]", &[]),
            ("C.[KEY*]", &[]),
            ("C.[A.*]", &[]),
            ("C.[?]", &[]),
            ("C.\"k\"", &["C.k"]),
            ("*.'k'", &["*.k"]),
            ("'k*'", &["k*"]),
            ("C.\"k*\"", &["C.'k*'", "C.k*"]),
        ] {
            assert_eq!(member_patterns(pattern), want, "{pattern}");
        }
    }

    #[test]
    fn one_entity_by_two_names() {
        assert!(names_key("a.ts", "C.k", "C['k']"));
        assert!(!names_key("a.ts", "C.k", "C['j']"));
        assert!(!names_key("a.py", "C.k", "C['k']"));
        assert!(same_name("a.js", "C.'k'", "C.\"k\""));
        assert!(names_key("a.ts", "C.[k]", "C.[ k ]"));
        assert!(!names_key("a.ts", "C.k", "C.[ k ]"));
        assert!(!same_name("a.js", "C.'k'", "D.'k'"));
        // Not the constructor.
        assert!(!same_name("a.js", "C['constructor']", "C.constructor"));
        assert!(names_key("a.js", "C.['constructor']", "C['constructor']"));
    }
}
