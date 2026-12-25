//! Bead yonk-1lp83.110: one side renames or removes a Makefile target, the
//! other adds a rule that needs it. The merge is clean and make stops with "No
//! rule to make target". Every case runs with the removal on either side.

use std::cell::Cell;
use std::path::Path;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};
use yonk_core::merge::{merge_files, MergeOptions};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

const GEN: &str = "gen:\n\techo gen\n";
const GENERATE: &str = "generate:\n\techo gen\n";
const MID: &str = "\nlint:\n\techo lint\n\ntest:\n\techo test\n";
const ALL: &str = "\nall: gen\n\techo all\n";

const RENAMED: &str =
    "{R} renamed the target `gen` to `generate`, but {A} added it as a prerequisite of `all` (line 10)";

/// The unchanged files of a repository, and how often it was asked.
#[derive(Default)]
struct Repo {
    files: Vec<(String, String)>,
    /// Whether directories, or names, can't be listed.
    no_dirs: bool,
    no_names: bool,
    dirs: Cell<usize>,
    others: Cell<usize>,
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
        self.others.set(self.others.get() + 1);
        (!self.no_names).then(|| self.paths(|_, name| names.iter().any(|n| n == name)))
    }

    fn files_in(&self, dir: &str) -> Option<Vec<String>> {
        self.dirs.set(self.dirs.get() + 1);
        (!self.no_dirs).then(|| self.paths(|d, _| d == dir))
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        self.others.set(self.others.get() + 1);
        let text = |p: &String| self.files.iter().find(|(path, _)| path == p);
        paths
            .iter()
            .map(|p| text(p).map(|(_, text)| text.clone()))
            .collect()
    }
}

/// Base, removing and adding side.
type Case = [String; 3];

/// The bead's case, with `top` above every version, `gen` in the base and the
/// adding side, and `added` at the end of the adding side.
fn case(top: &str, gen: &str, new: &str, added: &str) -> Case {
    [
        format!("{top}{gen}{MID}"),
        format!("{top}{new}{MID}"),
        format!("{top}{gen}{MID}{added}"),
    ]
}

