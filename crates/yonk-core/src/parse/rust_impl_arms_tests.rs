//! Rust methods split into their dispatch `match`'s arms (bead
//! yonk-l02r): three levels of members (`App.run.Cmd::Merge` in method
//! `App.run` of `impl App`), and merges of them that stay safe.

use super::super::conformance::{assert_conflicts, assert_entity_merge, assert_tiles, named};
use crate::line::{merge_lines, Labels};
use crate::merge::{merge_files_report, FallbackReason, MergeOptions, MergeReport, MergeStrategy};
use crate::EntityKind::{Class, Interstitial, Method};
use crate::{Language, MergeOutcome};
use std::path::Path;

fn rust() -> Language {
    Language::from_name("rust").expect("the rust pack is registered")
}

fn run(base: &str, ours: &str, theirs: &str) -> MergeReport {
    merge_files_report(
        Path::new("app.rs"),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .expect("merge runs")
}

fn names(src: &str) -> Vec<String> {
    named(rust(), src).into_iter().map(|(_, n)| n).collect()
}

/// `s` with `from` (which it must hold) replaced once by `to`.
fn edit(s: &str, from: &str, to: &str) -> String {
    assert!(s.contains(from), "{from:?} not in {s}");
    s.replacen(from, to, 1)
}

/// An `impl` with a plain method and a dispatch method.
const BASE: &str = "\
impl App {
    /// Makes one.
    pub fn new() -> Self {
        App
    }

    /// Runs a command.
    pub fn run(&self, cmd: Cmd) -> Result<()> {
        match cmd {
            Cmd::Merge(args) => self.merge(args),
            // Benchmarks.
            Cmd::Bench(args) => {
                self.bench(args)
            }
        }
    }
}
";

/// `src` with an arm for `Cmd::<name>` added after the last arm.
fn add_arm(src: &str, name: &str) -> String {
    let at = src.rfind("        }\n    }\n").expect("match end");
    format!(
        "{}            Cmd::{name}(args) => self.{}(args),\n{}",
        &src[..at],
        name.to_lowercase(),
        &src[at..]
    )
}

/// `src` with a method `name` added at the end of the `impl`.
fn add_method(src: &str, name: &str) -> String {
    let at = src.rfind("}\n").expect("impl end");
    format!("{}\n    fn {name}(&self) {{}}\n{}", &src[..at], &src[at..])
}

#[test]
fn impl_methods_split_into_their_arms() {
    assert_eq!(
        names(BASE),
        [
            "App",
            "App.new",
            "App.run",
            "App.run.Cmd::Merge",
            "App.run.Cmd::Bench"
        ]
    );
    let ents = assert_tiles(rust(), BASE);
    let text = |name: &str| {
        let e = ents.iter().find(|e| e.name == name).expect(name);
        &BASE[e.span.clone()]
    };
    assert_eq!(
        text("App.run"),
        "    /// Runs a command.\n    pub fn run(&self, cmd: Cmd) -> Result<()> {\n        match cmd {\n"
    );
    assert_eq!(
        text("App.run.Cmd::Merge"),
        "            Cmd::Merge(args) => self.merge(args),\n"
    );
    assert!(text("App.run.Cmd::Bench").starts_with("            // Benchmarks.\n"));
    assert!(ents
        .iter()
        .filter(|e| e.kind != Interstitial && e.name.starts_with("App."))
        .all(|e| e.kind == Method));
    // Trait impls and generic impls split too; the match may be a statement.
    let src = "impl<T> fmt::Display for W<T> {\n    fn fmt(&self, f: &mut F) -> R {\n        match self.0 {\n            K::A => f.write_str(\"a\")?,\n            K::B => f.write_str(\"b\")?,\n        }\n        Ok(())\n    }\n}\n";
    assert_eq!(
        names(src),
        [
            "fmt::Display for W<T>",
            "fmt::Display for W<T>.fmt",
            "fmt::Display for W<T>.fmt.K::A",
            "fmt::Display for W<T>.fmt.K::B"
        ]
    );
}

#[test]
fn doubtful_impl_methods_stay_whole() {
    let method = |body: &str| format!("impl A {{\n    fn f(e: E) {{\n{body}    }}\n}}\n");
    let cases: &[(&str, String)] = &[
        (
            "guard",
            method("        match e {\n            E::A if x => a(),\n            E::B => b(),\n        }\n"),
        ),
        (
            "wildcard",
            method("        match e {\n            E::A => a(),\n            _ => b(),\n        }\n"),
        ),
        (
            "arms on one line",
            method("        match e { E::A => a(), E::B => b() }\n"),
        ),
        (
            "match in a let",
            method("        let n = match e {\n            E::A => 1,\n        };\n"),
        ),
        // A `.` in the impl's name would make three levels ambiguous.
        (
            "dot in the owner",
            "impl A<{ m::X.0 }> {\n    fn f(e: E) {\n        match e {\n            E::A => a(),\n        }\n    }\n}\n".to_string(),
        ),
    ];
    for (what, src) in cases {
        let got = named(rust(), src);
        assert_eq!(got.len(), 2, "{what}: {got:?}");
        assert_eq!(got[0].0, Class, "{what}");
    }
    // Trait definitions and inline modules keep their functions whole.
    for src in [
        "trait T {\n    fn f(e: E) {\n        match e {\n            E::A => a(),\n        }\n    }\n}\n",
        "mod m {\n    fn f(e: E) {\n        match e {\n            E::A => a(),\n        }\n    }\n}\n",
    ] {
        assert_eq!(named(rust(), src).len(), 2, "{src}");
    }
}

