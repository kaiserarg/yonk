//! `*.prisma` files: refuse a clean line merge that leaves a name twice in one
//! block.
//!
//! These files are not merged by name: the result is always git's line merge.
//! Only where that merge is clean and one block repeats a name more often than
//! in base, ours and theirs each ([`added_twice`]) does the caller write a
//! whole-file conflict instead: both sides added the name in different places,
//! and `prisma validate` refuses the file. Equal lines conflict too.
//!
//! What counts are the fields of a `model`, `type` or `view` and the values of
//! an `enum`, for each block on its own. `@@` attributes, comments and the
//! settings of a `datasource` or `generator` don't count.
//!
//! The reader is a small scanner that knows blocks, brackets, strings and
//! comments. It gives up (git's result is kept) on what it can't read with
//! certainty: any other block or top-level line, a block written on one line,
//! an unclosed block, bracket, string or comment, a comment over several lines
//! that starts after other text, a lone `\r`, and a line in a block that is
//! neither a field or value, an attribute nor the rest of a bracket.

use std::collections::HashMap;

const BLANK: [char; 3] = [' ', '\t', '\r'];

/// The first name, in sorted order and with its block (`T.n`), that `merged`
/// repeats in one block more often than each of `sides` (base, ours, theirs)
/// does. `None` when there is none or a version can't be read with certainty.
pub(super) fn added_twice(sides: [&str; 3], merged: &str) -> Option<String> {
    let mut twice = repeats(merged)?;
    if twice.is_empty() {
        return None;
    }
    for side in sides {
        let had = repeats(side)?;
        twice.retain(|name, n| *n > had.get(name).copied().unwrap_or(0));
    }
    twice.into_keys().min()
}

/// What the lines of a block hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// `model`, `type`, `view`.
    Fields,
    /// `enum`.
    Values,
    /// `datasource`, `generator`: nothing that counts.
    Settings,
}

/// The block being read.
struct Block<'a> {
    kind: Kind,
    name: &'a str,
    counts: HashMap<&'a str, usize>,
    /// Open `(` and `[`.
    depth: usize,
}

/// The names (`T.n`) that a block of `text` holds more than once, with the
/// number of surplus copies; `None` when that is not certain.
fn repeats(text: &str) -> Option<HashMap<String, usize>> {
    let text = strip(text)?;
    let mut repeats = HashMap::new();
    let mut open: Option<Block<'_>> = None;
    for line in text.split('\n') {
        let line = line.trim_matches(BLANK);
        if line.is_empty() {
            continue;
        }
        let Some(block) = &mut open else {
            open = Some(block_start(line)?);
            continue;
        };
        if line == "}" && block.depth == 0 {
            for (name, n) in block.counts.drain().filter(|(_, n)| *n > 1) {
                *repeats.entry(format!("{}.{name}", block.name)).or_insert(0) += n - 1;
            }
            open = None;
            continue;
        }
        // A line that starts inside a bracket goes on with an attribute.
        if block.depth == 0 && !line.starts_with("@@") {
            let name = match block.kind {
                Kind::Fields => Some(field(line)?),
                Kind::Values => Some(value(line)?),
                Kind::Settings => None,
            };
            if let Some(name) = name {
                *block.counts.entry(name).or_insert(0) += 1;
            }
        }
        for c in line.chars() {
            match c {
                '(' | '[' => block.depth += 1,
                ')' | ']' => block.depth = block.depth.checked_sub(1)?,
                '{' | '}' => return None,
                _ => {}
            }
        }
    }
    open.is_none().then_some(repeats)
}

/// The block that `line` opens: exactly `<keyword> <name> {`.
fn block_start(line: &str) -> Option<Block<'_>> {
    let (keyword, name) = line.strip_suffix('{')?.split_once(BLANK)?;
    let kind = match keyword {
        "model" | "type" | "view" => Kind::Fields,
        "enum" => Kind::Values,
        "datasource" | "generator" => Kind::Settings,
        _ => return None,
    };
    let (name, rest) = identifier(name.trim_matches(BLANK))?;
    rest.is_empty().then(|| Block {
        kind,
        name,
        counts: HashMap::new(),
        depth: 0,
    })
}

/// The name of the field on `line`: `n Int ...`, or `n: Int ...` as in old
/// schemas.
fn field(line: &str) -> Option<&str> {
    let (name, rest) = identifier(line)?;
    let after = rest.trim_start_matches(BLANK);
    let ty = after.strip_prefix(':').unwrap_or(after);
    let apart = ty.len() < rest.len();
    let typed = ty
        .trim_start_matches(BLANK)
        .starts_with(char::is_alphabetic);
    (apart && typed).then_some(name)
}

