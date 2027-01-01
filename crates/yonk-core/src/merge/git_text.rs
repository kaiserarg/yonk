//! Git's own merge of the whole file (task merge-git-clean-rule): run at most
//! once per file and line diff ([`Scope`]), the one difference from its clean
//! text that Yonk keeps on purpose ([`only_tidier`]), and the checks of that
//! text that no other module has ([`added_twice`], [`imported_twice`],
//! [`imports_clash`]).

use super::doubled_bindings_ecma::bound;
use super::{Change, Entity, EntityChange, EntityKind, Sources};
use crate::line::{self, LineMerge, MergeOptions};
use crate::parse::{named_children, parse_with_tree};
use crate::Language;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use tree_sitter::Node;

/// Where a text is and how long it is: enough to know it again while the
/// caller of [`Scope::new`] still borrows it.
type Place = (usize, usize);

/// The line merges of one file that already ran.
struct Runs {
    file: [Place; 3],
    done: Vec<(MergeOptions, LineMerge)>,
}

thread_local! {
    static RUNS: RefCell<Option<Runs>> = const { RefCell::new(None) };
}

#[cfg(test)]
thread_local! {
    /// How many whole-file line merges ran inside a [`Scope`].
    pub(super) static RAN: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn places(texts: [&str; 3]) -> [Place; 3] {
    texts.map(|t| (t.as_ptr() as usize, t.len()))
}

/// While this lives, [`whole_lines`] keeps what it ran on these three texts.
/// The lifetime holds the borrow, so no other text can take their place in
/// memory. Per thread; the outer file's runs come back at the end.
pub(crate) struct Scope<'a> {
    outer: Option<Runs>,
    /// Whether the scope around this one is for the same file.
    same: bool,
    texts: std::marker::PhantomData<&'a str>,
}

impl<'a> Scope<'a> {
    pub(crate) fn new(base: &'a str, ours: &'a str, theirs: &'a str) -> Self {
        let file = places([base, ours, theirs]);
        RUNS.with_borrow_mut(|runs| {
            let same = runs.as_ref().is_some_and(|r| r.file == file);
            let done = Vec::new();
            Self {
                outer: (!same).then(|| runs.replace(Runs { file, done })).flatten(),
                same,
                texts: std::marker::PhantomData,
            }
        })
    }
}

impl Drop for Scope<'_> {
    fn drop(&mut self) {
        if !self.same {
            let outer = self.outer.take();
            RUNS.with_borrow_mut(|runs| *runs = outer);
        }
    }
}

/// The line merge of `base`, `ours` and `theirs`, with the default labels.
/// Inside a [`Scope`] for these texts it runs once per set of options.
pub(crate) fn whole_lines(base: &str, ours: &str, theirs: &str, opts: &MergeOptions) -> LineMerge {
    let file = places([base, ours, theirs]);
    let (whole, known) = RUNS.with_borrow(|runs| {
        let runs = runs.as_ref().filter(|r| r.file == file);
        let known = runs.and_then(|r| r.done.iter().find(|(o, _)| o == opts));
        (runs.is_some(), known.map(|(_, m)| m.clone()))
    });
    if let Some(m) = known {
        return m;
    }
    let labels = line::Labels::default();
    let m = line::merge_lines_with_options(base, ours, theirs, &labels, opts);
    if whole {
        #[cfg(test)]
        RAN.set(RAN.get() + 1);
        RUNS.with_borrow_mut(|runs| {
            if let Some(r) = runs {
                r.done.push((*opts, m.clone()));
            }
        });
    }
    m
}

