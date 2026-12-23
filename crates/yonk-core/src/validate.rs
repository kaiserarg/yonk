//! Validation of a clean entity merge before it is written. Owned by bead
//! yonk-slg.3.
//!
//! An entity merge that comes out clean is never trusted as is: `validate`
//! re-parses the result once and rejects it when
//!
//! 1. it no longer parses ([`Rejection::ParseError`]; the inputs all parsed,
//!    or the merge would not have gone entity by entity);
//! 2. code between entities was carried twice or lost, a line no side
//!    touched was lost or rewritten, or a definition left its top-level
//!    block ([`Rejection::MisplacedCode`]);
//! 3. it defines a name more often than either side does
//!    ([`Rejection::DuplicateDefinition`]);
//! 4. the semantic checks ([`crate::checks`]) flag a use of a name that one
//!    side renamed, deleted or stopped importing ([`Rejection::UnresolvedName`]).
//!
//! The caller then falls back to the whole-file line merge (conflicted if it
//! conflicts) and reports the reason as
//! [`FallbackReason::InvalidResult`](crate::merge::FallbackReason::InvalidResult).
//!
//! # Cost
//!
//! The result is parsed once, into entities and a syntax tree; the inputs
//! are not parsed again. Check 4 walks the trees of all four versions (the
//! merge's parses of the inputs, validation's of the result, bead
//! yonk-3kdk), so it only runs when a side deleted or renamed a definition,
//! or changed or deleted an import: without that, no name can have gone
//! missing. The common
//! merge (edits and additions) pays one parse and one pass over the result's
//! entities.

use crate::checks::{self, FindingKind};
use crate::matching::{Change, EntityChange, Sources};
use crate::merge::{block_of, emptied_blocks, family, unkey};
#[cfg(test)]
use crate::parse::parse_entities;
use crate::parse::{parse_with_tree, Parsed};
use crate::{Entity, EntityKind, Language};
use std::collections::HashMap;
use std::hash::Hash;

/// Why validation rejected a clean entity merge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Rejection {
    /// The merged text has a syntax error the inputs did not have.
    ParseError,
    /// A top-level statement or comment was carried twice or lost, or a
    /// definition landed outside (or inside) the wrong top-level block.
    MisplacedCode,
    /// The merged text defines a name more often than ours or theirs does.
    DuplicateDefinition,
    /// The checks flag a use of a name one side renamed, deleted or stopped
    /// importing ([`FindingKind::BrokenReference`]), or new uses of a name
    /// one side's import bound and the other side now takes from a global.
    UnresolvedName,
}

impl Rejection {
    /// Short, stable label for logs and `yonk bench`.
    pub fn label(self) -> &'static str {
        match self {
            Rejection::ParseError => "parse-error",
            Rejection::MisplacedCode => "misplaced-code",
            Rejection::DuplicateDefinition => "duplicate-definition",
            Rejection::UnresolvedName => "unresolved-name",
        }
    }
}

/// What the merge already knows about its inputs, so validation parses
/// nothing but the result.
pub(crate) struct Inputs<'a> {
    pub lang: Language,
    pub src: Sources<'a>,
    /// [`loose_lines`] of base, ours and theirs.
    pub loose: [&'a HashMap<LooseLine<'a>, i64>; 3],
    /// Ours' and theirs' entities (or units: they carry the same names).
    pub ours: &'a [Entity],
    pub theirs: &'a [Entity],
    /// The match the merge was built from.
    pub changes: &'a [EntityChange],
    /// Base, ours and theirs as the merge parsed them (entities and trees),
    /// so the checks parse only the result (bead yonk-3kdk).
    pub parsed: [&'a Parsed; 3],
}