#[test]
fn arms_added_on_both_sides_merge_cleanly() {
    let ours = add_arm(BASE, "Demo");
    let theirs = add_arm(BASE, "Show");
    assert!(!merge_lines(BASE, &ours, &theirs, &Labels::default()).is_clean());
    assert_entity_merge("app.rs", BASE, &ours, &theirs, &add_arm(&ours, "Show"));
}

#[test]
fn arm_and_method_added_merge_cleanly_either_way() {
    let arm = add_arm(BASE, "Demo");
    let method = add_method(BASE, "other");
    let want = add_method(&arm, "other");
    assert_entity_merge("app.rs", BASE, &arm, &method, &want);
    assert_entity_merge("app.rs", BASE, &method, &arm, &want);
    // An arm plus a method on one side, an arm on the other.
    let ours = add_method(&add_arm(BASE, "Demo"), "other");
    let theirs = add_arm(BASE, "Show");
    let want = add_method(&add_arm(&add_arm(BASE, "Demo"), "Show"), "other");
    assert_entity_merge("app.rs", BASE, &ours, &theirs, &want);
    // An arm, and an edit of the other method.
    let theirs = edit(BASE, "        App\n", "        App::default()\n");
    let want = edit(&arm, "        App\n", "        App::default()\n");
    assert_entity_merge("app.rs", BASE, &arm, &theirs, &want);
}

#[test]
fn unsafe_arm_merges_conflict() {
    let ours = add_arm(BASE, "Demo");
    // The same arm added with different bodies.
    let theirs = edit(&ours, "=> self.demo(args)", "=> self.quick(args)");
    assert_conflicts("app.rs", BASE, &ours, &theirs);
    // An arm deleted against an edit of it.
    let del = edit(BASE, "            Cmd::Merge(args) => self.merge(args),\n", "");
    let changed = edit(BASE, "=> self.merge(args)", "=> self.merge2(args)");
    assert_conflicts("app.rs", BASE, &del, &changed);
    // The method deleted against a new arm.
    let start = BASE.find("\n    /// Runs").expect("run");
    let end = BASE.rfind("}\n").expect("impl end");
    let gone = format!("{}\n{}", &BASE[..start], &BASE[end..]);
    assert!(run(BASE, &gone, &ours).outcome.conflicts() > 0);
    assert!(run(BASE, &ours, &gone).outcome.conflicts() > 0);
    // The whole impl deleted against a new arm.
    assert!(run(BASE, "", &ours).outcome.conflicts() > 0);
}

/// Arms keep their order (it can matter: overlapping patterns aside, it is
/// the order a reader expects): a side that moves them sends the merge to
/// git's line merge, as for a top-level function's arms.
#[test]
fn reordered_arms_fall_back_to_the_line_merge() {
    let swapped = edit(
        BASE,
        "            Cmd::Merge(args) => self.merge(args),\n            // Benchmarks.\n            Cmd::Bench(args) => {\n                self.bench(args)\n            }\n",
        "            // Benchmarks.\n            Cmd::Bench(args) => {\n                self.bench(args)\n            }\n            Cmd::Merge(args) => self.merge(args),\n",
    );
    let other = add_method(BASE, "other");
    for (o, t) in [(&swapped, &other), (&other, &swapped)] {
        let r = run(BASE, o, t);
        assert_eq!(r.strategy, MergeStrategy::Line(FallbackReason::Ambiguous));
    }
}

/// One side makes the match unsplittable (a guard arm), the other adds an
/// arm: never a clean entity merge that drops or misplaces code.
#[test]
fn a_side_that_stops_the_split_is_never_a_false_clean_merge() {
    let ours = edit(
        BASE,
        "            Cmd::Merge(args) => self.merge(args),\n",
        "            Cmd::Merge(args) if args.dry => Ok(()),\n            Cmd::Merge(args) => self.merge(args),\n",
    );
    assert_eq!(names(&ours), ["App", "App.new", "App.run"]);
    let theirs = add_arm(BASE, "Demo");
    for (o, t) in [(&ours, &theirs), (&theirs, &ours)] {
        let r = run(BASE, o, t);
        assert_ne!(r.strategy, MergeStrategy::Entity, "{:?}", r.outcome);
        if let MergeOutcome::Clean(text) = &r.outcome {
            assert!(text.contains("args.dry") && text.contains("Cmd::Demo"), "{text}");
        }
    }
}

