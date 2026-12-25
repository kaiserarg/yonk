//! Bead yonk-1lp83.224: one side renames or removes a Makefile variable, the
//! other adds a use of it. The merge is clean and make expands the variable to
//! nothing. Every case runs with the removal on either side.

use std::cell::Cell;
use std::path::Path;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::{merge_files, MergeOptions};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

const BIN: &str = "BIN := out\n";
const OUT: &str = "OUT := out\n";
const MID: &str = "\nclean:\n\techo c\n\nlast:\n\techo l\n";
const INSTALL: &str = "\ninstall:\n\tcp x $(BIN)\n";

const RENAMED: &str = "{R} renamed the variable `BIN` to `OUT`, but {A} added `$(BIN)` (line 13)";

/// The unchanged files of a repository, and how often it was asked.
#[derive(Default)]
struct Repo {
    files: Vec<(String, String)>,
    /// Whether directories, or names, can't be listed, or files not read.
    no_dirs: bool,
    no_names: bool,
    no_text: bool,
    calls: Cell<usize>,
}

impl Repo {
    fn with(files: &[(&str, &str)]) -> Self {
        let own = |(p, t): &(&str, &str)| (p.to_string(), t.to_string());
        Repo {
            files: files.iter().map(own).collect(),
            ..Repo::default()
        }
    }

    fn paths(&self, keep: impl Fn(&str, &str) -> bool) -> Vec<String> {
        self.calls.set(self.calls.get() + 1);
        let split = |p: &str| {
            let (dir, name) = p.rsplit_once('/').unwrap_or(("", p));
            keep(dir, name)
        };
        let paths = self.files.iter().map(|(p, _)| p.clone());
        paths.filter(|p| split(p)).collect()
    }
}

impl RepoFiles for Repo {
    fn files_named(&self, names: &[String]) -> Option<Vec<String>> {
        let found = self.paths(|_, name| names.iter().any(|n| n == name));
        (!self.no_names).then_some(found)
    }

    fn files_in(&self, dir: &str) -> Option<Vec<String>> {
        let found = self.paths(|d, _| d == dir);
        (!self.no_dirs).then_some(found)
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        self.calls.set(self.calls.get() + 1);
        let text = |p: &String| self.files.iter().find(|(path, _)| path == p);
        let read = paths.iter().map(|p| text(p).map(|(_, text)| text.clone()));
        read.map(|t| t.filter(|_| !self.no_text)).collect()
    }
}

/// Base, removing and adding side.
type Case = [String; 3];

fn all(var: &str) -> String {
    format!("\nall:\n\techo $({var})\n")
}

/// The bead's case, with `top` above every version, `old` replaced by `new` on
/// the removing side, and `added` at the end of the adding side.
fn case(top: &str, old: &str, new: &str, added: &str) -> Case {
    [
        format!("{top}{old}{}{MID}", all("BIN")),
        format!("{top}{new}{}{MID}", all("OUT")),
        format!("{top}{old}{}{MID}{added}", all("BIN")),
    ]
}

fn bead() -> Case {
    case("", BIN, OUT, INSTALL)
}

/// The bead's case with the variable `name` instead of `BIN`.
fn named(name: &str) -> Case {
    bead().map(|s| s.replace("BIN", name))
}

