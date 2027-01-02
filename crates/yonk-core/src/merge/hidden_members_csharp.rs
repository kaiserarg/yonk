//! Members of a C# type that an `#if` around one of them hides.
//!
//! A type or namespace with an `#if` around a member is one unit (see
//! `parse/csharp.rs`), so git's line merge decides inside it, and no check
//! sees the members: a side's edit can land in a look-alike member that the
//! other side added. The same versions with each such directive line written
//! as a comment split into members. They have the same lines at the same
//! places, so git's merge of them is the same too: when the members show that
//! it is wrong there, it is wrong here.

use super::Sources;
use crate::parse::Parsed;
use crate::Language;
use tree_sitter::Node;

/// What makes a directive line a comment of its own.
const COMMENT: &str = "//";

/// `[base, ours, theirs]` with the `#if`, `#elif`, `#else` and `#endif` lines
/// between members as comments. `None` if there are none.
pub(super) fn shown(lang: Language, src: Sources, parses: [&Parsed; 3]) -> Option<[String; 3]> {
    if lang.name() != "csharp" {
        return None;
    }
    let texts = [src.base, src.ours, src.theirs];
    let mut found = false;
    let shown = [0, 1, 2].map(|v| {
        let lines = between_members(parses[v].tree.root_node(), texts[v]);
        found |= !lines.is_empty();
        let mut out = String::with_capacity(texts[v].len() + COMMENT.len() * lines.len());
        let mut from = 0;
        for at in lines {
            out.push_str(texts[v].get(from..at).unwrap_or_default());
            out.push_str(COMMENT);
            from = at;
        }
        out.push_str(texts[v].get(from..).unwrap_or_default());
        out
    });
    found.then_some(shown)
}

/// Where the `#` of each conditional directive right in the body of a type or
/// namespace is, in order, and of those within an `#else` there.
fn between_members(root: Node, src: &str) -> Vec<usize> {
    let mut found = Vec::new();
    if !src.contains('#') {
        return found;
    }
    let mut cursor = root.walk();
    loop {
        let node = cursor.node();
        let in_body = || node.parent().is_some_and(|p| is_body(p.kind()));
        match node.kind() {
            // The `#` is a node of its own before these.
            "preproc_if" | "preproc_endif" if in_body() => {
                let before = src.get(..node.start_byte()).unwrap_or_default();
                let blank = |rest: &str| rest.bytes().all(|b| matches!(b, b' ' | b'\t'));
                found.extend(before.rfind('#').filter(|&at| blank(&before[at + 1..])));
            }
            // One node for all that follows it up to the `#endif`.
            "preproc_elif" | "preproc_else" if in_body() => {
                let mut at = node.start_byte();
                for line in src[node.byte_range()].split_inclusive('\n') {
                    if conditional(line) {
                        found.push(at + line.len() - line.trim_start().len());
                    }
                    at += line.len();
                }
            }
            _ => {}
        }
        // What can hold a body, not what is in a member.
        let holds = matches!(
            node.kind(),
            "compilation_unit" | "file_scoped_namespace_declaration"
        ) || is_body(node.kind())
            || node
                .child_by_field_name("body")
                .is_some_and(|b| is_body(b.kind()));
        if holds && cursor.goto_first_child() {
            continue;
        }
        while !cursor.goto_next_sibling() {
            if !cursor.goto_parent() {
                return found;
            }
        }
    }
}

/// Not an enum's: its entries have no code that an edit can land in, and two
/// of one name are fine under `#if A` and `#if !A`, which a comment doesn't say.
fn is_body(kind: &str) -> bool {
    kind == "declaration_list"
}

/// Whether a line is an `#if`, `#elif`, `#else` or `#endif`.
fn conditional(line: &str) -> bool {
    line.trim_start().strip_prefix('#').is_some_and(|rest| {
        let rest = rest.trim_start();
        let word = rest.split(|c: char| !c.is_ascii_alphabetic()).next();
        matches!(word, Some("if" | "elif" | "else" | "endif"))
    })
}

#[cfg(all(test, feature = "csharp"))]
mod tests {
    use super::*;

    #[test]
    fn directives_between_members_become_comments() {
        let text = "#if T\nusing A;\n#endif\nnamespace N\n{\n# if A\n  class C\n  {\n    \
            void F()\n    {\n#if B\n      x();\n#endif\n    }\n  #  if C\n    int a;\n#elif D\n    \
            int b;\n#else\n    int c;\n#endif\n#region R\n    int d;\n#endregion\n  }\n#endif\n}\n\
            enum E\n{\n#if F\n  X = 1,\n#endif\n  Y = 2,\n}\n";
        let want = ["# if A", "#  if C", "#elif D", "#else"]
            .iter()
            .fold(text.to_owned(), |t, d| t.replace(d, &format!("//{d}")))
            // Not those of T, B and F.
            .replace("int c;\n#endif", "int c;\n//#endif")
            .replace("  }\n#endif\n}", "  }\n//#endif\n}");
        let lang = Language::from_path(std::path::Path::new("A.cs")).unwrap();
        for (text, want) in [(&text, &want), (&"int x;", &String::new())].map(|(t, w)| (*t, w)) {
            for end in ["\n", "\r\n"] {
                let text = text.replace('\n', end);
                let parsed = crate::parse::parse_with_tree(lang, &text).unwrap();
                let src = Sources {
                    base: &text,
                    ours: &text,
                    theirs: &text,
                };
                let got = shown(lang, src, [&parsed; 3]).map(|[b, _, _]| b);
                let want = Some(want.replace('\n', end)).filter(|w| !w.is_empty());
                assert_eq!(got, want);
            }
        }
    }

    /// Both merges take as long, so the second one runs on a thread of its own.
    #[test]
    fn the_members_merge_beside_the_file_with_the_same_answer() {
        use crate::merge::{git_text, merge_files_report};
        use crate::parse::{with_parse_threads, ParseThreads, BESIDE};
        let class = |a: &str, members: &str| {
            format!(
                "class C\n{{\n    void A()\n    {{\n        {a}\n        log();\n    }}\n\n\
                 #if T\n    int t;\n#endif\n\n    void Z()\n    {{\n        z();\n        \
                 end();\n    }}\n{members}}}\n"
            )
        };
        let added = |body: &str| format!("\n    void {body}()\n    {{\n    }}\n");
        let base = class("a();", "");
        for (ours, theirs, clean) in [
            (class("b();", ""), class("a();", &added("N")), true),
            (class("b();", ""), class("c();", ""), false),
        ] {
            let merge = |mode| {
                let before = (git_text::RAN.get(), BESIDE.get());
                let opts = crate::MergeOptions::default();
                let path = std::path::Path::new("A.cs");
                let merge = || merge_files_report(path, &base, &ours, &theirs, &opts).unwrap();
                let r = with_parse_threads(mode, merge);
                let ran = git_text::RAN.get() - before.0;
                (ran, BESIDE.get() - before.1, r)
            };
            let (serial, _, want) = merge(ParseThreads::Serial);
            let (beside, helpers, got) = merge(ParseThreads::Always);
            assert_eq!(got, want);
            assert_eq!(matches!(got.outcome, crate::MergeOutcome::Clean(_)), clean);
            assert_eq!(
                beside < serial,
                clean,
                "{beside} of {serial} line merges here"
            );
            // A merge that conflicts in git too never asks: no work is started.
            assert_eq!(helpers, usize::from(clean));
        }
    }
}
