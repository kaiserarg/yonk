//! `.env` and `.properties` files: refuse a clean line merge that defines a
//! key twice.
//!
//! These files are not merged by key: the result is always git's line merge.
//! Only where that merge is clean and holds a key more often than base, ours
//! and theirs each do ([`added_twice`]) does the caller write a whole-file
//! conflict instead: both sides added the key in different places, and most
//! loaders would silently ignore one of the two values. Equal values conflict
//! too: dropping a copy could change the file, because a later line may use
//! the key (`${N}`) and so order matters.
//!
//! The files are `.env`, `.env.*` and `*.properties` ([`flavor`]). `.ini` and
//! `.cfg` files are left out: systemd, git and others allow a repeated key.
//!
//! The loaders of these formats disagree on details, so each reader gives up
//! (git's result is kept) on what it can't read with certainty:
//!
//! - **`.env`**: `KEY=value` with an optional `export ` before it, and `#`
//!   comments. A value may be quoted with `'`, `"` or a backtick, and spans
//!   lines only when the quote is its first character. Not read: a line
//!   without `=`, a key with characters other than `[A-Za-z0-9_.-]`, an
//!   unclosed quote, and backslashes on which loaders disagree.
//! - **`.properties`**: Java's rules. The key ends at the first unescaped
//!   `=`, `:` or blank, `#` and `!` start a comment line, and a final
//!   backslash continues the line. Escapes in keys are decoded. A `#---` or
//!   `!---` line starts a new Spring document, in which a key may be set
//!   again. Not read: a bad `\u` escape in a key, an empty key, and
//!   `[section]` lines, since sections may repeat a key.

use std::collections::HashMap;
use std::path::Path;

/// How a file's keys are read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Flavor {
    /// `.env`, `.env.*`.
    Env,
    /// `*.properties`.
    Properties,
}

/// The flavor for a path, from its file name; `None` for any other file and
/// for one a language claims (`.env.ts`).
pub(super) fn flavor(path: &Path) -> Option<Flavor> {
    let name = path.file_name()?.to_str()?;
    let flavor = if name == ".env" || name.strip_prefix(".env.").is_some_and(|s| !s.is_empty()) {
        Flavor::Env
    } else if name.ends_with(".properties") {
        Flavor::Properties
    } else {
        return None;
    };
    crate::Language::from_path(path).is_none().then_some(flavor)
}

/// The first key, in sorted order, that `merged` holds at least twice and
/// more often than each of `sides` (base, ours, theirs). `None` when there is
/// none or a version can't be read with certainty.
pub(super) fn added_twice(flavor: Flavor, sides: [&str; 3], merged: &str) -> Option<String> {
    let mut twice = counts(flavor, merged)?;
    twice.retain(|_, n| *n >= 2);
    if twice.is_empty() {
        return None;
    }
    for side in sides {
        let had = counts(flavor, side)?;
        twice.retain(|key, n| *n > had.get(key).copied().unwrap_or(0));
    }
    twice.into_keys().min()
}

/// How often `text` defines each key; `None` when that is not certain.
fn counts(flavor: Flavor, text: &str) -> Option<HashMap<String, usize>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    // Loaders disagree on whether a lone `\r` ends a line.
    let lone_cr = |(i, _)| text.as_bytes().get(i + 1) != Some(&b'\n');
    if text.match_indices('\r').any(lone_cr) {
        return None;
    }
    match flavor {
        Flavor::Env => env_counts(text),
        Flavor::Properties => properties_counts(text),
    }
}

fn env_counts(mut text: &str) -> Option<HashMap<String, usize>> {
    const BLANK: [char; 2] = [' ', '\t'];
    let mut counts = HashMap::new();
    while !text.is_empty() {
        let (line, next) = text.split_once('\n').unwrap_or((text, ""));
        let entry = line.trim_start_matches(BLANK);
        if matches!(entry, "" | "\r") || entry.starts_with('#') {
            text = next;
            continue;
        }
        let (key, _) = entry.split_once('=')?;
        let key = key
            .strip_prefix("export")
            .filter(|rest| rest.starts_with(BLANK))
            .unwrap_or(key)
            .trim_matches(BLANK);
        let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-');
        if key.is_empty() || !key.chars().all(plain) {
            return None;
        }
        *counts.entry(key.to_owned()).or_insert(0) += 1;
        // The value may go on over the next lines.
        let (_, value) = text.split_once('=')?;
        text = after_env_value(value)?;
    }
    Some(counts)
}

