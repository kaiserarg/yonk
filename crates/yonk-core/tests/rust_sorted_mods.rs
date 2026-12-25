//! Rust `mod` lines both sides add to one sorted run (bead yonk-u9f45).

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

fn merge([base, ours, theirs]: [&str; 3], diff: DiffAlgorithm) -> MergeOutcome {
    let mut opts = MergeOptions::default();
    opts.line.diff_algorithm = diff;
    merge_files(Path::new("a.rs"), base, ours, theirs, &opts).expect("merge never errors")
}

/// The merge is clean, with either diff: `want` as is, `swapped` with the
/// sides swapped.
fn assert_clean(name: &str, [base, ours, theirs]: [&str; 3], want: &str, swapped: &str) {
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        for (order, texts, want) in [
            ("as is", [base, ours, theirs], want),
            ("swapped", [base, theirs, ours], swapped),
        ] {
            match merge(texts, diff) {
                MergeOutcome::Clean(text) => assert_eq!(text, want, "{name} ({order}, {diff:?})"),
                MergeOutcome::Conflict { merged, .. } => {
                    panic!("{name} ({order}, {diff:?}) conflicts:\n{merged}")
                }
            }
        }
    }
}

/// `mod x;` for each word of `names`; a `|` is a blank line.
fn mods(names: &str) -> String {
    names
        .split_whitespace()
        .map(|n| match n {
            "|" => "\n".to_string(),
            n => format!("mod {n};\n"),
        })
        .collect()
}

#[test]
fn a_run_sorted_in_all_three_versions_stays_sorted() {
    let cases = [
        // (name, base, ours, theirs, result)
        (
            "one line each",
            "alpha beta gamma zeta",
            "alpha beta cat gamma zeta",
            "alpha beta bird gamma zeta",
            "alpha beta bird cat gamma zeta",
        ),
        (
            "seen in checks/mod.rs",
            "types_rust unbound variants",
            "types_rust unbound unused_local_go variants",
            "types_rust unbound unsafe_rust variants",
            "types_rust unbound unsafe_rust unused_local_go variants",
        ),
        (
            "several lines each",
            "a z",
            "a c e g z",
            "a b d f z",
            "a b c d e f g z",
        ),
        ("at the start", "m z", "c m z", "b m z", "b c m z"),
        ("at the end", "a m", "a m y", "a m x", "a m x y"),
        ("one side deletes", "a b m z", "a d m z", "a b c m z", "a c d m z"),
        // Bytes, not versions: rustfmt's order for `mod` in every edition.
        ("digits", "a z", "a v2 z", "a v10 z", "a v10 v2 z"),
        ("underscore", "a z", "a a_b z", "a a1 z", "a a1 a_b z"),
        ("raw name", "a z", "a u z", "a r#type z", "a r#type u z"),
        (
            "two runs",
            "a m | b n",
            "a d m | b f n",
            "a c m | b e n",
            "a c d m | b e f n",
        ),
    ];
    for (name, base, ours, theirs, want) in cases {
        let [base, ours, theirs, want] = [base, ours, theirs, want].map(mods);
        assert_clean(name, [&base, &ours, &theirs], &want, &want);
        let [base, ours, theirs, want] =
            [base, ours, theirs, want].map(|s| s.replace('\n', "\r\n"));
        let name = format!("{name}, CRLF");
        assert_clean(&name, [&base, &ours, &theirs], &want, &want);
    }
}

#[test]
fn a_mod_keeps_its_attributes_docs_visibility_and_comment() {
    let base = "//! Crate.\n\nuse x::y;\n\nmod a; // bead 1\nmod z;\n\nfn f() {}\n";
    let add = |lines: &str| base.replace("mod z;\n", &format!("{lines}mod z;\n"));
    let ours = add("/// Cats.\n#[cfg(test)]\npub(crate) mod cat; // bead 2\n");
    let theirs = add("pub mod bird; // bead 3\n");
    let want = add(
        "pub mod bird; // bead 3\n/// Cats.\n#[cfg(test)]\npub(crate) mod cat; // bead 2\n",
    );
    assert_clean("decorated", [base, &ours, &theirs], &want, &want);
}

