//! Indentation-aware merge of one unit that both sides changed, where one
//! side re-indented it: wrapped a function in a block (`if not
//! TYPE_CHECKING:`, `if (DEBUG) {`) or unwrapped it, and the other side
//! edited its body. A plain line merge sees every line of the re-indented
//! side changed and conflicts on the whole function.
//!
//! Here each version is taken apart into its *wrapper* (the block opener
//! folded in front of the definition), its *pad* (the extra indentation) and
//! its *core* (the definition at the shallowest indentation of the three).
//! The cores are line-merged; the wrapper and pad are merged as one value
//! (one side changed them, or both the same way). The result is the wrapper
//! plus the merged core re-indented by the pad.
//!
//! Re-indenting moves code into or out of a block, so it is only done when
//! the merged core is one self-contained definition: nothing before its
//! header but comments and decorators, and nothing after it at the header's
//! indentation (or, for brace languages, after its closing brace) but a
//! final closer. A statement the other side added next to the definition
//! would otherwise silently change scope (run only under the `if`, or no
//! longer under it). Anything else returns `None`, and the caller keeps the
//! plain line merge's conflict.

use super::{defines, line, line_merge, mentions, split_blank_prefix};

/// A version of the unit taken apart: `wrapper` + `core` indented by `pad`,
/// with `export` in front of the core's header line.
struct Shape<'a> {
    wrapper: &'a str,
    pad: &'a str,
    /// The header's `export ` or `export default ` (TS/JS), or "": a
    /// function moved into a block must lose it, so it is merged with the
    /// wrapper, not as part of the core.
    export: &'a str,
    core: String,
}

/// Merge `texts` (base, ours, theirs) of one unit whose definition is named
/// `names` (each side's short name) when one side re-indented it. `Some`
/// only for a clean, self-contained result, with the side (1 ours, 2
/// theirs) whose wrapper and indentation it took, so the caller knows which
/// block it is in; `None` when no side re-indented, the cores conflict, or
/// the result is not safe to re-indent.
pub(super) fn merge(
    texts: [&str; 3],
    names: [&str; 3],
    opts: &line::MergeOptions,
) -> Option<(String, usize)> {
    let split = texts.map(split_blank_prefix);
    let prefix = split[pick(split.map(|s| s.0))?].0;
    let bodies = split.map(|s| s.1);
    let mut lines: [Vec<&str>; 3] = Default::default();
    let mut indents = [""; 3];
    let mut headers = [0usize; 3];
    for i in 0..3 {
        lines[i] = bodies[i].split_inclusive('\n').collect();
        headers[i] = header(&lines[i], names[i])?;
        indents[i] = indent_of(lines[i][headers[i]]);
    }
    if indents[0] == indents[1] && indents[1] == indents[2] {
        return None;
    }
    let shallow = *indents.iter().min_by_key(|s| s.len())?;
    let mut shapes: Vec<Shape> = Vec::with_capacity(3);
    for i in 0..3 {
        let pad = indents[i].strip_prefix(shallow)?;
        shapes.push(shape(bodies[i], &lines[i], headers[i], pad)?);
    }
    let side = pick([0, 1, 2].map(|i| (shapes[i].wrapper, shapes[i].pad, shapes[i].export)))?;
    let (wrapper, pad, export) = (shapes[side].wrapper, shapes[side].pad, shapes[side].export);
    let m = line_merge(&shapes[0].core, &shapes[1].core, &shapes[2].core, opts);
    if !m.is_clean() || !self_contained(&m.text, shallow, &names) {
        return None;
    }
    let core = exported(&m.text, export)?;
    let mut out = String::with_capacity(prefix.len() + wrapper.len() + core.len() * 5 / 4);
    out.push_str(prefix);
    out.push_str(wrapper);
    indent(&mut out, &core, pad);
    Some((out, side))
}

