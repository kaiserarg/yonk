//! Bead yonk-1lp83.390: `$(BIN:a=b)` in a Makefile is a use of `BIN`, which the
//! other side renamed or removed. Every case runs with the removal on either
//! side.

use std::cell::Cell;
use std::path::Path;
use yonk_core::checks::{check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::{merge_files, MergeOptions};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

const BIN: &str = "BIN := out\n";
const OUT: &str = "OUT := out\n";
const REST: &str = "\nb:\n\techo b\n\nc:\n\techo c\n";
const USE: &str = "\nd:\n\trm -rf $(BIN:out=out2)\n";

const RENAMED: &str =
    "{R} renamed the variable `BIN` to `OUT`, but {A} added `$(BIN:out=out2)` (line 13)";

/// A repository with no other files, and how often it was asked.
#[derive(Default)]
struct Repo {
    calls: Cell<usize>,
}

impl Repo {
    fn none(&self) -> Option<Vec<String>> {
        self.calls.set(self.calls.get() + 1);
        Some(Vec::new())
    }
}

impl RepoFiles for Repo {
    fn files_named(&self, _: &[String]) -> Option<Vec<String>> {
        self.none()
    }

    fn files_in(&self, _: &str) -> Option<Vec<String>> {
        self.none()
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        self.calls.set(self.calls.get() + 1);
        vec![None; paths.len()]
    }
}

/// Base, removing and adding side.
type Case = [String; 3];

/// The bead's case, with `top` above every version, `old` replaced by `new` on
/// the removing side, and `added` at the end of the adding side.
fn case(top: &str, old: &str, new: &str, added: &str) -> Case {
    let a = |var: &str| format!("\na:\n\techo $({var})\n");
    [
        format!("{top}{old}{}{REST}", a("BIN")),
        format!("{top}{new}{}{REST}", a("OUT")),
        format!("{top}{old}{}{REST}{added}", a("BIN")),
    ]
}

fn bead() -> Case {
    case("", BIN, OUT, USE)
}

/// The bead's case with a recipe line that has `used`.
fn recipe(used: &str) -> Case {
    case("", BIN, OUT, &format!("\nd:\n\trm -rf {used}\n"))
}

fn sides<'a>(removing: &'a str, adding: &'a str, remover: MergeSide) -> (&'a str, &'a str) {
    match remover {
        MergeSide::Ours => (removing, adding),
        MergeSide::Theirs => (adding, removing),
    }
}

fn versions([base, removing, adding, merged]: [&str; 4], remover: MergeSide) -> FileVersions<'_> {
    let (ours, theirs) = sides(removing, adding, remover);
    FileVersions {
        path: "Makefile",
        base,
        ours,
        theirs,
        merged,
    }
}

fn merged([base, removing, adding]: &Case, remover: MergeSide) -> String {
    let (ours, theirs) = sides(removing, adding, remover);
    let merge = merge_lines(base, ours, theirs, &Labels::default());
    assert!(merge.is_clean(), "not a clean merge:\n{}", merge.text);
    merge.text
}

fn found(case: &Case, repo: &Repo, side: MergeSide) -> Vec<Finding> {
    let text = merged(case, side);
    let [base, removing, adding] = case;
    check_merge_in(&[versions([base, removing, adding, &text], side)], repo)
}

/// The one finding for `BIN`. `message` has `{R}` and `{A}` for the removing
/// and the adding side.
fn finding(message: &str, side: MergeSide) -> Finding {
    let (r, a) = sides("ours", "theirs", side);
    Finding {
        path: Some("Makefile".to_string()),
        kind: FindingKind::BrokenReference,
        symbol: "BIN".to_string(),
        side: Some(side),
        message: message.replace("{R}", r).replace("{A}", a),
    }
}

fn reports(name: &str, case: &Case, message: &str) {
    for side in SIDES {
        let got = found(case, &Repo::default(), side);
        assert_eq!(got, [finding(message, side)], "{name}, {side:?}");
    }
}

fn silent(name: &str, case: &Case) {
    for side in SIDES {
        let got = found(case, &Repo::default(), side);
        assert_eq!(got, [], "{name}, {side:?}");
    }
}

