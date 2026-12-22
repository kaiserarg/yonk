//! Repeated top-level statements merged as units, keyed by order within
//! their group: `app.use(logger)` and `app.use(router)` are `app.use(…)#1`
//! and `app.use(…)#2`, two `app.get('/x', ...)` routes are
//! `app.get('/x')#1` and `#2` ([`crate::parse::parse_for_merge`]).
//!
//! Folded into the unit before them (as they were), an edit on one side and
//! a delete or rename of that unit on the other conflicted on the whole unit.
//! As units of their own they merge on their own.
//!
//! Pairing by order is only right while no side added, deleted or
//! reordered a member of the group: after that, `#2` on one side is another
//! statement than `#2` in base, and an unpaired delete could silently keep a
//! statement or drop the wrong one. So a group stays split only when every
//! version has the same number of members and no member's text sits at
//! another position on a side ([`unstable`]); otherwise [`fold`] turns its
//! members back into the code between units, exactly where the plain parse
//! leaves them. The merge's duplicate-key guards (a `#n` unit added,
//! deleted, moved, or any reorder) then still apply to the groups kept; when
//! they would fall back, the merge first retries with every group folded.

use super::family;
use crate::{Entity, EntityKind};
use std::collections::{HashMap, HashSet};

/// Whether `e` is a statement numbered within its group.
pub(super) fn grouped(e: &Entity) -> bool {
    e.kind == EntityKind::Statement && family(&e.name).len() != e.name.len()
}

/// The groups (by key, without the `#n`) that can't be paired by order:
/// their member count differs between versions, or a side has a base
/// member at another position: its text unchanged, or edited but closer to
/// that other base member than to the one at its own position (see
/// [`closer_elsewhere`]).
pub(super) fn unstable<'a>(versions: [(&'a [Entity], &'a str); 3]) -> HashSet<&'a str> {
    let members = |(v, src): (&'a [Entity], &'a str)| {
        let mut out: HashMap<&'a str, Vec<&'a str>> = HashMap::new();
        for e in v.iter().filter(|e| grouped(e)) {
            out.entry(family(&e.name))
                .or_default()
                .push(src.get(e.span.clone()).unwrap_or_default());
        }
        out
    };
    let [b, o, t] = versions.map(members);
    let none = Vec::new();
    let mut out = HashSet::new();
    for &key in b.keys().chain(o.keys()).chain(t.keys()) {
        let [bm, om, tm] = [&b, &o, &t].map(|m| m.get(key).unwrap_or(&none));
        let shifted = |side: &Vec<&str>| {
            side.iter().enumerate().any(|(j, s)| {
                bm.iter().enumerate().any(|(i, base)| i != j && base == s)
                    || closer_elsewhere(bm, j, s)
            })
        };
        if bm.len() != om.len() || bm.len() != tm.len() || shifted(om) || shifted(tm) {
            out.insert(key);
        }
    }
    out
}

/// Whether `side`, the member at position `j` on a side, edited, is a base
/// member other than base's `j`th, moved here: it shares more code lines
/// (trimmed, blank ones left out, counted with repeats) with that one than
/// with base's `j`th (bead yonk-tg5t). A side that swapped two members and
/// edited both has neither's text anywhere in base, yet pairing by order
/// would merge the other side's edit of one into the other. Folding is
/// always safe (the members merge as plain code, as before), so any doubt
/// counts as a shift; only a tie keeps the pairing.
fn closer_elsewhere(bm: &[&str], j: usize, side: &str) -> bool {
    let Some(&own) = bm.get(j) else {
        return false;
    };
    if own == side {
        return false;
    }
    fn lines(s: &str) -> HashMap<&str, usize> {
        let mut m = HashMap::new();
        for l in s.lines().map(str::trim).filter(|l| !l.is_empty()) {
            *m.entry(l).or_insert(0) += 1;
        }
        m
    }
    let have = lines(side);
    let shared = |base: &str| -> usize {
        lines(base)
            .iter()
            .map(|(l, n)| (*n).min(have.get(l).copied().unwrap_or(0)))
            .sum()
    };
    let here = shared(own);
    bm.iter()
        .enumerate()
        .any(|(i, base)| i != j && shared(base) > here)
}