fn bead() -> Case {
    case("", GEN, GENERATE, ALL)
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

/// Exactly one finding, for `gen`, in both side orders. `message` has `{R}`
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
            symbol: "gen".to_string(),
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

/// One finding for `gen`, whatever its message.
fn reported(name: &str, case: &Case) {
    for side in SIDES {
        let got = found("Makefile", case, &[], &Repo::default(), side);
        assert_eq!(got.len(), 1, "{name}, {side:?}: {got:?}");
        assert_eq!(got[0].symbol, "gen", "{name}");
    }
}

fn silent(name: &str, case: &Case) {
    for side in SIDES {
        let got = found("Makefile", case, &[], &Repo::default(), side);
        assert_eq!(got, [], "{name}, {side:?}");
    }
}

#[test]
fn a_renamed_target_is_reported() {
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

    let empty = Repo::default();
    for path in ["GNUmakefile", "sub/Makefile", "a/b/GNUmakefile"] {
        reports_at(path, path, &bead(), &empty, RENAMED);
    }
    let including = Repo::with(&[("Makefile", "include rules.mk\n")]);
    reports_at("rules.mk", "rules.mk", &bead(), &including, RENAMED);

    reports("CRLF", &bead().map(|s| s.replace('\n', "\r\n")), RENAMED);
    reports("BOM", &bead().map(|s| format!("\u{feff}{s}")), RENAMED);
}

#[test]
fn a_removed_target_is_reported() {
    let removed = "{R} removed the target `gen`, but {A} added it as a prerequisite of `all`";
    let at = |line: usize| format!("{removed} (line {line})");
    let keep = "first:\n\techo first\n\n";
    reports("removed", &case(keep, GEN, "", ALL), &at(11));
    // Another recipe: it may do something else.
    let other = "generate:\n\techo other\n";
    reports("other recipe", &case("", GEN, other, ALL), &at(10));
    // No recipe to compare.
    let bare = case("", "gen: lint\n", "generate: lint\n", ALL);
    reports("no recipe", &bare, &at(9));
    // Two new targets with the recipe.
    let two = format!("{GENERATE}\nmake-it:\n\techo gen\n");
    reports("two", &case("", GEN, &two, ALL), &at(13));
}

#[test]
fn every_plain_form_of_a_use_is_reported() {
    for added in [
        "\nall: gen\n",
        "\nall: lint gen test\n",
        "\nall: lint | gen\n",
        "\nall:: gen\n",
        "\nall: ./gen # first\n",
        "\nall: gen ; echo all\n",
        "\nall: lint \\\n\ttest \\\n\tgen\n\techo all\n",
        "\nall other: gen\n",
        "\n.PHONY: all\nall: gen\n",
        "\nX := 1\nexport X\nall: gen\n\tif [ $$X = 1 ]; then \\\n\t  echo x; \\\n\tfi\n",
    ] {
        reported(added, &case("", GEN, GENERATE, added));
    }
    for gen in [
        "gen: $(wildcard *.c)\n\techo gen\n",
        "gen: ; echo gen\n",
        "gen::\n\techo gen\n",
        "gen other:\n\techo gen\n",
    ] {
        reported(gen, &case("", gen, GENERATE, ALL));
    }
    for top in [
        "%.o: %.c\n\tcc $<\n\n",
        ".c.o:\n\tcc $<\n\n",
        ".SUFFIXES: .c .o\n.DEFAULT_GOAL := lint\n\n",
        "X = $(shell echo a:b)\nifdef X\nY = 1\nelse\nY = 2\nendif\n\n",
        "# include the gen: rule\n\n",
    ] {
        reported(top, &case(top, GEN, GENERATE, ALL));
    }
}

#[test]
fn a_prerequisite_added_to_an_old_rule_is_reported() {
    let old = "\nall: lint\n\techo all\n";
    let new = "\nall: lint gen\n\techo all\n";
    let case = [
        format!("{GEN}{MID}{old}"),
        format!("{GENERATE}{MID}{old}"),
        format!("{GEN}{MID}{new}"),
    ];
    reports("old rule", &case, RENAMED);
}

#[test]
fn two_new_uses_give_one_finding() {
    let added = format!("{ALL}\nmore: gen\n");
    reports("two", &case("", GEN, GENERATE, &added), RENAMED);
}

#[test]
fn a_name_that_may_exist_is_silent() {
    for path in [
        "sub/gen",
        "sub/gen/a.txt",
        "sub/gen/deep/a.txt",
        "sub/gen.c",
        "sub/gen.sh",
    ] {
        // One the merge changed, empty or not.
        for side in SIDES {
            for text in ["", "x"] {
                let got = found(
                    "sub/Makefile",
                    &bead(),
                    &[(path, text)],
                    &Repo::default(),
                    side,
                );
                assert_eq!(got, [], "{path} in the merge");
            }
            if !path.contains("deep") {
                let repo = Repo::with(&[(path, "x")]);
                let got = found("sub/Makefile", &bead(), &[], &repo, side);
                assert_eq!(got, [], "{path} in the repository");
            }
        }
    }
    // None of these is `sub/gen`, or makes it.
    let repo = Repo::with(&[("gen", ""), ("sub/generic", ""), ("other/gen", "")]);
    reports_at("sub/Makefile", "other files", &bead(), &repo, RENAMED);

    // A built-in rule makes `a.o` from `a.c`.
    let object = bead().map(|s| s.replace("gen:", "a.o:").replace(": gen", ": a.o"));
    for (path, want) in [("a.c", 0), ("b.c", 1)] {
        for side in SIDES {
            let repo = Repo::with(&[(path, "")]);
            let got = found("Makefile", &object, &[], &repo, side);
            assert_eq!(got.len(), want, "{path}");
        }
    }
    let built = "\ngen.c:\n\techo x > gen.c\n";
    let added = format!("{built}{ALL}");
    silent("a target gen.c", &case("", GEN, GENERATE, &added));
}

#[test]
fn a_repository_that_cannot_tell_is_silent() {
    for side in SIDES {
        let text = merged(&bead(), side);
        let [base, removing, adding] = &bead();
        let v = versions("Makefile", [base, removing, adding, &text], side);
        assert_eq!(check_merge(&[v]), [], "no repository");
        for (no_dirs, no_names) in [(true, false), (false, true)] {
            let repo = Repo {
                no_dirs,
                no_names,
                ..Repo::default()
            };
            assert_eq!(check_merge_in(&[v], &repo), []);
        }
    }
}

/// Lines that make the whole file unreadable, or may make any name.
const UNKNOWN: [&str; 40] = [
    "include other.mk\n",
    "-include other.mk\n",
    "sinclude $(DEPS)\n",
    "ifdef X\ninclude other.mk\nendif\n",
    "define X\ngen:\nendef\n",
    "override define X\ngen:\nendef\n",
    "$(eval $(call rule,gen))\n",
    "X := $(eval gen:)\n",
    "$(call rule,gen)\n",
    "$(foreach t,gen,$(call rule,$t))\n",
    ".DEFAULT:\n\techo any\n",
    "%:\n\techo any\n",
    "g%:\n\techo any\n",
    "%n: %.c\n\techo any\n",
    ".sh:\n\tcp $< $@\n",
    "$(NAMES):\n\techo any\n",
    "$(NAMES): lint\n",
    "g*: lint\n",
    "g\\en: lint\n",
    ".PHONY: $(NAMES)\n",
    "vpath %.c src\n",
    "VPATH = src\n",
    "export VPATH = src\n",
    ".RECIPEPREFIX = >\n",
    "MAKEFILES = x.mk\n",
    "load x.so\n",
    ".include \"x.mk\"\n",
    ".include <a:b>\n",
    ".if X == Y\n.endif\n",
    ".for x in a:b\n.endfor\n",
    "!include x.mk\n",
    "!ifdef X\n",
    "\techo outside a rule\n",
    "x:\nY = 1\n\techo after an assignment\n",
    "ifdef X\n",
    "endif\n",
    "else\n",
    "X = $(shell echo\n",
    "just words\n",
    "<<<<<<< ours\n=======\n>>>>>>> theirs\n",
];

#[test]
fn a_file_that_cannot_be_read_with_certainty_is_silent() {
    for top in UNKNOWN {
        silent(top, &case(&format!("{top}\n"), GEN, GENERATE, ALL));
    }
    // The line is in one version only.
    for top in ["include other.mk\n", "$(call rule,gen)\n"] {
        let [base, removing, adding] = bead();
        silent(top, &[base, format!("{top}\n{removing}"), adding]);
    }
}

#[test]
fn a_use_that_is_not_certain_is_silent() {
    for added in [
        "\nall: $(X) gen\n",
        "\nall: $(addprefix x, gen lint)\n",
        "\nall: $(GEN)\n",
        "\nall-$(X): gen\n",
        "\nall: g*\n",
        "\nall: lint # gen\n",
        "\n# all: gen\n",
        "\nall:\n\tgen\n",
        "\nall:\n\t$(MAKE) gen\n",
        "\nall: ; gen\n",
        "\nall: lint \\\n# gen\n",
        "\nifdef X\nall: gen\nendif\n",
        "\nifdef X\nelse\nall: gen\nendif\n",
        "\nall: X = gen\n",
        "\nall: X := gen\n",
        "\nall: %: gen\n",
        "\n%.x: gen\n",
        "\nX = gen\nall: $(X)\n",
        "\nall: generic gen2 a/gen\n",
        "\n.PHONY: gen\n",
        "\nall: gen\n\n.PHONY: all gen\n",
        "\nall: gen\n\n.PRECIOUS: gen\n",
    ] {
        silent(added, &case("", GEN, GENERATE, added));
    }
    // A target that isn't certainly lost.
    for new in [
        "ifdef X\ngen:\nendif\ngenerate:\n\techo gen\n",
        "gen: X = 1\ngenerate:\n\techo gen\n",
        "generate gen:\n\techo gen\n",
        "generate &gen:\n\techo gen\n",
    ] {
        silent(new, &case("", GEN, new, ALL));
    }
    let conditional = format!("ifdef X\n{GEN}endif\n");
    silent("conditional", &case("", &conditional, GENERATE, ALL));
    // Names that are not looked up.
    for name in ["../gen", "/gen", ".gen"] {
        let renamed = |s: String| {
            s.replace("gen:", &format!("{name}:"))
                .replace(": gen", &format!(": {name}"))
        };
        silent(name, &bead().map(renamed));
    }
}

#[test]
fn what_the_merge_did_not_cause_is_silent() {
    let [base, removing, adding] = bead();
    let broken = format!("{GENERATE}{MID}{ALL}");
    let own = |s: &str| s.to_string();
    silent("one side", &[own(&base), own(&broken), own(&base)]);
    silent("same change", &[own(&base), own(&broken), own(&broken)]);
    silent("both renamed", &[own(&base), own(&removing), own(&broken)]);

    // The removing side still uses it, directly or through a variable.
    for left in ["old: gen\n\n", "old: $(X) gen\n\n", "X = gen\n\n"] {
        silent(left, &case(left, GEN, GENERATE, ALL));
    }
    // Never a target; something else was renamed.
    let other = "other:\n\techo gen\n";
    silent("before", &case("all: gen\n\n", other, GENERATE, "\nx: gen\n"));
    // The use is old; the resolution kept it.
    let old = [
        format!("{base}{ALL}"),
        format!("{removing}\nall: generate\n\techo all\n"),
        format!("{base}{ALL}\nmore:\n"),
    ];
    for side in SIDES {
        let text = format!("{removing}{ALL}");
        let v = versions("Makefile", [&old[0], &old[1], &old[2], &text], side);
        assert_eq!(check_merge_in(&[v], &Repo::default()), []);
        // The resolution put the target back.
        let v = versions("Makefile", [&base, &removing, &adding, &adding], side);
        assert_eq!(check_merge_in(&[v], &Repo::default()), []);
    }
}

#[test]
fn other_files_are_silent() {
    for side in SIDES {
        for path in ["Makefile.am", "makefile.txt", "rules.make", "mk"] {
            let got = found(path, &bead(), &[], &Repo::default(), side);
            assert_eq!(got, [], "{path}");
        }
        // Make reads the other file instead.
        for other in ["sub/GNUmakefile", "sub/makefile"] {
            let repo = Repo::with(&[(other, "include Makefile\n")]);
            assert_eq!(found("sub/Makefile", &bead(), &[], &repo, side), []);
            let extra = [(other, "include Makefile\n")];
            let got = found("sub/Makefile", &bead(), &extra, &Repo::default(), side);
            assert_eq!(got, [], "{other}");
        }
    }
}

#[test]
fn an_included_file_is_read_with_its_includer() {
    let one = |path: &'static str, text: &'static str| vec![(path, text)];
    for (name, path, files, want) in [
        ("plain", "mk/rules.mk", one("Makefile", "include mk/rules.mk\n"), 1),
        ("optional", "mk/rules.mk", one("Makefile", "X = 1\n-include ./mk/rules.mk # x\n"), 1),
        ("above", "rules.mk", one("a/Makefile", "include ../rules.mk\n"), 1),
        ("nobody", "rules.mk", vec![], 0),
        ("not this one", "rules.mk", one("Makefile", "include x.mk\n"), 0),
        ("defines it", "rules.mk", one("Makefile", "include rules.mk\ngen:\n"), 0),
        ("needs it", "rules.mk", one("Makefile", "include rules.mk\nx: gen\n"), 0),
        ("in .PHONY", "rules.mk", one("Makefile", "include rules.mk\n.PHONY: gen\n"), 0),
        ("in a variable", "rules.mk", one("Makefile", "include rules.mk\nX = gen\n"), 0),
        ("pattern", "rules.mk", one("Makefile", "include rules.mk\n%:\n\techo x\n"), 0),
        ("default", "rules.mk", one("Makefile", "include rules.mk\n.DEFAULT:\n\tx\n"), 0),
        ("define", "rules.mk", one("Makefile", "include rules.mk\ndefine X\nendef\n"), 0),
        ("eval", "rules.mk", one("Makefile", "include rules.mk\n$(eval $(X))\n"), 0),
        ("two", "rules.mk", one("Makefile", "include rules.mk x.mk\n"), 0),
        ("two lines", "rules.mk", one("Makefile", "include rules.mk\ninclude x.mk\n"), 0),
        ("variable", "rules.mk", one("Makefile", "include $(X)\n"), 0),
        ("glob", "rules.mk", one("Makefile", "include *.mk\n"), 0),
        ("conditional", "rules.mk", one("Makefile", "ifdef X\ninclude rules.mk\nendif\n"), 0),
        ("another path", "rules.mk", one("Makefile", "include mk/rules.mk\n"), 0),
        ("through a .mk", "mk/rules.mk", one("mk/x.mk", "include rules.mk\n"), 0),
        (
            "file beside the includer",
            "mk/rules.mk",
            vec![("Makefile", "include mk/rules.mk\n"), ("gen", "")],
            0,
        ),
        (
            "one of two defines it",
            "rules.mk",
            vec![
                ("Makefile", "include rules.mk\n"),
                ("a/Makefile", "include ../rules.mk\ngen:\n"),
            ],
            0,
        ),
    ] {
        for side in SIDES {
            let got = found(path, &bead(), &[], &Repo::with(&files), side);
            assert_eq!(got.len(), want, "{name}: {got:?}");
            // The same files in the merge.
            let got = found(path, &bead(), &files, &Repo::default(), side);
            assert_eq!(got.len(), want, "{name}, in the merge: {got:?}");
        }
    }
    // Listed, but not readable.
    struct Unreadable;
    impl RepoFiles for Unreadable {
        fn files_named(&self, names: &[String]) -> Option<Vec<String>> {
            let main = names.iter().any(|n| n == "Makefile");
            Some(main.then(|| "Makefile".to_string()).into_iter().collect())
        }
        fn files_in(&self, _: &str) -> Option<Vec<String>> {
            Some(Vec::new())
        }
        fn read(&self, paths: &[String]) -> Vec<Option<String>> {
            vec![None; paths.len()]
        }
    }
    let text = merged(&bead(), MergeSide::Ours);
    let [base, removing, adding] = &bead();
    let v = [base.as_str(), removing, adding, &text];
    for path in ["rules.mk", "sub/Makefile"] {
        let v = versions(path, v, MergeSide::Ours);
        assert_eq!(check_merge_in(&[v], &Unreadable), [], "{path}");
    }
}

/// A `Makefile` may be included too, but needs no includer to be reported.
#[test]
fn a_makefile_that_another_one_includes_is_read_with_it() {
    let root = |text: &'static str| vec![("Makefile", text)];
    for (name, files, want) in [
        ("nobody", vec![], 1),
        ("no include", root("x:\n\t$(MAKE) -C sub\n"), 1),
        ("cannot make it", root("include sub/Makefile\n"), 1),
        ("defines it", root("include sub/Makefile\n\ngen:\n\techo gen\n"), 0),
        ("pattern", root("include sub/Makefile\n\ng%:\n\techo $@\n"), 0),
        ("needs it", root("include sub/Makefile\nx: gen\n"), 0),
        ("variable", root("include $(DIR)/Makefile\n"), 0),
        ("eval", root("$(eval include sub/Makefile)\n"), 0),
        ("glob", root("-include */Makefile\n"), 0),
        ("conditional", root("ifdef X\ninclude sub/Makefile\nendif\n"), 0),
        ("and another", root("include sub/Makefile x.mk\n"), 0),
        ("not there", root("include generated.mk\n"), 0),
        ("GNUmakefile", vec![("a/GNUmakefile", "include ../sub/Makefile\ngen:\n")], 0),
        ("beside it", vec![("sub/x.mk", "include Makefile\ngen:\n")], 0),
        (
            "another file",
            vec![("Makefile", "include mk/x.mk\ngen:\n"), ("mk/x.mk", "X = 1\n")],
            1,
        ),
        (
            "through another file",
            vec![
                ("Makefile", "include mk/x.mk\ngen:\n"),
                ("mk/x.mk", "include mk/y.mk\n"),
                ("mk/y.mk", "include mk/x.mk\ninclude sub/Makefile\n"),
            ],
            0,
        ),
        (
            "in a circle",
            vec![("Makefile", "include mk/x.mk\n"), ("mk/x.mk", "include mk/x.mk\n")],
            1,
        ),
        (
            "variable in another file",
            vec![("Makefile", "include mk/x.mk\n"), ("mk/x.mk", "include $(X)\n")],
            0,
        ),
        (
            "file beside the includer",
            vec![("Makefile", "include sub/Makefile\n"), ("gen", "")],
            0,
        ),
    ] {
        for path in ["sub/Makefile", "sub/GNUmakefile"] {
            let own = |t: &str| t.replace("sub/Makefile", path).replace("e Makefile", &format!("e {}", &path[4..]));
            let texts: Vec<(&str, String)> = files.iter().map(|(p, t)| (*p, own(t))).collect();
            let files: Vec<(&str, &str)> = texts.iter().map(|(p, t)| (*p, t.as_str())).collect();
            for side in SIDES {
                // The including file unchanged, then part of the merge.
                let got = found(path, &bead(), &[], &Repo::with(&files), side);
                assert_eq!(got.len(), want, "{name}, {path}: {got:?}");
                let got = found(path, &bead(), &files, &Repo::default(), side);
                assert_eq!(got.len(), want, "{name}, {path}, in the merge: {got:?}");
            }
        }
    }
}

/// The built-in rule `%.out: %` copies `gen` to `gen.out`.
#[test]
fn a_file_that_make_copies_is_silent() {
    let out = bead().map(|s| s.replace("gen:", "gen.out:").replace(": gen", ": gen.out"));
    for (path, want) in [("gen", 0), ("gen.c", 0), ("general", 1)] {
        for side in SIDES {
            let got = found("Makefile", &out, &[], &Repo::with(&[(path, "")]), side);
            assert_eq!(got.len(), want, "{path}");
        }
    }
    let [base, removing, adding] = &out;
    let top = "gen:\n\techo x > gen\n\n";
    silent("a target gen", &[base, removing, adding].map(|s| format!("{top}{s}")));
}

#[test]
fn the_repository_is_not_asked_unless_something_is_wrong() {
    let [base, removing, adding] = bead();
    for (name, case) in [
        (
            "nothing lost",
            [base.clone(), base.replace("echo gen", "echo g"), adding],
        ),
        (
            "not used",
            [base.clone(), removing, format!("{base}\nall: lint\n")],
        ),
    ] {
        for side in SIDES {
            let repo = Repo::default();
            assert_eq!(found("Makefile", &case, &[], &repo, side), [], "{name}");
            assert_eq!((repo.dirs.get(), repo.others.get()), (0, 0), "{name}");
        }
    }
}

#[test]
fn odd_text_never_panics() {
    for odd in [
        ":", "::", ":::", "=", ":=", "&:", "\\", "\\\\", "\t", "\t\\", "$", "$(", "${", "$(}",
        "$)", "a:$", "a: b;", ";", "#", "\\#", "%", "%:%", ".:", "./:", "é: ü", "é = $(ü", "\r",
        "a:\r\n\tb\r", "include", "endif", "export", "override", "<<<<<<<", "|", "a: |",
    ] {
        for text in [
            odd.to_string(),
            format!("{odd}\n{}", bead()[2]),
            format!("{}{odd}", bead()[2]),
        ] {
            let [base, removing, adding] = &bead();
            for i in 0..4 {
                let clean = merged(&bead(), MergeSide::Ours);
                let mut v = [base.as_str(), removing, adding, &clean];
                v[i] = &text;
                for side in SIDES {
                    let v = versions("Makefile", v, side);
                    check_merge_in(&[v], &Repo::default());
                }
            }
        }
    }
    let text = merged(&bead(), MergeSide::Ours);
    let odd = "é: $(X) \\\r\n  gen ; ${Y}\r\n\t\"ü\\\n\nx.%: y | gen\nZ != a # b\n";
    let [base, removing, adding] = bead();
    let full = [base, removing, adding, text].map(|s| format!("{odd}{s}"));
    for v in 0..4 {
        for (i, _) in full[v].char_indices() {
            let mut cut = full.each_ref().map(|s| s.as_str());
            cut[v] = &full[v][..i];
            check_merge_in(
                &[versions("Makefile", cut, MergeSide::Ours)],
                &Repo::default(),
            );
        }
    }
}