/// The text after the line on which the `.env` value at the start of `text`
/// ends; `None` when loaders could disagree on where that is.
fn after_env_value(text: &str) -> Option<&str> {
    let mut chars = text.chars();
    let mut quote = None;
    // Whether the open quote was the value's first character.
    let mut quoted_value = false;
    // Whether a quoted part held a line break.
    let mut spanned = false;
    let mut started = false;
    let mut after_blank = false;
    // Backslashes just before this character, inside quotes.
    let mut backslashes = 0;
    while let Some(c) = chars.next() {
        if let Some(q) = quote {
            if c == '\\' {
                backslashes += 1;
                continue;
            }
            if c == '\n' {
                if !quoted_value {
                    return None;
                }
                spanned = true;
            } else if c == q {
                match (q, backslashes) {
                    (_, 0) => quote = None,
                    ('"', 1) => {}
                    _ => return None,
                }
            }
            backslashes = 0;
            continue;
        }
        match c {
            '\n' => return Some(chars.as_str()),
            '\r' => {}
            ' ' | '\t' => {
                after_blank = true;
                continue;
            }
            '#' if after_blank => {
                return Some(chars.as_str().split_once('\n').map_or("", |(_, next)| next));
            }
            _ if spanned => return None,
            '\\' if matches!(
                chars.clone().next(),
                None | Some('\r' | '\n' | '\'' | '"' | '`')
            ) =>
            {
                return None;
            }
            '\'' | '"' | '`' => {
                quote = Some(c);
                quoted_value = !started;
            }
            _ => {}
        }
        started = true;
        after_blank = false;
    }
    quote.is_none().then_some("")
}

/// What Java's `Properties.load` skips around keys, besides line ends.
const PROPERTIES_BLANK: [char; 3] = [' ', '\t', '\u{c}'];

/// Counts per Spring document; each key gets its highest count.
fn properties_counts(text: &str) -> Option<HashMap<String, usize>> {
    let mut highest = HashMap::new();
    let mut document = HashMap::new();
    let mut lines = text.lines();
    while let Some(line) = lines.next() {
        if matches!(line, "#---" | "!---") {
            keep_highest(&mut highest, &mut document);
            continue;
        }
        let line = line.trim_start_matches(PROPERTIES_BLANK);
        if line.starts_with(['#', '!']) {
            continue;
        }
        let (part, mut continued) = continuation(line);
        let mut entry = part.to_owned();
        while continued {
            let Some(line) = lines.next() else { break };
            let (part, more) = continuation(line.trim_start_matches(PROPERTIES_BLANK));
            entry.push_str(part);
            continued = more;
        }
        if entry.is_empty() {
            continue;
        }
        if entry.starts_with('[') && entry.trim_end_matches(PROPERTIES_BLANK).ends_with(']') {
            return None;
        }
        *document.entry(properties_key(&entry)?).or_insert(0) += 1;
    }
    keep_highest(&mut highest, &mut document);
    Some(highest)
}

/// Move the counts of `document` into `highest`, where they are higher.
fn keep_highest(highest: &mut HashMap<String, usize>, document: &mut HashMap<String, usize>) {
    for (key, n) in document.drain() {
        let most = highest.entry(key).or_insert(0);
        *most = n.max(*most);
    }
}

/// `line` without the backslash that continues it on the next line, and
/// whether there is one: an even number of them are escaped backslashes.
fn continuation(line: &str) -> (&str, bool) {
    let backslashes = line.bytes().rev().take_while(|b| *b == b'\\').count();
    match line.strip_suffix('\\') {
        Some(part) if backslashes % 2 == 1 => (part, true),
        _ => (line, false),
    }
}

