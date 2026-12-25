//! `*.txt` lists under comment headings, merged block by block, and removals
//! beside additions in requirements files (bead yonk-cw5k9.21). Every case is
//! one git's line merge conflicts on; whatever is in doubt stays that
//! conflict, byte for byte.

use proptest::{
    prelude::*,
    test_runner::{Config, RngSeed, TestRunner},
};
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;
use yonk_core::merge::{merge_files_report, MergeStrategy};
use yonk_core::{line, MergeOptions, MergeOutcome};

const LIST: &str = "accepted.txt";
const PIP: &str = "requirements.txt";

fn git(base: &str, ours: &str, theirs: &str) -> line::LineMerge {
    line::merge_lines(base, ours, theirs, &line::Labels::default())
}

/// The merged text, clean or not, and whether it is clean.
fn merge(path: &str, base: &str, ours: &str, theirs: &str) -> (bool, String) {
    let opts = MergeOptions::default();
    let r = merge_files_report(Path::new(path), base, ours, theirs, &opts).unwrap();
    match r.outcome {
        MergeOutcome::Clean(text) => {
            if !git(base, ours, theirs).is_clean() {
                assert_eq!(r.strategy, MergeStrategy::Entity);
            }
            (true, text)
        }
        MergeOutcome::Conflict { merged, .. } => (false, merged),
    }
}

/// `want` with ours and theirs as given, `swapped` the other way round, where
/// git conflicts.
fn assert_clean(what: &str, path: &str, [base, ours, theirs]: [&str; 3], want: &str, swapped: &str) {
    for (o, t, want) in [(ours, theirs, want), (theirs, ours, swapped)] {
        assert!(!git(base, o, t).is_clean(), "{what}: git is clean");
        assert_eq!(merge(path, base, o, t), (true, want.into()), "{what}");
    }
}

/// Both side orders keep git's conflict.
fn assert_conflict(what: &str, path: &str, [base, ours, theirs]: [&str; 3]) {
    for (o, t) in [(ours, theirs), (theirs, ours)] {
        let lm = git(base, o, t);
        assert!(!lm.is_clean(), "{what}: git is clean");
        assert_eq!(merge(path, base, o, t), (false, lm.text), "{what}");
    }
}

/// Four blocks, the third under a heading of two lines.
const BASE: &str = "\
## Slow on cold start
boot/alpha.case
boot/beta.case

## Known drift
drift/one.case

## Rounding
## see tracker/12
math/round.case
math/trunc.case

## Flaky
net/retry.case
";

const NEW_A: &str = "\n## Added by A\nnew/a.case\n";
const NEW_B: &str = "\n## Added by B\nnew/b.case\n";

fn plus(tail: &str) -> String {
    format!("{BASE}{tail}")
}

/// `BASE` with `from` replaced; it must be there.
fn with(from: &str, to: &str) -> String {
    replaced(BASE, from, to)
}

fn replaced(text: &str, from: &str, to: &str) -> String {
    assert!(text.contains(from), "no {from:?}");
    text.replacen(from, to, 1)
}

const DRIFT: &str = "## Known drift\ndrift/one.case\n\n";
const ROUNDING: &str = "## Rounding\n## see tracker/12\nmath/round.case\nmath/trunc.case\n\n";

#[test]
fn both_sides_append_a_block() {
    assert_clean(
        "append",
        LIST,
        [BASE, &plus(NEW_A), &plus(NEW_B)],
        &plus(&format!("{NEW_A}{NEW_B}")),
        &plus(&format!("{NEW_B}{NEW_A}")),
    );
}

#[test]
fn neighbouring_blocks_removed() {
    let want = replaced(&with(DRIFT, ""), ROUNDING, "");
    let (ours, theirs) = (with(DRIFT, ""), with(ROUNDING, ""));
    assert_clean("removed", LIST, [BASE, &ours, &theirs], &want, &want);
}

#[test]
fn another_block_edited_beside_appends() {
    let edit = |text: &str| replaced(text, "boot/beta.case\n", "boot/beta.case\nboot/gamma.case\n");
    let gone = |text: &str| replaced(&edit(text), DRIFT, "");
    assert_clean(
        "edit, removal and append",
        LIST,
        [BASE, &gone(&plus(NEW_A)), &plus(NEW_B)],
        &gone(&plus(&format!("{NEW_A}{NEW_B}"))),
        &gone(&plus(&format!("{NEW_B}{NEW_A}"))),
    );
}

