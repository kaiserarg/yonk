//! How alike each entity one side lost is to each it added, for the renames.
//!
//! A side that removed or moved hundreds of methods has hundreds of thousands
//! of such pairs, and almost none is a rename. So the lines of each text are
//! split and numbered once, and a pair whose line counts, or the lines the two
//! have in common in any order, rule out the threshold is never aligned line
//! by line. That changes no score: the pairs left out are below the threshold.

use super::{definition, identifier, lcs_len_by, rescoped, similarity};
use crate::Entity;
use std::collections::HashMap;

/// An entity that may be one end of a rename.
pub(super) struct Candidate<'a> {
    pub entity: &'a Entity,
    /// Its text as the pack normalises it.
    pub raw: String,
    /// `raw` with the entity's own name replaced (see [`super::normalize`]).
    pub norm: String,
}

/// A number for each different line, and for each different identifier.
#[derive(Default)]
struct Numbers<'t>(HashMap<&'t str, u32>);

impl<'t> Numbers<'t> {
    fn of(&mut self, s: &'t str) -> u32 {
        let next = self.0.len() as u32;
        *self.0.entry(s).or_insert(next)
    }
}

/// The lines of a [`Candidate`] as numbers, trimmed and without blank ones.
struct Lines {
    ident: u32,
    norm: Vec<u32>,
    /// `norm`, sorted.
    norm_bag: Vec<u32>,
    /// Whether the name stands in the text at all.
    named: bool,
    /// Each line as written and normalised, unless the two don't line up: a
    /// test's title can span lines, which its placeholder doesn't.
    written: Option<Written>,
}

struct Written {
    lines: Vec<[u32; 2]>,
    /// The lines as written, sorted.
    bag: Vec<u32>,
    /// How many lines hold the placeholder.
    marked: usize,
}

impl Lines {
    fn new<'t>(c: &'t Candidate, numbers: &mut Numbers<'t>) -> Self {
        let norm: Vec<u32> = c
            .norm
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty())
            .map(|l| numbers.of(l))
            .collect();
        let written = (c.raw.lines().count() == c.norm.lines().count()).then(|| {
            let mut marked = 0;
            let lines: Vec<[u32; 2]> = c
                .raw
                .lines()
                .zip(c.norm.lines())
                .map(|(raw, norm)| (raw.trim(), norm.trim()))
                .filter(|(raw, _)| !raw.is_empty())
                .map(|(raw, norm)| {
                    marked += usize::from(norm.contains('\u{0}'));
                    [numbers.of(raw), numbers.of(norm)]
                })
                .collect();
            Written {
                bag: sorted(lines.iter().map(|l| l[0]).collect()),
                lines,
                marked,
            }
        });
        Self {
            ident: numbers.of(identifier(&c.entity.name)),
            norm_bag: sorted(norm.clone()),
            norm,
            named: c.raw != c.norm,
            written,
        }
    }
}

/// The pairs of `base` and `side` that score at least `threshold`, as the
/// score and the two indices.
pub(super) fn pairs(
    base: &[Candidate],
    side: &[Candidate],
    threshold: f64,
) -> Vec<(f64, usize, usize)> {
    let mut numbers = Numbers::default();
    let was: Vec<Lines> = base.iter().map(|c| Lines::new(c, &mut numbers)).collect();
    let is: Vec<Lines> = side.iter().map(|c| Lines::new(c, &mut numbers)).collect();
    let mut out = Vec::new();
    for (b, (from, was)) in base.iter().zip(&was).enumerate() {
        for (s, (to, is)) in side.iter().zip(&is).enumerate() {
            if from.entity.kind != to.entity.kind {
                continue;
            }
            let score = normalised(was, is, threshold)
                .or_else(|| as_written(was, is, threshold))
                .or_else(|| {
                    // The identifiers first: it is the cheap half of `rescoped`.
                    let moved = was.ident == is.ident && rescoped(from.entity, to.entity);
                    let score = moved.then(|| {
                        similarity(&definition(&from.norm), &definition(&to.norm), threshold)
                    });
                    score.filter(|&s| s >= threshold)
                });
            if let Some(score) = score {
                out.push((score, b, s));
            }
        }
    }
    out
}

