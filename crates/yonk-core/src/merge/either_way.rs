//! One answer, whichever side is ours.
//!
//! The units are laid out in one side's order, with the other side's additions
//! after their nearest anchor. So the merge can find no safe place for a unit
//! with ours and theirs one way round, and find one the other way round:
//!
//! ```py
//! def dec(self):
//!     self.count -= 1  # ours edits this line
//! def added():  # theirs adds this function
//!     return 1
//! ```
//!
//! When it finds none ([`unplaced`]), the merge with the sides swapped is asked
//! too, and decides if it could place them all: its clean result, which passed
//! every check, stands, and so does its conflict where git's line merge is
//! clean. When neither way places them, the merge is clean only if both are.
//!
//! The second merge is left out of a file with very many entities
//! ([`MAX_ENTITIES`]), which can so still be clean one way round and conflict
//! the other way.

use super::{
    bump, merge_with_empty_ends, refused, with_bump_policy, Entity, EntityCounts, FallbackReason,
    MergeError, MergeOptions, MergeOutcome, MergeReport, MergeStrategy, Parsed, Sources,
};
use crate::provenance::{Decision, Trace};
use crate::structured::bump::Side;
use crate::validate::Rejection;
use crate::Language;

/// The most entities that the three versions may have together for the second
/// merge. It costs as much again as the first, without the parsing, and that
/// grows faster than the number of entities: a generated `types.d.ts` with
/// 17,000 took 12 seconds more, one with 10,000 took one second. Over 7,428
/// files from real merges, nothing else had more than 2,700. Entities tell
/// more than bytes do: tests of 1.9 MB have fewer than declarations of 0.6 MB.
/// Above this, whether the merge is clean can depend on which side is ours, as
/// a merge driver must not double such a wait: the conflict is the safe answer.
const MAX_ENTITIES: usize = 5_000;

/// Whether the merge left the file to git's line merge because it could not
/// tell where its units go.
fn unplaced(r: &MergeReport) -> bool {
    matches!(
        r.strategy,
        MergeStrategy::Line(
            FallbackReason::Ambiguous
                | FallbackReason::InvalidResult(Rejection::MisplacedCode | Rejection::ParseError)
        )
    )
}

fn clean(r: &MergeReport) -> bool {
    matches!(r.outcome, MergeOutcome::Clean(_))
}

/// [`merge_with_empty_ends`], with the same answer when the sides are swapped,
/// unless the versions have more than [`MAX_ENTITIES`].
pub(super) fn merge(
    lang: Language,
    src: Sources,
    parses: [&Parsed; 3],
    grouped: [Vec<Entity>; 3],
    opts: &MergeOptions,
    mut trace: Option<&mut Trace>,
) -> Result<MergeReport, MergeError> {
    if grouped.iter().map(Vec::len).sum::<usize>() > MAX_ENTITIES {
        return merge_with_empty_ends(lang, src, parses, Some(grouped), opts, trace);
    }
    let again = grouped.clone();
    let traced = trace.as_deref_mut();
    let own = merge_with_empty_ends(lang, src, parses, Some(grouped), opts, traced)?;
    if !unplaced(&own) {
        return Ok(own);
    }
    let swapped = Sources {
        base: src.base,
        ours: src.theirs,
        theirs: src.ours,
    };
    let [b, o, t] = again;
    let mut turned = trace.is_some().then(Trace::default);
    // The bumps of a result that is not taken are not the caller's to report.
    let (other, bumps) = with_bump_policy(bump::policy(), || {
        merge_with_empty_ends(
            lang,
            swapped,
            [parses[0], parses[2], parses[1]],
            Some([b, t, o]),
            opts,
            turned.as_mut(),
        )
    });
    let other = other?;
    match (clean(&own), clean(&other)) {
        (false, true) if !unplaced(&other) => {
            for b in bumps {
                let taken = match b.taken {
                    Side::Ours => Side::Theirs,
                    Side::Theirs => Side::Ours,
                };
                bump::record(&b.key, &b.theirs, &b.ours, taken);
            }
            if let (Some(trace), Some(turned)) = (trace, turned) {
                *trace = turn(turned);
            }
            Ok(MergeReport {
                entities: other.entities.map(|n| EntityCounts {
                    ours: n.theirs,
                    theirs: n.ours,
                    ..n
                }),
                ..other
            })
        }
        (true, false) => Ok(refused(src, &opts.line, own, trace)),
        _ => Ok(own),
    }
}

