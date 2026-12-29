//! Rust enum variants, struct fields and dispatch-`match` arms as members
//! (bead yonk-jllw): how items split, and that merges stay safe.

use super::super::conformance::{assert_conflicts, assert_entity_merge, assert_tiles, named};
use crate::line::{merge_lines, Labels};
use crate::merge::{merge_files_report, FallbackReason, MergeOptions, MergeStrategy};
use crate::EntityKind::{self, Function, Method, Type};
use crate::{Language, MergeOutcome};
use std::path::Path;

fn rust() -> Language {
    Language::from_name("rust").expect("the rust pack is registered")
}

fn run(base: &str, ours: &str, theirs: &str) -> crate::merge::MergeReport {
    merge_files_report(
        Path::new("main.rs"),
        base,
        ours,
        theirs,
        &MergeOptions::default(),
    )
    .expect("merge runs")
}

/// The member names under `owner` (`Cmd.Merge` -> `Merge`).
fn members(src: &str, owner: &str) -> Vec<String> {
    let prefix = format!("{owner}.");
    named(rust(), src)
        .into_iter()
        .filter(|(k, n)| *k == Method && n.starts_with(&prefix))
        .map(|(_, n)| n[prefix.len()..].to_string())
        .collect()
}

#[test]
fn enums_structs_and_dispatch_matches_split() {
    let src = "\
/// Commands.
#[derive(Subcommand)]
enum Cmd {
    /// Merge.
    Merge(merge::Args),
    #[command(hide = true)]
    Bench { n: u8 },
    Stats,
    Code = 3,
}

pub struct Options {
    pub size: usize,
    // A plain comment.
    level: Level,
}

fn run(cli: Cli) -> Result<()> {
    let cmd = cli.command;
    match cmd {
        Cmd::Merge(args) => merge::run(args),
        // Benchmarks.
        Cmd::Bench { n } => {
            bench::run(n)
        }
        Cmd::Stats => stats::run(),
        crate::Cmd::Code => Ok(()),
    }
}
";
    assert_eq!(members(src, "Cmd"), ["Merge", "Bench", "Stats", "Code"]);
    assert_eq!(members(src, "Options"), ["field size", "field level"]);
    assert_eq!(
        members(src, "run"),
        ["Cmd::Merge", "Cmd::Bench", "Cmd::Stats", "crate::Cmd::Code"]
    );
    let kinds: Vec<_> = named(rust(), src)
        .into_iter()
        .filter(|(k, _)| *k != Method)
        .collect();
    assert_eq!(
        kinds,
        [
            (Type, "Cmd".to_string()),
            (Type, "Options".to_string()),
            (Function, "run".to_string())
        ]
    );
    // Docs, attributes and comments go with their member; the header ends
    // where the first member's line starts.
    let ents = assert_tiles(rust(), src);
    let text = |name: &str| {
        let e = ents.iter().find(|e| e.name == name).expect(name);
        &src[e.span.clone()]
    };
    assert_eq!(text("Cmd"), "/// Commands.\n#[derive(Subcommand)]\nenum Cmd {\n");
    assert_eq!(text("Cmd.Merge"), "    /// Merge.\n    Merge(merge::Args),\n");
    assert_eq!(
        text("Cmd.Bench"),
        "    #[command(hide = true)]\n    Bench { n: u8 },\n"
    );
    assert_eq!(text("Options.field level"), "    // A plain comment.\n    level: Level,\n");
    assert_eq!(
        text("run"),
        "fn run(cli: Cli) -> Result<()> {\n    let cmd = cli.command;\n    match cmd {\n"
    );
    assert!(text("run.Cmd::Bench").starts_with("        // Benchmarks.\n"));
}