/// The 3-way merge of a value: the side (1 ours, 2 theirs) whose value wins
/// because only it changed the value or both changed it the same way.
fn pick<T: PartialEq>([b, o, t]: [T; 3]) -> Option<usize> {
    if o == t || t == b {
        Some(1)
    } else if o == b {
        Some(2)
    } else {
        None
    }
}

/// A line's leading whitespace.
fn indent_of(line: &str) -> &str {
    &line[..line.len() - line.trim_start().len()]
}

fn blank(line: &str) -> bool {
    line.trim().is_empty()
}

/// A comment or decorator line: may sit in front of a definition's header.
fn annotation(line: &str) -> bool {
    let l = line.trim_start();
    ["#", "//", "/*", "*", "@"].iter().any(|p| l.starts_with(p))
}

/// The line holding the definition's header: the first defining `name`,
/// else the first code line mentioning it (`class C:`).
fn header(lines: &[&str], name: &str) -> Option<usize> {
    if name.is_empty() {
        return None;
    }
    lines.iter().position(|l| defines(l, name)).or_else(|| {
        lines
            .iter()
            .position(|l| !annotation(l) && mentions(l, name))
    })
}

/// Take `body` apart: the lines before the run of `pad`-indented (or blank)
/// lines that holds the header are the wrapper; the rest, every line of it
/// `pad`-indented or blank, loses `pad` and is the core. `None` if a line
/// after the header is not indented by `pad` (the side put code outside the
/// block in this unit).
fn shape<'a>(body: &'a str, lines: &[&'a str], header: usize, pad: &'a str) -> Option<Shape<'a>> {
    let mut start = header;
    while start > 0 && (blank(lines[start - 1]) || lines[start - 1].starts_with(pad)) {
        start -= 1;
    }
    while start < header && blank(lines[start]) {
        start += 1;
    }
    if pad.is_empty() {
        start = 0;
    }
    let wrapper_len: usize = lines[..start].iter().map(|l| l.len()).sum();
    let mut core = String::with_capacity(body.len());
    let mut export = "";
    for (i, l) in lines.iter().enumerate().skip(start) {
        if blank(l) {
            core.push_str(l);
            continue;
        }
        let mut l = l.strip_prefix(pad)?;
        if i == header {
            export = EXPORTS
                .iter()
                .find(|e| l.starts_with(*e))
                .map_or("", |e| &l[..e.len()]);
            l = &l[export.len()..];
        }
        core.push_str(l);
    }
    Some(Shape {
        wrapper: &body[..wrapper_len],
        pad,
        export,
        core,
    })
}

/// The `export` prefixes a TS/JS definition's header may have, longest
/// first.
const EXPORTS: [&str; 2] = ["export default ", "export "];

/// `core` (one self-contained definition) with `export` put back in front
/// of its header line, the first line that is not blank or a comment or
/// decorator.
fn exported(core: &str, export: &str) -> Option<String> {
    if export.is_empty() {
        return Some(core.to_owned());
    }
    let mut out = String::with_capacity(core.len() + export.len());
    let mut done = false;
    for l in core.split_inclusive('\n') {
        if !done && !blank(l) && !annotation(l) {
            out.push_str(export);
            done = true;
        }
        out.push_str(l);
    }
    done.then_some(out)
}

/// Append `text` with `pad` in front of every non-blank line.
fn indent(out: &mut String, text: &str, pad: &str) {
    for l in text.split_inclusive('\n') {
        if !blank(l) {
            out.push_str(pad);
        }
        out.push_str(l);
    }
}

/// A line of only closing brackets and punctuation (`}`, `});`).
fn closer(line: &str) -> bool {
    let l = line.trim();
    !l.is_empty() && l.bytes().all(|b| b"})];,".contains(&b))
}