/// [`similarity`] of the normalised texts, if it reaches `threshold`.
fn normalised(a: &Lines, b: &Lines, threshold: f64) -> Option<f64> {
    let lens = [a.norm.len(), b.norm.len()];
    if lens == [0, 0] {
        return (1.0 >= threshold).then_some(1.0);
    }
    let reaches = |same: usize| reaches(same, lens, threshold);
    if a.norm == b.norm {
        return reaches(lens[0]);
    }
    reaches(lens[0].min(lens[1]))?;
    reaches(common(&a.norm_bag, &b.norm_bag))?;
    reaches(lcs_len_by(&a.norm, &b.norm, |x, y| x == y))
}

/// [`similarity`] where a line that is the same as written counts too, if it
/// reaches `threshold`. A rename may leave the old name in a line (`/** A. */`
/// above what is now `class B`): normalising replaces it on the old side only,
/// so the line nobody touched would read as edited. `None` also when no line
/// could differ that way, or the two forms don't line up.
fn as_written(a: &Lines, b: &Lines, threshold: f64) -> Option<f64> {
    if !a.named && !b.named {
        return None;
    }
    let (a, b) = (a.written.as_ref()?, b.written.as_ref()?);
    let lens = [a.lines.len(), b.lines.len()];
    if lens == [0, 0] {
        return None;
    }
    let reaches = |same: usize| reaches(same, lens, threshold);
    reaches(lens[0].min(lens[1]))?;
    // Two lines that are the same only when normalised both hold the placeholder.
    reaches(common(&a.bag, &b.bag) + a.marked.min(b.marked))?;
    reaches(lcs_len_by(&a.lines, &b.lines, |x, y| {
        x[0] == y[0] || x[1] == y[1]
    }))
}

/// The similarity of two texts of `lens` lines with `same` lines in common, if
/// it reaches `threshold`.
fn reaches(same: usize, lens: [usize; 2], threshold: f64) -> Option<f64> {
    let score = 2.0 * same as f64 / (lens[0] + lens[1]) as f64;
    (score >= threshold).then_some(score)
}

fn sorted(mut lines: Vec<u32>) -> Vec<u32> {
    lines.sort_unstable();
    lines
}

/// How many lines two sorted lists have in common, each as often as both do.
fn common(a: &[u32], b: &[u32]) -> usize {
    let (mut i, mut j, mut n) = (0, 0, 0);
    while i < a.len() && j < b.len() {
        let (x, y) = (a[i], b[j]);
        n += usize::from(x == y);
        i += usize::from(x <= y);
        j += usize::from(y <= x);
    }
    n
}

#[cfg(test)]
mod tests {
    use super::super::{normalize, normalize_test_call, LINES_COMPARED};
    use super::*;
    use crate::matching::{match_entities_with, Change, MatchOptions, Sources};
    use crate::parse::parse_entities;
    use crate::{EntityKind, Language};
    use proptest::prelude::*;

    /// [`as_written`] from the texts of one pair, in full.
    fn similarity_as_written(a: [&str; 2], b: [&str; 2], threshold: f64) -> f64 {
        fn lines([raw, norm]: [&str; 2]) -> Option<Vec<(&str, &str)>> {
            (raw.lines().count() == norm.lines().count()).then(|| {
                raw.lines()
                    .zip(norm.lines())
                    .map(|(raw, norm)| (raw.trim(), norm.trim()))
                    .filter(|(raw, _)| !raw.is_empty())
                    .collect()
            })
        }
        if a[0] == a[1] && b[0] == b[1] {
            return 0.0;
        }
        let (Some(a), Some(b)) = (lines(a), lines(b)) else {
            return 0.0;
        };
        let total = a.len() + b.len();
        if total == 0 || 2.0 * a.len().min(b.len()) as f64 / (total as f64) < threshold {
            return 0.0;
        }
        let same = |x: &(&str, &str), y: &(&str, &str)| x.0 == y.0 || x.1 == y.1;
        2.0 * lcs_len_by(&a, &b, same) as f64 / total as f64
    }

    /// What [`pairs`] has to answer: every pair scored in full.
    fn in_full(base: &[Candidate], side: &[Candidate], threshold: f64) -> Vec<(f64, usize, usize)> {
        let mut out = Vec::new();
        for (b, was) in base.iter().enumerate() {
            for (s, is) in side.iter().enumerate() {
                if was.entity.kind != is.entity.kind {
                    continue;
                }
                let mut score = similarity(&was.norm, &is.norm, threshold);
                if score < threshold {
                    let (was, is) = ([&*was.raw, &*was.norm], [&*is.raw, &*is.norm]);
                    score = similarity_as_written(was, is, threshold);
                }
                if score < threshold && rescoped(was.entity, is.entity) {
                    score = similarity(&definition(&was.norm), &definition(&is.norm), threshold);
                }
                if score >= threshold {
                    out.push((score, b, s));
                }
            }
        }
        out
    }

