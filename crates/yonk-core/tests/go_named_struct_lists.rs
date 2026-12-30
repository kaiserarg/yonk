//! Feature flags each side added to a Go list (bead yonk-cw5k9.67): both are
//! kept, ours first, and what must stay a conflict.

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

#[track_caller]
fn assert_merges(texts: [&str; 3], want: &str) {
    each_diff(texts, |how, got| match got {
        MergeOutcome::Clean(text) => assert_eq!(text, want, "{how}"),
        MergeOutcome::Conflict { merged, .. } => panic!("{how} conflicts:\n{merged}"),
    });
}

#[track_caller]
fn assert_conflict([base, ours, theirs]: [&str; 3]) {
    for texts in [[base, ours, theirs], [base, theirs, ours]] {
        each_diff(texts, |how, got| {
            if let MergeOutcome::Clean(text) = got {
                panic!("{how} merges clean:\n{text}");
            }
        });
    }
}

/// `@` marks where the tests add entries.
const FILE: &str = r#"// To change a flag, edit this file and run the generator.
package flags

var (
	// Register each toggle here
	kitchenFlags = []FeatureFlag{
		{
			Name:     "kitchen.timer",
			Summary:  "A timer for the oven",
			Stage:    StageTrial,
			Generate: Generate{Web: true},
			Hidden:   true,
		},
		{
			Name:     "kitchen.scale",
			Summary:  "Weigh in grams",
			Stage:    StageTrial,
			Generate: Generate{Web: true},
			Hidden:   true,
		},
		{
			// Kept until the old clients are gone, after a release.
			Name:     "kitchen.whisk",
			Summary:  "Pick an apron",
			Stage:    StageDone,
			Generate: Generate{Server: true},
		},
@
		// Name a new flag component.thing.
	}
)

func Embedded() int {
	return 1
}
"#;

fn flag(name: &str, extra: &str) -> String {
    format!("\t\t{{\n\t\t\tName:    \"{name}\",\n\t\t\tSummary: \"About {name}\",\n\t\t\tStage:   StageTrial,\n{extra}\t\t}},\n")
}

fn file(added: &str) -> String {
    FILE.replace("@\n", added)
}

/// The three versions when each side adds at the one place.
fn sides(ours: &str, theirs: &str) -> [String; 3] {
    [file(""), file(ours), file(theirs)]
}

fn refs(texts: &[String; 3]) -> [&str; 3] {
    [&texts[0], &texts[1], &texts[2]]
}

fn conflicts(ours: &str, theirs: &str) {
    assert_conflict(refs(&sides(ours, theirs)));
}

fn oven() -> String {
    flag("kitchen.oven", "\t\t\tHidden:  true,\n")
}

fn sink() -> String {
    flag("kitchen.sink", "\t\t\tHidden:  true,\n")
}

#[test]
fn both_flags_are_kept_ours_first() {
    let texts = sides(&oven(), &sink());
    assert_merges(refs(&texts), &file(&(oven() + &sink())));
    let [base, ours, theirs] = refs(&texts);
    assert_merges([base, theirs, ours], &file(&(sink() + &oven())));
}

#[test]
fn other_edits_and_removals_do_not_block() {
    let (scale, grams) = ("Weigh in grams", "Weigh in ounces");
    let timer = "\t\t{\n\t\t\tName:     \"kitchen.timer\",\n\t\t\tSummary:  \"A timer for the oven\",\n\t\t\tStage:    StageTrial,\n\t\t\tGenerate: Generate{Web: true},\n\t\t\tHidden:   true,\n\t\t},\n";
    let base = file("");
    assert!(base.contains(timer));
    let ours = file(&oven()).replace(timer, "").replace(scale, grams);
    let theirs = file(&sink());
    let want = file(&(oven() + &sink()))
        .replace(timer, "")
        .replace(scale, grams);
    assert_merges([&base, &ours, &theirs], &want);
}

#[test]
fn a_comment_of_theirs_stays_with_their_flag() {
    let theirs = sink().replace("\t\t{\n", "\t\t// For the washing up.\n\t\t{\n");
    let texts = sides(&oven(), &theirs);
    assert_merges(refs(&texts), &file(&(oven() + &theirs)));
    // As ours it would head their flag too.
    let [base, ours, _] = sides(&theirs, &oven());
    let other = file(&oven());
    each_diff([&base, &ours, &other], |how, got| {
        assert!(matches!(got, MergeOutcome::Conflict { .. }), "{how}");
    });
}

#[test]
fn one_name_on_both_sides() {
    conflicts(&oven(), &flag("kitchen.oven", ""));
    conflicts(&oven(), &flag("Kitchen.Oven", ""));
    // At two places of a unit the line merge leaves in conflict.
    let base = file("");
    let ours = file(&oven());
    let top = "kitchenFlags = []FeatureFlag{\n";
    let theirs = file(&sink()).replace(top, &format!("{top}{}", flag("kitchen.oven", "")));
    assert_conflict([&base, &ours, &theirs]);
}

