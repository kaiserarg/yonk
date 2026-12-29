//! Providers each side added to a Go `wire.NewSet(...)` (bead yonk-cw5k9.68):
//! all are kept, and what must stay a conflict.

use std::path::Path;
use yonk_core::line::DiffAlgorithm;
use yonk_core::merge::merge_files;
use yonk_core::{MergeOptions, MergeOutcome};

fn merge([base, ours, theirs]: [&str; 3], diff: DiffAlgorithm) -> MergeOutcome {
    let mut opts = MergeOptions::default();
    opts.line.diff_algorithm = diff;
    merge_files(Path::new("a.go"), base, ours, theirs, &opts).expect("merge never errors")
}

/// Merge with the default diff and with the merge driver's (histogram).
fn each_diff(texts: [&str; 3], check: impl Fn(&str, MergeOutcome)) {
    for diff in [DiffAlgorithm::Myers, DiffAlgorithm::Histogram] {
        check(&format!("{diff:?}"), merge(texts, diff));
    }
}

fn assert_merges(texts: [&str; 3], want: &str) {
    each_diff(texts, |how, got| match got {
        MergeOutcome::Clean(text) => assert_eq!(text, want, "{how}"),
        MergeOutcome::Conflict { merged, .. } => panic!("{how} conflicts:\n{merged}"),
    });
}

/// `wants`: the result, and the one with the sides swapped.
fn assert_clean([base, ours, theirs]: [&str; 3], wants: [&str; 2]) {
    assert_merges([base, ours, theirs], wants[0]);
    assert_merges([base, theirs, ours], wants[1]);
}

fn assert_conflict([base, ours, theirs]: [&str; 3]) {
    for texts in [[base, ours, theirs], [base, theirs, ours]] {
        each_diff(texts, |how, got| {
            if let MergeOutcome::Clean(text) = got {
                panic!("{how} merges clean:\n{text}");
            }
        });
    }
}

/// `@` marks where the tests add lines.
const FILE: &str = r#"package kitchen

import (
	"github.com/google/wire"

	"example.com/kitchen/bake"
	"example.com/kitchen/store"
)

var Tools = wire.NewSet(
	store.ProvideKnife,
	store.ProvideSpoon,
)

var Kitchen = wire.NewSet(
	bake.ProvideOven,
	wire.Bind(new(bake.Heater), new(*bake.Oven)),

	// What is kept cold.
	store.ProvideFridge, // needs power
@	store.ProvideShelf,
)

func Open() string { return "open" }
"#;

const OURS: &str = "\tbake.ProvideMixer,\n";
const THEIRS: &str = "\tstore.ProvideFreezer,\n";

/// `template` with nothing, `ours`, `theirs`, and both in each order at `@`.
fn versions(template: &str, ours: &str, theirs: &str) -> [String; 5] {
    let both = format!("{ours}{theirs}");
    let swapped = format!("{theirs}{ours}");
    ["", ours, theirs, &both, &swapped].map(|lines| template.replace('@', lines))
}

fn clean(template: &str, ours: &str, theirs: &str) {
    let [b, o, t, x, y] = versions(template, ours, theirs);
    assert_clean([&b, &o, &t], [&x, &y]);
}

fn conflict(template: &str, ours: &str, theirs: &str) {
    let [b, o, t, ..] = versions(template, ours, theirs);
    assert_conflict([&b, &o, &t]);
}

/// The template with one thing changed.
fn with(from: &str, to: &str) -> String {
    assert!(FILE.contains(from), "{from}");
    FILE.replace(from, to)
}

/// `text` with one thing changed on one side only.
fn edit(text: &str, from: &str, to: &str) -> String {
    assert_eq!(text.matches(from).count(), 1, "{from}");
    text.replace(from, to)
}

#[test]
fn a_provider_from_each_side_is_kept_ours_first() {
    clean(FILE, OURS, THEIRS);
}

#[test]
fn two_providers_of_one_side_stay_in_order() {
    let two = "\tbake.ProvideMixer,\n\tbake.ProvideWhisk,\n";
    clean(FILE, two, THEIRS);
}

#[test]
fn bare_names_are_kept() {
    clean(FILE, "\tProvideCook,\n", "\tProvideWaiter,\n");
    clean(FILE, "\tnewCook,\n", THEIRS);
}