#[test]
fn doubtful_items_stay_whole() {
    let cases: &[(&str, &str)] = &[
        // Members sharing a line.
        ("one-line enum", "enum E { A, B }\n"),
        ("two variants on a line", "enum E {\n    A, B,\n    C,\n}\n"),
        ("tuple struct", "struct S(u8, u8);\n"),
        ("unit struct", "struct S;\n"),
        ("empty enum", "enum E {}\n"),
        // Arms that are not plain `Path::Variant` patterns.
        (
            "guard",
            "fn f(e: E) {\n    match e {\n        E::A if x => a(),\n        E::B => b(),\n    }\n}\n",
        ),
        (
            "or-pattern",
            "fn f(e: E) {\n    match e {\n        E::A | E::C => a(),\n        E::B => b(),\n    }\n}\n",
        ),
        (
            "wildcard",
            "fn f(e: E) {\n    match e {\n        E::A => a(),\n        _ => b(),\n    }\n}\n",
        ),
        (
            "binding",
            "fn f(e: E) {\n    match e {\n        E::A => a(),\n        other => b(other),\n    }\n}\n",
        ),
        (
            "plain variant",
            "fn f(e: E) {\n    match e {\n        A => a(),\n        E::B => b(),\n    }\n}\n",
        ),
        (
            "same path twice",
            "fn f(e: E) {\n    match e {\n        E::A(Some(x)) => a(x),\n        E::A(None) => b(),\n    }\n}\n",
        ),
        (
            "two dispatch matches",
            "fn f(e: E, g: G) {\n    match e {\n        E::A => a(),\n    }\n    match g {\n        G::B => b(),\n    }\n}\n",
        ),
        (
            "match in a let",
            "fn f(e: E) -> u8 {\n    let n = match e {\n        E::A => 1,\n        E::B => 2,\n    };\n    n\n}\n",
        ),
        (
            "arms on one line",
            "fn f(e: E) {\n    match e { E::A => a(), E::B => b() }\n}\n",
        ),
    ];
    for (what, src) in cases {
        let got = named(rust(), src);
        assert!(got.iter().all(|(k, _)| *k != Method), "{what}: {got:?}");
    }
    // A non-dispatch match next to the dispatch one doesn't stop the split.
    let src = "fn f(e: E, n: u8) {\n    match n {\n        0 => {}\n        _ => {}\n    }\n    match e {\n        E::A => a(),\n    }\n}\n";
    assert_eq!(members(src, "f"), ["E::A"]);
}

/// A subcommand-style file: an enum, its dispatch match, a struct.
const BASE: &str = "\
mod bench;
mod merge;

#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    command: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Merge.
    Merge(merge::Args),
    /// Bench.
    Bench(bench::Args),
}

fn run(cli: Cli) -> Result<ExitCode> {
    match cli.command {
        Cmd::Merge(args) => merge::run(args),
        Cmd::Bench(args) => bench::run(args),
    }
}
";

/// `BASE` with a subcommand `name` (module `module`) added after the last
/// one: a `mod` line, a variant and an arm.
fn add_cmd(src: &str, name: &str, module: &str) -> String {
    let src = src.replace("mod merge;\n", &format!("mod merge;\nmod {module};\n"));
    let at = src.find("\n}\n\nfn run").expect("enum end") + 1;
    let src = format!(
        "{}    /// {name}.\n    {name}({module}::Args),\n{}",
        &src[..at],
        &src[at..]
    );
    let at = src.rfind("    }\n}\n").expect("match end");
    format!(
        "{}        Cmd::{name}(args) => {module}::run(args),\n{}",
        &src[..at],
        &src[at..]
    )
}

#[test]
fn subcommands_added_on_both_sides_merge_cleanly() {
    let ours = add_cmd(BASE, "Demo", "demo");
    let theirs = add_cmd(BASE, "Show", "show");
    let want = add_cmd(&ours, "Show", "show").replace(
        "mod merge;\nmod show;\nmod demo;\n",
        "mod merge;\nmod demo;\nmod show;\n",
    );
    assert!(!merge_lines(BASE, &ours, &theirs, &Labels::default()).is_clean());
    assert_entity_merge("main.rs", BASE, &ours, &theirs, &want);
    assert_eq!(members(&want, "Cmd"), ["Merge", "Bench", "Demo", "Show"]);
}

/// Dogfood: two branches each add a subcommand to the real
/// `crates/yonk/src/main.rs` (a `mod` line, a `Cmd` variant and its arm):
/// the merge is clean and keeps both, ours first.
///
/// The parse wall-clock cap is off (only the tick limits apply), so the
/// result doesn't depend on machine load: on a busy machine the clock could
/// cancel a parse and the merge would take the line fallback (beads
/// yonk-6q53, yonk-i9qa).
#[test]
fn subcommands_added_to_the_real_main_rs_merge_cleanly() {
    crate::parse::without_parse_clock(subcommands_added_to_the_real_main_rs_body);
}