fn versions<'a>(path: &'a str, v: [&'a str; 4], remover: MergeSide) -> FileVersions<'a> {
    let [base, removing, adding, merged] = v;
    let (ours, theirs) = match remover {
        MergeSide::Ours => (removing, adding),
        MergeSide::Theirs => (adding, removing),
    };
    FileVersions {
        path,
        base,
        ours,
        theirs,
        merged,
    }
}

fn merged([base, removing, adding]: &Case, remover: MergeSide) -> String {
    let (ours, theirs) = match remover {
        MergeSide::Ours => (removing, adding),
        MergeSide::Theirs => (adding, removing),
    };
    let merge = merge_lines(base, ours, theirs, &Labels::default());
    assert!(merge.is_clean(), "not a clean merge:\n{}", merge.text);
    merge.text
}

/// The findings for `case` at `path`, with `extra` files in the merge.
fn found(
    path: &str,
    case: &Case,
    extra: &[(&str, &str)],
    repo: &Repo,
    side: MergeSide,
) -> Vec<Finding> {
    let text = merged(case, side);
    let [base, removing, adding] = case;
    let mut files = vec![versions(path, [base, removing, adding, &text], side)];
    for (path, text) in extra {
        files.push(versions(path, ["", text, "", text], side));
    }
    check_merge_in(&files, repo)
}

/// Exactly one finding, for `BIN`, in both side orders. `message` has `{R}`
/// and `{A}` for the removing and the adding side.
fn reports_at(path: &str, name: &str, case: &Case, repo: &Repo, message: &str) {
    for side in SIDES {
        let (r, a) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: "BIN".to_string(),
            side: Some(side),
            message: message.replace("{R}", r).replace("{A}", a),
        };
        let got = found(path, case, &[], repo, side);
        assert_eq!(got, [want], "{name}, removed by {r}");
    }
}

fn reports(name: &str, case: &Case, message: &str) {
    reports_at("Makefile", name, case, &Repo::default(), message);
}

fn silent_in(name: &str, case: &Case, repo: &Repo) {
    for side in SIDES {
        let got = found("Makefile", case, &[], repo, side);
        assert_eq!(got, [], "{name}, {side:?}");
    }
}

fn silent(name: &str, case: &Case) {
    silent_in(name, case, &Repo::default());
}

#[test]
fn a_renamed_variable_is_reported() {
    reports("bead", &bead(), RENAMED);

    // The same through the merge that `yonk merge` runs.
    let [base, removing, adding] = &bead();
    for (ours, theirs, side) in [
        (removing, adding, MergeSide::Ours),
        (adding, removing, MergeSide::Theirs),
    ] {
        let opts = MergeOptions::default();
        let out = merge_files(Path::new("Makefile"), base, ours, theirs, &opts).unwrap();
        let v = versions("Makefile", [base, removing, adding, out.text()], side);
        let got = check_merge_in(&[v], &Repo::default());
        assert_eq!(got.len(), 1, "{}", out.text());
    }

    for path in ["GNUmakefile", "makefile", "sub/Makefile"] {
        reports_at(path, path, &bead(), &Repo::default(), RENAMED);
    }
    reports("CRLF", &bead().map(|s| s.replace('\n', "\r\n")), RENAMED);
    reports("BOM", &bead().map(|s| format!("\u{feff}{s}")), RENAMED);
}

#[test]
fn a_removed_variable_is_reported() {
    let removed = "{R} removed the variable `BIN`, but {A} added `$(BIN)` (line 14)";
    let top = "X := 1\n";
    let mut gone = case(top, BIN, "", INSTALL);
    gone[1] = gone[1].replace("$(OUT)", "out");
    reports("removed", &gone, &removed.replace("14", "13"));
    // Another value: it may be something else.
    reports("other value", &case(top, BIN, "OUT := y\n", INSTALL), removed);
    // Two new variables with the value.
    let two = removed.replace("14", "15");
    let new = format!("{OUT}DIR := out\n");
    reports("two", &case(top, BIN, &new, INSTALL), &two);
}

#[test]
fn every_plain_form_of_a_use_is_reported() {
    let at = |used: &str, line: usize| {
        RENAMED
            .replace("$(BIN)", used)
            .replace("13", &line.to_string())
    };
    for (added, used, line) in [
        ("\ninstall:\n\tcp x ${BIN}\n", "${BIN}", 13),
        ("\ninstall: $(BIN)\n\techo i\n", "$(BIN)", 12),
        ("\ninstall: ; cp x $(BIN)\n", "$(BIN)", 12),
        ("\nDIR := $(BIN)/x\n", "$(BIN)", 12),
        ("\nDIR = $(BIN)/x\n", "$(BIN)", 12),
        ("\nDIR += $(BIN)\n", "$(BIN)", 12),
        ("\ninstall:\n\tcp x \\\n\t  $(BIN)\n", "$(BIN)", 14),
        ("\ninstall:\n\n# copy it\n\t@cp x $(BIN)/$@\n", "$(BIN)", 15),
        ("\ninstall:\n\tcp x $(BIN)\n\nmore: $(BIN)\n", "$(BIN)", 13),
    ] {
        reports(added, &case("", BIN, OUT, added), &at(used, line));
    }
    for op in ["=", "?=", "::=", ":::="] {
        let set = |s: &str| s.replace(":=", op);
        reports(op, &case("", &set(BIN), &set(OUT), INSTALL), RENAMED);
    }
    // Conditions that have nothing to do with the name.
    let top = "ifdef X\nY = 1\nelse\nY = 2\nendif\nZ = $(if $(Y),1)\n";
    reports("other condition", &case(top, BIN, OUT, INSTALL), &at("$(BIN)", 19));
}