/// Whether `git` holds a definition or a keyed statement (a test suite, a
/// block) more often than each side does and than `text`, Yonk's clean merge:
/// both sides added it or moved it, to different places. `ours` are the
/// entities of that version. Compared as text: a parse gives a repeated
/// statement no name.
pub(super) fn added_twice(
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    ours: &[Entity],
    src: Sources,
    git: &str,
    text: &str,
) -> bool {
    let both: HashSet<&str> = changes
        .iter()
        .filter(|c| c.ours.change.is_changed() && c.theirs.change.is_changed())
        .filter_map(|c| Some(units[1].get(c.ours.index?)?.name.as_str()))
        .collect();
    // Whole lines only, at any depth.
    let count = |text: &str, code: &str| {
        text.match_indices(code)
            .filter(|(at, _)| {
                let line = text[..*at].rfind('\n').map_or(0, |n| n + 1);
                let rest = &text[at + code.len()..];
                text[line..*at].trim().is_empty()
                    && rest.lines().next().map_or(true, |l| l.trim().is_empty())
            })
            .count()
    };
    ours.iter()
        .filter(|e| !matches!(e.kind, EntityKind::Interstitial | EntityKind::Import))
        .filter(|e| both.contains(e.name.as_str()))
        .filter_map(|e| Some(src.ours.get(e.span.clone())?.trim()))
        .filter(|code| !code.is_empty())
        .any(|code| {
            let n = count(git, code);
            n > 1
                && [src.ours, src.theirs, text]
                    .iter()
                    .all(|t| (1..n).contains(&count(t, code)))
        })
}

/// Whether the import statements of `merged`, a clean merge of `texts`, bring
/// in a name more often than each version's do, in a language that refuses
/// that: both sides added the import, in different places. The other checks
/// look at one statement at a time.
pub(super) fn imported_twice(lang: Language, texts: [&str; 3], merged: &str) -> bool {
    twice(lang, texts, merged).is_some_and(|names| !names.is_empty())
}

/// [`imported_twice`] without the imports that a language takes twice: Rust's
/// `use a::*` and `use a::T as _`, and Go's `_ "a"`. They are untidy, which is
/// no reason to refuse a clean merge, only to like another one better.
pub(super) fn imports_clash(lang: Language, texts: [&str; 3], merged: &str) -> bool {
    let allowed = |name: &str| match lang {
        Language::Go => name.starts_with('_'),
        _ => name.ends_with("*;") || name.ends_with(" as _;"),
    };
    !texts[1..].contains(&merged)
        && twice(lang, texts, merged).is_some_and(|names| !names.iter().all(|n| allowed(n)))
}

/// What the imports of `merged` bring in more often than those of each of
/// `texts`: names, or whole imports in Go and Rust. `None` when a text can't
/// be read.
fn twice(lang: Language, texts: [&str; 3], merged: &str) -> Option<Vec<String>> {
    let statement = match lang {
        Language::TypeScript | Language::Tsx | Language::JavaScript => "import_statement",
        Language::Go => "import_spec",
        _ if lang.name() == "rust" => "use_declaration",
        _ => return None,
    };
    if !may_import_twice(statement, merged) {
        return Some(Vec::new());
    }
    let count = |text: &str| {
        let mut names: HashMap<String, usize> = HashMap::new();
        let parsed = parse_with_tree(lang, text).ok()?;
        for node in named_children(parsed.tree.root_node()) {
            let mut work = vec![node];
            while let Some(node) = work.pop() {
                if node.kind() == statement {
                    let bound = match statement {
                        "import_statement" => named_children(node)
                            .into_iter()
                            .flat_map(|clause| bound(clause, text))
                            .map(str::to_owned)
                            .collect(),
                        _ => Vec::from_iter(
                            text.get(node.byte_range())
                                .map(|code| format!("{}{code}", condition(node, text))),
                        ),
                    };
                    for name in bound {
                        *names.entry(name).or_default() += 1;
                    }
                } else if matches!(node.kind(), "import_declaration" | "import_spec_list") {
                    work.extend(named_children(node));
                }
            }
        }
        Some(names)
    };
    let mut found = count(merged)?;
    found.retain(|_, n| *n > 1);
    if found.is_empty() {
        return Some(Vec::new());
    }
    let [Some(b), Some(o), Some(t)] = texts.map(count) else {
        return None;
    };
    found.retain(|name, n| {
        [&b, &o, &t]
            .iter()
            .all(|m| m.get(name).copied().unwrap_or(0) < *n)
    });
    Some(found.into_keys().collect())
}