/// rustfmt sorts the lines on each side of a `#[macro_use]` module and moves
/// nothing past it.
#[test]
fn a_macro_use_mod_stays_in_place() {
    let base = "mod beta;\n#[macro_use]\nmod macros;\nmod alpha;\n";
    let above = |x: &str| base.replace("#[", &format!("mod {x};\n#["));
    let (cat, dog) = (above("cat"), above("dog"));
    let want = above("cat").replace("#[", "mod dog;\n#[");
    assert_clean("above", [base, &dog, &cat], &want, &want);
    let (ours, theirs) = (format!("{base}mod x;\n"), format!("{base}mod q;\n"));
    let want = format!("{base}mod q;\nmod x;\n");
    assert_clean("below", [base, &ours, &theirs], &want, &want);
}

/// Any doubt keeps the order the merge gave before.
#[test]
fn otherwise_the_order_is_unchanged() {
    let sorted = "mod alpha;\nmod beta;\nmod gamma;\nmod zeta;\n";
    let unsorted = "mod beta;\nmod alpha;\nmod gamma;\nmod zeta;\n";
    let zeta_first = "mod zeta;\nmod alpha;\nmod beta;\nmod gamma;\n";
    let cfg = "mod alpha;\n#[cfg(unix)]\nmod imp;\n#[cfg(windows)]\nmod imp;\nmod zeta;\n";
    let after = |text: &str, line: &str, new: &str| text.replace(line, &format!("{line}{new}"));
    let beta = |text: &str, new: &str| after(text, "mod beta;\n", new);
    let (cat, bird) = ("mod cat;\n", "mod bird;\n");
    let cases = [
        // (name, base, ours, theirs, result, result with the sides swapped)
        (
            "base unsorted",
            unsorted.to_string(),
            beta(sorted, cat),
            beta(sorted, bird),
            beta(sorted, "mod cat;\nmod bird;\n"),
            beta(sorted, "mod bird;\nmod cat;\n"),
        ),
        (
            "all unsorted",
            zeta_first.to_string(),
            beta(zeta_first, cat),
            beta(zeta_first, bird),
            beta(zeta_first, "mod cat;\nmod bird;\n"),
            beta(zeta_first, "mod bird;\nmod cat;\n"),
        ),
        (
            "ours unsorted",
            sorted.to_string(),
            beta(sorted, "mod cat;\nmod aaa;\n"),
            beta(sorted, bird),
            beta(sorted, "mod cat;\nmod aaa;\nmod bird;\n"),
            beta(sorted, "mod bird;\nmod cat;\nmod aaa;\n"),
        ),
        (
            "theirs unsorted",
            sorted.to_string(),
            beta(sorted, cat),
            beta(sorted, "mod bird;\nmod aaa;\n"),
            beta(sorted, "mod cat;\nmod bird;\nmod aaa;\n"),
            beta(sorted, "mod bird;\nmod aaa;\nmod cat;\n"),
        ),
        (
            "one side adds a blank line",
            sorted.to_string(),
            beta(sorted, "mod cat;\n\n"),
            beta(sorted, bird),
            beta(sorted, "mod cat;\nmod bird;\n\n"),
            beta(sorted, "mod bird;\nmod cat;\n\n"),
        ),
        (
            "one side adds a comment",
            sorted.to_string(),
            beta(sorted, "// section\nmod cat;\n"),
            beta(sorted, bird),
            beta(sorted, "// section\nmod cat;\nmod bird;\n"),
            beta(sorted, "mod bird;\n// section\nmod cat;\n"),
        ),
        (
            "one name twice",
            cfg.to_string(),
            after(cfg, "mod alpha;\n", cat),
            after(cfg, "mod alpha;\n", bird),
            after(cfg, "mod alpha;\n", "mod cat;\nmod bird;\n"),
            after(cfg, "mod alpha;\n", "mod bird;\nmod cat;\n"),
        ),
    ];
    for (name, base, ours, theirs, want, swapped) in &cases {
        assert_clean(name, [base, ours, theirs], want, swapped);
    }
}
