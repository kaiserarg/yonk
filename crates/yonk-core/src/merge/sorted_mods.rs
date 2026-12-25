//! Rust `mod x;` lines both sides added to one sorted run (bead yonk-u9f45).
//!
//! Each side adds its line where it sorts, but between the same two
//! neighbours the merge can only put one side's lines before the other's:
//! `mod cat;` and `mod bird;` can come out in an order `cargo fmt --check`
//! refuses. [`sort`] puts such a run of a clean result back in order when all
//! three versions kept theirs sorted. It only moves whole lines, and never
//! past a line where rustfmt ends a run: a blank line, a comment, another
//! statement, or a `#[macro_use]` module, whose place matters to the code
//! after it.
//!
//! The order is rustfmt's for modules: names by their bytes, without `r#`.
//! Its version sort (`v2` before `v10`) is for `use` lines only: every style
//! edition, 2024 too, writes `mod v10;` before `mod v2;`.

use super::family;
use crate::{Entity, EntityKind, Language};
use std::collections::HashSet;
use std::ops::Range;

/// The clean result `merged`, whose entities are `result`, with its runs of
/// `mod` lines sorted; `None` to keep it as it is. `versions` are base, ours
/// and theirs. A run is sorted only if its lines stand in one sorted run in
/// every version that has any of them, and nothing split that run since.
pub(super) fn sort(
    lang: Language,
    versions: [(&str, &[Entity]); 3],
    merged: &str,
    result: &[Entity],
) -> Option<String> {
    if lang.name() != "rust" {
        return None;
    }
    let runs = runs(merged, result);
    if runs.iter().all(|run| sorted(run)) {
        return None;
    }
    let before = versions.map(|(text, entities)| (self::runs(text, entities), entities));
    let mut out = String::with_capacity(merged.len());
    let mut done = 0;
    for run in runs.iter().filter(|run| !sorted(run)) {
        let names: HashSet<&str> = run.iter().map(|m| m.name).collect();
        // Each name declared once in the result, so by this run.
        let unique = declared(result).filter(|n| names.contains(n)).count() == run.len();
        if !unique
            || !before
                .iter()
                .all(|(runs, entities)| was_sorted(&names, runs, entities, result))
        {
            continue;
        }
        let (first, last) = (run.first()?, run.last()?);
        let mut order: Vec<&Mod> = run.iter().collect();
        order.sort_by_key(|m| m.name);
        out.push_str(merged.get(done..first.span.start)?);
        for m in order {
            out.push_str(merged.get(m.span.clone())?);
        }
        done = last.span.end;
    }
    if done == 0 {
        return None;
    }
    out.push_str(merged.get(done..)?);
    debug_assert_eq!(out.len(), merged.len());
    Some(out)
}

/// Whether the modules `names` that a version (its `runs` and `entities`)
/// has all stand in one sorted run there, whose other modules the merge
/// deleted rather than cut off from this run.
fn was_sorted(
    names: &HashSet<&str>,
    runs: &[Vec<Mod>],
    entities: &[Entity],
    result: &[Entity],
) -> bool {
    let present = declared(entities).filter(|n| names.contains(n)).count();
    if present == 0 {
        return true;
    }
    let Some(run) = runs
        .iter()
        .find(|run| run.iter().any(|m| names.contains(m.name)))
    else {
        return false;
    };
    let (here, others): (Vec<&Mod>, Vec<&Mod>) = run.iter().partition(|m| names.contains(m.name));
    here.len() == present
        && sorted(run)
        && (others.is_empty() || !declared(result).any(|n| others.iter().any(|m| m.name == n)))
}

/// A `mod x;` rustfmt may reorder: whole lines, from its first attribute or
/// doc comment through its newline.
#[derive(Debug, PartialEq)]
struct Mod<'a> {
    name: &'a str,
    span: Range<usize>,
}

/// Whether no module of `run` repeats or comes before the one above it.
fn sorted(run: &[Mod]) -> bool {
    run.windows(2)
        .all(|w| matches!(w, [a, b] if a.name < b.name))
}

/// The runs of `mod` lines in `text`: nothing stands between two of one run.
fn runs<'a>(text: &'a str, entities: &[Entity]) -> Vec<Vec<Mod<'a>>> {
    let mut runs: Vec<Vec<Mod>> = Vec::new();
    for m in entities.iter().filter_map(|e| module(text, e)) {
        match runs.last_mut() {
            Some(run) if run.last().is_some_and(|p| p.span.end == m.span.start) => run.push(m),
            _ => runs.push(vec![m]),
        }
    }
    runs
}

/// The names of the modules `entities` declare, in any form (`mod x;` or
/// `mod x { .. }`), and of the types, which look the same here.
fn declared(entities: &[Entity]) -> impl Iterator<Item = &str> {
    entities.iter().filter_map(|e| {
        let name = family(&e.name);
        match e.kind {
            EntityKind::Type => Some(bare(name)),
            _ => name.strip_prefix("mod ").map(bare),
        }
    })
}

/// `name` as rustfmt sorts it.
fn bare(name: &str) -> &str {
    name.strip_prefix("r#").unwrap_or(name)
}