/// `trace` of the swapped merge, told from this side.
fn turn(mut trace: Trace) -> Trace {
    for e in &mut trace.entities {
        std::mem::swap(&mut e.ours, &mut e.theirs);
        e.decision = match e.decision {
            Decision::Ours => Decision::Theirs,
            Decision::Theirs => Decision::Ours,
            same => same,
        };
    }
    trace
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::merge::merge_files_traced;
    use crate::provenance::EntityProvenance;
    use std::path::Path;

    const PY: &str = "class Counter:\n    def inc(self):\n        self.count += 1\n\n    def dec(self):\n        self.count -= 1\n\n    def reset(self):\n        self.count = 0\n";
    const JAVA: &str = "package shop;\n\npublic class Cart {\n    private int items = 0;\n\n    public int count() {\n        return items;\n    }\n\n    public int subtotal(int price) {\n        return items * price;\n    }\n}\n";
    const JS: &str = "const express = require('../');\n\ndescribe('res', function(){\n  describe('.send(body)', function(){\n    it('should send a string', function(done){\n      done();\n    })\n  })\n\n  describe('.status(code)', function(){\n    it('should set status', function(){\n      ok();\n    })\n  })\n})\n";
    const RS: &str = "/// Options for one merge.\n#[derive(Debug, Default)]\npub struct Options {\n    /// Conflict marker length.\n    pub marker_size: usize,\n}\n\nimpl Options {\n    pub fn new() -> Self {\n        Self::default()\n    }\n}\n";
    const TS: &str = "import { x } from \"./x\";\n\nif (FLAG) {\n  function f0(a: number) {\n    return a * x;\n  }\n}\n";

    /// `text` with each `from` (there once) replaced.
    fn with(text: &str, edits: &[(&str, &str)]) -> String {
        edits.iter().fold(text.to_owned(), |t, (from, to)| {
            assert_eq!(t.matches(from).count(), 1, "{from:?} in {t}");
            t.replacen(from, to, 1)
        })
    }

    fn traced(path: &str, base: &str, ours: &str, theirs: &str) -> (MergeReport, Trace) {
        let (opts, mut trace) = (MergeOptions::default(), Trace::default());
        let trace_to = Some(&mut trace);
        let r = merge_files_traced(Path::new(path), base, ours, theirs, &opts, trace_to).unwrap();
        (r, trace)
    }

    /// One side's edits, as `with` takes them.
    type Edits = &'static [(&'static str, &'static str)];

    #[test]
    fn swapping_the_sides_keeps_the_answer() {
        // The file, each side's edits, and whether the merge is clean: then it
        // holds both sides' edits and nothing else.
        let cases: &[(&str, &str, Edits, Edits, bool)] = &[
            // A function above a class whose header the other side renames.
            (
                "res.js",
                JS,
                &[(
                    "describe('res'",
                    "function added() {\n  return 1;\n}\ndescribe('res'",
                )],
                &[("'res'", "'response'")],
                true,
            ),
            // A renamed class and a deleted first field.
            (
                "Cart.java",
                JAVA,
                &[("class Cart", "class Basket")],
                &[("    private int items = 0;\n", "")],
                true,
            ),
            // A function right below the line that the other side edits.
            (
                "counter.py",
                PY,
                &[(
                    "self.count -= 1\n",
                    "self.count -= 1\ndef added():\n    return 1\n\n",
                )],
                &[("self.count -= 1", "self.total -= 1")],
                true,
            ),
            // A doc comment and the name of its struct.
            (
                "options.rs",
                RS,
                &[("Options for one", "Settings for one")],
                &[("pub struct Options", "pub struct Settings")],
                true,
            ),
            // A function below a deleted import.
            (
                "flag.ts",
                TS,
                &[("import { x } from \"./x\";\n", "")],
                &[(
                    "\"./x\";\n",
                    "\"./x\";\nfunction added() {\n  return 1;\n}\n",
                )],
                true,
            ),
            // A function that takes the class's other members out of it, while
            // the other side renames the first of them: git's line merge is
            // clean, and one way round the units show the clash.
            (
                "counter.py",
                PY,
                &[(
                    "    def dec(self)",
                    "def added():\n    return 1\n\n\n    def dec(self)",
                )],
                &[("def dec(self)", "def decrement(self)")],
                false,
            ),
        ];
        for (path, base, ours, theirs, clean) in cases {
            let both = match *clean {
                // The deleted import is part of theirs' edit there.
                true if *path == "flag.ts" => with(
                    base,
                    &[(
                        "import { x } from \"./x\";\n",
                        "function added() {\n  return 1;\n}\n",
                    )],
                ),
                true if *path == "counter.py" => with(
                    base,
                    &[(
                        "self.count -= 1\n",
                        "self.total -= 1\ndef added():\n    return 1\n\n",
                    )],
                ),
                true => with(&with(base, ours), theirs),
                false => String::new(),
            };
            let (ours, theirs) = (with(base, ours), with(base, theirs));
            for (ours, theirs) in [(&ours, &theirs), (&theirs, &ours)] {
                let (r, _) = traced(path, base, ours, theirs);
                match &r.outcome {
                    MergeOutcome::Clean(text) => {
                        assert!(clean, "{path} is clean: {text}");
                        assert_eq!(*text, both, "{path}");
                    }
                    MergeOutcome::Conflict { merged, .. } => {
                        assert!(!clean, "{path} conflicts: {merged}");
                        // The markers say which side is which.
                        let (head, tail) = merged.split_once("=======").unwrap();
                        let named = |t: &str| t.contains("decrement");
                        assert_eq!((named(head), named(tail)), (named(ours), named(theirs)));
                    }
                }
            }
        }
    }

    #[test]
    fn a_swapped_answer_is_told_from_this_side() {
        let named = with(JAVA, &[("class Cart", "class Basket")]);
        let cut = with(JAVA, &[("    private int items = 0;\n", "")]);
        let (one, a) = traced("Cart.java", JAVA, &named, &cut);
        let (two, b) = traced("Cart.java", JAVA, &cut, &named);
        assert_eq!(one.strategy, MergeStrategy::Entity);
        assert_eq!(two.strategy, MergeStrategy::Entity);
        let (n, m) = (one.entities.unwrap(), two.entities.unwrap());
        assert_eq!((n.ours, n.theirs, n.both), (m.theirs, m.ours, m.both));
        assert_ne!(n.ours, n.theirs);
        let sides = |t: &Trace, turned: bool| -> Vec<(String, String)> {
            let of = |e: &EntityProvenance| (e.ours.clone(), e.theirs.clone());
            let swap = |(o, t)| if turned { (t, o) } else { (o, t) };
            t.entities.iter().map(of).map(swap).collect()
        };
        assert!(!a.entities.is_empty());
        assert_eq!(sides(&a, false), sides(&b, true));
    }

    /// Each version gets more constants below the class: up to the limit the
    /// merge is clean both ways, and above it only one way round, as it was
    /// without a second merge.
    #[test]
    fn a_file_with_very_many_entities_is_merged_once() {
        let edit = [("self.count -= 1", "self.total -= 1")];
        let add = [(
            "self.count -= 1\n",
            "self.count -= 1\ndef added():\n    return 1\n\n",
        )];
        for (constants, want) in [
            (10, [true, true]),
            (MAX_ENTITIES / 3 - 20, [true, true]),
            (MAX_ENTITIES / 3 + 1, [false, true]),
        ] {
            let more: String = (0..constants).map(|i| format!("K{i} = {i}\n")).collect();
            let base = format!("{PY}\n\n{more}");
            let (edited, added) = (with(&base, &edit), with(&base, &add));
            let got = [(&edited, &added), (&added, &edited)]
                .map(|(ours, theirs)| clean(&traced("counter.py", &base, ours, theirs).0));
            assert_eq!(got, want, "{constants} constants");
        }
    }
}