#[test]
fn a_built_in_or_environment_variable_is_silent() {
    for name in [
        "CC", "MAKE", "RM", "SHELL", "CFLAGS", "MY_FLAGS", "LDLIBS", "PATH", "DESTDIR", "GOBIN",
        "GITHUB_SHA", "LC_ALL", "XDG_DATA_HOME", "B",
    ] {
        silent(name, &named(name));
    }
    let automatic = "\ninstall: x\n\tcp $< $@\n";
    silent("$@", &case("", BIN, OUT, automatic));
}

#[test]
fn a_file_that_cannot_be_read_with_certainty_is_silent() {
    for top in [
        "include other.mk\n",
        "-include other.mk\n",
        "sinclude other.mk\n",
        "ifdef X\ninclude other.mk\nendif\n",
        "define X\necho\nendef\n",
        "override define X\necho\nendef\n",
        "$(eval $(call set,x))\n",
        "$(call set,x)\n",
        "$(X) := 1\n",
        "export $(NAMES)\n",
        ".RECIPEPREFIX = >\n",
        "MAKEFILES = x.mk\n",
        "load x.so\n",
        ".include \"x.mk\"\n",
        ".if X == Y\n.endif\n",
        ".for x in a:b\n.endfor\n",
        "\techo outside a rule\n",
        "ifdef X\n",
        "endif\n",
        "else\n",
        "X = $(shell echo\n",
        "x:\n\techo $(shell echo\n",
        "<<<<<<< ours\n=======\n>>>>>>> theirs\n",
    ] {
        silent(top, &case(&format!("{top}\n"), BIN, OUT, INSTALL));
    }
    // The line is in one version only.
    for line in ["include other.mk\n", "$(eval $(X))\n", "<<<<<<< ours\n"] {
        for side in SIDES {
            let text = merged(&bead(), side);
            let [base, removing, adding] = &bead();
            for i in 0..4 {
                let mut v = [base, removing, adding, &text].map(String::clone);
                v[i] = format!("{line}{}", v[i]);
                let v = versions("Makefile", v.each_ref().map(|s| s.as_str()), side);
                assert_eq!(check_merge_in(&[v], &Repo::default()), [], "{line}, {i}");
            }
        }
    }
}

#[test]
fn a_variable_that_may_be_set_or_empty_on_purpose_is_silent() {
    for (old, new) in [
        ("export BIN := out\n", "export OUT := out\n"),
        ("BIN := out\nexport BIN\n", "OUT := out\nexport OUT\n"),
        ("override BIN := out\n", "override OUT := out\n"),
        ("define BIN\nout\nendef\n", "OUT := out\n"),
        ("BIN != echo out\n", "OUT != echo out\n"),
        ("BIN += out\n", "OUT += out\n"),
        ("BIN = $(BIN)/x\n", "OUT = $(OUT)/x\n"),
        ("ifdef X\nBIN := out\nendif\n", "OUT := out\n"),
        ("BIN :=\n", "OUT :=\n"),
        ("BIN := @\n", "OUT := @\n"),
        ("BIN := -v\n", "OUT := -v\n"),
        // A default that is removed, not renamed.
        ("BIN ?= out\n", ""),
        ("BIN ?= out\n", "OUT := y\n"),
        // The other side still has the word.
        ("BIN := out\n", "OUT := out\n# was BIN\n"),
    ] {
        silent(old, &case("", old, new, INSTALL));
    }
    for target in ["install: BIN := x\n", "%: BIN := x\n"] {
        silent(target, &case("", BIN, OUT, &format!("\n{target}{INSTALL}")));
    }
    let own = "\ninstall: BIN := x\ninstall:\n\tcp x $(BIN)\n";
    silent("target-specific", &case("", BIN, OUT, own));
}