#[test]
fn an_identical_added_block_is_kept_once() {
    let same = "\n## Same\nnew/same.case\n";
    let ours = plus(&format!("{same}{NEW_A}"));
    let theirs = plus(&format!("{same}{NEW_B}"));
    assert_clean(
        "same block",
        LIST,
        [BASE, &ours, &theirs],
        &plus(&format!("{same}{NEW_A}{NEW_B}")),
        &plus(&format!("{same}{NEW_B}{NEW_A}")),
    );
}

#[test]
fn a_double_blank_line_is_kept() {
    let wide = |text: &str| replaced(text, "\n## Rounding", "\n\n## Rounding");
    let base = wide(BASE);
    let (a, b) = (format!("\n{NEW_A}"), NEW_B);
    assert_clean(
        "double blank",
        LIST,
        [&base, &format!("{base}{a}"), &format!("{base}{b}")],
        &format!("{base}{a}{b}"),
        &format!("{base}{b}{a}"),
    );
}

/// Refusal 1.
#[test]
fn reordered_blocks_conflict() {
    let ours = replaced(&with(DRIFT, ""), ROUNDING, &format!("{ROUNDING}{DRIFT}")) + NEW_A;
    assert_conflict("reordered", LIST, [BASE, &ours, &plus(NEW_B)]);
}

/// Refusal 2.
#[test]
fn a_block_changed_twice_conflicts() {
    let edit = |new: &str| with("drift/one.case\n", new);
    let removed = with(DRIFT, "");
    let edited = edit("drift/one.case\ndrift/two.case\n");
    assert_conflict("removed and edited", LIST, [BASE, &removed, &edited]);
    let other = edit("drift/one.case\ndrift/three.case\n");
    assert_conflict("edited twice", LIST, [BASE, &edited, &other]);
}

/// Refusal 3.
#[test]
fn a_block_renamed_twice_conflicts() {
    let named = |name: &str| with("## Known drift\ndrift/one.case", name);
    let ours = named("## Old drift\nold/x.case");
    let theirs = named("## New drift\nnew/y.case");
    assert_conflict("two renames", LIST, [BASE, &ours, &theirs]);
    // One side only removed it, and the other's new block stands elsewhere.
    let ours = with(DRIFT, "") + NEW_A;
    let theirs = with(DRIFT, "") + NEW_B;
    assert_conflict("removed by both", LIST, [BASE, &ours, &theirs]);
}

/// Refusal 4.
#[test]
fn one_heading_added_twice_conflicts() {
    let new = |entry: &str| format!("\n## Added\n{entry}\n");
    let sides = [plus(&new("new/a.case")), plus(&new("new/b.case"))];
    assert_conflict("other entries", LIST, [BASE, &sides[0], &sides[1]]);
    let block = "## Added\nnew/a.case\n\n";
    let ours = with(DRIFT, &format!("{block}{DRIFT}")) + NEW_A;
    let theirs = with(ROUNDING, &format!("{block}{ROUNDING}")) + NEW_B;
    assert_conflict("other places", LIST, [BASE, &ours, &theirs]);
}

/// Refusal 5.
#[test]
fn a_shared_heading_line_conflicts() {
    let new = |head: &str, entry: &str| plus(&format!("\n{head}\n{entry}\n"));
    let ours = new("## Added by A\n## see tracker/40", "new/a.case");
    let theirs = new("## Added by B\n## See tracker/40", "new/b.case");
    assert_conflict("both added", LIST, [BASE, &ours, &theirs]);
    let ours = new("## Added", "new/a.case");
    let theirs = new("## Added:", "new/b.case");
    assert_conflict("closing colon", LIST, [BASE, &ours, &theirs]);
    let ours = with(DRIFT, "") + NEW_A;
    let theirs = new("## known drift", "new/b.case");
    assert_conflict("removed and added", LIST, [BASE, &ours, &theirs]);
}

/// Refusal 6.
#[test]
fn an_entry_under_two_headings_conflicts() {
    let new = |side: &str, entry: &str| plus(&format!("\n## Added by {side}\n{entry}\n"));
    let ours = new("A", "new/same.case");
    let theirs = new("B", "new/same.case");
    assert_conflict("one entry", LIST, [BASE, &ours, &theirs]);
    let theirs = new("B", "New/same.case=2");
    assert_conflict("one key", LIST, [BASE, &ours, &theirs]);
    // Moved by one side, removed by the other with its block.
    let ours = new("A", "drift/one.case");
    let theirs = with(DRIFT, "") + NEW_B;
    assert_conflict("removed and added", LIST, [BASE, &ours, &theirs]);
}

