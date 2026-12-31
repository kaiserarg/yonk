//! A TypeScript or JavaScript member's name as a user, a config file or an
//! older board spells it, against the one key the parser gives every spelling
//! of that name: `C."k"`, `C['k']` and `C.'k'` all mean `C.k`,
//! `C."a-b"` means `C.'a-b'`, and `C.[ KEY ]` means `C.[KEY]`.

use super::parse_entities;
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
    key == asked || canonical(path, asked) == key
}

/// Whether two entity names of the file `path`, neither surely a key, mean one
/// entity.
pub fn same_name(path: &str, a: &str, b: &str) -> bool {
    a == b || canonical(path, a) == canonical(path, b)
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
/// `if TYPE_CHECKING/foo` -> `foo`, `C.'a.b'` -> `'a.b'`.
pub fn last_part(name: &str) -> &str {
    let numbered = name
        .rsplit_once('#')
        .filter(|(_, n)| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
    let whole = numbered.map_or(name, |(head, _)| head);
    // A quoted name may hold the characters that divide the parts.
    for quote in ['\'', '"'] {
        let open = whole
            .strip_suffix(quote)
            .and_then(|inner| inner.rfind(quote));
        let Some(open) = open else { continue };
        let before = &name[..open];
        let accessor = ["get ", "set ", "field "]
            .iter()
            .find(|a| before.ends_with(**a));
        let start = open - accessor.map_or(0, |a| a.len());
        if start == 0 || name[..start].ends_with(['.', '/']) {
            return &name[start..];
        }
    }
    let tail = name.rsplit('/').next().unwrap_or(name);
    tail.rsplit('.').next().unwrap_or(tail)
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