/// Whether the import statements of `text` have a sign of something that is
/// there twice: if not, it is not parsed. In doubt yes: a wrong no is a wrong
/// clean merge.
fn may_import_twice(statement: &str, text: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$');
    let quote = ['"', '\'', '`'];
    // The code behind each keyword `key`.
    let behind = |key: &'static str| {
        text.match_indices(key).filter_map(move |(at, _)| {
            let rest = text.get(at + key.len()..)?;
            (!text.get(..at)?.ends_with(word) && !rest.starts_with(word)).then_some(rest)
        })
    };
    let mut seen = HashSet::new();
    match statement {
        // The path, on a line of its own or behind `import`.
        "import_spec" => text.lines().any(|line| {
            let line = line.trim_start();
            let (head, spec) = match line.strip_prefix("import") {
                Some(spec) => (true, spec.trim_start()),
                None => (false, line),
            };
            let alias = spec
                .trim_start_matches(|c| word(c) || c == '.')
                .trim_start();
            if !alias.starts_with(quote) {
                // Two imports on one line, or a comment before the path.
                return (head || spec.starts_with("/*")) && spec.contains(quote);
            }
            let mut parts = alias.split(quote);
            let path = parts.nth(1).unwrap_or("");
            parts.any(|p| p.contains(';')) || !seen.insert(path)
        }),
        // The first line of the statement, or all of it.
        "use_declaration" => behind("use").any(|rest| {
            let line = rest.split(['\n', ';']).next().unwrap_or("");
            !seen.insert(line.trim_end())
        }),
        // The words up to `from "..."`.
        _ => behind("import").any(|rest| {
            if rest.trim_start().starts_with(['(', '.', '"', '\'']) {
                return false;
            }
            let end = rest
                .match_indices("from")
                .find(|(at, from)| {
                    rest.get(at + from.len()..)
                        .is_some_and(|r| r.trim_start().starts_with(quote))
                })
                .map_or(rest.len(), |(at, _)| at);
            let clause = rest.get(..end).unwrap_or(rest);
            // A comment can hold a `from "..."` of its own, and a clause
            // without one (`import a = ..`, the word in a comment) runs on
            // into the next import.
            if ["//", "/*", "=", "import"]
                .iter()
                .any(|s| clause.contains(s))
            {
                return true;
            }
            // The name that is bound comes last: `type A`, `a as b`, `* as c`.
            clause
                .split(['{', '}', ','])
                .filter_map(|item| item.split_whitespace().last())
                .any(|name| !seen.insert(name))
        }),
    }
}

/// The `#[cfg(..)]` lines right above a Rust import: under two conditions, one
/// import may be there twice.
fn condition(node: Node, text: &str) -> String {
    let mut out = String::new();
    let mut above = node.prev_named_sibling();
    while let Some(attribute) = above.filter(|a| a.kind() == "attribute_item") {
        let code = text.get(attribute.byte_range()).unwrap_or("");
        if code.contains("cfg") {
            out.insert_str(0, code);
        }
        above = attribute.prev_named_sibling();
    }
    out
}

/// The line numbers of `text` that hold something, with the lines.
fn filled(text: &str) -> Vec<(usize, &str)> {
    text.lines()
        .enumerate()
        .filter(|(_, l)| !l.trim().is_empty())
        .collect()
}