/// Refusal 7.
#[test]
fn a_block_added_after_a_removed_one_conflicts() {
    let ours = with(DRIFT, "");
    let theirs = with(DRIFT, &format!("{DRIFT}## Added\nnew/b.case\n\n"));
    assert_conflict("after a removed block", LIST, [BASE, &ours, &theirs]);
}

/// Refusal 8.
#[test]
fn a_group_heading_removed_beside_an_added_block_conflicts() {
    let group = "# Group\n\n";
    let base = with(DRIFT, &format!("{group}{DRIFT}"));
    let ours = replaced(&base, group, "") + NEW_A;
    let theirs = format!("{base}{NEW_B}");
    assert_conflict("group heading", LIST, [&base, &ours, &theirs]);
    // With the group kept, the same appends merge.
    assert_clean(
        "group heading kept",
        LIST,
        [&base, &format!("{base}{NEW_A}"), &theirs],
        &format!("{base}{NEW_A}{NEW_B}"),
        &format!("{base}{NEW_B}{NEW_A}"),
    );
}

/// Refusal 9.
#[test]
fn added_blocks_that_may_nest_conflict() {
    let ours = plus("\n## Group\n\n## Added by A\nnew/a.case\n");
    assert_conflict("heading only", LIST, [BASE, &ours, &plus(NEW_B)]);
    let ours = plus("\n# Added by A\nnew/a.case\n");
    assert_conflict("heading level", LIST, [BASE, &ours, &plus(NEW_B)]);
}

/// A side's new block, or a base block, must not change parents through what
/// the other side did.
#[test]
fn an_added_block_keeps_its_parent() {
    const WINDOWS: &str = "# Windows\nw1\n\n";
    const DISK: &str = "## disk\nd1\n";
    let base = &format!("# Linux\nl1\n\n{WINDOWS}## network\nn1\n\n{DISK}");
    let gpu = |text: &str| format!("{text}\n## gpu\ng1\n");
    let audio = &format!("{base}\n## audio\na1\n");

    let ours = gpu(&replaced(base, WINDOWS, ""));
    assert_conflict("parent removed", LIST, [base, &ours, audio]);
    let ours = gpu(&replaced(base, "# Windows", "# macOS"));
    assert_conflict("parent renamed", LIST, [base, &ours, audio]);
    let ours = gpu(&replaced(base, DISK, &format!("# BSD\nb1\n\n{DISK}")));
    assert_conflict("parent added", LIST, [base, &ours, audio]);
    let ours = replaced(base, WINDOWS, "");
    let theirs = replaced(base, WINDOWS, &format!("# BSD\nb1\n\n{WINDOWS}"));
    assert_conflict("base blocks adopted", LIST, [base, &ours, &theirs]);

    assert_clean(
        "both append",
        LIST,
        [base, &gpu(base), audio],
        &format!("{base}\n## gpu\ng1\n\n## audio\na1\n"),
        &format!("{base}\n## audio\na1\n\n## gpu\ng1\n"),
    );
}

/// Each side removed another copy; the merge would keep none.
#[test]
fn an_entry_removed_from_two_blocks_conflicts() {
    let base = "## A\nsame/x\na/one\n\n## B\nb/one\nsame/x\n";
    let ours = replaced(base, "## A\nsame/x\n", "## A\n") + NEW_A;
    let theirs = replaced(base, "b/one\nsame/x\n", "b/one\n") + NEW_B;
    assert_conflict("two copies", LIST, [base, &ours, &theirs]);
}

/// Refusal 10.
#[test]
fn an_added_block_without_a_heading_conflicts() {
    let ours = format!("new/a.case\n\n{BASE}{NEW_A}");
    assert_conflict("no heading", LIST, [BASE, &ours, &plus(NEW_B)]);
}