/// Check a clean merge result. `nested` lists, per emitted unit nested in a
/// top-level block, its block-scoped names on ours and theirs (see
/// [`blocks_kept`]), `top_level` the names of the functions, classes and
/// types emitted outside any block (see [`top_level_kept`]). `members`, when some version has members of members
/// (a Rust method split into its match's arms), lists every emitted member
/// the same way (see [`members_kept`]). On success, returns the result's
/// entities, so the caller's own checks need not parse it again.
pub(crate) fn validate(
    inputs: &Inputs,
    merged: &str,
    nested: &[[Option<String>; 2]],
    top_level: &[[Option<String>; 2]],
    members: Option<&[[Option<String>; 2]]>,
) -> Result<Vec<Entity>, Rejection> {
    let Ok(parsed) = parse_with_tree(inputs.lang, merged) else {
        return Err(Rejection::ParseError);
    };
    let result = &parsed.entities;
    let [base, ours, theirs] = inputs.loose;
    // A block the merge took as plain code (`merge::unkey_emptied_blocks`)
    // counts as loose lines in the result too.
    let [pb, po, pt] = inputs.parsed;
    let emptied = emptied_blocks(&[&pb.entities, &po.entities, &pt.entities, result]);
    let loose = if emptied.is_empty() {
        loose_lines(result, merged)
    } else {
        let mut plain = result.clone();
        unkey(&mut plain, &emptied);
        loose_lines(&plain, merged)
    };
    if !loose_lines_conserved(base, ours, theirs, &loose)
        || !untouched_lines_kept(inputs.src, merged)
        || !blocks_kept(nested, result)
        || !top_level_kept(top_level, result)
        || members.is_some_and(|m| !members_kept(m, result))
    {
        return Err(Rejection::MisplacedCode);
    }
    if duplicates_added(inputs.lang, inputs.ours, inputs.theirs, result) {
        return Err(Rejection::DuplicateDefinition);
    }
    if removes_names(inputs.changes) && unresolved_names(inputs, merged, &parsed) {
        return Err(Rejection::UnresolvedName);
    }
    Ok(parsed.entities)
}

fn is_definition(e: &Entity) -> bool {
    !matches!(e.kind, EntityKind::Interstitial | EntityKind::Import)
}

/// Whether `result` defines some name more often than both `ours` and
/// `theirs` do. Names a language lets a scope repeat (Go's `init`, `_`) don't
/// count. Only names the result repeats are counted on the sides.
fn duplicates_added(lang: Language, ours: &[Entity], theirs: &[Entity], result: &[Entity]) -> bool {
    let mut seen: HashMap<&str, usize> = HashMap::with_capacity(result.len());
    for e in result.iter().filter(|e| is_definition(e)) {
        *seen.entry(family(&e.name)).or_insert(0) += 1;
    }
    let count = |side: &[Entity], name: &str| {
        side.iter()
            .filter(|e| is_definition(e) && family(&e.name) == name)
            .count()
    };
    seen.into_iter()
        .filter(|&(name, n)| n > 1 && !lang.may_repeat(name))
        .any(|(name, n)| n > count(ours, name).max(count(theirs, name)))
}

/// Whether a side deleted or renamed a definition, or changed or deleted an
/// import: the only ways a name the merged code uses can go missing.
pub(crate) fn removes_names(changes: &[EntityChange]) -> bool {
    changes.iter().any(|c| {
        let removed = |ch: &Change| match c.kind {
            EntityKind::Interstitial => false,
            EntityKind::Import => matches!(
                ch,
                Change::Deleted | Change::Modified | Change::Renamed { .. }
            ),
            _ => matches!(ch, Change::Deleted | Change::Renamed { .. }),
        };
        removed(&c.ours.change) || removed(&c.theirs.change)
    })
}

/// Whether the checks flag a broken reference in the merged text, which
/// `result` is the parse of, a name rebound to a global included
/// ([`checks::check_parsed_strict`]). Nothing is parsed again: the checks
/// walk the trees the merge and validation already have.
fn unresolved_names(inputs: &Inputs, merged: &str, result: &Parsed) -> bool {
    let Sources { base, ours, theirs } = inputs.src;
    let [b, o, t] = inputs.parsed;
    checks::check_parsed_strict(
        inputs.lang,
        [base, ours, theirs, merged],
        [Some(b), Some(o), Some(t), Some(result)],
    )
    .iter()
    .any(|f| f.kind == FindingKind::BrokenReference)
}