/// Whether `text` is one definition at indentation `at`, safe to move into
/// or out of a block as a whole: comments and decorators, then the header
/// (defining one of `names`) at `at`, then only lines indented deeper than
/// `at`, except a last line of closers at `at`. A header not ending in `:`
/// (a brace language) must also stay open, by bracket count, until that last
/// line, so a one-line `function f() {}` followed by indented code is not
/// taken for one definition.
fn self_contained(text: &str, at: &str, names: &[&str; 3]) -> bool {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let Some(h) = lines.iter().position(|l| !blank(l) && !annotation(l)) else {
        return false;
    };
    let head = lines[h];
    if indent_of(head) != at || !names.iter().any(|n| header(&[head], n).is_some()) {
        return false;
    }
    if lines[..h].iter().any(|l| !blank(l) && !l.starts_with(at)) {
        return false;
    }
    let Some(last) = lines.iter().rposition(|l| !blank(l)) else {
        return false;
    };
    let deeper = |l: &str| {
        l.strip_prefix(at)
            .is_some_and(|r| r.starts_with([' ', '\t']))
    };
    for (i, l) in lines.iter().enumerate().take(last + 1).skip(h + 1) {
        if blank(l) || deeper(l) || (i == last && indent_of(l) == at && closer(l)) {
            continue;
        }
        return false;
    }
    if head.trim_end().ends_with(':') {
        return true;
    }
    // Brace language: the definition closes on its last line, not before.
    let mut scan = Brackets::default();
    for (i, l) in lines.iter().enumerate().take(last + 1).skip(h) {
        let Some(depth) = scan.line(l) else {
            return false;
        };
        if (depth == 0) != (i == last) {
            return false;
        }
    }
    true
}

/// A rough bracket counter that skips string literals and `//` comments.
#[derive(Default)]
struct Brackets {
    depth: usize,
    quote: Option<u8>,
}