/// A section line reaches past blank lines and headings, so the other side's
/// block could land in the wrong section.
#[test]
fn section_lines_conflict() {
    let plain = "# libs\nanvil/1.3\n\n# build\nbellows/3.2\n\n# more libs\ncrucible/1.4\n";
    let sections = "# libs\n[needs]\nanvil/1.3\n\n# build\n[tools]\nbellows/3.2\n\n\
                    # more libs\n[tests]\ncrucible/1.4\n";
    let mocks = "\n# mocks\ndynamo/47\n";
    for section in ["[options]", "options:"] {
        for (what, base, new) in [
            ("in a new block", sections, format!("\n# linking\n{section}\nanvil/*:shared=True\n")),
            ("inside the last block", sections, format!("\n{section}\nanvil/*:shared=True\n")),
            ("only in the new block", plain, format!("\n# linking\n{section}\nanvil/*:shared=True\n")),
            ("only in the last block", plain, format!("\n{section}\nanvil/*:shared=True\n")),
        ] {
            let sides = [format!("{base}{new}"), format!("{base}{mocks}")];
            for path in ["conanfile.txt", LIST] {
                assert_conflict(&format!("{section} {what}"), path, [base, &sides[0], &sides[1]]);
            }
        }
    }
    // Without a section line the same append merges.
    let link = "\n# linking\nforge/2\n";
    assert_clean(
        "no section",
        "conanfile.txt",
        [plain, &format!("{plain}{link}"), &format!("{plain}{mocks}")],
        &format!("{plain}{link}{mocks}"),
        &format!("{plain}{mocks}{link}"),
    );
}

#[test]
fn text_that_is_no_headed_list_conflicts() {
    let sides = |base: &str| [base.into(), format!("{base}{NEW_A}"), format!("{base}{NEW_B}")];
    let stays = |what: &str, path: &str, [b, o, t]: [String; 3]| {
        assert_conflict(what, path, [&b, &o, &t]);
    };
    stays("prose", LIST, sides(&with("drift/one.case", "This one drifts.")));
    for path in ["LICENSE.txt", "CMakeLists.txt", "robots.txt", "accepted.lst"] {
        stays(path, path, sides(BASE));
    }
    stays("CRLF", LIST, sides(BASE).map(|s| s.replace('\n', "\r\n")));
    let cut = |s: String| s.strip_suffix('\n').unwrap().to_owned();
    stays("no final newline", LIST, sides(BASE).map(cut));
    stays("one block", LIST, sides("## Only\na/b.case\n"));
    stays("no headings", LIST, sides("b.case\na.case\n\nd.case\nc.case\n"));
    for (what, line) in [
        ("indented", "  drift/one.case"),
        ("negation", "!drift/one.case"),
        ("slashes", "// drift"),
        ("marker", "======="),
        ("control character", "drift\u{1}"),
    ] {
        stays(what, LIST, sides(&with("drift/one.case", line)));
    }
    stays("heading twice", LIST, sides(&with("## Flaky", "## Known drift")));
    stays("blank first line", LIST, sides(&format!("\n{BASE}")));
    let [b, o, t] = sides(BASE);
    stays("blank last line", LIST, [b, o + "\n", t]);
}

const PACKAGES: &str = "\
# Made by a script.

anvil<2
bellows>=1.4
crucible<9
forge<3; platform_system != 'Windows'
hammer==2.1
tongs
";

fn pip(from: &str, to: &str) -> String {
    replaced(PACKAGES, from, to)
}

#[test]
fn a_removal_beside_an_addition_merges() {
    let ours = pip("crucible<9\n", "");
    let theirs = pip("crucible<9\n", "crucible<9\ndynamo<5\n");
    let want = pip("crucible<9\n", "dynamo<5\n");
    assert_clean("sorted", PIP, [PACKAGES, &ours, &theirs], &want, &want);

    let theirs = pip("crucible<9\n", "crucible<9\ndynamo @ https://example.com/dynamo.whl\n");
    let want = pip("crucible<9\n", "dynamo @ https://example.com/dynamo.whl\n");
    assert_clean("a named URL", PIP, [PACKAGES, &ours, &theirs], &want, &want);

    // Unsorted: after the nearest line above it that is still there.
    let base = "tongs\nanvil<2\ncrucible<9\nbellows\n";
    let ours = replaced(base, "crucible<9\n", "");
    let theirs = replaced(base, "crucible<9\n", "crucible<9\nzinc\niron\n");
    let want = "tongs\nanvil<2\nzinc\niron\nbellows\n";
    assert_clean("unsorted", PIP, [base, &ours, &theirs], want, want);
}

