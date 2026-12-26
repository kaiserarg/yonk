//! Bead yonk-1lp83.386: one side renames or removes a Makefile target, the
//! other adds the recipe line `$(MAKE) build`. The merge is clean and make
//! stops with "No rule to make target". Every case runs in both side orders.

use std::cell::Cell;
use yonk_core::checks::{check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles};
use yonk_core::line::{merge_lines, Labels};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

const BUILD: &str = "build:\n\techo b\n";
const COMPILE: &str = "compile:\n\techo b\n";
const MID: &str = "\nx:\n\techo x\n\ny:\n\techo y\n";
const DEPLOY: &str = "\ndeploy:\n\t$(MAKE) build\n";

const RENAMED: &str = "{R} renamed the target `build` to `compile`, but {A} added `$(MAKE) build` to the recipe of `deploy` (line 11)";

/// The unchanged files of a repository, and how often it was asked.
#[derive(Default)]
struct Repo {
    files: Vec<(&'static str, &'static str)>,
    calls: Cell<usize>,
}

impl Repo {
    fn with(files: &[(&'static str, &'static str)]) -> Self {
        Repo {
            files: files.to_vec(),
            ..Repo::default()
        }
    }

    fn paths(&self, keep: impl Fn(&str, &str) -> bool) -> Option<Vec<String>> {
        self.calls.set(self.calls.get() + 1);
        let split = |p: &str| {
            let (dir, name) = p.rsplit_once('/').unwrap_or(("", p));
            keep(dir, name)
        };
        let paths = self.files.iter().map(|(p, _)| p.to_string());
        Some(paths.filter(|p| split(p)).collect())
    }
}

impl RepoFiles for Repo {
    fn files_named(&self, names: &[String]) -> Option<Vec<String>> {
        self.paths(|_, name| names.iter().any(|n| n == name))
    }

    fn files_in(&self, dir: &str) -> Option<Vec<String>> {
        self.paths(|d, _| d == dir)
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        self.calls.set(self.calls.get() + 1);
        let text = |p: &String| self.files.iter().find(|(path, _)| path == p);
        let texts = paths.iter().map(|p| text(p).map(|(_, t)| t.to_string()));
        texts.collect()
    }
}

/// Base, removing and adding side.
type Case = [String; 3];

/// The bead's case, with `top` above every version, `old` in the base and the
/// adding side, and `added` at the end of the adding side.
fn case(top: &str, old: &str, new: &str, added: &str) -> Case {
    [
        format!("{top}{old}{MID}"),
        format!("{top}{new}{MID}"),
        format!("{top}{old}{MID}{added}"),
    ]
}

fn bead() -> Case {
    case("", BUILD, COMPILE, DEPLOY)
}

fn added(text: &str) -> Case {
    case("", BUILD, COMPILE, text)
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

fn found(path: &str, case: &Case, repo: &Repo, side: MergeSide) -> Vec<Finding> {
    let text = merged(case, side);
    let [base, removing, adding] = case;
    let v = versions(path, [base, removing, adding, &text], side);
    check_merge_in(&[v], repo)
}

/// Exactly one finding, for `build`, in both side orders. `message` has `{R}`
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
            symbol: "build".to_string(),
            side: Some(side),
            message: message.replace("{R}", r).replace("{A}", a),
        };
        let got = found(path, case, repo, side);
        assert_eq!(got, [want], "{name}, removed by {r}");
    }
}

fn reports(name: &str, case: &Case, message: &str) {
    reports_at("Makefile", name, case, &Repo::default(), message);
}

fn count(name: &str, case: &Case, repo: &Repo, want: usize) {
    for side in SIDES {
        let got = found("Makefile", case, repo, side);
        assert_eq!(got.len(), want, "{name}, {side:?}: {got:?}");
    }
}

fn reported(name: &str, case: &Case) {
    count(name, case, &Repo::default(), 1);
}

fn silent(name: &str, case: &Case) {
    count(name, case, &Repo::default(), 0);
}

#[test]
fn a_lost_target_is_reported() {
    reports("bead", &bead(), RENAMED);
    reports("CRLF", &bead().map(|s| s.replace('\n', "\r\n")), RENAMED);
    let removed = "{R} removed the target `build`, but {A} added `$(MAKE) build` to the recipe of `deploy` (line 12)";
    let keep = "first:\n\techo first\n\n";
    reports("removed", &case(keep, BUILD, "", DEPLOY), removed);
    // The lost recipe names `build`, but doesn't run before.
    let [old, new] = [BUILD, COMPILE].map(|s| s.replace("echo b", "cargo build"));
    reports("cargo build", &case("", &old, &new, DEPLOY), RENAMED);
}