#[test]
fn a_use_that_is_not_certain_is_silent() {
    for added in [
        "\ninstall:\n\tcp x $(or $(BIN),y)\n",
        "\ninstall:\n\tcp x $(if $(BIN),$(BIN),y)\n",
        "\ninstall:\nifdef BIN\n\tcp x $(BIN)\nendif\n",
        "\nifdef X\ninstall:\n\tcp x $(BIN)\nendif\n",
        "\nifeq ($(BIN),)\nX = 1\nendif\n",
        "\ninstall:\n\tcp x $$(BIN)\n",
        "\ninstall:\n\tcp x $$BIN\n",
        "\ninstall:\n\tcp x $(BIN:.c=.o)\n",
        "\ninstall:\n\t[ -n \"$(BIN)\" ]\n",
        "\ninstall:\n\ttest -n \"$(BIN)\"\n",
        "\ninstall:\n\tif x $(BIN); then y; fi\n",
        "\ninstall:\n\tcp x $(BIN) || true\n",
        "\ninstall:\n\techo i # $(BIN)\n",
        "\n# $(BIN)\ninstall:\n\tcp x $(BIN)\n",
        "\ninstall:\n\t$(MAKE) -C sub BIN=$(BIN)\n",
        "\nDIR ?= $(BIN)\n",
        "\nDIR := $(BIN)\nX := $(if $(DIR),1)\n",
        "\nDIR := $(BIN)\nifdef X\nY = 1\nendif\n",
        "\ninstall:\n\tcp x $(BIN_DIR) $(MY_BIN)\n",
    ] {
        silent(added, &case("", BIN, OUT, added));
    }
}

#[test]
fn a_use_with_a_comment_about_the_environment_is_silent() {
    for added in [
        "\ninstall:\n\tcp x $(BIN) # from the environment\n",
        "\ninstall:\n\t# From the Environment\n\tcp x $(BIN)\n",
        "\ninstall:\n# passed by CI\n\tcp x $(BIN)\n",
        "\ninstall:\n\tcp x $(BIN)\n\t# set by the caller\n",
        "\n# Needs a value on the command line.\ninstall:\n\techo i\n\tcp x $(BIN)\n",
        "\n# Set in CI.\n# Copies.\n.PHONY: install\ninstall:\n\tcp x $(BIN)\n",
        "\ninstall: # exported by CI\n\tcp x $(BIN)\n",
        "\n# from the environment\nDIR := $(BIN)\n",
    ] {
        silent(added, &case("", BIN, OUT, added));
    }
    // About something else.
    let far = "\n# from the environment\n\ninstall:\n\tcp x $(BIN)\n";
    let message = RENAMED.replace("13", "15");
    reports("far", &case("", BIN, OUT, far), &message);
}

#[test]
fn a_break_that_the_merge_did_not_cause_is_silent() {
    let [base, removing, adding] = &bead();
    // Both edits on one side, and nothing or something else on the other.
    let both = format!("{removing}{INSTALL}");
    silent("one side", &[base.clone(), base.clone(), both.clone()]);
    let other = base.replace("echo c", "echo d");
    silent("other edit", &[base.clone(), both, other]);
    // The variable was not set before either.
    let unset = [base, removing, adding].map(|s| s.replace(BIN, "X := out\n"));
    silent("unset", &unset);
    // Read before the assignment.
    let early = [
        format!("X := 1\n\nY := 1\n{base}"),
        format!("X := 1\n\nY := 1\n{removing}"),
        format!("X := $(BIN)\n\nY := 1\n{base}"),
    ];
    silent("early", &early);
}

