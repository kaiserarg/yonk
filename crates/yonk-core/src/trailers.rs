//! Intent commits (bead yonk-5ns.6): the commit trailers `yonk save` writes
//! and the readers that parse them back.
//!
//! ```text
//! fix: cap the cart total
//!
//! Yonk-Entities: src/cart.ts::total, src/cart.ts::Cart.add
//! Yonk-Intent: cap the cart total at the credit limit
//! Bead: yonk-42
//! ```
//!
//! - `Yonk-Entities:` the entities the commit changed, as `path::name`
//!   (members as `Class.member`), separated by `, `.
//! - `Yonk-Intent:` one line saying what the change is for. Conflict packets
//!   show it for each side instead of the commit subject when present.
//! - `Bead:` the Beads issue the commit belongs to.
//!
//! The trailers go in the message's last paragraph, as `git interpret-trailers`
//! expects: when the message already ends in a trailer block (say
//! `Co-Authored-By:`), they join it instead of starting a new one. Folded
//! trailers (a value continued on lines that start with a space or tab) are
//! read back unfolded, like `git interpret-trailers --parse`.
//! Pure string work: no git, no I/O, never panics.

/// The trailer keys.
pub const ENTITIES: &str = "Yonk-Entities";
pub const INTENT: &str = "Yonk-Intent";
pub const BEAD: &str = "Bead";

/// What an intent commit records.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Trailers {
    /// Changed entities as `path::name`, in order, without duplicates.
    pub entities: Vec<String>,
    /// One line; `None` when absent.
    pub intent: Option<String>,
    /// The bead id; `None` when absent.
    pub bead: Option<String>,
}