#[test]
fn an_entry_both_sides_touch() {
    let base = file("");
    let ours = file(&oven()).replace("Weigh in grams", "Weigh in ounces");
    let theirs = file(&sink()).replace("Weigh in grams", "Weigh in pounds");
    assert_conflict([&base, &ours, &theirs]);
    let scale = "\t\t{\n\t\t\tName:     \"kitchen.scale\",\n\t\t\tSummary:  \"Weigh in grams\",\n\t\t\tStage:    StageTrial,\n\t\t\tGenerate: Generate{Web: true},\n\t\t\tHidden:   true,\n\t\t},\n";
    assert!(base.contains(scale));
    let theirs = file(&sink()).replace(scale, "");
    assert_conflict([&base, &ours, &theirs]);
}

#[test]
fn a_name_that_is_not_one_plain_string() {
    conflicts(
        &oven(),
        &sink().replace("Name:    \"kitchen.sink\"", "Name:    sinkName"),
    );
    conflicts(
        &oven(),
        &sink().replace("\"kitchen.sink\",", "\"kitchen.\" + sink,"),
    );
    conflicts(
        &oven(),
        &sink().replace("\t\t\tName:    \"kitchen.sink\",\n", ""),
    );
    conflicts(&oven(), "\t\tsinkFlag,\n");
}

#[test]
fn a_place_or_a_number_in_an_entry() {
    for extra in [
        "\t\t\tOrder:   first,\n",
        "\t\t\tPriority: High,\n",
        "\t\t\tTier:    2,\n",
        "\t\t\tAfter:   \"kitchen.scale\",\n",
        "\t\t\tNextRule: none,\n",
    ] {
        conflicts(&oven(), &flag("kitchen.sink", extra));
    }
    conflicts(&oven(), &sink().replace("\t\t{\n", "\t\t7: {\n"));
}

#[test]
fn entries_that_speak_of_each_other() {
    conflicts(
        &oven(),
        &flag(
            "kitchen.sink",
            "\t\t\tAliases: []string{\"kitchen.oven\"},\n",
        ),
    );
    let alias = "\t\t\tAliases: []string{\"basin\"},\n";
    conflicts(&flag("kitchen.oven", alias), &flag("kitchen.sink", alias));
    // Only one flag may be the fallback: nothing says two can.
    let only = "\t\t\tFallback: true,\n";
    conflicts(&flag("kitchen.oven", only), &flag("kitchen.sink", only));
}

#[test]
fn a_list_where_the_place_is_a_rule() {
    let texts = sides(&oven(), &sink());
    for (from, to) in [
        // Any other kind of list: the first route that matches wins.
        ("FeatureFlag{", "Route{"),
        ("[]FeatureFlag{", "[...]FeatureFlag{"),
        // The type, with whatever it says of the place, is in the file.
        (
            "func Embedded",
            "// FeatureFlag is one flag.\ntype FeatureFlag struct{}\n\nfunc Embedded",
        ),
        // The file reads the list.
        ("return 1", "return len(kitchenFlags)"),
        // Comments, wherever they stand.
        ("// Register each toggle here", "// The first match wins."),
        ("// Register each toggle here", "// Keep this sorted."),
        (
            "// Register each toggle here",
            "// Listed in ascending age.",
        ),
        (
            "// Register each toggle here",
            "// Add yours before the apron.",
        ),
        ("// To change", "// Longest prefix first.\n\n// To change"),
        (
            "// To change",
            "// Each may override an earlier one.\n// To change",
        ),
        (
            "func Embedded",
            "// Embedded applies them one by one.\nfunc Embedded",
        ),
        (
            "// Name a new flag component.thing.",
            "// New flags go at the end.",
        ),
        (
            "// Name a new flag component.thing.",
            "// The final entry is the default.",
        ),
        ("// Kept until", "// Must stay last. Kept until"),
    ] {
        let changed = texts.clone().map(|t| {
            assert!(t.contains(from), "{from}");
            t.replace(from, to)
        });
        assert_conflict(refs(&changed));
    }
    let timed = sink().replace("\t\t{\n", "\t\t// Turn on after the oven.\n\t\t{\n");
    conflicts(&oven(), &timed);
}

#[test]
fn a_list_sorted_by_name() {
    let texts = sides(&oven(), &sink());
    let sorted = texts.map(|t| t.replace("kitchen.timer", "kitchen.apple"));
    assert_conflict(refs(&sorted));
}

#[test]
fn entries_that_share_a_line_elsewhere() {
    let texts = sides(&oven(), &sink()).map(|t| {
        let from = "Hidden:   true,\n\t\t},\n\t\t{\n\t\t\tName:     \"kitchen.scale\"";
        assert!(t.contains(from));
        t.replace(
            from,
            "Hidden:   true,\n\t\t}, {\n\t\t\tName:     \"kitchen.scale\"",
        )
    });
    let want = texts[1].replacen(&oven(), &(oven() + &sink()), 1);
    assert_merges(refs(&texts), &want);
}