fn subcommands_added_to_the_real_main_rs_body() {
    let path = crate::test_support::manifest_dir().join("../yonk/src/main.rs");
    let base = std::fs::read_to_string(&path).expect("read main.rs");
    let ents = assert_tiles(rust(), &base);
    let last = |owner: &str| {
        ents.iter()
            .rev()
            .find(|e| e.kind == Method && e.name.starts_with(&format!("{owner}.")))
            .map(|e| e.span.end)
            .unwrap_or_else(|| panic!("main.rs: no {owner} members"))
    };
    let (variant_at, arm_at) = (last("Cmd"), last("run"));
    let mod_at = ents
        .iter()
        .find(|e| e.kind == Type && base[e.span.clone()].starts_with("mod "))
        .map(|e| e.span.start)
        .expect("a mod line");
    let side = |name: &str, module: &str| {
        let mut s = base.clone();
        // Back to front, so earlier offsets stay valid.
        s.insert_str(
            arm_at,
            &format!("        Cmd::{name}(args) => {module}::run(args),\n"),
        );
        s.insert_str(
            variant_at,
            &format!("    /// {name}.\n    {name}({module}::{name}Args),\n"),
        );
        s.insert_str(mod_at, &format!("mod {module};\n"));
        s
    };
    let ours = side("YonkOurs", "yonk_ours");
    let theirs = side("YonkTheirs", "yonk_theirs");
    let r = run(&base, &ours, &theirs);
    assert_eq!(r.strategy, MergeStrategy::Entity);
    let MergeOutcome::Clean(merged) = r.outcome else {
        panic!("main.rs: conflict");
    };
    let cmds = members(&merged, "Cmd");
    let arms = members(&merged, "run");
    assert_eq!(&cmds[cmds.len() - 2..], ["YonkOurs", "YonkTheirs"]);
    assert_eq!(&arms[arms.len() - 2..], ["Cmd::YonkOurs", "Cmd::YonkTheirs"]);
    assert_eq!(merged.matches("mod yonk_").count(), 2);
}

#[test]
fn unsafe_member_merges_conflict_or_fall_back() {
    let edit = |src: &str, from: &str, to: &str| {
        assert!(src.contains(from), "{from}");
        src.replacen(from, to, 1)
    };
    // The same variant added on both sides with different payloads.
    let ours = add_cmd(BASE, "Demo", "demo");
    let theirs = edit(&ours, "Demo(demo::Args)", "Demo { quick: bool }");
    assert_conflicts("main.rs", BASE, &ours, &theirs);
    // The same arm added on both sides with different bodies.
    let theirs = edit(&ours, "=> demo::run(args)", "=> demo::quick(args)");
    assert_conflicts("main.rs", BASE, &ours, &theirs);
    // A variant deleted against an edit of it.
    let ours = edit(BASE, "    /// Bench.\n    Bench(bench::Args),\n", "");
    let theirs = edit(BASE, "Bench(bench::Args)", "Bench(bench::Opts)");
    assert_conflicts("main.rs", BASE, &ours, &theirs);
    // An arm deleted against an edit of it.
    let ours = edit(BASE, "        Cmd::Bench(args) => bench::run(args),\n", "");
    let theirs = edit(BASE, "=> bench::run(args)", "=> bench::go(args)");
    assert_conflicts("main.rs", BASE, &ours, &theirs);
    // The enum deleted against a new variant.
    let start = BASE.find("#[derive(Subcommand)]").expect("enum");
    let end = BASE.find("fn run").expect("fn");
    let ours = format!("{}{}", &BASE[..start], &BASE[end..]);
    let theirs = add_cmd(BASE, "Demo", "demo");
    assert!(run(BASE, &ours, &theirs).outcome.conflicts() > 0);
}