/// `text` as one line: whitespace runs (newlines included) become one space.
pub fn one_line(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The trailer lines for `t`, each ending in `\n`; empty fields are left out.
/// Entity names are kept on one line; a `, ` inside one would split it on
/// parse, so commas in names are not expected (no supported language allows
/// them in identifiers).
pub fn format(t: &Trailers) -> String {
    let mut out = String::new();
    let entities: Vec<String> = t
        .entities
        .iter()
        .map(|e| one_line(e))
        .filter(|e| !e.is_empty())
        .collect();
    if !entities.is_empty() {
        out.push_str(&format!("{ENTITIES}: {}\n", entities.join(", ")));
    }
    if let Some(i) = t.intent.as_deref().map(one_line).filter(|i| !i.is_empty()) {
        out.push_str(&format!("{INTENT}: {i}\n"));
    }
    if let Some(b) = t.bead.as_deref().map(one_line).filter(|b| !b.is_empty()) {
        out.push_str(&format!("{BEAD}: {b}\n"));
    }
    out
}

/// `message` with `t`'s trailers appended to its trailer block (or a new
/// one). Trailing whitespace of `message` is trimmed; the result ends in `\n`.
pub fn append(message: &str, t: &Trailers) -> String {
    let body = message.trim_end();
    let lines = format(t);
    if lines.is_empty() {
        return format!("{body}\n");
    }
    if body.is_empty() {
        return lines;
    }
    let joins_block =
        last_paragraph(body).is_some_and(|(p, only)| !only && trailer_block(p).is_some());
    let sep = if joins_block { "\n" } else { "\n\n" };
    format!("{body}{sep}{lines}")
}

/// The message's trailers. Only the last paragraph is read, as git does, and
/// only when every line of it is a trailer (`Key: value`) and it is not the
/// subject. A key that appears twice keeps its last value; `Yonk-Entities`
/// lines add up. A line starting with a space or tab continues the trailer
/// above it (a folded trailer, as git writes and reads them); the value is
/// unfolded with one space per line break.
pub fn parse(message: &str) -> Trailers {
    let mut t = Trailers::default();
    let Some((para, only)) = last_paragraph(message.trim_end()) else {
        return t;
    };
    if only {
        return t;
    }
    let Some(lines) = trailer_block(para) else {
        return t;
    };
    for (key, value) in lines {
        let value = value.as_str();
        if key.eq_ignore_ascii_case(ENTITIES) {
            for e in value.split(", ").map(str::trim).filter(|e| !e.is_empty()) {
                if !t.entities.iter().any(|x| x == e) {
                    t.entities.push(e.to_owned());
                }
            }
        } else if key.eq_ignore_ascii_case(INTENT) {
            t.intent = Some(value.to_owned()).filter(|v| !v.is_empty());
        } else if key.eq_ignore_ascii_case(BEAD) {
            t.bead = Some(value.to_owned()).filter(|v| !v.is_empty());
        }
    }
    t
}

/// What a commit meant, in one line: its `Yonk-Intent:` trailer when
/// present, else its subject. `None` for an empty message.
pub fn intent_of(message: &str) -> Option<String> {
    let intent = parse(message).intent;
    // `lines` keeps a bare `\r`, which Markdown reads as a line break.
    intent
        .as_deref()
        .or_else(|| message.lines().find(|l| !l.trim().is_empty()))
        .map(one_line)
}

/// The last blank-line-separated paragraph of `text`, and whether it is the
/// only one (the subject paragraph never holds trailers).
fn last_paragraph(text: &str) -> Option<(&str, bool)> {
    let text = text.trim_end();
    if text.trim().is_empty() {
        return None;
    }
    // The start of the last paragraph: just after the last blank line. Its
    // indentation stays, so an indented example is not read as trailers.
    let mut start = 0;
    let mut offset = 0;
    for line in text.split_inclusive('\n') {
        offset += line.len();
        if line.trim().is_empty() {
            start = offset;
        }
    }
    let para = &text[start..];
    // A message whose only text follows leading blank lines is one paragraph.
    let only = text[..start].trim().is_empty();
    Some((para, only))
}

/// The trailers of `para` as `(key, unfolded value)`, or `None` when some
/// line is neither a trailer nor a continuation of one. A continuation line
/// starts with a space or tab and adds its text to the trailer above it; one
/// before any trailer makes the paragraph not a trailer block.
fn trailer_block(para: &str) -> Option<Vec<(&str, String)>> {
    let mut out: Vec<(&str, String)> = Vec::new();
    for line in para.lines() {
        if line.starts_with([' ', '\t']) {
            let (_, value) = out.last_mut()?;
            let more = line.trim();
            if !more.is_empty() {
                if !value.is_empty() {
                    value.push(' ');
                }
                value.push_str(more);
            }
        } else {
            let (key, value) = trailer_line(line)?;
            out.push((key, value.to_owned()));
        }
    }
    Some(out)
}

/// `Key: value` with a git-style token key (letters, digits, `-`).
fn trailer_line(line: &str) -> Option<(&str, &str)> {
    let (key, value) = line.split_once(':')?;
    let ok = !key.is_empty() && key.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-');
    ok.then(|| (key, value.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn full() -> Trailers {
        Trailers {
            entities: vec!["src/cart.ts::total".into(), "src/cart.ts::Cart.add".into()],
            intent: Some("cap the cart total".into()),
            bead: Some("yonk-42".into()),
        }
    }

    #[test]
    fn written_trailers_parse_back() {
        let msg = append("fix: cap the total", &full());
        assert_eq!(
            msg,
            "fix: cap the total\n\n\
             Yonk-Entities: src/cart.ts::total, src/cart.ts::Cart.add\n\
             Yonk-Intent: cap the cart total\n\
             Bead: yonk-42\n"
        );
        assert_eq!(parse(&msg), full());
        assert_eq!(intent_of(&msg).as_deref(), Some("cap the cart total"));
    }

    #[test]
    fn empty_fields_are_left_out_and_parse_as_absent() {
        let t = Trailers {
            intent: Some("why".into()),
            ..Trailers::default()
        };
        let msg = append("subject", &t);
        assert_eq!(msg, "subject\n\nYonk-Intent: why\n");
        assert_eq!(parse(&msg), t);
        assert_eq!(append("subject  \n\n", &Trailers::default()), "subject\n");
        let blank = Trailers {
            entities: vec![" ".into()],
            intent: Some("  ".into()),
            bead: Some(String::new()),
        };
        assert_eq!(format(&blank), "");
    }

    #[test]
    fn multi_line_values_are_folded_to_one_line() {
        let t = Trailers {
            intent: Some("first\nsecond\n\n  third".into()),
            bead: Some("b-1\n".into()),
            entities: vec!["a.py::f\nx".into()],
        };
        let msg = append("s", &t);
        let back = parse(&msg);
        assert_eq!(back.intent.as_deref(), Some("first second third"));
        assert_eq!(back.bead.as_deref(), Some("b-1"));
        assert_eq!(back.entities, vec!["a.py::f x"]);
    }

    #[test]
    fn joins_an_existing_trailer_block() {
        let msg = append("feat: x\n\nbody text\n\nCo-Authored-By: A <a@x>\n", &full());
        assert!(
            msg.contains("Co-Authored-By: A <a@x>\nYonk-Entities: "),
            "{msg}"
        );
        assert_eq!(parse(&msg), full());
        // A body paragraph that is not trailers gets a new block after it.
        let msg = append(
            "feat: x\n\nWhy: because. More prose here\nand more",
            &full(),
        );
        assert!(msg.contains("and more\n\nYonk-Entities: "), "{msg}");
        assert_eq!(parse(&msg), full());
        // The subject alone never counts as a trailer block.
        let msg = append("fix: y", &full());
        assert!(msg.starts_with("fix: y\n\nYonk-"), "{msg}");
    }

    #[test]
    fn parse_reads_only_a_trailing_trailer_block() {
        let cases: &[(&str, Option<&str>)] = &[
            ("", None),
            ("Yonk-Intent: subject only", None),
            ("s\n\nYonk-Intent: a\nnot a trailer line", None),
            ("s\n\nYonk-Intent: a\n\nlater prose", None),
            (
                "s\n\nYonk-Intent: early\n\nBead: b\nYonk-Intent: late\n",
                Some("late"),
            ),
            ("s\n\nyonk-intent:   spaced  \n", Some("spaced")),
            (
                "s\n\n\n\nYonk-Intent: after blanks\n\n",
                Some("after blanks"),
            ),
            ("s\r\n\r\nYonk-Intent: crlf\r\n", Some("crlf")),
        ];
        for (msg, want) in cases {
            assert_eq!(parse(msg).intent.as_deref(), *want, "{msg:?}");
        }
    }

    #[test]
    fn entities_accumulate_without_duplicates() {
        let msg = "s\n\nYonk-Entities: a.py::f, b.py::g\nYonk-Entities: a.py::f, c.go::H\n";
        assert_eq!(parse(msg).entities, vec!["a.py::f", "b.py::g", "c.go::H"]);
    }

    #[test]
    fn intent_falls_back_to_the_subject() {
        assert_eq!(
            intent_of("fix: thing\n\nbody").as_deref(),
            Some("fix: thing")
        );
        assert_eq!(
            intent_of("\n\n  lead blank\n").as_deref(),
            Some("lead blank")
        );
        assert_eq!(intent_of("fix\n\nBead: b-1").as_deref(), Some("fix"));
        assert_eq!(intent_of(""), None);
    }

    #[test]
    fn an_indented_last_paragraph_is_not_a_trailer_block() {
        for msg in [
            "s\n\n  Yonk-Intent: x\n",
            "s\r\n\r\n  Yonk-Intent: x\r\n",
            "s\n\n\tYonk-Intent: x\n",
            "s\n\n\n    Yonk-Intent: x\nBead: b\n",
        ] {
            assert_eq!(parse(msg), Trailers::default(), "{msg:?}");
            let out = append(msg, &full());
            let want = format!("{}\n\n{}", msg.trim_end(), format(&full()));
            assert_eq!(out, want);
            assert_eq!(parse(&out), full(), "{out:?}");
        }
    }

    #[test]
    fn intent_of_folds_a_bare_carriage_return() {
        for msg in ["a\rb", "s\n\nYonk-Intent: a\rb"] {
            assert_eq!(intent_of(msg).as_deref(), Some("a b"), "{msg:?}");
        }
    }

    #[test]
    fn folded_trailers_are_unfolded() {
        let cases: &[(&str, Option<&str>, &[&str])] = &[
            // A folded intent: continuation lines join with one space.
            (
                "s\n\nYonk-Intent: cap the total\n  at the credit\n\tlimit\nBead: b-1\n",
                Some("cap the total at the credit limit"),
                &[],
            ),
            // A folded entity list, split after the comma.
            (
                "s\n\nYonk-Entities: a.py::f,\n b.py::g, c.go::H\n",
                None,
                &["a.py::f", "b.py::g", "c.go::H"],
            ),
            // An empty value continued on the next line.
            (
                "s\n\nYonk-Intent:\n  on the next line\n",
                Some("on the next line"),
                &[],
            ),
            // CRLF folding.
            (
                "s\r\n\r\nYonk-Intent: one\r\n two\r\n",
                Some("one two"),
                &[],
            ),
            // A folded foreign trailer still lets the block parse.
            (
                "s\n\nCo-Authored-By: A\n  <a@x>\nYonk-Intent: why\n",
                Some("why"),
                &[],
            ),
            // A continuation before any trailer: not a trailer block.
            ("s\n\n  indented prose\nYonk-Intent: no\n", None, &[]),
            // Prose after a trailer, unindented: still not a block.
            ("s\n\nYonk-Intent: a\n  b\nprose\n", None, &[]),
        ];
        for (msg, intent, entities) in cases {
            let t = parse(msg);
            assert_eq!(t.intent.as_deref(), *intent, "{msg:?}");
            assert_eq!(t.entities, *entities, "{msg:?}");
        }
        let msg = "s\n\nYonk-Intent: a\n  b\nBead: x\n";
        assert_eq!(parse(msg).bead.as_deref(), Some("x"));
        assert_eq!(intent_of(msg).as_deref(), Some("a b"));
    }

    #[test]
    fn append_joins_a_folded_trailer_block() {
        let msg = append("feat: x\n\nCo-Authored-By: A\n  <a@x>\n", &full());
        assert!(msg.contains("  <a@x>\nYonk-Entities: "), "{msg}");
        assert_eq!(parse(&msg), full());
    }

    /// Folded trailers read the same as `git interpret-trailers --parse`.
    #[test]
    fn unfolding_matches_git() {
        let msgs = [
            "s\n\nYonk-Intent: cap the total\n  at the credit\n\tlimit\nBead: b-1\n",
            "s\n\nYonk-Entities: a.py::f,\n b.py::g\nYonk-Intent:\n  next line\n",
        ];
        for msg in msgs {
            let out = std::process::Command::new("git")
                .args(["interpret-trailers", "--parse"])
                .stdin(std::process::Stdio::piped())
                .stdout(std::process::Stdio::piped())
                .spawn()
                .and_then(|mut c| {
                    use std::io::Write;
                    c.stdin.take().expect("stdin").write_all(msg.as_bytes())?;
                    c.wait_with_output()
                })
                .expect("git interpret-trailers");
            let git = String::from_utf8_lossy(&out.stdout).into_owned();
            let want: Vec<(String, String)> = git
                .lines()
                .filter_map(|l| l.split_once(':'))
                .map(|(k, v)| (k.to_owned(), v.trim().to_owned()))
                .collect();
            let (para, _) = last_paragraph(msg).expect("paragraph");
            let ours: Vec<(String, String)> = trailer_block(para)
                .expect("block")
                .into_iter()
                .map(|(k, v)| (k.to_owned(), v))
                .collect();
            assert_eq!(ours, want, "{msg:?}");
        }
    }
}