    fn entity((name, kind): (&str, EntityKind)) -> Entity {
        let mut all = parse_entities(Language::Python, "def f():\n    pass\n").unwrap();
        let mut e = all.remove(0);
        e.name = name.to_owned();
        e.kind = kind;
        e
    }

    const NAMES: [(&str, EntityKind); 7] = [
        ("foo", EntityKind::Function),
        ("bar", EntityKind::Function),
        ("if (DEBUG)/foo", EntityKind::Function),
        ("C.foo", EntityKind::Method),
        ("C.bar#2", EntityKind::Method),
        ("describe('foo\nbar')", EntityKind::Class),
        ("bar", EntityKind::Class),
    ];

    const LINES: [&str; 12] = [
        "foo()\n",
        "  foo()\r\n",
        "bar()\n",
        "// foo and bar\n",
        "export function foo() {\n",
        "export function bar() {\n",
        "describe('foo\nbar', () => {\n",
        "if (DEBUG) {\n",
        "}\n",
        "}\n\n",
        "  return 1;\n",
        "\u{0}()\n",
    ];

    fn sides() -> impl Strategy<Value = Vec<(usize, Vec<usize>)>> {
        let lines = prop::collection::vec(0..LINES.len(), 0..7);
        prop::collection::vec((0..NAMES.len(), lines), 1..6)
    }

    proptest! {
        #[test]
        fn a_pair_left_out_is_below_the_threshold(
            base in sides(),
            side in sides(),
            threshold in prop::sample::select(vec![0.2, 0.5, 0.6, 0.8, 1.0]),
        ) {
            let entities = NAMES.map(entity);
            let candidates = |of: &[(usize, Vec<usize>)]| -> Vec<Candidate> {
                of.iter()
                    .map(|(name, lines)| {
                        let entity = &entities[*name];
                        let raw: String = lines.iter().map(|&l| LINES[l]).collect();
                        let norm = normalize_test_call(normalize(&raw, &entity.name), &entity.name);
                        Candidate { entity, raw, norm }
                    })
                    .collect()
            };
            let (base, side) = (candidates(&base), candidates(&side));
            prop_assert_eq!(pairs(&base, &side, threshold), in_full(&base, &side, threshold));
        }
    }

    /// dotnet/efcore 0103866b680b and 4b0f83050c69, QueryBugsTest.cs: one side
    /// removed hundreds of tests and added as many, and the merge took 14
    /// seconds to align each one removed with each one added.
    #[test]
    fn many_methods_replaced_are_not_aligned_pair_by_pair() {
        const METHODS: usize = 120;
        let file = |name: &str, renamed: &str| {
            let mut out = String::from("class Tests:\n");
            for i in 0..METHODS {
                let (name, what) = if i == 7 {
                    (renamed, "kept")
                } else {
                    (name, name)
                };
                out.push_str(&format!("    def {name}_{i}(self):\n"));
                out.push_str("        with self.context() as context:\n");
                for line in 0..10 {
                    out.push_str(&format!("            context.{what}({i}, {line})\n"));
                }
                out.push_str("            context.save()\n\n");
            }
            out
        };
        let (base, ours) = (file("old", "before"), file("new", "after"));
        let parse = |s: &str| parse_entities(Language::Python, s).unwrap();
        let (b, o) = (parse(&base), parse(&ours));
        let src = Sources {
            base: &base,
            ours: &ours,
            theirs: &base,
        };
        LINES_COMPARED.set(0);
        let opts = MatchOptions::for_language(Language::Python);
        let out = match_entities_with(&b, &o, &b, src, &opts);
        let renamed: Vec<_> = out
            .iter()
            .filter(|c| matches!(c.ours.change, Change::Renamed { .. }))
            .map(|c| c.name.as_str())
            .collect();
        assert_eq!(renamed, ["Tests.after_7"]);
        // Without the bounds it is nearly five million.
        let compared = LINES_COMPARED.get();
        assert!(compared < 5_000, "{compared} lines compared");
    }
}