/// Moving variants or arms (their order can matter: discriminants,
/// `derive(Ord)`, `--help`) sends the merge to git's line merge.
#[test]
fn reordered_members_fall_back_to_the_line_merge() {
    let swap_variants = BASE.replace(
        "    /// Merge.\n    Merge(merge::Args),\n    /// Bench.\n    Bench(bench::Args),\n",
        "    /// Bench.\n    Bench(bench::Args),\n    /// Merge.\n    Merge(merge::Args),\n",
    );
    let swap_arms = BASE.replace(
        "        Cmd::Merge(args) => merge::run(args),\n        Cmd::Bench(args) => bench::run(args),\n",
        "        Cmd::Bench(args) => bench::run(args),\n        Cmd::Merge(args) => merge::run(args),\n",
    );
    let fields = BASE.replace("    command: Cmd,\n", "    command: Cmd,\n    verbose: bool,\n");
    for moved in [&swap_variants, &swap_arms] {
        assert_ne!(moved, BASE);
        for (o, t) in [(moved, &fields), (&fields, moved)] {
            let r = run(BASE, o, t);
            assert_eq!(r.strategy, MergeStrategy::Line(FallbackReason::Ambiguous));
        }
    }
    // Methods of an `impl` may still move: their order means nothing.
    let base = "impl A {\n    fn a() {}\n    fn b() {}\n}\n\nfn c() {}\n";
    let ours = "impl A {\n    fn b() {}\n    fn a() {}\n}\n\nfn c() {}\n";
    let theirs = "impl A {\n    fn a() {}\n    fn b() {}\n}\n\nfn c() {}\n\nfn d() {}\n";
    let want = "impl A {\n    fn b() {}\n    fn a() {}\n}\n\nfn c() {}\n\nfn d() {}\n";
    assert_entity_merge("a.rs", base, ours, theirs, want);
}

/// One side turns the dispatch match into one that does not split (a guard
/// arm), the other adds an arm: the versions disagree on the split, which
/// must never produce a clean entity merge that drops or misplaces code.
#[test]
fn a_side_that_stops_the_split_is_never_a_false_clean_merge() {
    let ours = BASE.replace(
        "        Cmd::Bench(args) => bench::run(args),\n",
        "        Cmd::Bench(args) if args.quick => bench::quick(args),\n        Cmd::Bench(args) => bench::run(args),\n",
    );
    assert!(members(&ours, "run").is_empty());
    let theirs = add_cmd(BASE, "Demo", "demo");
    let r = run(BASE, &ours, &theirs);
    if let MergeOutcome::Clean(text) = &r.outcome {
        assert!(text.contains("bench::quick") && text.contains("Cmd::Demo"), "{text}");
        assert!(crate::parse::parse_entities(rust(), text).is_ok(), "{text}");
    }
    assert_ne!(r.strategy, MergeStrategy::Entity, "{:?}", r.outcome);
}

mod props {
    use super::*;
    use proptest::prelude::*;

    /// An enum with variants `B0..` then `added`, and a function matching
    /// all of them. `alt` marks added variants whose payload and arm differ.
    fn file(base: usize, added: &[(usize, bool)], edit: Option<usize>) -> String {
        let mut names: Vec<(String, bool)> = (0..base).map(|i| (format!("B{i}"), false)).collect();
        names.extend(added.iter().map(|&(i, alt)| (format!("A{i}"), alt)));
        let mut s = String::from("#[derive(Debug)]\npub enum E {\n");
        for (i, (n, alt)) in names.iter().enumerate() {
            let ty = if *alt || edit == Some(i) { "u16" } else { "u8" };
            s.push_str(&format!("    /// {n}.\n    {n}({ty}),\n"));
        }
        s.push_str("}\n\npub fn code(e: &E) -> u32 {\n    match e {\n");
        for (n, alt) in &names {
            let k = if *alt { 2 } else { 1 };
            s.push_str(&format!("        E::{n}(x) => u32::from(*x) * {k},\n"));
        }
        s.push_str("    }\n}\n");
        s
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(128))]

        /// Different variants (and their arms) added on both sides, plus an
        /// edit of a base variant, always merge cleanly with every variant
        /// once, ours' additions before theirs'. The same variant added
        /// with a different payload never merges cleanly.
        #[test]
        fn parallel_variant_additions(
            base in 1usize..4,
            ours_ids in proptest::collection::btree_set(0usize..6, 0..4),
            theirs_ids in proptest::collection::btree_set(0usize..6, 0..4),
            clash in any::<bool>(),
            edit in proptest::option::of(0usize..4),
        ) {
            let edit = edit.filter(|&e| e < base);
            let ours_add: Vec<_> = ours_ids.iter().map(|&i| (i, false)).collect();
            let theirs_add: Vec<_> = theirs_ids
                .iter()
                .map(|&i| (i, clash && ours_ids.contains(&i)))
                .collect();
            let b = file(base, &[], None);
            let o = file(base, &ours_add, edit);
            let t = file(base, &theirs_add, None);
            let shared = ours_ids.intersection(&theirs_ids).count();
            let r = run(&b, &o, &t);
            if clash && shared > 0 {
                prop_assert!(r.outcome.conflicts() > 0, "{:?}", r.outcome);
            } else if shared == 0 {
                let mut all: Vec<_> = ours_add.clone();
                all.extend(theirs_add.iter().copied());
                let want = file(base, &all, edit);
                prop_assert_eq!(r.outcome.text(), want.as_str());
                prop_assert!(r.outcome.conflicts() == 0);
            } else if let MergeOutcome::Clean(text) = &r.outcome {
                // Identical additions on both sides: each kept once.
                for i in ours_ids.union(&theirs_ids) {
                    prop_assert_eq!(text.matches(&format!("    A{i}(")).count(), 1);
                    prop_assert_eq!(text.matches(&format!("E::A{i}(")).count(), 1);
                }
                prop_assert!(crate::parse::parse_entities(rust(), text).is_ok());
            }
        }
    }
}