#[test]
fn a_sorted_file_beside_an_addition_merges() {
    let base = "# Made by a script.\n\ntongs\nForge<3\nanvil<2\nhammer>=2\nbellows\n";
    let ours = "# Made by a script.\n\nForge<3\nanvil<2\nbellows\nhammer>=2\ntongs\n";
    let theirs = replaced(base, "anvil<2\n", "anvil<2\ncrucible<9\n");
    let want = replaced(ours, "bellows\n", "bellows\ncrucible<9\n");
    assert_clean("sorted by one side", PIP, [base, ours, &theirs], &want, &want);
}

#[test]
fn doubtful_requirements_conflict() {
    let gone = pip("crucible<9\n", "");
    let add = |new: &str| pip("crucible<9\n", &format!("crucible<9\n{new}"));
    let cases: &[(&str, String, String)] = &[
        ("two limits", add("dynamo<5\n"), add("dynamo<6\n")),
        ("two limits beside a removal", pip("crucible<9\n", "dynamo<5\n"), add("dynamo<6\n")),
        ("removed and bumped", gone.clone(), pip("crucible<9", "crucible<10")),
        ("a rename beside an addition", pip("crucible<9", "kiln<9"), add("dynamo\n")),
        ("both only remove", gone.clone(), pip("forge<3; platform_system != 'Windows'\n", "")),
        ("a bare URL", gone.clone(), add("git+https://example.com/dynamo\n")),
        ("a file name", gone.clone(), add("dynamo-1.0-py3-none-any.whl\n")),
        ("a path", gone.clone(), add("vendor/dynamo\n")),
        ("a Windows path", gone.clone(), add("vendor\\dynamo\n")),
        ("a path after extras", gone.clone(), add("dynamo[x]/sub\n")),
        ("extras left open", gone.clone(), add("dynamo[x\n")),
        ("an archive", gone.clone(), add("dynamo-1.0.tbz\n")),
        ("a host and path", gone.clone(), add("git@example.com:some/dynamo\n")),
        (
            "a bare URL with an @ in its comment",
            gone.clone(),
            add("git+https://example.com/dynamo  # pinned @ v1\n"),
        ),
        ("an option", gone.clone(), add("-r more.txt\n")),
        ("a comment", gone.clone(), add("# for sparks\ndynamo\n")),
        ("a package listed twice", gone.clone(), add("Anvil\n")),
    ];
    for (what, ours, theirs) in cases {
        assert_conflict(what, PIP, [PACKAGES, ours, theirs]);
    }

    // The path may be the very package the other side removed.
    assert_conflict(
        "a path to the removed package",
        PIP,
        ["flask\nanvil\nzinc\n", "anvil\nzinc\n", "flask\nvendor/flask\nanvil\nzinc\n"],
    );
    assert_conflict(
        "a removed path",
        PIP,
        [
            "anvil\nvendor/flask\nzinc\n",
            "anvil\nzinc\n",
            "anvil\nvendor/flask\nflask\nzinc\n",
        ],
    );

    // The comment is about the removed package, not the new one.
    let base = "anvil\n# melts at 900\ncrucible\nbellows\n";
    let ours = "anvil\n# melts at 900\nbellows\n";
    let theirs = "anvil\n# melts at 900\ncrucible\ndynamo\nbellows\n";
    assert_conflict("comment above", PIP, [base, ours, theirs]);

    let base = "anvil\n# old note\ncrucible\nbellows\n";
    let ours = "anvil\n# new note\nbellows\n";
    let theirs = "anvil\n# old note\ncrucible\ndynamo\nbellows\n";
    assert_conflict("a changed comment", PIP, [base, ours, theirs]);

    let crlf = |s: &str| s.replace('\n', "\r\n");
    let (b, o, t) = (crlf(PACKAGES), crlf(&gone), crlf(&add("dynamo\n")));
    assert_conflict("CRLF", PIP, [&b, &o, &t]);
}

type Pair = (String, String);
/// Blocks in order: heading, entries.
type Blocks = Vec<(String, Vec<String>)>;
/// One side's edits and names, for [`edited`].
type Edits = (Vec<u8>, Vec<u8>);

fn text(blocks: &Blocks) -> String {
    let block = |(h, e): &(String, Vec<String>)| format!("## {h}\n{}\n", e.join("\n"));
    blocks.iter().map(block).collect::<Vec<_>>().join("\n")
}

/// Every `(heading, entry)` of a text, with how often it is there.
fn pairs(text: &str) -> BTreeMap<Pair, usize> {
    let mut found = BTreeMap::new();
    let mut heading = String::new();
    for l in text.lines().filter(|l| !l.is_empty()) {
        match l.strip_prefix("## ") {
            Some(h) => heading = h.into(),
            None => *found.entry((heading.clone(), l.into())).or_insert(0) += 1,
        }
    }
    found
}