/// A counted loose line: the class whose closers it is among (empty, so
/// unallocated, for any other line) and its trimmed text.
pub(crate) type LooseLine<'a> = (String, &'a str);

/// Trimmed non-blank lines of the interstitials, with their counts.
///
/// A class with members ends at its header; its closer is an interstitial
/// right after its last member. A class without members (both sides
/// deleted one each) is one entity holding its closer. In both forms the
/// closer lines (closers only, `}` or `})`) that end a class are
/// counted per class, under the class they follow (the last class header
/// before them): identical closers of different classes would pool, and
/// both sides deleting one class while each adds another would read as a
/// closer carried twice (bead yonk-slg.63). Counted per class, a closer
/// one class lost while another class's closer was carried twice is caught
/// even though the brackets balance and the result parses: the second
/// class then nests in the first, whose closer run follows the nested
/// class's last member (bead yonk-wj5x).
pub(crate) fn loose_lines<'a>(entities: &[Entity], src: &'a str) -> HashMap<LooseLine<'a>, i64> {
    let mut counts = HashMap::new();
    let mut after_member = false;
    let mut class = "";
    for e in entities {
        if e.kind == EntityKind::Interstitial {
            let text = src.get(e.span.clone()).unwrap_or("");
            // The class's closers: the leading run of closer-only lines.
            let mut closing = after_member;
            for line in text.lines() {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                closing &= closer_only(line);
                let owner = if closing { class } else { "" };
                *counts.entry((owner.to_owned(), line)).or_insert(0) += 1;
            }
        } else if e.kind == EntityKind::Class {
            class = family(&e.name);
            // A class without members holds its own closers: the trailing
            // run of closer-only lines after its header line.
            let text = src.get(e.span.clone()).unwrap_or("");
            let body = text.split_once('\n').map_or("", |(_, rest)| rest);
            let lines = body.lines().map(str::trim).filter(|l| !l.is_empty());
            let run = lines.rev().take_while(|l| closer_only(l));
            for line in run {
                *counts.entry((class.to_owned(), line)).or_insert(0) += 1;
            }
        }
        after_member = e.kind == EntityKind::Method;
    }
    counts
}

/// Whether a trimmed line holds nothing but closers (`}`, `})`, `];`).
fn closer_only(line: &str) -> bool {
    line.bytes().all(|b| b"{}()[];,".contains(&b))
}

/// Whether `merged` holds every non-blank line that neither side touched
/// (as often as base, ours and theirs all hold it): a line merge never
/// loses or rewrites such a line, so a clean entity merge that does (a
/// trailing comment split off its line, bead yonk-2py3) is wrong, and the
/// line merge decides. One pass over the four texts, lines compared whole
/// (indentation included).
pub(crate) fn untouched_lines_kept(src: Sources, merged: &str) -> bool {
    let Sources { base, ours, theirs } = src;
    let mut counts: HashMap<&str, [u32; 4]> = HashMap::new();
    for (i, text) in [base, ours, theirs].into_iter().enumerate() {
        for line in text.lines().filter(|l| !l.trim().is_empty()) {
            counts.entry(line).or_default()[i] += 1;
        }
    }
    counts.retain(|_, [b, o, t, _]| b == o && o == t);
    if counts.is_empty() {
        return true;
    }
    for line in merged.lines() {
        if let Some(c) = counts.get_mut(line) {
            c[3] += 1;
        }
    }
    counts.values().all(|[b, _, _, n]| n >= b)
}

/// Whether a clean result keeps the code between entities (top-level
/// statements, loose comments, closing braces) consistent with a 3-way merge:
/// each line appears at least `min(o, t, o + t - b)` and at most
/// `max(o, t, o + t - b)` times. Catches a statement carried twice or lost.
pub(crate) fn loose_lines_conserved<K: Eq + Hash>(
    base: &HashMap<K, i64>,
    ours: &HashMap<K, i64>,
    theirs: &HashMap<K, i64>,
    out: &HashMap<K, i64>,
) -> bool {
    let get = |m: &HashMap<K, i64>, k: &K| m.get(k).copied().unwrap_or(0);
    base.keys()
        .chain(ours.keys())
        .chain(theirs.keys())
        .chain(out.keys())
        .all(|k| {
            let (b, o, t, n) = (get(base, k), get(ours, k), get(theirs, k), get(out, k));
            let sum = o + t - b;
            o.min(t).min(sum) <= n && n <= o.max(t).max(sum)
        })
}