/// The message of the bead's case for `used` on `line`.
fn at(used: &str, line: usize) -> String {
    RENAMED
        .replace("$(BIN:out=out2)", used)
        .replace("13", &line.to_string())
}

#[test]
fn a_substitution_of_a_renamed_variable_is_reported() {
    reports("bead", &bead(), RENAMED);

    // The same through the merge that `yonk merge` runs.
    let [base, removing, adding] = &bead();
    for side in SIDES {
        let (ours, theirs) = sides(removing, adding, side);
        let opts = MergeOptions::default();
        let out = merge_files(Path::new("Makefile"), base, ours, theirs, &opts).unwrap();
        let v = versions([base, removing, adding, out.text()], side);
        let got = check_merge_in(&[v], &Repo::default());
        assert_eq!(got, [finding(RENAMED, side)], "{}", out.text());
    }
}

#[test]
fn a_substitution_of_a_removed_variable_is_reported() {
    let mut gone = case("X := 1\n", BIN, "", USE);
    gone[1] = gone[1].replace("$(OUT)", "out");
    let removed = "{R} removed the variable `BIN`, but {A} added `$(BIN:out=out2)` (line 13)";
    reports("removed", &gone, removed);
}

#[test]
fn every_form_of_a_substitution_is_reported() {
    for used in [
        "${BIN:out=out2}",
        "$(BIN:.c=.o)",
        "$(BIN:=.o)",
        "$(BIN:.exe=)",
        "$(BIN:%.c=x/%.o)",
        "$(BIN:$(X)=$(Y:a=b))",
    ] {
        reports(used, &recipe(used), &at(used, 13));
    }
    let used = "$(BIN:%.c=$(DIR)/%.o)";
    let dir = case("DIR := d\n", BIN, OUT, &format!("\nd:\n\techo {used}\n"));
    reports(used, &dir, &at(used, 14));

    for (added, used, line) in [
        ("\nd: $(BIN:a=b)\n\techo d\n", "$(BIN:a=b)", 12),
        ("\nOBJ := $(BIN:a=b)\n", "$(BIN:a=b)", 12),
        // One finding for a name, at the first use.
        ("\nd:\n\tx $(BIN)\n\ty $(BIN:a=b)\n", "$(BIN)", 13),
        ("\nd:\n\tx $(BIN:a=b)\n\ty $(BIN)\n", "$(BIN:a=b)", 13),
    ] {
        reports(added, &case("", BIN, OUT, added), &at(used, line));
    }
    reports("CRLF", &bead().map(|s| s.replace('\n', "\r\n")), RENAMED);
}

#[test]
fn a_name_with_a_variable_in_it_is_silent() {
    for used in ["$(BIN$(X):a=b)", "$($(BIN):a=b)", "$(X_$(BIN):a=b)"] {
        silent(used, &recipe(used));
    }
}

#[test]
fn a_test_and_what_is_left_out_for_a_plain_use_are_silent() {
    for added in [
        "\nd:\n\t[ -n \"$(BIN:a=b)\" ]\n",
        "\nd:\n\ttest -n \"$(BIN:a=b)\"\n",
        "\nd:\n\tif x $(BIN:a=b); then y; fi\n",
        "\nd:\n\trm $(BIN:a=b) || true\n",
        "\nd:\nifdef BIN\n\trm $(BIN:a=b)\nendif\n",
        "\nifdef X\nd:\n\trm $(BIN:a=b)\nendif\n",
        "\nifeq ($(BIN:a=b),)\nX = 1\nendif\n",
        "\nd:\n\trm $(or $(BIN:a=b),y)\n",
        "\nd:\n\trm $$(BIN:a=b)\n",
        "\nd:\n\techo d # $(BIN:a=b)\n",
        "\nDIR ?= $(BIN:a=b)\n",
        "\nd:\n\trm $(BIN:a=b) # from the environment\n",
        "\nd:\n\t# passed by CI\n\trm $(BIN:a=b)\n",
    ] {
        silent(added, &case("", BIN, OUT, added));
    }
    silent("CC", &bead().map(|s| s.replace("BIN", "CC")));
    silent("include", &case("include x.mk\n", BIN, OUT, USE));
    let exported = case("", "export BIN := out\n", "export OUT := out\n", USE);
    silent("export", &exported);
    silent("default", &case("X := 1\n", "BIN ?= out\n", "", USE));
}