/// `e` as a `mod x;` rustfmt may reorder, if it is one.
fn module<'a>(text: &'a str, e: &Entity) -> Option<Mod<'a>> {
    if e.kind != EntityKind::Type {
        return None;
    }
    let start = e.span.start;
    if start != 0 && !text.get(..start)?.ends_with('\n') {
        return None;
    }
    let code = text.get(e.span.clone())?.trim_end();
    let (lead, line) = code.rsplit_once('\n').unwrap_or(("", code));
    let name = declaration(line)?;
    if pinned(lead) {
        return None;
    }
    // The span ends at the `;` when a comment follows it.
    let code_end = start + code.len();
    let rest = text.get(code_end..)?;
    let rest = rest.get(..=rest.find('\n')?)?;
    let trailing = rest.trim();
    if !trailing.is_empty() && !trailing.starts_with("//") {
        return None;
    }
    Some(Mod {
        name,
        span: start..code_end + rest.len(),
    })
}

/// The name `line` declares, if it is `mod x;` and nothing else, with or
/// without a visibility.
fn declaration(line: &str) -> Option<&str> {
    let rest = match line.strip_prefix("pub") {
        Some(rest) => match rest.strip_prefix('(') {
            Some(scope) => scope.split_once(')')?.1,
            None => rest,
        }
        .strip_prefix(' ')?,
        None => line,
    };
    let name = bare(rest.strip_prefix("mod ")?.strip_suffix(';')?);
    let ident = !name.is_empty() && name.chars().all(|c| c.is_alphanumeric() || c == '_');
    ident.then_some(name)
}

/// Whether the lines above a `mod` hold it in place: rustfmt starts a new run
/// at a plain comment and moves no `#[macro_use]` or `#[rustfmt::skip]` item.
fn pinned(lead: &str) -> bool {
    let doc = |slashes: &str, more: &str| lead.starts_with(slashes) && !lead.starts_with(more);
    let comment = lead.starts_with("//") || lead.starts_with("/*");
    (comment && !doc("///", "////") && !doc("/**", "/***"))
        || lead.contains("macro_use")
        || lead.contains("rustfmt::skip")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse::parse_entities;
    use std::path::Path;

    fn rust() -> Language {
        Language::from_path(Path::new("a.rs")).expect("Rust is supported")
    }

    /// The names of each run in `text`.
    fn names(text: &str) -> Vec<Vec<String>> {
        let entities = parse_entities(rust(), text).expect("parses");
        let runs = runs(text, &entities);
        for m in runs.iter().flatten() {
            assert!(text[m.span.clone()].ends_with('\n'), "{text:?}");
        }
        runs.iter()
            .map(|run| run.iter().map(|m| m.name.to_string()).collect())
            .collect()
    }

    #[test]
    fn finds_the_runs_rustfmt_sorts() {
        let cases: &[(&str, &[&[&str]])] = &[
            ("mod a;\nmod b;\n", &[&["a", "b"]]),
            ("mod a;\r\nmod b; // x\r\nmod c;\r\n", &[&["a", "b", "c"]]),
            (
                "mod a; // x\npub mod b;\npub(crate) mod c;\n",
                &[&["a", "b", "c"]],
            ),
            ("pub(in crate::x) mod a;\nmod r#type;\n", &[&["a", "type"]]),
            (
                "#[cfg(test)]\nmod a;\n/// d\nmod b;\n/** d */\nmod c;\n",
                &[&["a", "b", "c"]],
            ),
            ("mod a;\nmod b;\nmod a;\n", &[&["a", "b", "a"]]),
            // What ends a run.
            ("mod a;\n\nmod b;\n", &[&["a"], &["b"]]),
            ("mod a;\nuse x::y;\nmod b;\n", &[&["a"], &["b"]]),
            ("mod a;\n// x\nmod b;\nmod c;\n", &[&["a"], &["c"]]),
            ("mod a;\n//// x\nmod b;\nmod c;\n", &[&["a"], &["c"]]),
            ("mod a;\n/* x */\nmod b;\nmod c;\n", &[&["a"], &["c"]]),
            ("mod a;\n#[macro_use]\nmod b;\nmod c;\n", &[&["a"], &["c"]]),
            (
                "mod a;\n#[cfg_attr(x, macro_use)]\nmod b;\nmod c;\n",
                &[&["a"], &["c"]],
            ),
            (
                "mod a;\n#[rustfmt::skip]\nmod b;\nmod c;\n",
                &[&["a"], &["c"]],
            ),
            // Not a line of its own.
            ("mod a;\nmod b;", &[&["a"]]),
            ("mod a; /* x */\nmod b;\n", &[&["b"]]),
            ("mod a; mod b;\nmod c;\n", &[&["c"]]),
            ("#[cfg(x)] mod a;\nmod b;\n", &[&["b"]]),
            ("mod a;\n  mod b;\nmod c;\n", &[&["a"], &["c"]]),
            // Not a declaration.
            ("mod a {}\nmod b { mod c; }\nstruct D;\ntype E = u8;\n", &[]),
        ];
        for (text, want) in cases {
            assert_eq!(names(text), *want, "{text:?}");
        }
    }

    #[test]
    fn sorts_only_rust() {
        let (base, merged) = ("mod a;\n", "mod c;\nmod b;\nmod a;\n");
        let [b, m] = [base, merged].map(|s| parse_entities(rust(), s).expect("parses"));
        let versions = [(base, &b[..]); 3];
        assert_eq!(
            sort(rust(), versions, merged, &m).as_deref(),
            Some("mod a;\nmod b;\nmod c;\n")
        );
        assert_eq!(sort(Language::Go, versions, merged, &m), None);
    }
}