#[test]
fn every_plain_form_is_reported() {
    for text in [
        "\ndeploy:\n\t${MAKE} build\n",
        "\ndeploy:\n\t$(MAKE)  x \t build y\n",
        "\ndeploy: x\n\techo go\n\t$(MAKE) build\n\techo done\n",
        "\ndeploy other:\n\t$(MAKE) build\n",
        "\n.PHONY: deploy\ndeploy:\n\t$(MAKE) build\n",
        "\ndeploy:\n\t$(MAKE) x\n\t$(MAKE) build\n",
        // Targets that need each other.
        "\na: b\nb: a\ndeploy: a\n\t$(MAKE) b\n\t$(MAKE) build\n",
        // This one doesn't run before.
        "\nother:\n\tmkdir build\n\ndeploy:\n\t$(MAKE) build\n",
        // Two uses, one finding.
        "\ndeploy:\n\t$(MAKE) build\n\nmore:\n\t$(MAKE) build\n",
    ] {
        reported(text, &added(text));
    }
}

#[test]
fn a_line_added_to_an_old_rule_is_reported() {
    let old = "\ndeploy:\n\techo d\n";
    let new = "\ndeploy:\n\techo d\n\t$(MAKE) build\n";
    let case = [
        format!("{BUILD}{MID}{old}"),
        format!("{COMPILE}{MID}{old}"),
        format!("{BUILD}{MID}{new}"),
    ];
    reports("old rule", &case, &RENAMED.replace("line 11", "line 12"));
}

#[test]
fn a_prerequisite_is_reported_as_before() {
    let want = "{R} renamed the target `build` to `compile`, but {A} added it as a prerequisite of `all` (line 13)";
    reports("both", &added(&format!("{DEPLOY}\nall: build\n")), want);
}

#[test]
fn other_lines_are_silent() {
    for line in [
        "$(MAKE) -C sub build",
        "$(MAKE) -f x.mk build",
        "$(MAKE) build -k",
        "$(MAKE) X=1 build",
        "$(MAKE) $(X) build",
        "$(MAKE) build$(X)",
        "cd sub && $(MAKE) build",
        "$(MAKE) build || true",
        "$(MAKE) build; true",
        "$(MAKE) build # x",
        "-$(MAKE) build",
        "- $(MAKE) build",
        "@$(MAKE) build",
        "+$(MAKE) build",
        "$(MAKE)build",
        "$(MAKE) \\\n\tbuild",
        "# $(MAKE) build",
        "$(MAKE) builder x/build",
        "make build",
        "$(MAKE)",
    ] {
        silent(line, &added(&format!("\ndeploy:\n\t{line}\n")));
    }
    silent("inline", &added("\ndeploy: ; $(MAKE) build\n"));
}

#[test]
fn an_unclear_context_is_silent() {
    for text in [
        "\ndeploy:\nifdef X\n\t$(MAKE) build\nendif\n",
        "\nifdef X\ndeploy:\n\t$(MAKE) build\nendif\n",
        "\ndeploy: MAKE = x\ndeploy:\n\t$(MAKE) build\n",
        "\n%.x:\n\t$(MAKE) build\n",
        "\ndeploy: $(X)\n\t$(MAKE) build\n",
        // Only the last recipe runs.
        "\ndeploy:\n\t$(MAKE) build\n\ndeploy:\n\techo d\n",
    ] {
        silent(text, &added(text));
    }
    for top in [
        "MAKE = x\n\n",
        "MAKEFLAGS+=-i\n\n",
        "MAKEFLAGS += -k\n\n",
        "GNUMAKEFLAGS = -i\n\n",
        "MFLAGS = -i\n\n",
        "export MAKEFLAGS\n\n",
        ".ONESHELL:\n\n",
        ".IGNORE:\n\n",
        ".IGNORE: deploy\n\n",
        "OUT = out/build\n\n",
    ] {
        silent(top, &case(top, BUILD, COMPILE, DEPLOY));
    }
}

