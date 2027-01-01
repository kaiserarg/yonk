//! Two different insertions at one place that the line diff read as two
//! places (bead yonk-hcqwp).
//!
//! An inserted block that shares its first line with the statement after it
//! (or its last with the one before) has more than one reading: adding
//! `if (x) {` / `a();` / `}` above another `if (x) {` is also adding
//! `a();` / `}` / `if (x) {` one line further down. When the diff picks that
//! reading, an insertion the other side made at the same place looks apart,
//! and the line merge takes both in an order nobody chose. [`clashes`] slides
//! both sides' insertions back before comparing where they are.
//!
//! A paragraph that slides only over the blank line beside it stays where it
//! is: the other side's line at the end of the paragraph above is as far from
//! it as from code inserted without a blank line of its own, which no reading
//! moves. That holds only for statements whose order can't matter as far as
//! the text shows ([`independent`]).

use super::code_line;
use crate::line;
use crate::parse::parse_entities;
use crate::{EntityKind, Language};
use std::borrow::Cow;

/// Whether both sides inserted different whole statements at one place of
/// `texts` (`[base, ours, theirs]`, one definition), in any reading of the
/// two insertions. Only for code bodies in TypeScript, JavaScript, Python
/// and Go.
pub(super) fn clashes(
    lang: Language,
    kind: EntityKind,
    texts: [&str; 3],
    opts: &line::MergeOptions,
) -> bool {
    if !matches!(
        lang,
        Language::TypeScript
            | Language::Tsx
            | Language::JavaScript
            | Language::Python
            | Language::Go
    ) || !matches!(
        kind,
        EntityKind::Function | EntityKind::Method | EntityKind::Statement
    ) {
        return false;
    }
    let [b, o, t] = texts.map(closed);
    let ours = Insertions::new(&b, &o, opts);
    if ours.found.is_empty() {
        return false;
    }
    let theirs = Insertions::new(&b, &t, opts);
    ours.found.iter().any(|x| {
        theirs.found.iter().any(|y| {
            x.readings.iter().any(|&(at, i, slid)| {
                y.readings
                    .iter()
                    .filter(|&&(there, ..)| there == at)
                    .any(|&(_, j, other)| {
                        let new = ours.lines.get(i..i + x.len).unwrap_or_default();
                        let rival = theirs.lines.get(j..j + y.len).unwrap_or_default();
                        // `whole` parses, so it comes last.
                        new != rival
                            && !(slid != other
                                && ![slid, other].contains(&Slid::OverCode)
                                && independent(lang, new, rival))
                            && whole(lang, new)
                            && whole(lang, rival)
                    })
            })
        })
    })
}

/// `text` with a final newline, so its last line compares like the others.
fn closed(text: &str) -> Cow<'_, str> {
    if text.is_empty() || text.ends_with('\n') {
        Cow::Borrowed(text)
    } else {
        Cow::Owned(format!("{text}\n"))
    }
}

/// How a reading of an insertion differs from the diff's.
#[derive(Clone, Copy, PartialEq)]
enum Slid {
    No,
    OverBlank,
    OverCode,
}

/// One pure insertion of `len` lines.
struct Insertion {
    len: usize,
    /// Every way to read it: the base line it goes before, its first line in
    /// the side, and how it got there from where the diff has it.
    readings: Vec<(usize, usize, Slid)>,
}

/// A side's lines and its pure insertions.
struct Insertions<'a> {
    lines: Vec<&'a str>,
    found: Vec<Insertion>,
}

impl<'a> Insertions<'a> {
    fn new(base: &str, side: &'a str, opts: &line::MergeOptions) -> Self {
        let lines: Vec<&str> = side.split_inclusive('\n').collect();
        let hunks = line::diff_ranges(base, side, opts.diff_algorithm);
        let same = |i: usize, j: usize| lines.get(i).is_some_and(|l| lines.get(j) == Some(l));
        let mut found = Vec::new();
        for (n, (at, new)) in hunks.iter().enumerate() {
            if !at.is_empty() || new.is_empty() {
                continue;
            }
            // Slide only over the unchanged lines up to the next hunks, and
            // by less than the insertion's length: one that slides further
            // repeats its neighbour, and its place makes no difference.
            let floor = n
                .checked_sub(1)
                .and_then(|p| hunks.get(p))
                .map_or(0, |(_, prev)| prev.end);
            let ceiling = hunks.get(n + 1).map_or(lines.len(), |(_, next)| next.start);
            let len = new.len();
            let over = |passed: std::ops::Range<usize>| {
                let passed = lines.get(passed).unwrap_or_default();
                match passed.iter().all(|l| l.trim().is_empty()) {
                    true => Slid::OverBlank,
                    false => Slid::OverCode,
                }
            };
            let mut readings = vec![(at.start, new.start, Slid::No)];
            readings.extend(
                (1..len)
                    .map_while(|k| {
                        let start = new.start.checked_sub(k).filter(|s| *s >= floor)?;
                        Some((at.start.checked_sub(k)?, start, over(start..new.start)))
                    })
                    .take_while(|&(_, start, _)| same(start, start + len)),
            );
            readings.extend(
                (1..len)
                    .take_while(|k| {
                        new.end + k <= ceiling && same(new.start + k - 1, new.end + k - 1)
                    })
                    .map(|k| (at.start + k, new.start + k, over(new.end..new.end + k))),
            );
            found.push(Insertion { len, readings });
        }
        Insertions { lines, found }
    }
}

