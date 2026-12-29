//! Requirements files with a comment above each package, merged block by
//! block (bead yonk-h6z5s). Every case is one git's line merge conflicts on;
//! whatever is in doubt stays a conflict.

use std::path::Path;
use yonk_core::merge::merge_files_report;
use yonk_core::{line, MergeOptions, MergeOutcome};

const HEAD: &str = "# Example Hub, all integrations\n-r requirements.txt\n";

/// The packages of base. `nori` is commented out, and `vaultar` ends like an
/// archive.
const BASE: &[&str] = &[
    "# hub.components.amber\namber-api==1.0.0",
    "# hub.components.birch\nbirch==2.1.0",
    "# hub.components.cedar\n# hub.components.cone\ncedar[fast]==0.4",
    "# hub.components.maple\nmaple==3.0.1",
    "# hub.components.kelp\n# nori==1.9.3",
    "# hub.components.olive\nolive>=5.0",
    "# hub.components.poplar\npoplar==6.2.0",
    "# hub.components.vault\nvaultar==7.0.0",
];

/// Two different packages for the same place, between `cedar` and `maple`.
const ELDER: &str = "# hub.components.elder\nelder==1.1";
const FERN: &str = "# hub.components.fern\nfern==2.2";

fn file(head: &str, blocks: &[&str]) -> String {
    format!("{head}\n{}\n", blocks.join("\n\n"))
}

/// Base with `new` put in before `maple`, after each `(from, to)` in `edits`
/// replaced one block (`to` empty: removed it).
fn side(new: &[&str], edits: &[(&str, &str)]) -> String {
    let mut blocks = Vec::new();
    for block in BASE {
        if block.ends_with("maple==3.0.1") {
            blocks.extend_from_slice(new);
        }
        match edits.iter().find(|(from, _)| block.ends_with(from)) {
            Some((_, "")) => {}
            Some((_, to)) => blocks.push(to),
            None => blocks.push(block),
        }
    }
    file(HEAD, &blocks)
}

fn merge(what: &str, base: &str, ours: &str, theirs: &str) -> MergeOutcome {
    let git = line::merge_lines(base, ours, theirs, &line::Labels::default());
    assert!(!git.is_clean(), "{what}: git is clean");
    let path = Path::new("requirements_all.txt");
    merge_files_report(path, base, ours, theirs, &MergeOptions::default())
        .unwrap()
        .outcome
}

fn assert_clean(what: &str, [base, ours, theirs]: [&str; 3], want: &str) {
    for (o, t) in [(ours, theirs), (theirs, ours)] {
        match merge(what, base, o, t) {
            MergeOutcome::Clean(text) => assert_eq!(text, want, "{what}"),
            MergeOutcome::Conflict { merged, .. } => panic!("{what}: conflict:\n{merged}"),
        }
    }
}

fn assert_conflict(what: &str, [base, ours, theirs]: [&str; 3]) {
    for (o, t) in [(ours, theirs), (theirs, ours)] {
        let outcome = merge(what, base, o, t);
        assert!(outcome.conflicts() > 0, "{what}: {outcome:?}");
    }
}

#[test]
fn different_packages_at_one_place_are_both_kept() {
    let base = side(&[], &[]);
    let (ours, theirs) = (side(&[ELDER], &[]), side(&[FERN], &[]));
    assert_clean(
        "one each",
        [&base, &ours, &theirs],
        &side(&[ELDER, FERN], &[]),
    );
}

#[test]
fn bumps_and_removals_elsewhere_are_kept_too() {
    let base = side(&[], &[]);
    let bump = ("birch==2.1.0", "# hub.components.birch\nbirch==2.2.0");
    let gone = ("poplar==6.2.0", "");
    let theirs_bump = ("vaultar==7.0.0", "# hub.components.vault\nvaultar==7.1.0");
    let ours = side(&[ELDER], &[bump, gone]);
    let theirs = side(&[FERN], &[theirs_bump]);
    let want = side(&[ELDER, FERN], &[bump, gone, theirs_bump]);
    assert_clean("bump and removal", [&base, &ours, &theirs], &want);
}

#[test]
fn the_order_of_the_file_decides() {
    // By bytes `foo-bar==1` comes before `foo==1`, by name it would not.
    let base = side(&[], &[]);
    let foo = "# hub.components.foo\nfoo==1";
    let foo_bar = "# hub.components.foo_bar\nfoo-bar==1";
    let (ours, theirs) = (side(&[foo], &[]), side(&[foo_bar], &[]));
    assert_clean(
        "byte order",
        [&base, &ours, &theirs],
        &side(&[foo_bar, foo], &[]),
    );
}