#[test]
fn a_reference_that_is_not_certainly_a_substitution_is_silent() {
    for used in [
        "$(BIN:x)",
        "$(BIN:)",
        "$(BIN:$(X))",
        "$(BIN:$(X:a=b))",
        "$(BIN :a=b)",
        "$(BIN:a=$(BIN))",
        "$(BIN:BIN=b)",
        "${BIN:-a=b}",
        "${BIN:+a=b}",
        "${BIN:?a=b}",
        "${BIN:!a=b!}",
        "${BIN::=x}",
        "${BIN:Ux=y}",
        "$(BIN:a#b=c)",
        "$(BIN:a=\\\n\t  b)",
        "$(BIN_DIR:a=b) $(MY_BIN:a=b)",
    ] {
        silent(used, &recipe(used));
        // Nor is another use in the same file then.
        if !used.contains("BIN_") {
            silent(used, &recipe(&format!("$(BIN:a=b) {used}")));
        }
    }
}

#[test]
fn a_break_that_the_merge_did_not_cause_is_silent() {
    let [base, removing, adding] = &bead();
    // Both edits on one side, and nothing or something else on the other.
    let both = format!("{removing}{USE}");
    silent("one side", &[base.clone(), base.clone(), both.clone()]);
    let other = base.replace("echo b", "echo x");
    silent("other edit", &[base.clone(), both, other]);
    // The variable was not set before either.
    let unset = [base, removing, adding].map(|s| s.replace(BIN, "X := out\n"));
    silent("unset", &unset);
    // Read before the assignment.
    let early = [
        format!("X := 1\n\nY := 1\n{base}"),
        format!("X := 1\n\nY := 1\n{removing}"),
        format!("X := $(BIN:a=b)\n\nY := 1\n{base}"),
    ];
    silent("early", &early);
}

#[test]
fn a_moved_substitution_is_silent() {
    let rule = "a:\n\trm $(BIN:a=b)\n";
    let base = format!("{BIN}\n{rule}{REST}");
    let removing = format!("{OUT}{REST}");
    let adding = format!("{BIN}{REST}\n{rule}");
    let text = format!("{OUT}{REST}\n{rule}");
    for side in SIDES {
        let v = versions([&base, &removing, &adding, &text], side);
        assert_eq!(check_merge_in(&[v], &Repo::default()), []);
    }
}

#[test]
fn the_repository_is_not_asked_unless_something_is_wrong() {
    let [base, removing, adding] = bead();
    let kept = base.replace("echo b", "echo x");
    let unused = format!("{base}\nd:\n\techo d\n");
    for (name, case) in [
        ("nothing lost", [base.clone(), kept, adding]),
        ("not used", [base, removing, unused]),
    ] {
        for side in SIDES {
            let repo = Repo::default();
            assert_eq!(found(&case, &repo, side), [], "{name}");
            assert_eq!(repo.calls.get(), 0, "{name}");
        }
    }
}

#[test]
fn odd_text_never_panics() {
    let text = merged(&bead(), MergeSide::Ours);
    let [base, removing, adding] = bead();
    let full = [base, removing, adding, text].map(|s| format!("{s}é: ${{BIN:é=ü}}\n{s}"));
    for v in 0..4 {
        for (i, _) in full[v].char_indices() {
            for tail in ["", "$(BIN:", "${BIN:é=", "$(BIN:=", "$(BIN:$(", "$(BIN:$)"] {
                let cut = format!("{}{tail}", &full[v][..i]);
                let mut all = full.each_ref().map(|s| s.as_str());
                all[v] = &cut;
                check_merge_in(&[versions(all, MergeSide::Ours)], &Repo::default());
            }
        }
    }
}
