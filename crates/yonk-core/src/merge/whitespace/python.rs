//! Python lines for [`yield_layout`](super::yield_layout) (bead yonk-8v4xz):
//! which blank lines are layout, and which are inside a string.
//!
//! Strict on purpose. Mistaking code for a string, or a string for code,
//! could call a blank line of a docstring layout, so [`lines`] gives up on
//! the whole text wherever the two could be confused.

use super::Line;

/// Where the lexer is.
#[derive(Clone, Copy)]
enum Mode {
    Code,
    Str(Str),
}

#[derive(Clone, Copy)]
struct Str {
    quote: char,
    triple: bool,
    /// Open `{` of an f-string's or t-string's replacement field; `None`
    /// for a string without fields.
    fields: Option<u32>,
}

/// Lex `text` line by line. A blank line has the key `""` and any other
/// line its exact text without the line ending: indentation and spacing are
/// never layout here. A line has no key when a blank line in its place
/// could mean something: it starts or ends inside a string, ends in a
/// backslash, or follows a line that does.
///
/// `None` when the lexer can't be sure of the text: an unclosed string or
/// bracket, a stray backslash or carriage return, or an f-string field with
/// anything in it that Python versions read differently.
pub(super) fn lines(text: &str) -> Option<Vec<Line<'_>>> {
    let mut mode = Mode::Code;
    let mut depth = 0i64;
    // The line above ends in a backslash, in code.
    let mut continued = false;
    let mut out = Vec::new();
    for raw in text.split_inclusive('\n') {
        let body = raw.strip_suffix('\n').unwrap_or(raw);
        let body = match body.strip_suffix('\r') {
            Some(body) if raw.ends_with('\n') => body,
            _ => body,
        };
        // Python reads a lone carriage return as a line ending.
        if body.contains('\r') {
            return None;
        }
        let in_code = matches!(mode, Mode::Code) && !continued;
        let first = body.trim_start_matches([' ', '\t', '\x0c']);
        let continues = lex(body, &mut mode, &mut depth)?;
        let safe = in_code && !continues && matches!(mode, Mode::Code);
        out.push(Line {
            raw,
            key: safe.then(|| if first.is_empty() { "" } else { body }.to_owned()),
            depth,
            starts_code: in_code && !first.is_empty() && !first.starts_with('#'),
        });
        continued = continues;
    }
    (matches!(mode, Mode::Code) && depth == 0 && !continued).then_some(out)
}

/// Lex one line, `body`, from `mode`. Whether it ends in a backslash in
/// code; `None` when unsure (see [`lines`]).
fn lex(body: &str, mode: &mut Mode, depth: &mut i64) -> Option<bool> {
    let mut chars = body.chars().peekable();
    // The word right before the current character, for string prefixes.
    let mut word = String::new();
    while let Some(c) = chars.next() {
        let Mode::Str(s) = mode else {
            match c {
                '#' => return Some(false),
                // Only a line's last character may be a backslash.
                '\\' => return chars.next().is_none().then_some(true),
                '\'' | '"' => {
                    let mut triple = false;
                    if chars.peek() == Some(&c) {
                        chars.next();
                        triple = chars.next_if_eq(&c).is_some();
                        if !triple {
                            // An empty string.
                            word.clear();
                            continue;
                        }
                    }
                    *mode = Mode::Str(Str {
                        quote: c,
                        triple,
                        fields: has_fields(&word).then_some(0),
                    });
                }
                '(' | '[' | '{' => *depth += 1,
                ')' | ']' | '}' => {
                    *depth -= 1;
                    if *depth < 0 {
                        return None;
                    }
                }
                _ => {}
            }
            if c.is_alphanumeric() || c == '_' {
                word.push(c);
            } else {
                word.clear();
            }
            continue;
        };
        match &mut s.fields {
            Some(open @ 1..) => match c {
                '{' => *open += 1,
                '}' => *open -= 1,
                '#' | '\\' => return None,
                _ if c == s.quote => return None,
                // A string inside the field, in the other kind of quote.
                '\'' | '"' => loop {
                    match chars.next()? {
                        '\\' => return None,
                        n if n == s.quote => return None,
                        n if n == c => break,
                        _ => {}
                    }
                },
                _ => {}
            },
            fields => match c {
                // The next character is not a closing quote. In a string
                // with fields, a brace there still opens one.
                '\\' => {
                    let next = chars.next();
                    if fields.is_some() && matches!(next, Some('{' | '}')) {
                        return None;
                    }
                    if next.is_none() && !s.triple {
                        // A one-quote string goes on on the next line.
                        return Some(false);
                    }
                }
                '{' => {
                    if let Some(open) = fields {
                        if chars.next_if_eq(&'{').is_none() {
                            *open = 1;
                        }
                    }
                }
                _ if c == s.quote => {
                    if !s.triple {
                        *mode = Mode::Code;
                    } else if chars.peek() == Some(&c) {
                        // One or two quotes are content; three close it.
                        let mut ahead = chars.clone();
                        ahead.next();
                        if ahead.next() == Some(c) {
                            chars = ahead;
                            *mode = Mode::Code;
                        }
                    }
                }
                _ => {}
            },
        }
    }
    // A one-quote string must close on its line (but for a backslash above).
    let open = matches!(mode, Mode::Str(s) if !s.triple);
    (!open).then_some(false)
}