/// The key of a logical line, escapes decoded; `None` when it is empty or
/// has a bad `\u` escape.
fn properties_key(entry: &str) -> Option<String> {
    let mut key = String::new();
    let mut chars = entry.chars();
    while let Some(c) = chars.next() {
        match c {
            '=' | ':' => break,
            _ if PROPERTIES_BLANK.contains(&c) => break,
            '\\' => key.push(match chars.next()? {
                't' => '\t',
                'n' => '\n',
                'r' => '\r',
                'f' => '\u{c}',
                'u' => {
                    let mut code = 0;
                    for _ in 0..4 {
                        code = code * 16 + chars.next()?.to_digit(16)?;
                    }
                    // Half of a surrogate pair is no character.
                    char::from_u32(code)?
                }
                other => other,
            }),
            _ => key.push(c),
        }
    }
    (!key.is_empty()).then_some(key)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn read(flavor: Flavor, text: &str) -> Option<Vec<(String, usize)>> {
        let mut all: Vec<_> = counts(flavor, text)?.into_iter().collect();
        all.sort();
        Some(all)
    }

    /// A text and the count of each key, `None` when that is not certain.
    type Case<'a> = (&'a str, Option<&'a [(&'a str, usize)]>);

    fn check(flavor: Flavor, cases: &[Case<'_>]) {
        for (text, want) in cases {
            let want = want.map(|w| w.iter().map(|(k, n)| ((*k).to_owned(), *n)).collect());
            assert_eq!(read(flavor, text), want, "{text:?}");
        }
    }

    #[test]
    fn flavors() {
        for (path, want) in [
            (".env", Some(Flavor::Env)),
            ("a/.env.local", Some(Flavor::Env)),
            ("a/b.properties", Some(Flavor::Properties)),
            (".env.", None),
            (".envrc", None),
            (".env.ts", None),
            ("a.env", None),
            ("a.ini", None),
            ("a.cfg", None),
            ("a.properties.bak", None),
        ] {
            assert_eq!(flavor(Path::new(path)), want, "{path}");
        }
    }

    #[test]
    fn env_keys() {
        check(
            Flavor::Env,
            &[
                ("\u{feff}A=1\r\n\r\n B = 2\nA=", Some(&[("A", 2), ("B", 1)])),
                (
                    "export A=1\nexport\tA=2\nexport=3",
                    Some(&[("A", 2), ("export", 1)]),
                ),
                (
                    "# A=1\n  #A=1\nA=1 # it's\nB= # \"\n",
                    Some(&[("A", 1), ("B", 1)]),
                ),
                (
                    "A=\"x\nB=1\n\\\"\nC=1\" # c\nD=1",
                    Some(&[("A", 1), ("D", 1)]),
                ),
                ("A='x\r\nB=1'\r\nC=`\n`\n", Some(&[("A", 1), ("C", 1)])),
                (
                    "A=\"x # y\"\nB=a#b\nC=c:\\d",
                    Some(&[("A", 1), ("B", 1), ("C", 1)]),
                ),
                // Not certain.
                ("A", None),
                ("export A", None),
                ("=1", None),
                ("export =1", None),
                ("A B=1", None),
                ("A: b=1", None),
                ("A=1\rB=1\n", None),
                ("A='x", None),
                ("A=it's\nB=it's\n", None),
                ("A=\"x\ny\"z\n", None),
                ("A=\"x\ny\"#z\n", None),
                ("A=\"x\\\\\"\n", None),
                ("A='x\\'\n", None),
                ("A=x\\\nB=1\n", None),
                ("A=x\\\r\nB=1\r\n", None),
                ("A=x\\\"\n", None),
            ],
        );
    }

    #[test]
    fn properties_keys() {
        check(
            Flavor::Properties,
            &[
                ("\u{feff}a=1\r\n a : 2\na 3\n\u{c}a\n", Some(&[("a", 4)])),
                ("# a=1\\\n! a=1\na=1", Some(&[("a", 1)])),
                ("a=1\\\n  b=2\\\\\nc=3", Some(&[("a", 1), ("c", 1)])),
                ("a=1\\\n#b=2\nc=3\\", Some(&[("a", 1), ("c", 1)])),
                ("a=1\\\n\nb=2", Some(&[("a", 1), ("b", 1)])),
                ("\\\nab=1\na\\\n  b=2", Some(&[("ab", 2)])),
                (
                    "\\u006E=1\na\\ b\\=\\:\\n=1",
                    Some(&[("a b=:\n", 1), ("n", 1)]),
                ),
                ("a=1\n#---\na=2\na=3\n!---\na=4", Some(&[("a", 2)])),
                // Not certain.
                ("\\u12=1", None),
                ("\\u+123=1", None),
                ("\\ud800=1", None),
                ("=1", None),
                ("[a]\nb=1", None),
                ("a=1\rb=1", None),
            ],
        );
    }
}