#[test]
fn a_name_with_settings_in_it_is_no_set() {
    clean(FILE, "\tbake.ProvideSettings,\n", THEIRS);
}

#[test]
fn the_first_and_the_last_place_work_too() {
    let none = with("@", "");
    let first = none.replace("\tbake.ProvideOven,\n", "@\tbake.ProvideOven,\n");
    let last = none.replace("\tstore.ProvideShelf,\n", "\tstore.ProvideShelf,\n@");
    clean(&first, OURS, THEIRS);
    clean(&last, OURS, THEIRS);
}

#[test]
fn crlf_line_endings_are_kept() {
    let crlf = |text: &str| text.replace('\n', "\r\n");
    clean(&crlf(FILE), &crlf(OURS), &crlf(THEIRS));
}

#[test]
fn wire_may_have_another_name() {
    let file = with("\"github.com/google/wire\"", "di \"github.com/google/wire\"");
    clean(&file.replace("wire.", "di."), OURS, THEIRS);
}

/// The set as one spec of a `var (...)` group.
#[test]
fn a_set_in_a_var_group_is_merged() {
    let file = with("var Kitchen = ", "var (\n\tPort = 80\n\n\tKitchen = ");
    let file = file.replace("ProvideShelf,\n)\n", "ProvideShelf,\n\t)\n)\n");
    clean(&file, OURS, THEIRS);
}

/// The shape of one of the real files.
#[test]
fn a_provider_one_side_removed_from_another_set_stays_removed() {
    let [b, o, t, x, y] = versions(FILE, OURS, THEIRS);
    let drop = |text: &str| edit(text, "\tstore.ProvideKnife,\n", "");
    assert_clean([&b, &drop(&o), &t], [&drop(&x), &drop(&y)]);
}

#[test]
fn an_import_one_side_added_for_its_provider_is_kept() {
    let [b, o, t, x, y] = versions(FILE, "\tcool.ProvideFan,\n", THEIRS);
    let import = |text: &str| {
        let store = "\t\"example.com/kitchen/store\"\n";
        let both = format!("\t\"example.com/kitchen/cool\"\n{store}");
        edit(text, store, &both)
    };
    assert_clean([&b, &import(&o), &t], [&import(&x), &import(&y)]);
}

#[test]
fn another_function_conflicts() {
    for call in ["= wire.Build(", "= newList(", "= bake.NewList("] {
        conflict(&with("= wire.NewSet(", call), OURS, THEIRS);
    }
}

#[test]
fn new_set_of_another_package_conflicts() {
    let other = with("github.com/google/wire", "example.com/kitchen/wire");
    conflict(&other, OURS, THEIRS);
    let none = with("\t\"github.com/google/wire\"\n\n", "");
    conflict(&none, OURS, THEIRS);
    let wrong = with("Kitchen = wire.NewSet(", "Kitchen = bake.NewSet(");
    conflict(&wrong, OURS, THEIRS);
}

#[test]
fn a_dot_import_conflicts() {
    let dot = with("\t\"example.com/kitchen/bake\"\n", "\t\"example.com/kitchen/bake\"\n\t. \"example.com/kitchen/plate\"\n");
    conflict(&dot, OURS, THEIRS);
}

#[test]
fn the_same_provider_on_both_sides_conflicts() {
    let ours = format!("{OURS}\tbake.ProvideWhisk,\n");
    let theirs = format!("{OURS}{THEIRS}");
    conflict(FILE, &ours, &theirs);
}

#[test]
fn the_same_provider_under_two_package_names_conflicts() {
    let import = "\t\"example.com/kitchen/bake\"\n";
    let both = format!("{import}\toven \"example.com/kitchen/bake\"\n");
    let file = with(import, &both);
    conflict(&file, OURS, "\toven.ProvideMixer,\n");
    conflict(&file, OURS, "\toven.ProvideOven,\n");
}

#[test]
fn a_removed_provider_conflicts() {
    let [b, o, t, ..] = versions(FILE, OURS, THEIRS);
    let less = edit(&t, "\tstore.ProvideShelf,\n", "");
    assert_conflict([&b, &o, &less]);
    let less = edit(&t, "\tstore.ProvideFridge, // needs power\n", "");
    assert_conflict([&b, &o, &less]);
}