/// Per base block one number: what a side does to it and puts after it.
/// Names come from small pools, so the sides often clash.
fn edited(base: &Blocks, edits: &[u8], names: &[u8]) -> Blocks {
    let mut out = Blocks::new();
    let mut names = names.iter();
    for (i, (h, entries)) in base.iter().enumerate() {
        let edit = edits.get(i).copied().unwrap_or(99);
        let mut entries = entries.clone();
        match edit {
            0..=7 => entries.clear(),
            8..=13 => {
                entries.pop();
            }
            14..=19 => entries.extend(names.next().map(|n| format!("n{n}"))),
            _ => {}
        }
        if !entries.is_empty() {
            out.push((h.clone(), entries));
        }
        // More often after the last block, as people append.
        if (20..=25).contains(&edit) || (i + 1 == base.len() && edit % 4 != 0) {
            if let (Some(h), Some(e)) = (names.next(), names.next()) {
                out.push((format!("New {h}"), vec![format!("n{e}")]));
            }
        }
    }
    let mut seen = BTreeSet::new();
    out.retain(|(h, _)| seen.insert(h.clone()));
    out
}

/// Random blocks, random edits: no panic, and a clean result where git
/// conflicts holds exactly the three-way set of `(heading, entry)` pairs,
/// each once, in both side orders.
#[test]
fn clean_means_the_three_way_set() {
    let side = || {
        (
            prop::collection::vec(0u8..100, 6),
            prop::collection::vec(0u8..40, 20),
        )
    };
    let input = (prop::collection::vec(1usize..4, 2..6), side(), side());
    let merged = std::cell::Cell::new(0);
    let check = |(sizes, ours, theirs): (Vec<usize>, Edits, Edits)| {
        let base: Blocks = sizes
            .iter()
            .enumerate()
            .map(|(i, n)| {
                let entries = (0..*n).map(|e| format!("b{i}/{e}")).collect();
                (format!("Block {i}"), entries)
            })
            .collect();
        let [b, o, t] = [
            text(&base),
            text(&edited(&base, &ours.0, &ours.1)),
            text(&edited(&base, &theirs.0, &theirs.1)),
        ];
        for (o, t) in [(&o, &t), (&t, &o)] {
            let (clean, got) = merge(LIST, &b, o, t);
            let lm = git(&b, o, t);
            if lm.is_clean() || !clean {
                prop_assert_eq!((clean, got), (lm.is_clean(), lm.text));
                continue;
            }
            let [pb, po, pt] = [pairs(&b), pairs(o), pairs(t)];
            let every: BTreeSet<_> = pb.keys().chain(po.keys()).chain(pt.keys()).collect();
            let want: BTreeMap<Pair, usize> = every
                .into_iter()
                .filter(|p| {
                    let [b, o, t] = [&pb, &po, &pt].map(|m| m.contains_key(*p));
                    if b { o && t } else { o || t }
                })
                .map(|p| (p.clone(), 1))
                .collect();
            prop_assert_eq!(pairs(&got), want);
            merged.set(merged.get() + 1);
        }
        Ok(())
    };
    let env = Config::default();
    let config = Config {
        cases: env.cases.max(2048),
        rng_seed: match env.rng_seed {
            RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
            fixed => fixed,
        },
        failure_persistence: None,
        ..env
    };
    TestRunner::new(config).run(&input, check).unwrap();
    // Refusing everything would pass the checks above.
    assert!(merged.get() >= 100, "only {} merged", merged.get());
}

/// Odd text never panics.
#[test]
fn odd_input_does_not_panic() {
    let texts = [
        "", "\n", "#", "#\n", "é\n", "# é\né\n", "#\n\n#\n", BASE, PACKAGES, "a\n\n# b\nc\n\n## d\ne\n",
        "# b\nc\n\n## d\n", "# b\nc\n\n# d\ne\n", "# d\ne\n\n# b\nc\n", "é==1\né\n", "a\\\n",
        "a[\n", "a[x]@\n", "a/b\n", "### a\nb\n\n# c\n\n## d\ne\n",
    ];
    for b in texts {
        for o in texts {
            for t in texts {
                merge(LIST, b, o, t);
                merge(PIP, b, o, t);
            }
        }
    }
}