/// The lines that hold code: not blank, a comment or only brackets.
fn code_lines<'a>(lang: Language, lines: &[&'a str]) -> Vec<&'a str> {
    let mut in_comment = false;
    lines
        .iter()
        .copied()
        .filter(|line| {
            let mut rest = line.trim();
            if lang == Language::Python {
                return !rest.starts_with('#') && code_line(rest).is_some();
            }
            loop {
                if in_comment {
                    let Some((_, after)) = rest.split_once("*/") else {
                        return false;
                    };
                    in_comment = false;
                    rest = after.trim_start();
                }
                let Some(comment) = rest.strip_prefix("/*") else {
                    break;
                };
                in_comment = true;
                rest = comment;
            }
            !rest.starts_with("//") && code_line(rest).is_some()
        })
        .collect()
}

/// Whether the statements `a` and `b` mean the same in either order, as far as
/// their words tell: neither may leave the function or delete something, and
/// neither sets a name that the other one mentions. A name counts as set when
/// it stands before the last `=` of its statements, beside a `++` or behind a
/// Go `&`, and every name does in statements that may set one without a `=`.
fn independent(lang: Language, a: &[&str], b: &[&str]) -> bool {
    const LEAVES: [&str; 15] = [
        "return",
        "break",
        "continue",
        "goto",
        "fallthrough",
        "throw",
        "raise",
        "yield",
        "panic",
        "exit",
        "Exit",
        "Fatal",
        "Fatalf",
        "del",
        "delete",
    ];
    const BINDS: [&str; 10] = [
        "for", "as", "import", "def", "class", "function", "match", "global", "nonlocal", "except",
    ];
    fn words(text: &str) -> impl Iterator<Item = &str> {
        text.split(|c: char| !(c.is_alphanumeric() || c == '_' || c == '$'))
            .filter(|w| !w.is_empty())
    }
    // Everything up to the last assignment: `=`, `:=`, `+=`, `++` or `--`, but
    // no comparison or arrow.
    fn set(text: &str) -> &str {
        if words(text).any(|w| BINDS.contains(&w)) {
            return text;
        }
        let bytes = text.as_bytes();
        let near = |i: usize| bytes.get(i).copied().unwrap_or(b' ');
        let last = (0..bytes.len()).rev().find(|&i| match bytes[i] {
            b'=' => {
                let before = near(i.wrapping_sub(1));
                let shift = matches!(before, b'<' | b'>') && near(i.wrapping_sub(2)) == before;
                (shift || !b"=!<>".contains(&before)) && !b"=>".contains(&near(i + 1))
            }
            c @ (b'+' | b'-') => near(i + 1) == c,
            _ => false,
        });
        // `++` may stand before its name: take the whole line.
        let end = last.map_or(0, |i| {
            text[i..].find('\n').map_or(text.len(), |n| match bytes[i] {
                b'=' => i,
                _ => i + n,
            })
        });
        &text[..end]
    }
    let [a, b] = [a, b].map(|lines| code_lines(lang, lines).concat());
    let leaves = |text: &str| words(text).any(|w| LEAVES.contains(&w));
    let sets_for = |x: &str, y: &str| {
        let seen: std::collections::HashSet<&str> = words(y).collect();
        let held = x.split('&').skip(1).flat_map(|rest| {
            let end = rest.find(|c: char| !(c.is_alphanumeric() || c == '_' || c == '.'));
            words(&rest[..end.unwrap_or(rest.len())])
        });
        words(set(x)).chain(held).any(|w| seen.contains(w))
    };
    !leaves(&a) && !leaves(&b) && !sets_for(&a, &b) && !sets_for(&b, &a)
}

