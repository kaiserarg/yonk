//! Bead yonk-1lp83.207: one side renames or removes a target of the Makefile at
//! the root, the other adds a workflow step `make build`. The merge is clean and
//! the step stops with "No rule to make target". Every case runs with the
//! removal on either side.

use std::cell::Cell;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

const MAKEFILE: &str = "Makefile";
const FLOW: &str = ".github/workflows/w.yml";

const BUILD: &str = "build:\n\techo b\n\nz:\n\techo z\n";
const COMPILE: &str = "compile:\n\techo b\n\nz:\n\techo z\n";
const HEAD: &str = "on: push\njobs:\n  a:\n    runs-on: ubuntu-latest\n    steps:\n";
const HI: &str = "      - run: echo hi\n";
const MAKE: &str = "      - run: make build\n";

const RENAMED: &str = "{R} renamed the target `build` to `compile` in Makefile, \
    but {A} added `make build` to the job `a` (line 7)";

/// The unchanged files of a repository, and how often it was asked.
#[derive(Default)]
struct Repo {
    files: Vec<&'static str>,
    asked: Cell<usize>,
}

impl Repo {
    fn paths(&self, keep: impl Fn(&str, &str) -> bool) -> Option<Vec<String>> {
        self.asked.set(self.asked.get() + 1);
        let split = |p: &str| {
            let (dir, name) = p.rsplit_once('/').unwrap_or(("", p));
            keep(dir, name)
        };
        let kept = self.files.iter().filter(|p| split(p));
        Some(kept.map(|p| p.to_string()).collect())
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
        vec![None; paths.len()]
    }
}