#[test]
fn a_moved_use_is_silent() {
    let side = MergeSide::Ours;
    let use_line = "a:\n\tcp x $(BIN)\n";
    let base = format!("{BIN}\n{use_line}{MID}");
    let removing = format!("{OUT}{MID}");
    let adding = format!("{BIN}{MID}\n{use_line}");
    let text = format!("{OUT}{MID}\n{use_line}");
    let v = versions("Makefile", [&base, &removing, &adding, &text], side);
    assert_eq!(check_merge_in(&[v], &Repo::default()), []);
}

#[test]
fn another_file_that_may_set_the_variable_is_silent() {
    const INCLUDES: &str = "include x.mk\nall:\n\t$(MAKE) -C sub\n";
    for (path, text, want) in [
        ("sub/GNUmakefile", "", 0),
        ("sub/makefile", "", 0),
        ("Makefile", "all:\n\tmake -C sub BIN=x\n", 0),
        ("Makefile", INCLUDES, 0),
        (".github/workflows/ci.yml", "run: make BIN=x\n", 0),
        (".github/workflows/ci.yml", "env:\n  BIN: x\nrun: Make\n", 0),
        ("Makefile", "all:\n\techo $(BIN)\n", 1),
        ("Makefile", "all:\n\t$(MAKE) -C sub\n", 1),
        ("other/Makefile", INCLUDES, 1),
        (".github/workflows/ci.yml", "run: make\n", 1),
    ] {
        for side in SIDES {
            let files = [(path, text)];
            let case = bead();
            let got = found("sub/Makefile", &case, &[], &Repo::with(&files), side);
            assert_eq!(got.len(), want, "{path}: {text}");
            let got = found("sub/Makefile", &case, &files, &Repo::default(), side);
            assert_eq!(got.len(), want, "{path}, in the merge: {text}");
        }
    }
    for side in SIDES {
        let script = [("ci.sh", "make BIN=x\n")];
        let got = found("Makefile", &bead(), &script, &Repo::default(), side);
        assert_eq!(got, [], "a changed script");
    }
    let large = "#".repeat(1024 * 1024 + 1);
    silent_in("large", &bead(), &Repo::with(&[("a/Makefile", &large)]));
}

#[test]
fn a_repository_that_cannot_tell_is_silent() {
    for side in SIDES {
        let text = merged(&bead(), side);
        let [base, removing, adding] = &bead();
        let v = versions("Makefile", [base, removing, adding, &text], side);
        assert_eq!(check_merge(&[v]), [], "no repository");
    }
    for (no_dirs, no_names, no_text) in [
        (true, false, false),
        (false, true, false),
        (false, false, true),
    ] {
        let repo = Repo {
            no_dirs,
            no_names,
            no_text,
            ..Repo::with(&[("a/Makefile", "x:\n")])
        };
        silent_in("can't tell", &bead(), &repo);
    }
}

#[test]
fn the_repository_is_not_asked_unless_something_is_wrong() {
    let [base, removing, adding] = bead();
    let kept = base.replace("echo c", "echo d");
    let unused = format!("{base}\ninstall:\n\tcp x y\n");
    for (name, case) in [
        ("nothing lost", [base.clone(), kept, adding]),
        ("not used", [base, removing, unused]),
    ] {
        let repo = Repo::default();
        silent_in(name, &case, &repo);
        // make_targets asks nothing here either.
        assert_eq!(repo.calls.get(), 0, "{name}");
    }
}

#[test]
fn odd_text_never_panics() {
    let odd = "é: $(X) \\\r\n  gen ; ${Y}\r\n\t\"ü\\\n\nZ != a # b\n$";
    let text = merged(&bead(), MergeSide::Ours);
    let [base, removing, adding] = bead();
    let full = [base, removing, adding, text].map(|s| format!("{s}{odd}{s}"));
    for v in 0..4 {
        for (i, _) in full[v].char_indices() {
            for tail in ["", "$", "$(", "${BIN", "\\", "=", "$é"] {
                let cut = format!("{}{tail}", &full[v][..i]);
                let mut all = full.each_ref().map(|s| s.as_str());
                all[v] = &cut;
                let v = versions("Makefile", all, MergeSide::Ours);
                check_merge_in(&[v], &Repo::default());
            }
        }
    }
}