/// Whether a clean result kept every definition in its block: the result's
/// block-scoped names are exactly those of the emitted units nested in a
/// block, each under its ours or theirs name. A unit spliced into the wrong
/// place (a function that one side added at the end of an `if` block landing
/// after a top-level function the other side added there, so it nests in
/// that function; a top-level function landing inside a block) still
/// parses, but changes its name or loses it.
pub(crate) fn blocks_kept(emitted: &[[Option<String>; 2]], result: &[Entity]) -> bool {
    names_kept(emitted, result.iter().filter(|e| block_of(e).is_some()))
}

/// Whether every definition emitted at top level is still there in the
/// result, under its ours or theirs name: one that landed inside a class or
/// an `impl` block (bead yonk-tksjh) parses as a member, or not at all.
/// The result may hold more: code folded into a unit can define names too.
pub(crate) fn top_level_kept(emitted: &[[Option<String>; 2]], result: &[Entity]) -> bool {
    let top = result
        .iter()
        .filter(|e| is_definition(e) && e.kind != EntityKind::Method);
    names_left(emitted, top).is_some()
}

/// Whether a clean result holds exactly the emitted members, each under its
/// ours or theirs name. With three levels (a Rust method's match arms), a
/// unit that landed in the wrong scope can still parse: a method spliced
/// into another method's body becomes a nested `fn`, no member at all.
pub(crate) fn members_kept(emitted: &[[Option<String>; 2]], result: &[Entity]) -> bool {
    names_kept(
        emitted,
        result.iter().filter(|e| e.kind == EntityKind::Method),
    )
}

/// Whether `found` holds exactly one entity per `emitted` unit, named after
/// one of its names.
fn names_kept<'a>(
    emitted: &[[Option<String>; 2]],
    found: impl Iterator<Item = &'a Entity>,
) -> bool {
    names_left(emitted, found) == Some(0)
}