/// Whether `text` is `git` without some of the blank lines left where a side
/// deleted a definition, and nothing else (the owner's decision of December
/// 30, 2026). The lines around such a place are those around the definition
/// in the version that kept it.
pub(super) fn only_tidier(
    changes: &[EntityChange],
    units: [&[Entity]; 3],
    src: Sources,
    git: &str,
    text: &str,
) -> bool {
    let (g, y) = (filled(git), filled(text));
    if !g.iter().map(|(_, l)| l).eq(y.iter().map(|(_, l)| l)) {
        return false;
    }
    // Around each deleted definition: the lines above and below it that stay.
    let mut around = Vec::new();
    for ours_deleted in [true, false] {
        let (units, keeper) = match ours_deleted {
            true => (units[2], src.theirs),
            false => (units[1], src.ours),
        };
        let mut gone = vec![false; keeper.lines().count()];
        for c in changes {
            let (deleter, kept) = match ours_deleted {
                true => (&c.ours, &c.theirs),
                false => (&c.theirs, &c.ours),
            };
            if deleter.change != Change::Deleted || c.kind == EntityKind::Interstitial {
                continue;
            }
            let Some(span) = kept.index.and_then(|i| units.get(i)).map(|e| &e.span) else {
                continue;
            };
            let (Some(before), Some(own)) = (keeper.get(..span.start), keeper.get(span.clone()))
            else {
                return false;
            };
            let first = before.matches('\n').count();
            for l in gone.iter_mut().skip(first).take(own.lines().count()) {
                *l = true;
            }
        }
        let mut above = None;
        let mut open = false;
        for ((_, line), gone) in keeper.lines().enumerate().zip(gone) {
            if gone {
                open = true;
            } else if !line.trim().is_empty() {
                if std::mem::take(&mut open) {
                    around.push((above, Some(line)));
                }
                above = Some(line);
            }
        }
        if open {
            around.push((above, None));
        }
    }
    // Blank lines above line `i` of the filled ones, or after the last one.
    let blanks = |v: &[(usize, &str)], all: usize, i: usize| {
        let from = i.checked_sub(1).map_or(0, |p| v[p].0 + 1);
        v.get(i).map_or(all, |l| l.0).saturating_sub(from)
    };
    let (git_lines, text_lines) = (git.lines().count(), text.lines().count());
    (0..=g.len()).all(|i| {
        let (was, now) = (blanks(&g, git_lines, i), blanks(&y, text_lines, i));
        let above = i.checked_sub(1).map(|p| g[p].1);
        let here = (above, g.get(i).map(|l| l.1));
        was == now || now < was && around.contains(&here)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge::{merge_files_report, MergeOptions as Options, MergeStrategy};
    use std::path::Path;

    /// The driver's options, so there is one line diff to run.
    fn runs(path: &str, base: &str, ours: &str, theirs: &str) -> (usize, MergeStrategy) {
        let mut opts = Options::default();
        opts.line.diff_algorithm = line::DiffAlgorithm::Histogram;
        RAN.set(0);
        let r = merge_files_report(Path::new(path), base, ours, theirs, &opts).unwrap();
        (RAN.get(), r.strategy)
    }

    /// Whatever path a merge takes, the whole file is line-merged once.
    #[test]
    fn the_line_merge_runs_once_per_file() {
        let py = "def a():\n    return 1\n\n\ndef b():\n    return 2\n\n\ndef c():\n    return 3\n";
        let added = |n: &str| format!("{py}\n\ndef {n}():\n    return 0\n");
        // An empty class makes the merge run twice (`merge_with_empty_ends`).
        let empty = |n: &str| format!("{py}\n\nclass {n}:\n    pass\n");
        let ts = "class A {\n  m() {\n    return 1;\n  }\n}\n\nit('x', f);\nit('x', g);\n";
        let cases = [
            ("both add", "x.py", py, added("d"), added("e")),
            (
                "git clean",
                "x.py",
                py,
                added("d"),
                py.replace("return 1", "return 5"),
            ),
            (
                "conflict",
                "x.py",
                py,
                py.replace("return 1", "return 5"),
                py.replace("return 1", "return 6"),
            ),
            (
                "delete",
                "x.py",
                py,
                py.replace("def b():\n    return 2\n\n\n", ""),
                added("d"),
            ),
            ("classes", "x.py", py, empty("D"), empty("E")),
            (
                "empty class",
                "x.ts",
                ts,
                format!("{ts}\nclass B {{\n}}\n"),
                format!("{ts}\nit('x', h);\n"),
            ),
            (
                "json",
                "x.json",
                "{\n  \"a\": 1\n}\n",
                "{\n  \"a\": 1,\n  \"b\": 2\n}\n".into(),
                "{\n  \"a\": 3\n}\n".into(),
            ),
            (
                "yaml",
                "x.yml",
                "a: 1\nb: 2\nc: 3\n",
                "a: 4\nb: 2\nc: 3\n".into(),
                "a: 1\nb: 2\nc: 5\n".into(),
            ),
        ];
        for (name, path, base, ours, theirs) in cases {
            for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
                let (n, strategy) = runs(path, base, o, t);
                assert_eq!(n, 1, "{name}: {strategy:?}");
            }
        }
    }

    /// A scope ends with its merge, also inside another file's.
    #[test]
    fn scopes_nest() {
        let (a, b, c) = ("a\n", "b\n", "a\nc\n");
        let opts = MergeOptions::default();
        RAN.set(0);
        let outer = Scope::new(a, b, c);
        whole_lines(a, b, c, &opts);
        {
            let _same = Scope::new(a, b, c);
            whole_lines(a, b, c, &opts);
            assert_eq!(RAN.get(), 1);
        }
        {
            let _other = Scope::new(c, b, a);
            whole_lines(c, b, a, &opts);
            assert_eq!(RAN.get(), 2);
        }
        whole_lines(a, b, c, &opts);
        assert_eq!(RAN.get(), 2);
        drop(outer);
        whole_lines(a, b, c, &opts);
        assert_eq!(RAN.get(), 2, "no scope, nothing kept");
    }

    #[test]
    fn imports_that_are_there_twice() {
        let rust = Language::from_path(Path::new("x.rs")).unwrap();
        let ts = Language::TypeScript;
        for (lang, base, side, merged, want) in [
            (
                ts,
                "",
                "import { a } from 'a';\n",
                "import { a } from 'a';\nimport { a } from 'a';\n",
                true,
            ),
            (
                ts,
                "",
                "import a from 'a';\n",
                "import a from 'a';\nimport { b as a } from 'b';\n",
                true,
            ),
            (
                ts,
                "",
                "import { a } from 'a';\n",
                "import { a } from 'a';\nimport { b } from 'a';\n",
                false,
            ),
            (
                Language::Go,
                "package p\n",
                "package p\n\nimport \"a\"\n",
                "package p\n\nimport (\n\t\"a\"\n\t\"a\"\n)\n",
                true,
            ),
            (rust, "", "use a::b;\n", "use a::b;\nuse a::b;\n", true),
            // Python and Java allow it.
            (
                Language::Python,
                "",
                "import a\n",
                "import a\nimport a\n",
                false,
            ),
        ] {
            assert_eq!(
                imported_twice(lang, [base, side, side], merged),
                want,
                "{merged}"
            );
            // A repeat that a side wrote itself is not new.
            assert!(
                !imported_twice(lang, [base, side, merged], merged),
                "{merged}"
            );
        }
    }

    /// A text with a doubled import is always parsed, one without rarely.
    #[test]
    fn only_text_that_may_import_twice_is_parsed() {
        let (ts, go, rust) = ("import_statement", "import_spec", "use_declaration");
        for (statement, text, want) in [
            (
                ts,
                "import { a } from 'a';\nimport { b } from 'b';\n",
                false,
            ),
            (
                ts,
                "import type { A } from 'a';\nimport type B from 'b';\n",
                false,
            ),
            (
                ts,
                "import { a as b } from 'a';\nimport { a } from 'a';\n",
                false,
            ),
            (
                ts,
                "import { type } from 'a';\nimport type from 'b';\n",
                true,
            ),
            (ts, "import a = require('a');\nimport a from 'b';\n", true),
            (ts, "import 'a';\nimport 'a';\nawait import('a');\n", false),
            (
                ts,
                "import { a } from 'a';\nimport { c, a } from 'b';\n",
                true,
            ),
            (
                ts,
                "import {\n  c as a, // don't\n} from 'a'\nimport a from \"b\"\n",
                true,
            ),
            (
                ts,
                "import { 'x y' as a } from 'a';import * as a from 'b'\n",
                true,
            ),
            (
                ts,
                "// we import\nimport { a } from 'a';\nimport a from 'b';\n",
                true,
            ),
            (
                ts,
                "import { a }/**/from/**/'a';\nimport a from 'b';\n",
                true,
            ),
            (
                ts,
                "import { // from 'x'\n  a } from 'a';\nimport a from 'b';\n",
                true,
            ),
            (go, "import (\n\t\"a\"\n\t/* x */ \"a\"\n)\n", true),
            (go, "import (\n\t\"a\"; \"a\"\n)\n", true),
            (go, "import (\n\t\"a\"\n\tb \"b\"\n)\n", false),
            (go, "import \"a\"\nimport \"b\"\n", false),
            (go, "import (\n\t\"a\"\n\t\"b\"\n\t\"a\" // x\n)\n", true),
            (go, "import \"a\"\nimport (\n\tx \"a\"\n)\n", true),
            (go, "import \"a\"; import \"a\"\n", true),
            (go, "import (\"a\"; \"a\")\n", true),
            (rust, "use a::b;\nuse a::c;\n", false),
            (rust, "use a::b;\npub use a::b;\n", true),
            (rust, "use a::b; use a::b;\n", true),
            (rust, "use a::{\n    b,\n};\nuse a::{\n    b,\n};\n", true),
        ] {
            assert_eq!(may_import_twice(statement, text), want, "{text}");
        }
    }
}