/// Whether a string with prefix `word` has replacement fields: an f-string
/// or a t-string. Generous: any word of prefix letters counts.
fn has_fields(word: &str) -> bool {
    let has = |set: &str, c: char| set.contains(c.to_ascii_lowercase());
    word.chars().all(|c| has("rbuft", c)) && word.chars().any(|c| has("ft", c))
}

#[cfg(test)]
mod tests {
    use super::lines;

    /// Each line's key (`None` for an unsure line) and depth.
    type Want<'a> = &'a [(Option<&'a str>, i64)];

    #[test]
    fn keys_and_depths() {
        let blank = (Some(""), 0);
        let none = (None, 0);
        let cases: &[(&str, &str, Want)] = &[
            ("empty text", "", &[]),
            ("blank lines", "\n \t\n\x0c\n", &[blank, blank, blank]),
            (
                "other spaces are not blank",
                "\u{a0}\n\x0b\n",
                &[(Some("\u{a0}"), 0), (Some("\x0b"), 0)],
            ),
            (
                "text is verbatim",
                "  f(a,  b) \n",
                &[(Some("  f(a,  b) "), 0)],
            ),
            (
                "no final newline",
                "a\n\nb",
                &[(Some("a"), 0), blank, (Some("b"), 0)],
            ),
            (
                "CRLF",
                "a\r\n\r\nb\r\n",
                &[(Some("a"), 0), blank, (Some("b"), 0)],
            ),
            (
                "CRLF after a backslash",
                "a \\\r\nb\r\n\r\n",
                &[none, none, blank],
            ),
            (
                "a backslash and the line after it",
                "a \\\n\nb\n",
                &[none, none, (Some("b"), 0)],
            ),
            (
                "brackets",
                "f([\n\n{\n}])\n",
                &[
                    (Some("f(["), 2),
                    (Some(""), 2),
                    (Some("{"), 3),
                    (Some("}])"), 0),
                ],
            ),
            (
                "brackets in strings and comments",
                "f('(', \"[\") # {\n",
                &[(Some("f('(', \"[\") # {"), 0)],
            ),
            (
                "quotes in a comment",
                "# don't \"\"\" '''\n\n",
                &[(Some("# don't \"\"\" '''"), 0), blank],
            ),
            (
                "backslash ending a comment",
                "a # b \\\n\n",
                &[(Some("a # b \\"), 0), blank],
            ),
            (
                "hash in a string",
                "a('#', \"#\")\n\n",
                &[(Some("a('#', \"#\")"), 0), blank],
            ),
            (
                "triple double quotes",
                "\"\"\"a\n\nb\"\"\"\n\n",
                &[none, none, none, blank],
            ),
            (
                "triple single quotes",
                "'''a\n\nb'''\n\n",
                &[none, none, none, blank],
            ),
            (
                "triple on one line",
                "'''it's'''\n\n",
                &[(Some("'''it's'''"), 0), blank],
            ),
            (
                "other quotes in a triple",
                "'''\"\"\"\n# '\n'''\n\n",
                &[none, none, none, blank],
            ),
            (
                "four and five quotes",
                "\"\"\"\"a\"\"\"\n\"\"\" \"\" \"\"\"\n",
                &[
                    (Some("\"\"\"\"a\"\"\""), 0),
                    (Some("\"\"\" \"\" \"\"\""), 0),
                ],
            ),
            (
                "escaped quote in a triple",
                "'''\\'''\n'''\n\n",
                &[none, none, blank],
            ),
            (
                "empty strings",
                "a('', \"\")\n\n",
                &[(Some("a('', \"\")"), 0), blank],
            ),
            (
                "escaped quotes",
                "'\\'' \"\\\"\"\n\n",
                &[(Some("'\\'' \"\\\"\""), 0), blank],
            ),
            (
                "escapes in a raw string",
                "r'\\'' r'\\\\'\n\n",
                &[(Some("r'\\'' r'\\\\'"), 0), blank],
            ),
            (
                "one quote over two lines",
                "'a\\\nb'\n\n",
                &[none, none, blank],
            ),
            (
                "one quote over two CRLF lines",
                "'a\\\r\nb'\r\n\r\n",
                &[none, none, blank],
            ),
            (
                "not ASCII",
                "é = '✓' # ñ\n\n",
                &[(Some("é = '✓' # ñ"), 0), blank],
            ),
            (
                "f-string field",
                "f\"{a['k']:>{w}}\"\n\n",
                &[(Some("f\"{a['k']:>{w}}\""), 0), blank],
            ),
            (
                "f-string doubled brace",
                "f'{{' rF'{{{a}}}'\n\n",
                &[(Some("f'{{' rF'{{{a}}}'"), 0), blank],
            ),
            (
                "t-string field",
                "T'{a(\"#\")}'\n\n",
                &[(Some("T'{a(\"#\")}'"), 0), blank],
            ),
            (
                "triple f-string",
                "f'''{\na}\n\n'''\n\n",
                &[none, none, none, none, blank],
            ),
            (
                "brace in a plain string",
                "b'{' u'{' x.f('{')\n\n",
                &[(Some("b'{' u'{' x.f('{')"), 0), blank],
            ),
        ];
        for (name, text, want) in cases {
            let got = lines(text).unwrap_or_else(|| panic!("{name}: unsure"));
            let keys: Vec<_> = got.iter().map(|l| (l.key.as_deref(), l.depth)).collect();
            assert_eq!(&keys, want, "{name}");
            let raw: String = got.iter().map(|l| l.raw).collect();
            assert_eq!(&raw, text, "{name}");
        }
    }

    #[test]
    fn starts_code() {
        let text = "a\n\n  # b\n  c \\\n  d\n'''\ne\n'''\nf\n";
        let got: Vec<bool> = lines(text).unwrap().iter().map(|l| l.starts_code).collect();
        let want = [true, false, false, true, false, true, false, false, true];
        assert_eq!(got, want);
    }

    #[test]
    fn unsure_texts() {
        let cases = [
            ("unclosed one-quote string", "a('b)\n'\n"),
            ("unclosed at the end of the text", "a = 'b"),
            ("unclosed triple", "'''a\n''\n"),
            ("backslash inside a line", "a \\ b\n"),
            ("backslash and a space", "a \\ \nb\n"),
            ("backslash at the end of the text", "a \\"),
            ("backslash on the last line", "a \\\n"),
            ("string continued past the text", "'a\\\n"),
            ("lone carriage return", "a\rb\n"),
            ("carriage return at the end", "a\r"),
            ("two carriage returns", "a\r\r\n"),
            ("carriage return in a string", "'''a\rb'''\n"),
            ("bracket closed twice", "a)\n(\n"),
            ("bracket left open", "f(a\n"),
            ("own quote in a field", "f\"{a[\"k\"]}\"\n"),
            ("own quote in a triple's field", "f'''{a['k']}'''\n"),
            ("comment in a field", "f'''{a # b\n}'''\n"),
            ("backslash in a field", "f'{a\\\n}'\n"),
            ("outer quote in a nested string", "f'{a[\"'\"]}'\n"),
            ("backslash in a nested string", "f'{a[\"\\n\"]}'\n"),
            ("nested string left open", "f'''{a[\"b\n\"]}'''\n"),
            ("escaped brace", "f'\\{a}'\n"),
            ("field left open", "f'{a'\n"),
            ("one-quote field over two lines", "f'{\na}'\n"),
        ];
        for (name, text) in cases {
            assert!(lines(text).is_none(), "{name}");
        }
    }
}