/// The members check catches a method that landed in another method's
/// body: the result still parses, but the method is no member any more.
#[test]
fn a_method_inside_another_method_is_not_kept() {
    use crate::validate::members_kept;
    let emitted = |src: &str| -> Vec<[Option<String>; 2]> {
        named(rust(), src)
            .into_iter()
            .filter(|(k, _)| *k == Method)
            .map(|(_, n)| [Some(n), None])
            .collect()
    };
    let good = add_method(BASE, "other");
    let ents = assert_tiles(rust(), &good);
    assert!(members_kept(&emitted(&good), &ents));
    // `fn other` inside `run`'s body, after its match.
    let bad = edit(
        BASE,
        "        }\n    }\n}\n",
        "        }\n        fn other(&self) {}\n    }\n}\n",
    );
    let bad_ents = assert_tiles(rust(), &bad);
    assert!(!members_kept(&emitted(&good), &bad_ents));
}

mod props {
    use super::*;
    use proptest::prelude::*;

    /// An `impl` with a method `run` matching arms `B0..` then the
    /// `added` ones (`alt`: a different body), then methods `m<i>`.
    fn file(base: usize, arms: &[(usize, bool)], methods: &[usize], edit: Option<usize>) -> String {
        let mut s = String::from("impl App {\n    pub fn run(&self, e: &E) -> u32 {\n        match e {\n");
        let all = (0..base)
            .map(|i| (format!("B{i}"), false, edit == Some(i)))
            .chain(arms.iter().map(|&(i, alt)| (format!("A{i}"), alt, false)));
        for (n, alt, edited) in all {
            let k = if alt { 2 } else { 1 };
            let f = if edited { "u64" } else { "u32" };
            s.push_str(&format!("            E::{n}(x) => {f}::from(*x) * {k},\n"));
        }
        s.push_str("        }\n    }\n");
        for m in methods {
            s.push_str(&format!("\n    fn m{m}(&self) {{}}\n"));
        }
        s.push_str("}\n");
        s
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(128))]

        /// Different arms and methods added on both sides, plus an edit of
        /// a base arm, merge cleanly with every addition once, ours'
        /// before theirs'. The same arm added with a different body never
        /// merges cleanly; a clean merge never loses or repeats code.
        #[test]
        fn parallel_arm_and_method_additions(
            base in 1usize..4,
            ours_arms in proptest::collection::btree_set(0usize..6, 0..4),
            theirs_arms in proptest::collection::btree_set(0usize..6, 0..4),
            ours_methods in proptest::collection::btree_set(0usize..3, 0..2),
            theirs_methods in proptest::collection::btree_set(3usize..6, 0..2),
            clash in any::<bool>(),
            edit in proptest::option::of(0usize..4),
        ) {
            let edit = edit.filter(|&e| e < base);
            let oa: Vec<_> = ours_arms.iter().map(|&i| (i, false)).collect();
            let ta: Vec<_> = theirs_arms
                .iter()
                .map(|&i| (i, clash && ours_arms.contains(&i)))
                .collect();
            let om: Vec<_> = ours_methods.iter().copied().collect();
            let tm: Vec<_> = theirs_methods.iter().copied().collect();
            let b = file(base, &[], &[], None);
            let o = file(base, &oa, &om, edit);
            let t = file(base, &ta, &tm, None);
            let shared = ours_arms.intersection(&theirs_arms).count();
            let r = run(&b, &o, &t);
            if clash && shared > 0 {
                prop_assert!(r.outcome.conflicts() > 0, "{:?}", r.outcome);
            } else if shared == 0 {
                let mut arms = oa.clone();
                arms.extend(ta.iter().copied());
                let mut methods = om.clone();
                methods.extend(tm.iter().copied());
                let want = file(base, &arms, &methods, edit);
                prop_assert_eq!(r.outcome.text(), want.as_str());
                prop_assert!(r.outcome.conflicts() == 0);
            }
            if let MergeOutcome::Clean(text) = &r.outcome {
                for i in ours_arms.union(&theirs_arms) {
                    prop_assert_eq!(text.matches(&format!("E::A{i}(")).count(), 1);
                }
                for m in ours_methods.union(&theirs_methods) {
                    prop_assert_eq!(text.matches(&format!("fn m{m}(")).count(), 1);
                }
                prop_assert!(crate::parse::parse_entities(rust(), text).is_ok());
            }
        }
    }
}

/// The closers after a dispatch match's last arm are their own unit, so
/// units both sides add after the function (top level or in an `impl`)
/// don't each carry them.
#[test]
fn units_added_after_a_dispatch_fn_on_both_sides_merge_cleanly() {
    let top = "fn run(e: &E) -> u32 {\n    match e {\n        E::A(x) => 1,\n    }\n}\n";
    let ours = format!("{top}\nfn m0() {{}}\n");
    let theirs = format!("{top}\nfn m1() {{}}\n");
    let want = format!("{top}\nfn m0() {{}}\n\nfn m1() {{}}\n");
    assert_entity_merge("app.rs", top, &ours, &theirs, &want);
    let want = add_method(&add_method(BASE, "m0"), "m1");
    assert_entity_merge(
        "app.rs",
        BASE,
        &add_method(BASE, "m0"),
        &add_method(BASE, "m1"),
        &want,
    );
}