/// How many of `found` are left when each `emitted` unit takes one entity
/// named after one of its names, or `None` when a unit finds none.
fn names_left<'a>(
    emitted: &[[Option<String>; 2]],
    found: impl Iterator<Item = &'a Entity>,
) -> Option<usize> {
    let mut have: HashMap<&str, usize> = HashMap::new();
    for e in found {
        *have.entry(family(&e.name)).or_insert(0) += 1;
    }
    for names in emitted {
        let found = names
            .iter()
            .flatten()
            .find(|n| have.get(n.as_str()).is_some_and(|&c| c > 0));
        *found.and_then(|n| have.get_mut(n.as_str()))? -= 1;
    }
    Some(have.values().sum())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::matching::{match_entities_with, MatchOptions};

    /// Validate `merged` as the clean result of merging `base`, `ours` and
    /// `theirs`, with nothing nested in a block.
    fn check(
        lang: Language,
        base: &str,
        ours: &str,
        theirs: &str,
        merged: &str,
    ) -> Result<(), Rejection> {
        let parse = |s| parse_with_tree(lang, s).expect("test inputs parse");
        let parsed = [parse(base), parse(ours), parse(theirs)];
        let [b, o, t] = parsed.each_ref().map(|p| p.entities.clone());
        let src = Sources { base, ours, theirs };
        let changes = match_entities_with(&b, &o, &t, src, &MatchOptions::for_language(lang));
        let loose = (
            loose_lines(&b, base),
            loose_lines(&o, ours),
            loose_lines(&t, theirs),
        );
        let inputs = Inputs {
            lang,
            src,
            loose: [&loose.0, &loose.1, &loose.2],
            ours: &o,
            theirs: &t,
            changes: &changes,
            parsed: parsed.each_ref(),
        };
        // The names the merge would emit at top level: a side's definition,
        // unless the other side deleted it.
        let top_level: Vec<_> = changes
            .iter()
            .filter(|c| matches!(c.kind, EntityKind::Function | EntityKind::Class))
            .filter(|c| c.base.is_none() || (c.ours.index.is_some() && c.theirs.index.is_some()))
            .map(|c| {
                [(c.ours.index, &o), (c.theirs.index, &t)]
                    .map(|(at, v)| at.map(|i| family(&v[i].name).to_owned()))
            })
            .collect();
        validate(&inputs, merged, &[], &top_level, None).map(|_| ())
    }

    /// Bead yonk-tksjh: ours' new function inside the `impl` block above it
    /// parses, and every line and closer is there.
    #[test]
    fn a_function_inside_the_block_above_it_is_rejected() {
        let (k0, k2) = ("impl K0 {\n}\n", "impl K2 {\n}\n");
        let (m1, no) = ("fn m1() {\n  a();\n}\n", "fn no() {\n  b();\n}\n");
        let base = [k0, m1, k2].concat();
        let ours = [k0, m1, no, k2].concat();
        let theirs = [k0, k2].concat();
        let rust = Language::from_path(std::path::Path::new("x.rs")).unwrap();
        let sound = [k0, no, k2].concat();
        assert_eq!(check(rust, &base, &ours, &theirs, &sound), Ok(()));
        let inside = ["impl K0 {\n", no, "}\n", k2].concat();
        assert_eq!(
            check(rust, &base, &ours, &theirs, &inside),
            Err(Rejection::MisplacedCode)
        );
    }

    const PY_BASE: &str =
        "import os\n\n\ndef foo():\n    return 1\n\n\ndef main():\n    return 0\n";

    #[test]
    fn a_sound_merge_passes() {
        let ours = "import os\n\n\ndef foo():\n    return 2\n\n\ndef main():\n    return 0\n";
        let theirs = "import os\n\n\ndef foo():\n    return 1\n\n\ndef main():\n    return 3\n";
        let merged = "import os\n\n\ndef foo():\n    return 2\n\n\ndef main():\n    return 3\n";
        assert_eq!(
            check(Language::Python, PY_BASE, ours, theirs, merged),
            Ok(())
        );
    }

    #[test]
    fn each_rejection_reason() {
        struct Case {
            name: &'static str,
            lang: Language,
            base: &'static str,
            ours: &'static str,
            theirs: &'static str,
            merged: &'static str,
            want: Result<(), Rejection>,
        }
        let cases = [
            Case {
                name: "result has a syntax error",
                lang: Language::Python,
                base: PY_BASE,
                ours: "import os\n\n\ndef foo():\n    return 2\n\n\ndef main():\n    return 0\n",
                theirs: "import os\n\n\ndef foo():\n    return 1\n\n\ndef main():\n    return 3\n",
                merged: "import os\n\n\ndef foo(:\n    return 2\n\n\ndef main():\n    return 3\n",
                want: Err(Rejection::ParseError),
            },
            Case {
                name: "top-level statement carried twice",
                lang: Language::Python,
                base: "def foo():\n    return 1\nsetup()\n\n\ndef main():\n    return 0\n",
                ours: "def foo():\n    return 2\nsetup()\n\n\ndef main():\n    return 0\n",
                theirs: "def foo():\n    return 1\nsetup()\n\n\ndef main():\n    return 3\n",
                merged: "def foo():\n    return 2\nsetup()\nsetup()\n\n\ndef main():\n    return 3\n",
                want: Err(Rejection::MisplacedCode),
            },
            Case {
                name: "both sides' additions emitted twice",
                lang: Language::Python,
                base: PY_BASE,
                ours: "import os\n\n\ndef foo():\n    return 1\n\n\ndef main():\n    return 0\n\n\ndef bar():\n    return 5\n",
                theirs: "import os\n\n\ndef foo():\n    return 1\n\n\ndef main():\n    return 3\n",
                merged: "import os\n\n\ndef foo():\n    return 1\n\n\ndef main():\n    return 3\n\n\ndef bar():\n    return 5\n\n\ndef bar():\n    return 5\n",
                want: Err(Rejection::DuplicateDefinition),
            },
            Case {
                name: "a duplicate one side already has is kept",
                lang: Language::Python,
                base: "def foo():\n    return 1\n\n\ndef foo():\n    return 2\n",
                ours: "def foo():\n    return 3\n\n\ndef foo():\n    return 2\n",
                theirs: "def foo():\n    return 1\n\n\ndef foo():\n    return 4\n",
                merged: "def foo():\n    return 3\n\n\ndef foo():\n    return 4\n",
                want: Ok(()),
            },
            Case {
                name: "go init may repeat",
                lang: Language::Go,
                base: "package p\n\nfunc init() {}\n",
                ours: "package p\n\nfunc init() {}\n\nfunc init() { a() }\n",
                theirs: "package p\n\nfunc init() {}\n\nfunc init() { b() }\n",
                merged: "package p\n\nfunc init() {}\n\nfunc init() { a() }\n\nfunc init() { b() }\n",
                want: Ok(()),
            },
            Case {
                name: "go function defined twice",
                lang: Language::Go,
                base: "package p\n\nfunc a() {}\n",
                ours: "package p\n\nfunc a() {}\n\nfunc b() { x() }\n",
                theirs: "package p\n\nfunc a() { y() }\n",
                merged: "package p\n\nfunc a() { y() }\n\nfunc b() { x() }\n\nfunc b() { x() }\n",
                want: Err(Rejection::DuplicateDefinition),
            },
            Case {
                name: "renamed function still called",
                lang: Language::Python,
                base: PY_BASE,
                ours: "import os\n\n\ndef bar():\n    return 1\n\n\ndef main():\n    return 0\n",
                theirs: "import os\n\n\ndef foo():\n    return 1\n\n\ndef main():\n    return foo()\n",
                merged: "import os\n\n\ndef bar():\n    return 1\n\n\ndef main():\n    return foo()\n",
                want: Err(Rejection::UnresolvedName),
            },
            Case {
                name: "deleted function still called (typescript)",
                lang: Language::TypeScript,
                base: "function foo() {\n  return 1;\n}\n\nfunction main() {\n  return 0;\n}\n",
                ours: "function main() {\n  return 0;\n}\n",
                theirs: "function foo() {\n  return 1;\n}\n\nfunction main() {\n  return foo();\n}\n",
                merged: "function main() {\n  return foo();\n}\n",
                want: Err(Rejection::UnresolvedName),
            },
            Case {
                name: "removed import still used",
                lang: Language::Python,
                base: "import os\n\n\ndef foo():\n    return os.sep\n\n\ndef main():\n    return 0\n",
                ours: "\n\ndef foo():\n    return 1\n\n\ndef main():\n    return 0\n",
                theirs: "import os\n\n\ndef foo():\n    return os.sep\n\n\ndef main():\n    return os.name\n",
                merged: "\n\ndef foo():\n    return 1\n\n\ndef main():\n    return os.name\n",
                want: Err(Rejection::UnresolvedName),
            },
            // Bead yonk-js91 (nest 5d1b19b sse-stream.spec.ts): ours drops
            // chai's `expect` for the runner's global one; theirs adds a
            // chai-style test. `yonk check` takes the global as ambient
            // (bead yonk-emxk), but the new test was written against the
            // import: the clean entity merge is rejected, so git decides.
            Case {
                name: "removed import, other side adds uses of the now global name",
                lang: Language::TypeScript,
                base: "import { expect } from 'chai';\n\nit('a', () => {\n  expect(1).to.equal(1);\n});\n",
                ours: "it('a', () => {\n  expect(1).toBe(1);\n});\n",
                theirs: "import { expect } from 'chai';\n\nit('a', () => {\n  expect(1).to.equal(1);\n});\n\nit('b', () => {\n  expect(2).to.equal(2);\n});\n",
                merged: "it('a', () => {\n  expect(1).toBe(1);\n});\n\nit('b', () => {\n  expect(2).to.equal(2);\n});\n",
                want: Err(Rejection::UnresolvedName),
            },
            // Control: theirs' new test doesn't use the name.
            Case {
                name: "removed import, other side adds no use of the now global name",
                lang: Language::TypeScript,
                base: "import { expect } from 'chai';\n\nit('a', () => {\n  expect(1).to.equal(1);\n});\n",
                ours: "it('a', () => {\n  expect(1).toBe(1);\n});\n",
                theirs: "import { expect } from 'chai';\n\nit('a', () => {\n  expect(1).to.equal(1);\n});\n\nit('b', () => {\n  return 2;\n});\n",
                merged: "it('a', () => {\n  expect(1).toBe(1);\n});\n\nit('b', () => {\n  return 2;\n});\n",
                want: Ok(()),
            },
            Case {
                name: "rename with its callers updated",
                lang: Language::Python,
                base: "def foo():\n    return 1\n\n\ndef main():\n    return foo()\n",
                ours: "def bar():\n    return 1\n\n\ndef main():\n    return bar()\n",
                theirs: "def foo():\n    return 1\n\n\ndef main():\n    return foo()\n\n\ndef other():\n    return 2\n",
                merged: "def bar():\n    return 1\n\n\ndef main():\n    return bar()\n\n\ndef other():\n    return 2\n",
                want: Ok(()),
            },
        ];
        for c in &cases {
            let got = check(c.lang, c.base, c.ours, c.theirs, c.merged);
            assert_eq!(got, c.want, "{}", c.name);
        }
    }

    #[test]
    fn class_closers_are_counted_per_class() {
        // Test suites split into cases (bead yonk-slg.63): each suite's
        // `})` closer follows its last case.
        let d = |n: &str| {
            format!("describe('{n}', function(){{\n  it('t', function(){{\n    {n};\n  }})\n}})\n")
        };
        let js = Language::JavaScript;
        let base = [d("a"), d("b"), d("c")].join("\n");
        // Both delete `c`, each adds another suite: four closers where
        // `o + t - b` counts three, and the result is sound.
        let ours = [d("a"), d("o"), d("b")].join("\n");
        let theirs = [d("a"), d("b"), d("t")].join("\n");
        let merged = [d("a"), d("o"), d("b"), d("t")].join("\n");
        assert_eq!(check(js, &base, &ours, &theirs, &merged), Ok(()));
        // A closer carried twice or lost no longer parses.
        let twice = merged.replacen("  })\n})\n", "  })\n})\n})\n", 1);
        assert_eq!(
            check(js, &base, &ours, &theirs, &twice),
            Err(Rejection::ParseError)
        );
        let lost = merged.replacen("  })\n})\n", "  })\n", 1);
        assert_eq!(
            check(js, &base, &ours, &theirs, &lost),
            Err(Rejection::ParseError)
        );
        // `o` lost its closer and `b` carries two (bead yonk-wj5x): the
        // brackets balance, the result parses, but `b` now nests in `o`.
        // Counted per class, `o` has two closers and `b` none.
        let lost_o = d("o").replacen("  })\n})\n", "  })\n", 1);
        let twice_b = d("b").replacen("  })\n})\n", "  })\n})\n})\n", 1);
        let renested = [d("a"), lost_o, twice_b, d("t")].join("\n");
        assert_eq!(
            check(js, &base, &ours, &theirs, &renested),
            Err(Rejection::MisplacedCode)
        );
    }

    #[test]
    fn closers_count_under_the_class_they_end() {
        let js = Language::JavaScript;
        let src = "x();\n\ndescribe('a', function(){\n  it('t', function(){\n  })\n})\n\nclass B {\n  m() {}\n}\n\nclass C {\n}\n\n// done\n";
        let entities = parse_entities(js, src).expect("parses");
        let mut got: Vec<_> = loose_lines(&entities, src).into_iter().collect();
        got.sort();
        let want = [
            ((String::new(), "// done"), 1),
            ((String::new(), "x();"), 1),
            (("B".to_owned(), "}"), 1),
            // A class without members holds its closer.
            (("C".to_owned(), "}"), 1),
            (("describe('a')".to_owned(), "})"), 1),
        ];
        assert_eq!(got, want);
    }

    #[test]
    fn names_can_only_go_missing_through_a_delete_rename_or_import_change() {
        let changes = |base: &str, ours: &str, theirs: &str| {
            let lang = Language::Python;
            let parse = |s| parse_entities(lang, s).unwrap();
            let (b, o, t) = (parse(base), parse(ours), parse(theirs));
            let src = Sources { base, ours, theirs };
            match_entities_with(&b, &o, &t, src, &MatchOptions::for_language(lang))
        };
        let base = "import os\n\n\ndef foo():\n    return 1\n";
        // Edits and additions: nothing removed, the checks are skipped.
        let edit = "import os\n\n\ndef foo():\n    return 2\n\n\ndef bar():\n    return 3\n";
        assert!(!removes_names(&changes(base, edit, base)));
        // A deleted function.
        assert!(removes_names(&changes(base, "import os\n", base)));
        // A changed import.
        let import = "import sys\n\n\ndef foo():\n    return 1\n";
        assert!(removes_names(&changes(base, base, import)));
    }

    /// Bead yonk-2py3: a clean merge that splits a line all three versions
    /// hold (a member's trailing comment moved onto a line of its own) is
    /// rejected, so the line merge decides.
    #[test]
    fn a_split_untouched_line_is_rejected() {
        let base = "class Block:\n    end: int  # comment\n\n\ndef f():\n    return 1\n";
        let ours = "class Block:\n    end: int  # comment\n\n\ndef f():\n    return 2\n";
        let theirs = "class Block:\n    end: int  # comment\n\n\ndef f():\n    return 1\n\n\ndef g():\n    return 3\n";
        let sound = "class Block:\n    end: int  # comment\n\n\ndef f():\n    return 2\n\n\ndef g():\n    return 3\n";
        let split = sound.replace("    end: int  # comment\n", "    end: int\n  # comment\n");
        let py = Language::Python;
        assert_eq!(check(py, base, ours, theirs, sound), Ok(()));
        assert_eq!(
            check(py, base, ours, theirs, &split),
            Err(Rejection::MisplacedCode)
        );
    }

    #[test]
    fn untouched_lines_kept_counts_lines_all_versions_hold() {
        let src = |base, ours, theirs| Sources { base, ours, theirs };
        // (base, ours, theirs, merged, want)
        let cases = [
            // A line all three hold, kept.
            ("a\nb\n", "a\nc\n", "a\nb\nd\n", "a\nc\nd\n", true),
            // ... lost or rewritten.
            (
                "a  # x\nb\n",
                "a  # x\nc\n",
                "a  # x\nb\nd\n",
                "a\n  # x\nc\nd\n",
                false,
            ),
            // Held twice by all three, once in the merge.
            ("x\nx\n", "x\nx\ny\n", "x\nx\nz\n", "x\ny\nz\n", false),
            // A line one side deletes may go.
            ("a\nb\n", "a\n", "a\nb\nc\n", "a\nc\n", true),
            // Blank lines don't count.
            ("a\n\nb\n", "a\n\nb\n", "a\n\nb\n", "a\nb\n", true),
            // Indentation counts: a reindented line is a different line.
            ("  a\n", "  a\n", "  a\n", "a\n", false),
        ];
        for (b, o, t, merged, want) in cases {
            assert_eq!(
                untouched_lines_kept(src(b, o, t), merged),
                want,
                "{merged:?}"
            );
        }
    }

    #[test]
    fn labels_are_stable() {
        let all = [
            Rejection::ParseError,
            Rejection::MisplacedCode,
            Rejection::DuplicateDefinition,
            Rejection::UnresolvedName,
        ];
        let labels: Vec<&str> = all.iter().map(|r| r.label()).collect();
        assert_eq!(
            labels,
            [
                "parse-error",
                "misplaced-code",
                "duplicate-definition",
                "unresolved-name"
            ]
        );
    }
}