/// Ours adds a provider to the set that theirs takes out of the file.
#[test]
fn a_provider_the_other_side_removed_elsewhere_conflicts() {
    let [b, o, t, ..] = versions(FILE, "\tstore.ProvideKnife,\n", THEIRS);
    let less = edit(&t, "\tstore.ProvideKnife,\n", "");
    assert_conflict([&b, &o, &less]);
}

#[test]
fn a_provider_the_other_side_put_in_another_set_conflicts() {
    let [b, o, t, ..] = versions(FILE, OURS, THEIRS);
    let more = edit(
        &t,
        "\tstore.ProvideSpoon,\n",
        "\tstore.ProvideSpoon,\n\tbake.ProvideMixer,\n",
    );
    assert_conflict([&b, &o, &more]);
}

#[test]
fn an_added_bind_conflicts() {
    conflict(
        FILE,
        "\twire.Bind(new(bake.Mixer), new(*bake.Stand)),\n",
        THEIRS,
    );
}

#[test]
fn an_added_bind_over_several_lines_conflicts() {
    let bind = "\twire.Bind(\n\t\tnew(bake.Mixer),\n\t\tnew(*bake.Stand),\n\t),\n";
    conflict(FILE, bind, THEIRS);
}

#[test]
fn an_added_struct_conflicts() {
    conflict(FILE, "\twire.Struct(new(bake.Mixer), \"*\"),\n", THEIRS);
}

#[test]
fn an_added_value_conflicts() {
    conflict(FILE, "\twire.Value(bake.Mixer{}),\n", THEIRS);
}

/// The place is between the arguments of a call inside the set.
#[test]
fn names_added_inside_a_bind_conflict() {
    let bind = "\twire.Bind(\n@\t\tnew(bake.Heater),\n\t\tnew(*bake.Oven),\n\t),\n";
    let file = with("@", "").replace(
        "\twire.Bind(new(bake.Heater), new(*bake.Oven)),\n",
        bind,
    );
    assert!(file.contains('@'));
    conflict(&file, OURS, THEIRS);
}

#[test]
fn names_added_inside_a_comment_conflict() {
    conflict(&with("@", "\t/* Not yet:\n@\t*/\n"), OURS, THEIRS);
}

#[test]
fn an_added_line_with_more_than_a_name_conflicts() {
    for ours in [
        "\tbake.ProvideMixer, // loud\n",
        "\t// Loud.\n\tbake.ProvideMixer,\n",
        "\tbake.ProvideMixer, bake.ProvideWhisk,\n",
        "\tbake.ProvideMixer(),\n",
        "\tbake.Default.ProvideMixer,\n",
    ] {
        conflict(FILE, ours, THEIRS);
    }
}

#[test]
fn a_moved_provider_conflicts() {
    let [b, _, t, ..] = versions(FILE, OURS, THEIRS);
    let moved = edit(&b, "\tbake.ProvideOven,\n", "");
    let moved = edit(
        &moved,
        "\tstore.ProvideShelf,\n",
        "\tbake.ProvideOven,\n\tstore.ProvideShelf,\n",
    );
    assert_conflict([&b, &moved, &t]);
}

/// A set may hold the provider the other side added.
#[test]
fn an_added_set_conflicts() {
    for ours in ["\tbake.WireSet,\n", "\tbake.SetForTests,\n", "\tTools,\n"] {
        conflict(FILE, ours, THEIRS);
    }
}

#[test]
fn a_package_name_with_two_meanings_conflicts() {
    let [b, o, t, ..] = versions(FILE, "\tcool.ProvideFan,\n", THEIRS);
    let import = |text: &str, line: &str| {
        let store = "\t\"example.com/kitchen/store\"\n";
        edit(text, store, &format!("{line}{store}"))
    };
    let plain = import(&o, "\t\"example.com/kitchen/cool\"\n");
    let same_name = import(&t, "\tcool \"example.com/garden/cool\"\n");
    assert_conflict([&b, &plain, &same_name]);
    let same_path = import(&t, "\tfrost \"example.com/kitchen/cool\"\n");
    assert_conflict([&b, &plain, &same_path]);
}