#[test]
fn one_package_changed_in_two_ways_conflicts() {
    let base = side(&[], &[]);
    let same = |ours: &str, theirs: &str| {
        let ours = side(&[ELDER, ours], &[]);
        let theirs = side(&[theirs, FERN], &[]);
        assert_conflict("same package", [&base, &ours, &theirs]);
    };
    for name in ["elm-kit", "elm_kit", "elm.kit", "ELM-Kit"] {
        same(
            "# hub.components.elm\nelm-kit==1.0",
            &format!("# hub.components.elm\n{name}==2.0"),
        );
    }
    let birch = "birch==2.1.0";
    let bumped = "# hub.components.birch\nbirch==2.2.0";
    let higher = "# hub.components.birch\nbirch==2.3.0";
    let noted = "# hub.components.birch\n# hub.components.bark\nbirch==2.1.0";
    for (what, ours, theirs) in [
        ("two bumps", bumped, higher),
        ("bump and removal", bumped, ""),
        ("comment and bump", noted, bumped),
        ("comment and removal", noted, ""),
    ] {
        let ours = side(&[ELDER], &[(birch, ours)]);
        let theirs = side(&[FERN], &[(birch, theirs)]);
        assert_conflict(what, [&base, &ours, &theirs]);
    }
}

/// Both sides took `birch` out, so its own block agrees, but at least one of
/// them put something in its place.
#[test]
fn a_package_replaced_on_one_side_and_gone_on_the_other_conflicts() {
    let base = side(&[], &[]);
    let birch = "birch==2.1.0";
    let replaced = "# hub.components.birch\nbirchng==1.0";
    let other_user = "# hub.components.bark\nbirchlib==3.0";
    let cedar = "cedar[fast]==0.4";
    let cedar_for_birch =
        "# hub.components.birch\n# hub.components.cedar\n# hub.components.cone\ncedar[fast]==0.4";
    for (what, ours, theirs) in [
        (
            "replaced and deleted",
            side(&[], &[(birch, replaced)]),
            side(&[], &[(birch, "")]),
        ),
        (
            "replaced, and deleted with an unrelated addition",
            side(&[], &[(birch, replaced)]),
            side(&[FERN], &[(birch, "")]),
        ),
        (
            "replaced in two ways under different comments",
            side(&[], &[(birch, replaced)]),
            side(&[], &[(birch, other_user)]),
        ),
        (
            "replaced by a kept package, and deleted",
            side(&[], &[(birch, ""), (cedar, cedar_for_birch)]),
            side(&[], &[(birch, "")]),
        ),
    ] {
        assert_conflict(what, [&base, &ours, &theirs]);
    }
}

#[test]
fn option_lines_conflict() {
    let base = side(&[], &[]);
    let theirs = side(&[FERN], &[]);
    for head in [
        "# Example Hub, all integrations\n-r requirements_core.txt\n",
        "# Example Hub, all integrations\n-r requirements.txt\n-c limits.txt\n",
        "# Example Hub, all integrations\n--index-url https://pypi.example.org/simple\n-r requirements.txt\n",
        "# Example Hub, all integrations\n",
    ] {
        let ours = side(&[ELDER], &[]).replacen(HEAD, head, 1);
        assert_conflict(head, [&base, &ours, &theirs]);
    }
    // Between the packages.
    let ours = side(&[ELDER, "-c limits.txt"], &[]);
    assert_conflict("option among packages", [&base, &ours, &theirs]);
}

#[test]
fn doubtful_files_conflict() {
    let base = side(&[], &[]);
    let (ours, theirs) = (side(&[ELDER], &[]), side(&[FERN], &[]));

    let rival = side(&["# hub.components.elder\nfern==2.2"], &[]);
    assert_conflict("two packages for one user", [&base, &ours, &rival]);

    let enabled = "# hub.components.kelp\nnori==1.9.3";
    let bumped = "# hub.components.kelp\n# nori==1.9.4";
    for change in [enabled, bumped, ""] {
        let ours = side(&[ELDER], &[("nori==1.9.3", change)]);
        assert_conflict("commented-out pin", [&base, &ours, &theirs]);
    }

    let unsorted = |text: &str| text.replace("amber-api", "zinnia");
    assert_conflict(
        "unsorted",
        [&unsorted(&base), &unsorted(&ours), &unsorted(&theirs)],
    );

    let url = side(&["# hub.components.fern\n./wheels/fern.whl"], &[]);
    assert_conflict("path", [&base, &ours, &url]);
}