impl Brackets {
    /// The depth after `line`; `None` if it closes more than it opened.
    fn line(&mut self, line: &str) -> Option<usize> {
        let b = line.as_bytes();
        let mut i = 0;
        while i < b.len() {
            let c = b[i];
            match self.quote {
                Some(_) if c == b'\\' => i += 1,
                Some(q) if c == q => self.quote = None,
                Some(_) => {}
                None => match c {
                    b'"' | b'\'' | b'`' => self.quote = Some(c),
                    b'/' if b.get(i + 1) == Some(&b'/') => break,
                    b'{' | b'(' | b'[' => self.depth += 1,
                    b'}' | b')' | b']' => self.depth = self.depth.checked_sub(1)?,
                    _ => {}
                },
            }
            i += 1;
        }
        // Only template literals span lines.
        if self.quote != Some(b'`') {
            self.quote = None;
        }
        Some(self.depth)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(b: &str, o: &str, t: &str, name: &str) -> Option<String> {
        merge([b, o, t], [name; 3], &line::MergeOptions::default()).map(|r| r.0)
    }

    const PY_BASE: &str = "\n\ndef f(a):\n    x = a + 1\n    y = x * 2\n    return y\n";
    const PY_WRAPPED: &str =
        "\n\nif not TYPE_CHECKING:\n\n    def f(a):\n        x = a + 1\n        y = x * 2\n        return y\n";

    #[test]
    fn wrap_versus_body_edit() {
        let edited = PY_BASE.replace("return y", "return y + 1");
        let want = PY_WRAPPED.replace("return y", "return y + 1");
        assert_eq!(run(PY_BASE, PY_WRAPPED, &edited, "f"), Some(want.clone()));
        assert_eq!(run(PY_BASE, &edited, PY_WRAPPED, "f"), Some(want));
    }

    #[test]
    fn unwrap_versus_body_edit() {
        let edited = PY_WRAPPED.replace("x = a + 1", "x = a + 3");
        let want = PY_BASE.replace("x = a + 1", "x = a + 3");
        assert_eq!(run(PY_WRAPPED, PY_BASE, &edited, "f"), Some(want.clone()));
        assert_eq!(run(PY_WRAPPED, &edited, PY_BASE, "f"), Some(want));
    }

    #[test]
    fn no_reindent_or_a_conflict_is_none() {
        let a = PY_BASE.replace("x = a + 1", "x = a + 2");
        let b = PY_BASE.replace("x = a + 1", "x = a + 3");
        // Same indentation everywhere: not this merge's job.
        assert_eq!(run(PY_BASE, &a, &b, "f"), None);
        // The wrap also edits the line the other side edits.
        let wrapped = PY_WRAPPED.replace("x = a + 1", "x = a + 2");
        assert_eq!(run(PY_BASE, &wrapped, &b, "f"), None);
        // Two different wraps.
        let other = PY_WRAPPED.replace("if not TYPE_CHECKING:", "if DEBUG:");
        assert_eq!(run(PY_BASE, PY_WRAPPED, &other, "f"), None);
    }

    #[test]
    fn code_outside_the_block_is_none() {
        // The wrapping side left a top-level line in the unit.
        let wrapped = format!("{PY_WRAPPED}print(f(1))\n");
        let edited = PY_BASE.replace("return y", "return y + 1");
        assert_eq!(run(PY_BASE, &wrapped, &edited, "f"), None);
    }

    #[test]
    fn statement_added_next_to_the_definition_is_none() {
        // Re-indenting would move theirs' top-level statement into the block.
        let after = format!("{PY_BASE}print(f(1))\n");
        let before = PY_BASE.replace("def f", "setup()\ndef f");
        for t in [after, before] {
            assert_eq!(run(PY_BASE, PY_WRAPPED, &t, "f"), None, "{t}");
        }
    }

    #[test]
    fn brace_one_liner_followed_by_indented_code_is_none() {
        let base = "function f() { return 1; }\n";
        let wrapped = "if (X) {\n  function f() { return 1; }\n";
        let theirs = "function f() { return 1; }\n  foo();\n";
        assert_eq!(run(base, wrapped, theirs, "f"), None);
    }

    #[test]
    fn typescript_wrap_versus_body_edit() {
        let base = "export function f(a: number): number {\n  const b = a + 1;\n  const c = b * 2;\n  return c;\n}\n";
        let wrapped = "if (DEBUG) {\n  function f(a: number): number {\n    const b = a + 1;\n    const c = b * 2;\n    return c;\n  }\n";
        let edited = base.replace("return c;", "return c + 1;");
        let want = wrapped.replace("return c;", "return c + 1;");
        assert_eq!(run(base, wrapped, &edited, "f"), Some(want.clone()));
        assert_eq!(run(base, &edited, wrapped, "f"), Some(want));
    }

    #[test]
    fn self_contained_cases() {
        let names = ["f"; 3];
        let yes = [
            ("def f():\n    return 1\n", ""),
            ("# doc\n@dec\ndef f():\n\n    return 1\n", ""),
            ("    def f():\n        return 1\n", "    "),
            ("function f() {\n  return 1;\n}\n", ""),
            ("function f() {\n  const s = \"}\";\n}\n", ""),
            ("def f():\n    x = g(\n)\n", ""),
        ];
        for (text, at) in yes {
            assert!(self_contained(text, at, &names), "{text}");
        }
        let no = [
            ("x = 1\ndef f():\n    return 1\n", ""),
            ("def f():\n    return 1\nx = 1\n", ""),
            ("def f():\n    return 1\n)\nx = 1\n", ""),
            ("def g():\n    return 1\n", ""),
            ("    def f():\n        return 1\n", ""),
            ("function f() {}\n  foo();\n", ""),
            ("function f() {\n}\n  foo();\n}\n", ""),
            ("function f() {\n  return 1;\n", ""),
            ("", ""),
        ];
        for (text, at) in no {
            assert!(!self_contained(text, at, &names), "{text}");
        }
    }

    #[test]
    fn whitespace_only_lines_round_trip() {
        // The wrapping side's whitespace-only line is kept as it wrote it.
        let base = "def f():\n    a = 1\n\n    b = 2\n    return a + b\n";
        let wrapped =
            "if X:\n    def f():\n        a = 1\n    \n        b = 2\n        return a + b\n";
        let edited = base.replace("a + b", "a - b");
        assert_eq!(
            run(base, wrapped, &edited, "f"),
            Some(wrapped.replace("a + b", "a - b"))
        );
    }

    mod files {
        //! Property, through the whole merge: one side wraps `f` in an `if`
        //! block (Python); the other edits a line of `f` and may add a
        //! top-level statement or comment right before or after it. A clean
        //! merge keeps every edit, keeps `f` in the block, and never moves
        //! the top-level statement into it.
        use crate::merge::{merge_files_report, MergeOptions, MergeOutcome};
        use proptest::prelude::*;
        use std::path::Path;

        fn file(wrap: bool, edit: Option<usize>, before: &str, after: &str) -> String {
            let pad = if wrap { "    " } else { "" };
            let mut f = String::new();
            for i in 0..4 {
                let v = if edit == Some(i) { 90 + i } else { i };
                f.push_str(&format!("{pad}    v{i} = a + {v}\n"));
            }
            let head = if wrap {
                "if not TYPE_CHECKING:\n\n"
            } else {
                ""
            };
            format!(
                "import os\n\n\n{before}{head}{pad}def f(a):\n{f}{pad}    return v3\n{after}\n\ndef g():\n    return 2\n"
            )
        }

        proptest! {
            #![proptest_config(ProptestConfig::with_cases(256))]
            #[test]
            fn clean_only_when_right(
                edit in proptest::option::of(0usize..4),
                extra in 0usize..5,
                swap in any::<bool>(),
            ) {
                let (before, after) = match extra {
                    1 => ("setup()\n", ""),
                    2 => ("", "\n\nprint(f(1))\n"),
                    3 => ("# about f\n", ""),
                    4 => ("", "print(f(1))\n"),
                    _ => ("", ""),
                };
                let base = file(false, None, "", "");
                let wrapped = file(true, None, "", "");
                let edited = file(false, edit, before, after);
                let (o, t) = if swap { (&wrapped, &edited) } else { (&edited, &wrapped) };
                let r = merge_files_report(Path::new("m.py"), &base, o, t, &MergeOptions::default())
                    .expect("never errors");
                let ctx = format!("({:?})\n--- ours\n{o}--- theirs\n{t}--- merged\n{}", r.strategy, r.outcome.text());
                if let MergeOutcome::Clean(text) = &r.outcome {
                    prop_assert!(text.contains("\n    def f(a):\n"), "f left the block {}", ctx);
                    if let Some(i) = edit {
                        let line = format!("\n        v{i} = a + {}\n", 90 + i);
                        prop_assert!(text.contains(&line), "edit lost {}", ctx);
                    }
                    for stmt in ["setup()", "print(f(1))"] {
                        let nested = format!("    {stmt}");
                        prop_assert!(!text.contains(&nested), "statement nested {}", ctx);
                        if before.contains(stmt) || after.contains(stmt) {
                            prop_assert!(text.contains(&format!("\n{stmt}\n")), "statement lost {}", ctx);
                        }
                    }
                }
                if extra == 0 {
                    prop_assert!(r.outcome.conflicts() == 0, "false conflict {}", ctx);
                }
            }
        }

        mod short_ts {
            //! Property, through the whole merge (bead yonk-47h7): one side wraps
            //! a short exported TS function `f` in `if (DEBUG) {`, dropping
            //! `export`; the other edits a line of `f`, may add a top-level
            //! statement right before or after it, and may change its `export`.
            //! The wrap is matched as a rename however short `f` is. A clean
            //! merge keeps every edit, keeps `f` in the block and unexported,
            //! and never moves the statement into the block; a plain edit next
            //! to the wrap merges clean.
            use crate::merge::{merge_files_report, MergeOptions, MergeOutcome};
            use proptest::prelude::*;
            use proptest::test_runner::{Config, RngSeed, TestRunner};
            use std::path::Path;

            fn file(
                wrap: bool,
                lines: usize,
                edit: Option<usize>,
                export: &str,
                extra: (&str, &str),
            ) -> String {
                let pad = if wrap { "  " } else { "" };
                let mut f = String::new();
                for i in 0..lines {
                    let v = if edit == Some(i) { 90 + i } else { i };
                    f.push_str(&format!("{pad}  const v{i} = a + {v};\n"));
                }
                let (open, close) = if wrap {
                    ("if (DEBUG) {\n", "}\n")
                } else {
                    ("", "")
                };
                let export = if wrap { "" } else { export };
                format!(
                "import {{ a }} from \"./a\";\n\n{}{open}{pad}{export}function f(a: number): number {{\n{f}{pad}  return a;\n{pad}}}\n{close}{}\nexport function g(): number {{\n  return 2;\n}}\n",
                extra.0, extra.1
            )
            }

            fn check(
                lines: usize,
                edit: Option<usize>,
                extra: usize,
                export: usize,
                swap: bool,
            ) -> Result<(), TestCaseError> {
                let stmts = match extra {
                    1 => ("setup();\n\n", ""),
                    2 => ("", "\nrun(f(1));\n"),
                    _ => ("", ""),
                };
                let new_export = ["export ", "export default ", ""][export];
                let base = file(false, lines, None, "export ", ("", ""));
                let wrapped = file(true, lines, None, "export ", ("", ""));
                let edited = file(false, lines, edit, new_export, stmts);
                let (o, t) = if swap {
                    (&wrapped, &edited)
                } else {
                    (&edited, &wrapped)
                };
                let r =
                    merge_files_report(Path::new("m.ts"), &base, o, t, &MergeOptions::default())
                        .expect("never errors");
                let ctx = format!(
                    "({:?})\n--- base\n{base}--- ours\n{o}--- theirs\n{t}--- merged\n{}",
                    r.strategy,
                    r.outcome.text()
                );
                if let MergeOutcome::Clean(text) = &r.outcome {
                    prop_assert!(
                        text.contains("if (DEBUG) {\n  function f(a"),
                        "f left the block {}",
                        ctx
                    );
                    prop_assert!(export == 0, "export change merged clean {}", ctx);
                    if let Some(i) = edit {
                        let line = format!("\n    const v{i} = a + {};\n", 90 + i);
                        prop_assert!(text.contains(&line), "edit lost {}", ctx);
                    }
                    for stmt in ["setup();", "run(f(1));"] {
                        prop_assert!(
                            !text.contains(&format!("  {stmt}")),
                            "statement nested {}",
                            ctx
                        );
                        if stmts.0.contains(stmt) || stmts.1.contains(stmt) {
                            prop_assert!(
                                text.contains(&format!("\n{stmt}\n")),
                                "statement lost {}",
                                ctx
                            );
                        }
                    }
                }
                if extra == 0 && export == 0 {
                    prop_assert!(r.outcome.conflicts() == 0, "false conflict {}", ctx);
                }
                Ok(())
            }

            #[test]
            fn short_wrap_clean_only_when_right() {
                let env = Config::default();
                let config = Config {
                    cases: env.cases.max(256),
                    rng_seed: match env.rng_seed {
                        RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
                        fixed => fixed,
                    },
                    failure_persistence: None,
                    ..env
                };
                let input = (
                    0usize..4,
                    proptest::option::of(0usize..4),
                    0usize..3,
                    prop_oneof![6 => Just(0usize), 1 => Just(1usize), 1 => Just(2usize)],
                    any::<bool>(),
                );
                let result =
                    TestRunner::new(config).run(&input, |(lines, edit, extra, export, swap)| {
                        check(lines, edit.filter(|&e| e < lines), extra, export, swap)
                    });
                if let Err(e) = result {
                    panic!("{e}");
                }
            }
        }
    }
}