/// One file: its path, and its base, removing and adding version.
type Case = (&'static str, [String; 3]);

fn file(path: &'static str, texts: [&str; 3]) -> Case {
    (path, texts.map(String::from))
}

fn makefile() -> Case {
    file(MAKEFILE, [BUILD, COMPILE, BUILD])
}

/// A workflow whose adding side has `added` at its end.
fn flow(added: &str) -> Case {
    let base = format!("{HEAD}{HI}");
    file(FLOW, [&base, &base, &format!("{base}{added}")])
}

/// A workflow that only the adding side has.
fn new_flow(text: &str) -> Case {
    file(FLOW, ["", "", text])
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

fn merged([base, removing, adding]: &[String; 3], remover: MergeSide) -> String {
    let (ours, theirs) = match remover {
        MergeSide::Ours => (removing, adding),
        MergeSide::Theirs => (adding, removing),
    };
    let merge = merge_lines(base, ours, theirs, &Labels::default());
    assert!(merge.is_clean(), "not a clean merge:\n{}", merge.text);
    merge.text
}

fn found(cases: &[Case], repo: &Repo, side: MergeSide) -> Vec<Finding> {
    let texts: Vec<String> = cases.iter().map(|(_, c)| merged(c, side)).collect();
    let files: Vec<FileVersions> = cases
        .iter()
        .zip(&texts)
        .map(|((path, [base, removing, adding]), text)| {
            versions(path, [base, removing, adding, text], side)
        })
        .collect();
    check_merge_in(&files, repo)
}

/// Exactly one finding, for `build` in the workflow, in both side orders.
/// `message` has `{R}` and `{A}` for the removing and the adding side.
fn reports(name: &str, cases: &[Case], message: &str) {
    for side in SIDES {
        let (r, a) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(FLOW.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: "build".to_string(),
            side: Some(side),
            message: message.replace("{R}", r).replace("{A}", a),
        };
        let got = found(cases, &Repo::default(), side);
        assert_eq!(got, [want], "{name}, removed by {r}");
    }
}

fn reports_at_line(name: &str, cases: &[Case], line: usize) {
    let message = RENAMED.replace("line 7", &format!("line {line}"));
    reports(name, cases, &message);
}

fn silent_in(name: &str, cases: &[Case], repo: &Repo) {
    for side in SIDES {
        assert_eq!(found(cases, repo, side), [], "{name}, {side:?}");
    }
}

fn silent(name: &str, cases: &[Case]) {
    silent_in(name, cases, &Repo::default());
}

/// Silent with the bead's Makefile and `added` at the end of the workflow.
fn silent_steps(added: &str) {
    silent(added, &[makefile(), flow(added)]);
}

/// Silent with the bead's workflow and `top` above each Makefile.
fn silent_makefile(top: &str) {
    let texts = [BUILD, COMPILE, BUILD].map(|t| format!("{top}\n{t}"));
    silent(top, &[(MAKEFILE, texts), flow(MAKE)]);
}

#[test]
fn a_renamed_target_is_reported() {
    reports("bead", &[makefile(), flow(MAKE)], RENAMED);
    reports("other order", &[flow(MAKE), makefile()], RENAMED);
    let crlf = |(path, texts): Case| (path, texts.map(|t| t.replace('\n', "\r\n")));
    reports("CRLF", &[crlf(makefile()), crlf(flow(MAKE))], RENAMED);
    let gnu = file("GNUmakefile", [BUILD, COMPILE, BUILD]);
    let message = RENAMED.replace("in Makefile", "in GNUmakefile");
    reports("GNUmakefile", &[gnu, flow(MAKE)], &message);
}

#[test]
fn a_removed_target_is_reported() {
    let removed = file(MAKEFILE, [BUILD, "z:\n\techo z\n", BUILD]);
    let message = "{R} removed the target `build` from Makefile, \
        but {A} added `make build` to the job `a` (line 7)";
    reports("removed", &[removed, flow(MAKE)], message);
}

#[test]
fn every_plain_form_of_a_step_is_reported() {
    for (added, line) in [
        ("      - run: make z build\n", 7),
        ("      - run: npm ci && make build\n", 7),
        ("      - run: \"make build\"\n", 7),
        ("      - run: make build # all\n", 7),
        ("      - name: build\n        run: make build\n", 8),
        ("      - run: |\n          make z\n\n          make build\n", 10),
        ("      - run: |\n          set -eu\n          make z \\\n            build\n", 9),
        ("      - run: |\n          # then\n          make build\n          echo \"$X\"\n", 9),
        ("      - uses: actions/checkout@v4\n      - run: make build\n", 8),
        ("      - shell: bash\n        run: make build\n", 8),
        ("      - continue-on-error: false\n        run: make build\n", 8),
    ] {
        reports_at_line(added, &[makefile(), flow(added)], line);
    }
    let text = format!("{HEAD}{MAKE}");
    reports_at_line("new workflow", &[makefile(), new_flow(&text)], 6);
    // Two steps are one finding.
    let twice = format!("{MAKE}{MAKE}");
    reports("twice", &[makefile(), flow(&twice)], RENAMED);
    // The adding side edits the Makefile too.
    let edited = format!("{BUILD}\ny:\n\techo y\n");
    let both = file(MAKEFILE, [BUILD, COMPILE, &edited]);
    reports("both edit it", &[both, flow(MAKE)], RENAMED);
}

#[test]
fn a_directory_or_file_option_is_silent() {
    for options in ["-C sub", "-f other.mk", "--directory sub", "--directory=sub"] {
        silent_steps(&format!("      - run: make {options} build\n"));
        silent_steps(&format!("      - run: make build {options}\n"));
    }
}

#[test]
fn a_cd_before_it_is_silent() {
    silent_steps("      - run: cd sub && make build\n");
    silent_steps("      - run: |\n          cd sub\n          make build\n");
    silent_steps("      - run: |\n          pushd sub\n          make build\n");
}

#[test]
fn a_working_directory_is_silent() {
    silent_steps("      - run: make build\n        working-directory: sub\n");
    silent_steps("      - working-directory: sub\n        run: make build\n");
    let defaults = "defaults:\n  run:\n    working-directory: sub\n";
    let text = format!("{defaults}{HEAD}{MAKE}");
    silent("workflow defaults", &[makefile(), new_flow(&text)]);
    let own = "  a:\n    defaults:\n      run:\n        working-directory: sub\n";
    let text = format!("{HEAD}{MAKE}").replace("  a:\n", own);
    assert!(text.contains("working-directory"));
    silent("job defaults", &[makefile(), new_flow(&text)]);
}

#[test]
fn an_include_is_silent() {
    silent_makefile("include other.mk\n");
    silent_makefile("-include other.mk\n");
}

#[test]
fn a_pattern_rule_that_could_match_is_silent() {
    silent_makefile("%:\n\techo any\n");
    silent_makefile("b%:\n\techo any\n");
}

#[test]
fn options_and_assignments_are_silent() {
    for run in [
        "make V=1",
        "make V=1 build",
        "make build V=1",
        "make -j4 build",
        "make -k build",
        "make --silent build",
    ] {
        silent_steps(&format!("      - run: {run}\n"));
    }
}

#[test]
fn an_unclear_step_is_silent() {
    for run in [
        "make build || true",
        "make build; true",
        "make build | tee log",
        "make build &",
        "make $X build",
        "make ${{ matrix.x }} build",
        "make 'build'",
        "make ../build",
        "sudo make build",
        "gmake build",
        "cmake build",
        "echo make build",
        "test -f x && make build",
        "make builder build2",
        "mkdir build && make build",
        "mkdir -p out/build && make build",
        "echo 'x' > build && make build",
    ] {
        silent_steps(&format!("      - run: {run}\n"));
    }
    for lines in [
        ["if test -f x", "then make build", "fi"],
        ["if [ -f x ]; then", "  make build", "fi"],
        ["cat <<EOF", "make build", "EOF"],
        ["set +e", "make build", "echo done"],
        ["exit 0", "make build", ""],
        ["mkdir build", "make build", ""],
        ["# not joined \\", "mkdir build", "make build"],
        ["git checkout other", "make build", ""],
        ["cp Makefile.in Makefile", "make build", ""],
        ["# make build", "echo x", ""],
    ] {
        let body: String = lines.iter().map(|l| format!("          {l}\n")).collect();
        silent_steps(&format!("      - run: |\n{body}"));
    }
    for step in [
        "      - run: >\n          make\n          build\n",
        "      - run: make build\n        continue-on-error: true\n",
        "      - run: make build\n        if: false\n",
        "      - run: make build\n        shell: pwsh\n",
        "      - run: \"make build\\n\"\n",
        "      - {run: make build}\n",
        "      - name: make build\n",
        "      - uses: actions/checkout@v4\n        with:\n          path: sub\n      - run: make build\n",
        "      - uses: actions/checkout@v4\n        with:\n          ref: x\n      - run: make build\n",
        "      - uses: actions/cache@v4\n        with:\n          path: |\n            build/x\n      - run: make build\n",
        "      - run: mkdir build\n        shell: pwsh\n      - run: make build\n",
        "      - run: echo x; mkdir build\n      - run: make build\n",
    ] {
        silent_steps(step);
    }
}

#[test]
fn an_unclear_workflow_is_silent() {
    let text = format!("{HEAD}{MAKE}");
    for (from, to) in [
        ("on: push", "on: workflow_call"),
        ("on: push", "on: push\nenv:\n  MAKEFLAGS: -C sub"),
        ("on: push", "on: push\ndefaults:\n  run:\n    shell: pwsh"),
        ("on: push", "on: push\non: push"),
        ("  a:\n", "  a:\n    continue-on-error: true\n"),
        ("  a:\n", "  a:\n    if: false\n"),
        ("  a:\n", "  {% x %}:\n"),
        ("on: push", "<<<<<<< ours\non: push\n=======\n>>>>>>> theirs"),
    ] {
        let changed = text.replacen(from, to, 1);
        assert_ne!(changed, text);
        silent(to, &[makefile(), new_flow(&changed)]);
    }
}

#[test]
fn a_name_that_make_may_still_find_is_silent() {
    silent_makefile(".PHONY: build\n");
    // The removing side still needs it, or has it in a variable.
    silent_makefile("all: build\n");
    silent_makefile("X = build\n");
    for path in ["build", "build/x", "build.sh"] {
        let repo = Repo {
            files: vec![path],
            ..Repo::default()
        };
        silent_in(path, &[makefile(), flow(MAKE)], &repo);
        // The same file in the merge.
        silent(path, &[makefile(), flow(MAKE), file(path, ["", "", "x\n"])]);
    }
}

#[test]
fn another_makefile_or_workflow_is_silent() {
    for path in ["sub/Makefile", "rules.mk", "Makefile.am"] {
        let other = file(path, [BUILD, COMPILE, BUILD]);
        silent(path, &[other, flow(MAKE)]);
    }
    for path in [
        ".github/workflows/sub/w.yml",
        ".github/w.yml",
        "sub/.github/workflows/w.yml",
        ".github/workflows/w.txt",
    ] {
        silent(path, &[makefile(), (path, flow(MAKE).1)]);
    }
    // Make reads the other file instead.
    for path in ["GNUmakefile", "makefile"] {
        let repo = Repo {
            files: vec![path],
            ..Repo::default()
        };
        silent_in(path, &[makefile(), flow(MAKE)], &repo);
        let other = file(path, ["", "", "x:\n\techo x\n"]);
        silent(path, &[makefile(), flow(MAKE), other]);
    }
}

#[test]
fn a_repository_that_cannot_tell_is_silent() {
    for side in SIDES {
        let (make, steps) = (makefile().1, flow(MAKE).1);
        let texts = [merged(&make, side), merged(&steps, side)];
        let files = [
            versions(MAKEFILE, [&make[0], &make[1], &make[2], &texts[0]], side),
            versions(FLOW, [&steps[0], &steps[1], &steps[2], &texts[1]], side),
        ];
        assert_eq!(check_merge(&files), []);
        assert_eq!(check_merge_in(&files, &Repo::default()).len(), 1);
    }
}

#[test]
fn what_the_merge_did_not_cause_is_silent() {
    let base = format!("{HEAD}{HI}");
    let used = format!("{base}{MAKE}");
    let step = |texts: [&str; 3]| file(FLOW, texts);
    // One side makes both changes: the other one changes nothing here.
    silent("one side", &[makefile(), step([&base, &used, &base])]);
    silent("both add it", &[makefile(), step([&base, &used, &used])]);
    silent("already in base", &[makefile(), step([&used, &used, &used])]);
    let more = format!("{used}      - run: echo more\n");
    silent("only near it", &[makefile(), step([&used, &used, &more])]);
    let never = file(MAKEFILE, [COMPILE, COMPILE, COMPILE]);
    silent("never a target", &[never, flow(MAKE)]);
    let both = file(MAKEFILE, [BUILD, COMPILE, COMPILE]);
    silent("both renamed it", &[both, flow(MAKE)]);

    // The removing side runs it in another workflow.
    let other = file(".github/workflows/x.yml", [&base, &used, &base]);
    silent("remover runs it", &[makefile(), flow(MAKE), other]);
    // The adding side moved the step here.
    let moved = file(".github/workflows/x.yml", [&used, &base, &base]);
    silent("moved", &[makefile(), flow(MAKE), moved]);

    // The resolution put the target back, or left the step out.
    for side in SIDES {
        for (make, steps) in [(BUILD, used.as_str()), (COMPILE, base.as_str())] {
            let files = [
                versions(MAKEFILE, [BUILD, COMPILE, BUILD, make], side),
                versions(FLOW, [&base, &base, &used, steps], side),
            ];
            assert_eq!(check_merge_in(&files, &Repo::default()), []);
        }
    }
}

#[test]
fn the_repository_is_not_asked_unless_something_is_wrong() {
    let kept = file(MAKEFILE, [BUILD, &BUILD.replace("echo b", "echo c"), BUILD]);
    for (name, cases) in [
        ("nothing lost", [kept, flow(MAKE)]),
        ("not used", [makefile(), flow("      - run: make z\n")]),
        ("no make", [makefile(), flow("      - run: echo build\n")]),
    ] {
        for side in SIDES {
            let repo = Repo::default();
            assert_eq!(found(&cases, &repo, side), [], "{name}");
            assert_eq!(repo.asked.get(), 0, "{name}");
        }
    }
}

#[test]
fn cut_text_never_panics() {
    let odd = "      - name: \"é ü\"\n        run: |\n          make é \\\n            build && ü\n";
    for newline in ["\n", "\r\n"] {
        let own = |t: String| t.replace('\n', newline);
        let make = [BUILD, COMPILE, BUILD, COMPILE].map(|t| own(format!("# é\n{t}")));
        let base = format!("{HEAD}{HI}");
        let used = format!("{base}{odd}{MAKE}");
        let steps = [&base, &base, &used, &used].map(|t| own(t.clone()));
        let full = [make, steps];
        for f in 0..2 {
            for v in 0..4 {
                for (i, _) in full[f][v].char_indices() {
                    let mut cut = full.each_ref().map(|t| t.each_ref().map(String::as_str));
                    cut[f][v] = &full[f][v][..i];
                    let files = [
                        versions(MAKEFILE, cut[0], MergeSide::Ours),
                        versions(FLOW, cut[1], MergeSide::Ours),
                    ];
                    check_merge_in(&files, &Repo::default());
                }
            }
        }
    }
}