/// The name of the enum value on `line`: `A`, or `A @map("a")`.
fn value(line: &str) -> Option<&str> {
    let (name, rest) = identifier(line)?;
    let after = rest.trim_start_matches(BLANK);
    let attribute = after.len() < rest.len() && after.starts_with('@');
    (rest.is_empty() || attribute).then_some(name)
}

/// The identifier `text` starts with, and what follows it.
fn identifier(text: &str) -> Option<(&str, &str)> {
    let end = text
        .find(|c: char| !(c.is_alphanumeric() || matches!(c, '_' | '-')))
        .unwrap_or(text.len());
    (end > 0).then(|| text.split_at(end))
}

/// `text` without its comments and with every string empty, so that each
/// bracket left is a real one; `None` when that is not certain.
fn strip(text: &str) -> Option<String> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut out = String::with_capacity(text.len());
    // Whether the line so far holds anything but blanks and comments.
    let mut started = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\n' => started = false,
            '\r' if chars.peek() != Some(&'\n') => return None,
            ' ' | '\t' | '\r' => {}
            '"' => {
                loop {
                    match chars.next()? {
                        '"' => break,
                        '\n' | '\r' => return None,
                        '\\' if matches!(chars.next()?, '\n' | '\r') => return None,
                        _ => {}
                    }
                }
                started = true;
                out.push('"');
            }
            '/' if chars.peek() == Some(&'/') => {
                // Up to the line end, which the next round reads.
                while chars.next_if(|c| !matches!(c, '\n' | '\r')).is_some() {}
                continue;
            }
            '/' if chars.next_if_eq(&'*').is_some() => {
                let mut star = false;
                loop {
                    let c = chars.next()?;
                    if star && c == '/' {
                        break;
                    }
                    if c == '\n' && started {
                        return None;
                    }
                    star = c == '*';
                }
                out.push(' ');
                continue;
            }
            _ => started = true,
        }
        out.push(c);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_repeats() {
        /// A text and its repeats, `None` when they are not certain.
        type Case<'a> = (&'a str, Option<&'a [(&'a str, usize)]>);
        let cases: &[Case<'_>] = &[
            ("", Some(&[])),
            (
                "\u{feff}model T{\r\n n Int\r\n\tn\tInt\r\n}\r\n",
                Some(&[("T.n", 1)]),
            ),
            ("type T {\nn Int\nn: Int\nn :Int[]\n}", Some(&[("T.n", 2)])),
            ("view T {\nn Int\nN Int\n}\nview U {\nn Int\n}", Some(&[])),
            // Each block counts on its own, also under one name.
            ("model T {\nn Int\n}\nmodel T {\nn Int\n}", Some(&[])),
            (
                "enum E {\nA\nA @map(\"}\") // A\n@@map(\"A\")\n}",
                Some(&[("E.A", 1)]),
            ),
            ("generator g {\na = [\n\"x\",\n]\na = 1\n}", Some(&[])),
            ("/* model\n{ */ model T { // {\n/// n Int\n}", Some(&[])),
            (
                "model T {\n/* a **/ n Int\n/* n Int\n*/ n Int\n}",
                Some(&[("T.n", 1)]),
            ),
            (
                "model T {\nn S @default(\"\\\"//{\")\nn S\n}",
                Some(&[("T.n", 1)]),
            ),
            (
                "model T {\nn S @a(\n)\n@@index([\nn,\nn\n])\nn S\n}",
                Some(&[("T.n", 1)]),
            ),
            // Not certain.
            ("T {\n}", None),
            ("table T {\n}", None),
            ("model T U {\n}", None),
            ("model {\n}", None),
            ("model T\n{\n}", None),
            ("model T { }", None),
            ("type A = Int", None),
            ("}", None),
            ("model T {\nn Int", None),
            ("model T {\nn Int }", None),
            ("model T {\nn Int {\n}", None),
            ("model T {\nn\n}", None),
            ("model T {\nn: \n}", None),
            ("model T {\nn @id\n}", None),
            ("model T {\nn? Int\n}", None),
            ("model T {\n@id\n}", None),
            ("enum T {\nA B\n}", None),
            ("enum T {\nA@map\n}", None),
            ("model T {\nn Int)\n}", None),
            ("model T {\n@@index([a)\n}", None),
            ("model T {\nn S @a(\"x\n\")\n}", None),
            ("model T {\nn S @a(\"\\\n\")\n}", None),
            ("model T {\nn S @a(\"\\", None),
            ("model T {\nn Int /* a\n*/ n Int\n}", None),
            ("/*/", None),
            ("model T {\rn Int\n}", None),
        ];
        for (text, want) in cases {
            let got = repeats(text).map(|all| {
                let mut all: Vec<_> = all.into_iter().collect();
                all.sort();
                all
            });
            let want = want.map(|w| w.iter().map(|(k, n)| ((*k).to_owned(), *n)).collect());
            assert_eq!(got, want, "{text:?}");
        }
    }
}