/// Whether `lines` are one or more complete statements: they hold code, and
/// make up the whole body of a function on their own.
fn whole(lang: Language, lines: &[&str]) -> bool {
    const NAME: &str = "yonk_w";
    let code = code_lines(lang, lines);
    let (Some(first), Some(last)) = (code.first(), code.last()) else {
        return false;
    };
    let body = lines.concat();
    let src = match lang {
        Language::Python => {
            // The parser takes a header without its body, and a dedent.
            let indent = |l: &str| l.len() - l.trim_start().len();
            if code.iter().any(|l| indent(l) < indent(first))
                || last.trim_end().ends_with([':', '\\'])
            {
                return false;
            }
            format!("def {NAME}():\n{body}")
        }
        Language::Go => format!("package p\n\nfunc {NAME}() {{\n{body}}}\n"),
        _ => format!("async function* {NAME}() {{\n{body}}}\n"),
    };
    // `} if (x) {` parses too, but closes the function early.
    parse_entities(lang, &src).is_ok_and(|found| {
        found.iter().any(|e| {
            e.kind == EntityKind::Function && e.name == NAME && e.span.end >= src.trim_end().len()
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{merge_files, MergeOptions, MergeOutcome};
    use std::path::Path;

    /// One function around `body`, whose lines are indented to fit.
    fn func(ext: &str, body: &str) -> String {
        let (head, pad, tail) = match ext {
            "py" => ("def f(x0, x2):\n", "    ", ""),
            "go" => ("package p\n\nfunc f(x0, x2 int) {\n", "\t", "}\n"),
            "rs" => ("fn f(x0: i32, x2: bool) {\n", "    ", "}\n"),
            _ => ("function f(x0, x2) {\n", "  ", "}\n"),
        };
        let body: String = body.lines().map(|l| format!("{pad}{l}\n")).collect();
        format!("{head}{body}{tail}")
    }

    /// `if (x2) { call }` in the language.
    fn block(ext: &str, call: &str) -> String {
        match ext {
            "py" => format!("if x2:\n    {call}(x2)\n"),
            "go" => format!("if x2 > 0 {{\n\t{call}(x2)\n}}\n"),
            "rs" => format!("if x2 {{\n    {call}(x2);\n}}\n"),
            _ => format!("if (x2) {{\n  {call}(x2);\n}}\n"),
        }
    }

    fn assign(ext: &str) -> &'static str {
        match ext {
            "py" | "go" => "x0 = do_t1(x0)\n",
            _ => "x0 = do_t1(x0);\n",
        }
    }

    /// The bead's case: `[base, ours, theirs]`.
    fn bead_case(ext: &str) -> [String; 3] {
        let base = block(ext, "do_b3");
        [
            func(ext, &base),
            func(ext, &(block(ext, "do_o1") + &base)),
            func(ext, &(assign(ext).to_owned() + &base)),
        ]
    }

    /// `merged` with ours (or theirs) taken in every conflict block.
    fn take(merged: &str, ours: bool) -> String {
        let mut keep = [true; 2];
        let mut out = String::new();
        for line in merged.split_inclusive('\n') {
            if line.starts_with("<<<<<<<") {
                keep = [true, false];
            } else if line.starts_with("=======") {
                keep = [false, true];
            } else if line.starts_with(">>>>>>>") {
                keep = [true; 2];
            } else if keep[usize::from(!ours)] {
                out.push_str(line);
            }
        }
        out
    }

    fn merge(ext: &str, [b, o, t]: [&str; 3]) -> MergeOutcome {
        let path = format!("x.{ext}");
        merge_files(Path::new(&path), b, o, t, &MergeOptions::default()).unwrap()
    }

    /// The line merge takes both sides, and Yonk conflicts losslessly.
    fn assert_conflicts(ext: &str, [b, o, t]: &[String; 3]) {
        for (o, t) in [(o, t), (t, o)] {
            let lines = line::merge_lines(b, o, t, &line::Labels::default());
            assert!(lines.is_clean(), "{ext}: the diff shows it already\n{b}");
            let MergeOutcome::Conflict { merged, .. } = merge(ext, [b, o, t]) else {
                panic!("{ext} merged clean:\n{b}\n{o}\n{t}");
            };
            assert_eq!(&take(&merged, true), o, "{ext}\n{merged}");
            assert_eq!(&take(&merged, false), t, "{ext}\n{merged}");
        }
    }

    #[test]
    fn a_slid_block_at_the_place_of_another_insertion_conflicts() {
        for ext in ["ts", "tsx", "js", "py", "go"] {
            assert_conflicts(ext, &bead_case(ext));
        }
    }

    #[test]
    fn other_slid_statements_conflict() {
        // A split assignment shares its first line only.
        let base = "x0 =\n  do_b(x1);\n";
        let split = [
            func("ts", base),
            func("ts", &format!("x0 =\n  do_o(x1);\n{base}")),
            func("ts", &format!("log(x2);\n{base}")),
        ];
        assert_conflicts("ts", &split);
        // The bead's case in a method.
        let method = bead_case("ts").map(|f| {
            let body = f.replace("function f", "f").replace('\n', "\n  ");
            format!("class C {{\n  {}}}\n", body.trim_end_matches(' '))
        });
        assert_conflicts("ts", &method);
    }

    #[test]
    fn repeated_lines_and_different_places_still_merge_clean() {
        for (ext, end) in [("ts", ";"), ("js", ";"), ("py", ""), ("go", "")] {
            let (tick, a, z) = (
                format!("tick(){end}\n"),
                format!("a(){end}\n"),
                format!("z(){end}\n"),
            );
            let base = block(ext, "do_b3");
            let own = block(ext, "do_o1");
            let new = assign(ext);
            let cases = [
                // Ours repeats a line, theirs inserts above it.
                (
                    format!("{a}{tick}{z}"),
                    format!("{a}{tick}{tick}{z}"),
                    format!("{a}{new}{tick}{z}"),
                    format!("{a}{new}{tick}{tick}{z}"),
                ),
                // Ours inserts above base's block, theirs below it.
                (
                    format!("{a}{base}{z}"),
                    format!("{a}{own}{base}{z}"),
                    format!("{a}{base}{new}{z}"),
                    format!("{a}{own}{base}{new}{z}"),
                ),
            ];
            for (b, o, t, want) in cases {
                let [b, o, t, want] = [b, o, t, want].map(|s| func(ext, &s));
                for (o, t) in [(&o, &t), (&t, &o)] {
                    let got = merge(ext, [&b, o, t]);
                    assert_eq!(got, MergeOutcome::Clean(want.clone()), "{ext}");
                }
            }
        }
    }

    #[test]
    fn a_paragraph_under_the_other_sides_new_line_merges_clean() {
        for (ext, end) in [("ts", ";"), ("js", ";"), ("py", ""), ("go", "")] {
            let [first, last] = ["a", "z"].map(|n| format!("reg(\"{n}\"){end}\n"));
            let line = format!("reg(\"b\", x0){end}\n");
            let note = if ext == "py" { "#" } else { "//" };
            let more = format!("{note} more\nreg(\"c\", x2){end}\n");
            let texts = |line: &str, more: &str| {
                [
                    format!("{first}\n{last}"),
                    format!("{first}\n{more}\n{last}"),
                    format!("{first}{line}\n{last}"),
                ]
                .map(|b| func(ext, &b))
            };
            let [b, o, t] = texts(&line, &more);
            let want = func(ext, &format!("{first}{line}\n{more}\n{last}"));
            for (o, t) in [(&o, &t), (&t, &o)] {
                let got = merge(ext, [&b, o, t]);
                assert_eq!(got, MergeOutcome::Clean(want.clone()), "{ext}");
            }
            // One side sets what the other reads, or leaves the function.
            assert_conflicts(ext, &texts(assign(ext), &more.replace("x2", "x0")));
            assert_conflicts(ext, &texts(&line, &format!("x0 = reg(x2){end}\n")));
            assert_conflicts(ext, &texts(&format!("return{end}\n"), &more));
        }
    }

    #[test]
    fn independent_statements_share_no_name_that_one_sets() {
        let go = Language::Go;
        let (js, py) = (Language::JavaScript, Language::Python);
        for (lang, a, b, want) in [
            (go, "f(a, x)\n", "f(b, x)\n", true),
            (go, "x := 1\n", "f(y)\n", true),
            (go, "x := 1\n", "f(x)\n", false),
            (go, "x += 1\n", "f(x)\n", false),
            (go, "x <<= 1\n", "f(x)\n", false),
            (go, "x++\n", "f(x)\n", false),
            (js, "++x;\n", "f(x);\n", false),
            (go, "if x == 1 {\n\tf()\n}\n", "g(x)\n", true),
            (go, "if x <= 1 {\n\tf()\n}\n", "g(x)\n", true),
            (js, "g(() => x);\n", "f(x);\n", true),
            (go, "read(&c.x)\n", "f(c)\n", false),
            (go, "if p && x {\n\tf()\n}\n", "g(x)\n", true),
            (js, "const {\n  x,\n  y,\n} = g();\n", "f(x);\n", false),
            (py, "for x in y:\n    f()\n", "g(x)\n", false),
            (py, "import x\n", "x.g()\n", false),
            (js, "function x() {}\n", "x();\n", false),
            (go, "panic(1)\n", "f()\n", false),
            (js, "delete a.b;\n", "f(c);\n", false),
        ] {
            let [a, b] = [a, b].map(|t| t.split_inclusive('\n').collect::<Vec<_>>());
            assert_eq!(independent(lang, &a, &b), want, "{a:?} {b:?}");
            assert_eq!(independent(lang, &b, &a), want, "{b:?} {a:?}");
        }
    }

    fn clash(lang: Language, kind: EntityKind, [b, o, t]: [&str; 3]) -> bool {
        let opts = line::MergeOptions::default();
        let got = clashes(lang, kind, [b, o, t], &opts);
        assert_eq!(got, clashes(lang, kind, [b, t, o], &opts), "side order");
        got
    }

    #[test]
    fn only_whole_statements_in_supported_code_clash() {
        let ts = bead_case("ts");
        let ts = [&*ts[0], &*ts[1], &*ts[2]];
        assert!(clash(Language::TypeScript, EntityKind::Function, ts));
        // No final newline.
        assert!(clash(
            Language::TypeScript,
            EntityKind::Function,
            ts.map(str::trim_end)
        ));
        assert!(!clash(Language::TypeScript, EntityKind::Constant, ts));
        assert!(!clash(
            Language::from_name("java").unwrap(),
            EntityKind::Method,
            ts
        ));
        let rs = bead_case("rs");
        assert!(!clash(
            Language::from_name("rust").unwrap(),
            EntityKind::Function,
            [&rs[0], &rs[1], &rs[2]]
        ));
        // Both sides insert the same block.
        assert!(!clash(
            Language::TypeScript,
            EntityKind::Function,
            [ts[0], ts[1], ts[1]]
        ));
        for filler in ["\n", "// note\n", "/* a\n   b(); */\n", "}\n"] {
            let theirs = func("ts", &format!("{filler}{}", block("ts", "do_b3")));
            assert!(
                !clash(
                    Language::JavaScript,
                    EntityKind::Function,
                    [ts[0], ts[1], &theirs]
                ),
                "{filler:?}"
            );
        }
    }

    #[test]
    fn whole_takes_complete_statements_only() {
        let cases: [(Language, &str, bool); 22] = [
            (Language::TypeScript, "if (x2) {\n  do_o1(x2);\n}\n", true),
            (Language::TypeScript, "do_o1(x2);\n}\nif (x2) {\n", false),
            (Language::TypeScript, "}\nif (x2) {\ndo_o1(x2);\n", false),
            (
                Language::TypeScript,
                "// note\nawait a();\n\nreturn 1;\n",
                true,
            ),
            (Language::TypeScript, "/* a */ b();\n", true),
            (Language::TypeScript, "/* a\n b();\n*/\n", false),
            (Language::TypeScript, "\n", false),
            (Language::TypeScript, "}\n", false),
            (Language::TypeScript, "", false),
            (Language::Tsx, "const a = <b>x</b>;\n", true),
            (Language::JavaScript, "yield a;\n", true),
            (Language::JavaScript, "a(\n", false),
            (Language::Python, "    if x2:\n        do_o1(x2)\n", true),
            (Language::Python, "        do_o1(x2)\n    if x2:\n", false),
            (Language::Python, "        a()\n    b()\n", false),
            (Language::Python, "    a()\n    if x2:\n", false),
            (Language::Python, "    # note\n", false),
            (Language::Python, "    x0 = \\\n", false),
            (Language::Go, "\tif x2 > 0 {\n\t\tdo_o1(x2)\n\t}\n", true),
            (Language::Go, "\t\tdo_o1(x2)\n\t}\n\tif x2 > 0 {\n", false),
            (Language::Go, "\tx := 1\n", true),
            (Language::Go, "\t// note\n", false),
        ];
        for (lang, text, want) in cases {
            let lines: Vec<&str> = text.split_inclusive('\n').collect();
            assert_eq!(whole(lang, &lines), want, "{lang:?} {text:?}");
        }
    }
}