/// `entities` with each statement that `fold` picks turned back into code
/// between units: an interstitial, joined with the interstitials around it.
/// That includes a member its version has only once: a string-keyed call
/// (`app.get('/x', a)`) is numbered only where it repeats, and left as a unit
/// of its own where the others fold it would be merged against nothing (an
/// edit dropped by a delete, or a deleted statement brought back).
pub(super) fn fold(entities: Vec<Entity>, fold: impl Fn(&Entity) -> bool) -> Vec<Entity> {
    let folds = |e: &Entity| e.kind == EntityKind::Statement && fold(e);
    if !entities.iter().any(folds) {
        return entities;
    }
    let mut out: Vec<Entity> = Vec::with_capacity(entities.len());
    for mut e in entities {
        if folds(&e) {
            e.kind = EntityKind::Interstitial;
        }
        match out.last_mut() {
            Some(prev)
                if prev.kind == EntityKind::Interstitial
                    && e.kind == EntityKind::Interstitial
                    && prev.span.end == e.span.start =>
            {
                prev.span.end = e.span.end;
            }
            _ => out.push(e),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ent(kind: EntityKind, name: &str, span: std::ops::Range<usize>) -> Entity {
        Entity {
            kind,
            name: name.into(),
            span,
        }
    }

    #[test]
    fn unstable_groups_change_count_or_shift() {
        // Each version: its group members' texts, in order.
        let render = |texts: &[&str]| -> (Vec<Entity>, String) {
            let mut src = String::new();
            let mut v = Vec::new();
            for (k, t) in texts.iter().enumerate() {
                let start = src.len();
                src.push_str(t);
                v.push(ent(
                    EntityKind::Statement,
                    &format!("app.use(…)#{}", k + 1),
                    start..src.len(),
                ));
            }
            (v, src)
        };
        let base = ["a\n", "c\n"];
        // (ours, theirs, unstable)
        let cases: &[(&[&str], &[&str], bool)] = &[
            (&base, &base, false),
            // Edits in place.
            (&["a2\n", "c\n"], &["a\n", "c2\n"], false),
            (&["d\n", "c\n"], &base, false),
            // Added or deleted.
            (&["a\n", "b\n", "c\n"], &base, true),
            (&["c\n"], &base, true),
            (&["a\n"], &["c\n"], true),
            // Shifted: deleted one and added one, or swapped.
            (&["c\n", "d\n"], &base, true),
            (&base, &["c\n", "a\n"], true),
        ];
        let (b, bs) = render(&base);
        for (k, (o, t, want)) in cases.iter().enumerate() {
            let (o, os) = render(o);
            let (t, ts) = render(t);
            let got = unstable([(&b, &bs), (&o, &os), (&t, &ts)]);
            assert_eq!(got.contains("app.use(…)"), *want, "case {k}");
        }
    }

    /// A side swapped two members and edited both: neither's text is
    /// anywhere in base, but each is closer to the other's base position
    /// (bead yonk-tg5t). Edits in place, and members alike in everything
    /// but their body, stay paired.
    #[test]
    fn swapped_and_edited_members_are_unstable() {
        let render = |texts: &[&str]| -> (Vec<Entity>, String) {
            let mut src = String::new();
            let mut v = Vec::new();
            for (k, t) in texts.iter().enumerate() {
                let start = src.len();
                src.push_str(t);
                v.push(ent(
                    EntityKind::Statement,
                    &format!("app.use(…)#{}", k + 1),
                    start..src.len(),
                ));
            }
            (v, src)
        };
        let f =
            "app.use(function f(x) {\n  x = x + 1\n  x = x + 1\n  const a = 4;\n  return x;\n});\n";
        let g = "app.use(function g(x) {\n  const b = 5;\n  return x;\n});\n";
        let f2 = "app.use(function f(x) {\n  const c = 7;\n  x = x + 1\n  x = x + 1\n  const a = 4;\n  return x;\n});\n";
        let g2 = "app.use(function g(x) {\n  x = x + 1\n  const b = 5;\n  return x;\n});\n";
        let anon = |body: &str| format!("app.use(function (req, res) {{\n  {body}\n}});\n");
        let (a1, a2, a3) = (anon("one();"), anon("two();"), anon("three();"));
        let base = [f, g];
        // (base, ours, theirs, unstable)
        type Case<'a> = (&'a [&'a str], &'a [&'a str], &'a [&'a str], bool);
        let cases: &[Case] = &[
            // Swapped, both edited.
            (&base, &[g2, f2], &base, true),
            // Edited in place.
            (&base, &[f2, g2], &[f, g2], false),
            // Anonymous handlers alike but for one line: an edit in place.
            (&[&a1, &a2], &[&a3, &a2], &[&a1, &a2], false),
        ];
        for (k, (b, o, t, want)) in cases.iter().enumerate() {
            let (b, bs) = render(b);
            let (o, os) = render(o);
            let (t, ts) = render(t);
            let got = unstable([(&b, &bs), (&o, &os), (&t, &ts)]);
            assert_eq!(got.contains("app.use(…)"), *want, "case {k}");
        }
    }

    #[test]
    fn closer_elsewhere_needs_strictly_more_shared_lines() {
        let base = ["a\nb\n", "c\nd\n"];
        // Unchanged, or no closer to the other: stays.
        assert!(!closer_elsewhere(&base, 0, "a\nb\n"));
        assert!(!closer_elsewhere(&base, 0, "a\nd\n"));
        assert!(!closer_elsewhere(&base, 0, "x\n"));
        // Closer to the other member.
        assert!(closer_elsewhere(&base, 0, "c\nd\ne\n"));
        // No base member at that position (an addition): not this test's.
        assert!(!closer_elsewhere(&base, 2, "c\nd\n"));
    }

    #[test]
    fn the_merge_parse_numbers_groups_and_the_plain_parse_leaves_them_out() {
        use crate::parse::{parse_entities, parse_for_merge};
        use crate::Language;
        // (language, source, the merge parse's statement keys)
        let cases: &[(Language, &str, &[&str])] = &[
            (
                Language::JavaScript,
                "app.use(logger);\napp.get('/a', one);\napp.use(router);\napp.get('/a', two);\napp.get('/b', three);\n",
                &["app.use(…)#1", "app.get('/a')#1", "app.use(…)#2", "app.get('/a')#2", "app.get('/b')"],
            ),
            (
                Language::TypeScript,
                "app.use(`/x/${y}`, h);\n",
                &["app.use(…)#1"],
            ),
            (
                Language::Python,
                "app.register_blueprint(bp)\nwarnings.filterwarnings(\"ignore\")\n",
                &["app.register_blueprint(…)#1", "warnings.filterwarnings('ignore')"],
            ),
        ];
        let statements = |v: &[Entity]| -> Vec<String> {
            v.iter()
                .filter(|e| e.kind == EntityKind::Statement)
                .map(|e| e.name.clone())
                .collect()
        };
        for &(lang, src, want) in cases {
            let (parsed, merge) = parse_for_merge(lang, src).unwrap();
            assert_eq!(statements(&merge), want, "{src}");
            // The plain parse keeps only the unique, string-keyed ones, and
            // the merge's single parse hands it back too.
            assert_eq!(parsed.entities, parse_entities(lang, src).unwrap());
            let plain = statements(&parsed.entities);
            let unique: Vec<&str> = want.iter().copied().filter(|k| !k.contains('#')).collect();
            assert_eq!(plain, unique, "{src}");
            // Both tile the file.
            let joined: String = merge.iter().map(|e| &src[e.span.clone()]).collect();
            assert_eq!(joined, src);
        }
    }

    #[test]
    fn fold_joins_the_interstitials_around() {
        let v = vec![
            ent(EntityKind::Function, "f", 0..5),
            ent(EntityKind::Interstitial, "f|x", 5..6),
            ent(EntityKind::Statement, "app.use(…)#1", 6..10),
            ent(EntityKind::Interstitial, "x|y", 10..11),
            ent(EntityKind::Statement, "app.get('/')", 11..15),
            ent(EntityKind::Statement, "app.use(…)#2", 15..20),
            ent(EntityKind::Function, "g", 20..25),
        ];
        let folded = fold(v.clone(), |e| e.name != "app.get('/')");
        assert_eq!(
            folded,
            vec![
                ent(EntityKind::Function, "f", 0..5),
                ent(EntityKind::Interstitial, "f|x", 5..11),
                ent(EntityKind::Statement, "app.get('/')", 11..15),
                ent(EntityKind::Interstitial, "app.use(…)#2", 15..20),
                ent(EntityKind::Function, "g", 20..25),
            ]
        );
        assert_eq!(fold(v.clone(), |_| false), v);
        // A member numbered nowhere (once in this version) folds too.
        let once = fold(v.clone(), |e| e.name == "app.get('/')");
        assert_eq!(once[3], ent(EntityKind::Interstitial, "x|y", 10..15));
    }
}

#[cfg(test)]
mod merge_tests {
    use crate::merge::{merge_files_report, MergeStrategy};
    use crate::{MergeOptions, MergeOutcome};
    use std::path::Path;

    fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> (MergeOutcome, MergeStrategy) {
        let r = merge_files_report(
            Path::new(path),
            base,
            ours,
            theirs,
            &MergeOptions::default(),
        )
        .expect("never errors");
        (r.outcome, r.strategy)
    }

    const APP: &str = "function f() {\n  return 1;\n}\napp.use(logger);\napp.use(router);\n\nfunction g() {\n  return 2;\n}\n";

    #[test]
    fn an_edited_statement_merges_past_a_deleted_or_renamed_neighbour() {
        let delete_f = APP.replace("function f() {\n  return 1;\n}\n", "");
        let rename_f = APP.replace("function f()", "function h()");
        let edit = APP.replace("app.use(router)", "app.use(router, opts)");
        // (ours, theirs, expected)
        let cases = [
            (
                &edit,
                &delete_f,
                delete_f.replace("app.use(router)", "app.use(router, opts)"),
            ),
            (
                &edit,
                &rename_f,
                rename_f.replace("app.use(router)", "app.use(router, opts)"),
            ),
        ];
        for (k, (ours, theirs, want)) in cases.into_iter().enumerate() {
            for (o, t) in [(ours, theirs), (theirs, ours)] {
                let (got, strategy) = merge("app.js", APP, o, t);
                assert_eq!(got, MergeOutcome::Clean(want.clone()), "case {k}");
                assert_eq!(strategy, MergeStrategy::Entity, "case {k}");
            }
        }
        // Python: `app.register_blueprint(bp)` the same way.
        let py = "def f():\n    return 1\napp.register_blueprint(a)\napp.register_blueprint(b)\n\n\ndef g():\n    return 2\n";
        let ours = py.replace("blueprint(b)", "blueprint(b, url_prefix=\"/b\")");
        let theirs = py.replace("def f():\n    return 1\n", "");
        let (got, _) = merge("app.py", py, &ours, &theirs);
        assert_eq!(
            got,
            MergeOutcome::Clean(theirs.replace("blueprint(b)", "blueprint(b, url_prefix=\"/b\")"))
        );
    }

    #[test]
    fn group_changes_are_never_merged_wrongly() {
        let base = "app.use(a);\napp.use(c);\n\nfunction g() {}\n";
        // (ours, theirs, the only clean result allowed; None: must conflict)
        let cases: [(&str, &str, Option<&str>); 7] = [
            // Each side deletes a different one: both go.
            (
                "app.use(c);\n\nfunction g() {}\n",
                "app.use(a);\n\nfunction g() {}\n",
                Some("\nfunction g() {}\n"),
            ),
            // One inserts, the other edits: all three changes kept.
            (
                "app.use(a);\napp.use(b);\napp.use(c);\n\nfunction g() {}\n",
                "app.use(a);\napp.use(c2);\n\nfunction g() {}\n",
                Some("app.use(a);\napp.use(b);\napp.use(c2);\n\nfunction g() {}\n"),
            ),
            // One swaps them, the other edits one.
            (
                "app.use(c);\napp.use(a);\n\nfunction g() {}\n",
                "app.use(a2);\napp.use(c);\n\nfunction g() {}\n",
                None,
            ),
            // Both edit the same one differently.
            (
                "app.use(a1);\napp.use(c);\n\nfunction g() {}\n",
                "app.use(a2);\napp.use(c);\n\nfunction g() {}\n",
                None,
            ),
            // One deletes it, the other edits it.
            (
                "app.use(c);\n\nfunction g() {}\n",
                "app.use(a2);\napp.use(c);\n\nfunction g() {}\n",
                None,
            ),
            // Deleted one and added one (same count), the other edits.
            (
                "app.use(c);\napp.use(d);\n\nfunction g() {}\n",
                "app.use(a);\napp.use(c2);\n\nfunction g() {}\n",
                None,
            ),
            // Both append a different one.
            (
                "app.use(a);\napp.use(c);\napp.use(d);\n\nfunction g() {}\n",
                "app.use(a);\napp.use(c);\napp.use(e);\n\nfunction g() {}\n",
                None,
            ),
        ];
        for (k, (ours, theirs, allowed)) in cases.into_iter().enumerate() {
            for (o, t) in [(ours, theirs), (theirs, ours)] {
                match (merge("app.js", base, o, t).0, allowed) {
                    (MergeOutcome::Conflict { .. }, _) => {}
                    (MergeOutcome::Clean(m), Some(want)) => assert_eq!(m, want, "case {k}"),
                    (MergeOutcome::Clean(m), None) => panic!("case {k}: false clean merge {m:?}"),
                }
            }
        }
    }

    /// A string-keyed call is numbered only where it repeats: once, it is a
    /// plain unit. In a group whose count changed, that unit must fold too,
    /// or one version keeps a unit the others folded into the code around.
    #[test]
    fn a_group_of_one_folds_with_its_group() {
        let f = "function f() {\n  return 1;\n}\n";
        let g = "function g() {\n  return 2;\n}\n";
        let get = |h: &str| format!("app.get('/x', {h});\n");
        let (a, a2, b) = (get("a"), get("a2"), get("b"));
        // Edit against delete.
        let base = format!("{f}{a}{g}");
        let ours = format!("{f}{a2}{b}{g}");
        let theirs = format!("{f}{g}");
        for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
            let got = merge("app.js", &base, o, t).0;
            assert!(got.conflicts() > 0, "false clean merge {:?}", got.text());
        }
        // A deleted member must not come back.
        let base = format!("{f}{a}{g}{b}");
        let ours = format!("{f}{g}");
        let theirs = format!("{f}{a}{g}");
        for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
            if let MergeOutcome::Clean(m) = merge("app.js", &base, o, t).0 {
                assert!(!m.contains(a.trim_end()), "deleted member is back {m:?}");
            }
        }
    }

    /// A file of functions, each followed by an `app.use(...)` line. Each
    /// side keeps, edits or deletes each function and keeps or edits each
    /// statement. A clean merge must hold exactly every change; a function
    /// deleted against an edit, or the same line edited two ways, must
    /// conflict.
    mod by_order {
        use super::*;
        use proptest::prelude::*;
        use proptest::test_runner::{Config, RngSeed, TestRunner};

        /// 0 keep, 1 edit, 2 delete (functions only).
        type Sides = Vec<(u8, u8, u8, u8)>;

        fn render(
            n: usize,
            f: impl Fn(usize) -> Option<String>,
            s: impl Fn(usize) -> String,
        ) -> String {
            let mut out = Vec::new();
            for k in 0..n {
                let mut block = String::new();
                if let Some(body) = f(k) {
                    block.push_str(&format!("function f{k}() {{\n  return {body};\n}}\n"));
                }
                block.push_str(&format!("app.use({});\n", s(k)));
                out.push(block);
            }
            out.join("\n")
        }

        fn check(sides: &Sides) -> Result<bool, TestCaseError> {
            let n = sides.len();
            let fun = |k: usize, op: u8, tag: &str| match op {
                0 => Some(format!("{k}")),
                1 => Some(format!("{k}{tag}")),
                _ => None,
            };
            let stmt = |k: usize, op: u8, tag: &str| match op {
                0 => format!("m{k}"),
                _ => format!("m{k}{tag}"),
            };
            let base = render(n, |k| fun(k, 0, ""), |k| stmt(k, 0, ""));
            let ours = render(n, |k| fun(k, sides[k].0, "o"), |k| stmt(k, sides[k].1, "o"));
            let theirs = render(n, |k| fun(k, sides[k].2, "t"), |k| stmt(k, sides[k].3, "t"));
            let must_conflict = sides.iter().any(|&(fo, so, ft, st)| {
                (fo != 0 && ft != 0 && (fo, ft) != (2, 2)) || (so == 1 && st == 1)
            });
            let pick = |o: u8, t: u8| if o != 0 { (o, "o") } else { (t, "t") };
            let want = render(
                n,
                |k| {
                    let (op, tag) = pick(sides[k].0, sides[k].2);
                    fun(k, op, tag)
                },
                |k| {
                    let (op, tag) = pick(sides[k].1.min(1), sides[k].3.min(1));
                    stmt(k, op, tag)
                },
            );
            let (got, strategy) = merge("app.js", &base, &ours, &theirs);
            let entity_clean = strategy == MergeStrategy::Entity && got.conflicts() == 0;
            let ctx = format!("--- base\n{base}--- ours\n{ours}--- theirs\n{theirs}");
            match got {
                MergeOutcome::Clean(m) => {
                    prop_assert!(!must_conflict, "false clean merge\n{ctx}--- result\n{m}");
                    let lines = |s: &str| {
                        s.lines()
                            .filter(|l| !l.trim().is_empty())
                            .map(str::to_owned)
                            .collect::<Vec<_>>()
                    };
                    prop_assert_eq!(lines(&m), lines(&want), "\n{}--- result\n{}", ctx, m);
                }
                MergeOutcome::Conflict { .. } => {}
            }
            Ok(entity_clean)
        }

        #[test]
        fn statements_next_to_changed_functions_merge_exactly() {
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
            let side = (0u8..3, 0u8..2, 0u8..3, 0u8..2);
            let cases = config.cases;
            let mut runner = TestRunner::new(config);
            let clean = std::cell::Cell::new(0u32);
            let result = runner.run(&proptest::collection::vec(side, 1..6), |s| {
                clean.set(clean.get() + u32::from(check(&s)?));
                Ok(())
            });
            if let Err(e) = result {
                panic!("{e}");
            }
            // Not vacuous: the entity merge itself comes out clean (most
            // other cases are git-identical merges or must conflict).
            assert!(
                clean.get() >= cases / 50,
                "{} clean entity merges",
                clean.get()
            );
        }
    }
}