#[test]
fn a_name_that_may_exist_is_silent() {
    for top in [
        "%:\n\techo any\n\n",
        "b%:\n\techo any\n\n",
        ".PHONY: build\n\n",
    ] {
        silent(top, &case(top, BUILD, COMPILE, DEPLOY));
    }
    for (path, want) in [("build", 0), ("build/a", 0), ("build.c", 0), ("built", 1)] {
        count(path, &bead(), &Repo::with(&[(path, "")]), want);
    }
    for text in [
        // Earlier in the recipe.
        "\ndeploy:\n\tmkdir build\n\t$(MAKE) build\n",
        "\ndeploy:\n\ttouch out/build/x\n\t$(MAKE) build\n",
        "\ndeploy:\n\tgit checkout other\n\t$(MAKE) build\n",
        "\ndeploy:\n\t./configure\n\t$(MAKE) build\n",
        // By a prerequisite, of any rule for the target, or one further down.
        "\nd:\n\tmkdir build\n\ndeploy: d\n\t$(MAKE) build\n",
        "\nd:\n\tmkdir build\n\ndeploy:\n\t$(MAKE) build\n\ndeploy: d\n",
        "\nd:\n\tmkdir build\n\ne: d\n\ndeploy: e\n\t$(MAKE) build\n",
        "\nbuild/a:\n\tmkdir -p $(@D)\n\ndeploy: build/a\n\t$(MAKE) build\n",
        "\n%.d:\n\tmkdir build\n\ndeploy: a.d\n\t$(MAKE) build\n",
        // By an earlier submake, plain or not, or the same one.
        "\nd:\n\tmkdir build\n\ndeploy:\n\t$(MAKE) d\n\t$(MAKE) build\n",
        "\nd:\n\tmkdir build\n\ndeploy:\n\t@$(MAKE) -s d\n\t$(MAKE) build\n",
        "\nd:\n\tmkdir build\n\ndeploy:\n\t$(MAKE) d build\n",
    ] {
        silent(text, &added(text));
    }
}

#[test]
fn what_the_merge_did_not_cause_is_silent() {
    let [base, removing, _] = bead();
    let broken = format!("{COMPILE}{MID}{DEPLOY}");
    let own = |s: &str| s.to_string();
    silent("one side", &[own(&base), own(&broken), own(&base)]);
    silent("same change", &[own(&base), own(&broken), own(&broken)]);
    silent("both renamed", &[own(&base), own(&removing), own(&broken)]);

    // The removing side still runs it.
    for left in ["$(MAKE) build", "@$(MAKE) build", "$(MAKE) -s build"] {
        let top = format!("old:\n\t{left}\n\n");
        silent(left, &case(&top, BUILD, COMPILE, DEPLOY));
    }
    // The recipe ran it before; the resolution kept that.
    for before in ["$(MAKE) build", "@$(MAKE) build"] {
        let old = format!("{base}\ndeploy:\n\t{before}\n");
        let removing = format!("{removing}\ndeploy:\n\t$(MAKE) compile\n");
        let adding = format!("{base}{DEPLOY}\nmore:\n");
        for side in SIDES {
            let v = versions("Makefile", [&old, &removing, &adding, &broken], side);
            assert_eq!(check_merge_in(&[v], &Repo::default()), [], "{before}");
        }
    }
}

#[test]
fn an_included_file_is_read_with_its_includer() {
    let plain = Repo::with(&[("Makefile", "include rules.mk\n\nz:\n\techo z\n")]);
    reports_at("rules.mk", "plain", &bead(), &plain, RENAMED);
    for text in [
        "MAKEFLAGS += -i\ninclude rules.mk\n",
        "include rules.mk\n.ONESHELL:\n",
        "include rules.mk\nz:\n\t@$(MAKE) build\n",
        "include rules.mk\nz:\n\tmkdir build\n",
        "include rules.mk\nOUT = build/x\n",
        "include rules.mk\ndeploy: z\n",
        "include rules.mk\nbuild:\n",
    ] {
        for side in SIDES {
            let repo = Repo::with(&[("Makefile", text)]);
            assert_eq!(found("rules.mk", &bead(), &repo, side), [], "{text}");
        }
    }
}

#[test]
fn the_repository_is_not_asked_unless_something_is_wrong() {
    let [base, removing, adding] = bead();
    let changed = base.replace("echo b", "echo c");
    let unused = format!("{base}\ndeploy:\n\t$(MAKE) x\n");
    for (name, case) in [
        ("nothing lost", [base.clone(), changed, adding]),
        ("not used", [base, removing, unused]),
    ] {
        for side in SIDES {
            let repo = Repo::default();
            assert_eq!(found("Makefile", &case, &repo, side), [], "{name}");
            assert_eq!(repo.calls.get(), 0, "{name}");
        }
    }
}

#[test]
fn odd_text_never_panics() {
    let text = merged(&bead(), MergeSide::Ours);
    let [base, removing, adding] = bead();
    let full = [base, removing, adding, text];
    for tail in ["", "$(MAKE", "${MAKE}", "$(MAKE)é", "$(MAKE) é", "\\"] {
        for v in 0..4 {
            let ends = full[v].char_indices().map(|(i, _)| i);
            for i in ends.chain([full[v].len()]) {
                let odd = format!("{}{tail}", &full[v][..i]);
                let mut cut = full.each_ref().map(|s| s.as_str());
                cut[v] = &odd;
                for side in SIDES {
                    check_merge_in(&[versions("Makefile", cut, side)], &Repo::default());
                }
            }
        }
    }
}