#[test]
fn members_are_methods_of_their_owner() {
    // The header keeps its kind; members are `Method`s, which is what the
    // merge engine keys membership off.
    for (src, owner, kind) in [
        ("enum E {\n    A,\n}\n", "E", Type),
        ("struct S {\n    a: u8,\n}\n", "S", Type),
        (
            "fn f(e: E) {\n    match e {\n        E::A => {}\n    }\n}\n",
            "f",
            Function,
        ),
    ] {
        let got = named(rust(), src);
        assert_eq!(got.first(), Some(&(kind, owner.to_string())), "{src}");
        assert!(got[1..].iter().all(|(k, n)| *k == EntityKind::Method
            && n.starts_with(&format!("{owner}."))));
    }
}

/// A struct field and its same-named getter are two keys (`Foo.field len`
/// and `Foo.len`), not a duplicate `Foo.len` whose `#n` numbering sends
/// every structural change to the line merge (bead yonk-0hfz).
#[test]
fn fields_and_same_named_getters_are_keyed_apart() {
    const BASE: &str = "\
pub struct Buf {
    len: usize,
}

impl Buf {
    pub fn len(&self) -> usize {
        self.len
    }
}
";
    let names: Vec<String> = named(rust(), BASE).into_iter().map(|(_, n)| n).collect();
    assert_eq!(names, ["Buf", "Buf.field len", "Buf", "Buf.len"]);
    assert!(names.iter().all(|n| !n.contains('#')), "{names:?}");

    // Each side adds a field and its getter at the end: git conflicts twice,
    // the entity merge keeps both pairs.
    let add = |field: &str, ty: &str| {
        BASE.replace(
            "    len: usize,\n",
            &format!("    len: usize,\n    {field}: {ty},\n"),
        )
        .replace(
            "        self.len\n    }\n",
            &format!(
                "        self.len\n    }}\n\n    pub fn {field}(&self) -> {ty} {{\n        self.{field}\n    }}\n"
            ),
        )
    };
    let ours = add("cap", "usize");
    let theirs = add("name", "String");
    assert!(!merge_lines(BASE, &ours, &theirs, &Labels::default()).is_clean());
    let want = "\
pub struct Buf {
    len: usize,
    cap: usize,
    name: String,
}

impl Buf {
    pub fn len(&self) -> usize {
        self.len
    }

    pub fn cap(&self) -> usize {
        self.cap
    }

    pub fn name(&self) -> String {
        self.name
    }
}
";
    assert_entity_merge("main.rs", BASE, &ours, &theirs, want);
    let r = run(BASE, &ours, &theirs);
    assert_eq!(r.strategy, MergeStrategy::Entity);

    // A field changed on both sides differently still conflicts, and a
    // getter changed on both sides still conflicts, each under its own key.
    let field_a = BASE.replace("len: usize", "len: u32");
    let field_b = BASE.replace("len: usize", "len: u64");
    assert_conflicts("main.rs", BASE, &field_a, &field_b);
    let get_a = BASE.replace("        self.len\n", "        self.len + 1\n");
    let get_b = BASE.replace("        self.len\n", "        self.len + 2\n");
    assert_conflicts("main.rs", BASE, &get_a, &get_b);
    // The field changed on one side, the getter on the other: clean.
    let r = run(BASE, &field_a, &get_b);
    assert!(
        matches!(r.strategy, MergeStrategy::Entity | MergeStrategy::GitIdentical),
        "{r:?}"
    );
    assert_eq!(
        r.outcome,
        crate::MergeOutcome::Clean(
            BASE.replace("len: usize", "len: u32")
                .replace("        self.len\n", "        self.len + 2\n")
        )
    );
}
