//! New Dockerfile `COPY`s and workflow steps that name a file the other side
//! moved or deleted (bead yonk-1lp83.50).
use std::cell::RefCell;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};

const OLD: &str = "scripts/run.sh";
const NEW: &str = "scripts/start.sh";
const SCRIPT: &str = "#!/bin/sh\nset -e\necho building\nexec ./app\n";
const CI: &str = ".github/workflows/ci.yml";
const DOCKER: &str = "FROM alpine\nRUN true\n";
const ACTION: &str = "name: Setup\nruns:\n  using: composite\n";
const ACTION_YML: &str = ".github/actions/setup/action.yml";
const ACTION_DIR: &str = ".github/actions/setup";

/// One file: its path, and its text in base, on the side that removes the
/// script and on the side that adds the use (`""`: no such file).
#[derive(Clone)]
struct File {
    path: String,
    base: String,
    remover: String,
    adder: String,
    /// The merged text, if not Git's own merge.
    merged: Option<String>,
}

fn file(path: &str, base: &str, remover: &str, adder: &str) -> File {
    let [base, remover, adder] = [base, remover, adder].map(str::to_string);
    File {
        path: path.to_string(),
        base,
        remover,
        adder,
        merged: None,
    }
}

/// A file only the removing side changed.
fn removed(path: &str, base: &str, remover: &str) -> File {
    file(path, base, remover, base)
}

/// A file only the adding side changed.
fn added(path: &str, base: &str, adder: &str) -> File {
    file(path, base, base, adder)
}

/// The move of the bead's example.
fn moved() -> Vec<File> {
    vec![removed(OLD, SCRIPT, ""), removed(NEW, "", SCRIPT)]
}

/// The bead's move, and `more`.
fn moved_and(more: impl IntoIterator<Item = File>) -> Vec<File> {
    let mut files = moved();
    files.extend(more);
    files
}

/// The bead's move, and a Dockerfile with these new lines.
fn docker(lines: &str) -> Vec<File> {
    moved_and([added("Dockerfile", DOCKER, &format!("{DOCKER}{lines}\n"))])
}

/// A workflow whose one job has these steps after its checkout.
fn workflow(steps: &str) -> String {
    format!(
        "name: CI\non: push\njobs:\n  build:\n    runs-on: ubuntu-latest\n    steps:\n      \
         - uses: actions/checkout@v4\n{steps}"
    )
}

/// The bead's move, and new steps in a workflow.
fn steps(steps: &str) -> Vec<File> {
    moved_and([added(CI, &workflow(""), &workflow(steps))])
}

/// The bead's move, and a new workflow.
fn new_workflow(text: &str) -> Vec<File> {
    moved_and([added(CI, "", text)])
}

/// The repository's unchanged files, recording what is read.
struct Repo<'a> {
    files: &'a [(&'a str, &'a str)],
    reads: RefCell<Vec<Vec<String>>>,
}

impl<'a> Repo<'a> {
    fn new(files: &'a [(&'a str, &'a str)]) -> Self {
        let reads = RefCell::default();
        Repo { files, reads }
    }
}

impl RepoFiles for Repo<'_> {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        self.reads.borrow_mut().push(paths.to_vec());
        let text = |p: &String| self.files.iter().find(|(path, _)| path == p);
        paths
            .iter()
            .map(|p| text(p).map(|(_, text)| text.to_string()))
            .collect()
    }
}

fn run_as(name: &str, files: &[File], repo: Option<&Repo>, remover: MergeSide) -> Vec<Finding> {
    let sides: Vec<(&str, &str)> = files
        .iter()
        .map(|f| match remover {
            MergeSide::Ours => (f.remover.as_str(), f.adder.as_str()),
            MergeSide::Theirs => (f.adder.as_str(), f.remover.as_str()),
        })
        .collect();
    let merged: Vec<String> = files
        .iter()
        .zip(&sides)
        .map(|(f, (ours, theirs))| {
            f.merged.clone().unwrap_or_else(|| {
                let m = merge_lines(&f.base, ours, theirs, &Labels::default());
                assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
                m.text
            })
        })
        .collect();
    let versions: Vec<FileVersions> = files
        .iter()
        .zip(&sides)
        .zip(&merged)
        .map(|((f, (ours, theirs)), merged)| FileVersions {
            path: &f.path,
            base: &f.base,
            ours,
            theirs,
            merged,
        })
        .collect();
    match repo {
        Some(repo) => check_merge_in(&versions, repo),
        None => check_merge(&versions),
    }
}

/// The findings with the removing side as ours, then as theirs.
fn run(name: &str, files: &[File], repo: Option<&Repo>) -> [(MergeSide, Vec<Finding>); 2] {
    [MergeSide::Ours, MergeSide::Theirs].map(|r| (r, run_as(name, files, repo, r)))
}

/// Asserts that both side orders give exactly the one finding, with and
/// without a repository. `yonk check` exits 2 for every kind but
/// `BothEdited`.
fn assert_found(name: &str, files: &[File], path: &str, symbol: &str, change: &str, line: &str) {
    let repo = Repo::new(&[]);
    for repo in [None, Some(&repo)] {
        for (remover, found) in run(name, files, repo) {
            let (x, y) = match remover {
                MergeSide::Ours => ("ours", "theirs"),
                MergeSide::Theirs => ("theirs", "ours"),
            };
            let want = Finding {
                path: Some(path.to_string()),
                kind: FindingKind::BrokenReference,
                symbol: symbol.to_string(),
                side: Some(remover),
                message: format!("{x} {change}, but {y} added {line}"),
            };
            assert_eq!(found, [want], "{name}, {remover:?} removes");
        }
    }
}

/// [`assert_found`] for the bead's move.
fn assert_moved(name: &str, files: &[File], path: &str, line: &str) {
    let change = format!("moved `{OLD}` to `{NEW}`");
    assert_found(name, files, path, OLD, &change, line);
}

fn assert_quiet(name: &str, files: &[File]) {
    let repo = Repo::new(&[]);
    for repo in [None, Some(&repo)] {
        for (remover, found) in run(name, files, repo) {
            assert_eq!(found, [], "{name}, {remover:?} removes");
        }
    }
}

#[test]
fn reports_the_beads_example() {
    let files = docker("COPY scripts/run.sh /run.sh");
    assert_moved(
        "example",
        &files,
        "Dockerfile",
        "`COPY scripts/run.sh /run.sh` (line 3)",
    );
    assert_eq!(
        run_as("example", &files, None, MergeSide::Ours)[0].message,
        "ours moved `scripts/run.sh` to `scripts/start.sh`, but theirs added \
         `COPY scripts/run.sh /run.sh` (line 3)"
    );
}

#[test]
fn reports_every_form_of_copy() {
    for (lines, line) in [
        ("ADD scripts/run.sh /", "`ADD scripts/run.sh /` (line 3)"),
        ("copy ./scripts/run.sh /", "`copy ./scripts/run.sh /` (line 3)"),
        (
            "COPY --chmod=755 scripts/run.sh $HOME/",
            "`COPY --chmod=755 scripts/run.sh $HOME/` (line 3)",
        ),
        (
            "COPY [\"scripts/run.sh\", \"/run.sh\"]",
            "`COPY [\"scripts/run.sh\", \"/run.sh\"]` (line 3)",
        ),
        (
            "COPY a.txt scripts/run.sh b.txt /",
            "`COPY a.txt scripts/run.sh b.txt /` (line 3)",
        ),
        (
            "COPY a.txt \\\n  # why\n\n  scripts/run.sh \\\n  /",
            "`scripts/run.sh` (line 6)",
        ),
        (
            "COPY scripts/run.sh /a\nCOPY scripts/run.sh /b",
            "`COPY scripts/run.sh /a` (line 3)",
        ),
    ] {
        assert_moved(lines, &docker(lines), "Dockerfile", line);
    }
}

#[test]
fn reports_every_form_of_script_step() {
    for (text, line) in [
        ("      - run: bash scripts/run.sh\n", "`run: bash scripts/run.sh` (line 8)"),
        ("      - run: sh ./scripts/run.sh\n", "`run: sh ./scripts/run.sh` (line 8)"),
        ("      - run: ./scripts/run.sh # go\n", "`run: ./scripts/run.sh # go` (line 8)"),
        ("      - run: \"./scripts/run.sh\"\n", "`run: \"./scripts/run.sh\"` (line 8)"),
        (
            "      - name: Go\n        shell: bash\n        run: |\n          bash scripts/run.sh\n",
            "`bash scripts/run.sh` (line 11)",
        ),
        (
            "      - run: chmod +x scripts/run.sh\n      - run: ./scripts/run.sh\n",
            "`run: ./scripts/run.sh` (line 9)",
        ),
        // Not a step's own keys.
        (
            "      - uses: a/b@v1\n        with:\n          working-directory: x\n      \
             - run: bash scripts/run.sh\n",
            "`run: bash scripts/run.sh` (line 11)",
        ),
    ] {
        assert_moved(text, &steps(text), CI, line);
    }
    // List items at the column of their key, and a job after this one.
    let flat = "on: push\njobs:\n  a:\n    steps:\n    - run: bash scripts/run.sh\n    \
                timeout-minutes: 5\n  b:\n    steps:\n    - run: cat scripts/run.sh\n";
    assert_moved("flat", &new_workflow(flat), CI, "`run: bash scripts/run.sh` (line 5)");
    // Windows line ends.
    let mut crlf = steps("      - run: bash scripts/run.sh\n");
    let user = &mut crlf[2];
    for text in [&mut user.base, &mut user.remover, &mut user.adder] {
        *text = text.replace('\n', "\r\n");
    }
    assert_moved("crlf", &crlf, CI, "`run: bash scripts/run.sh` (line 8)");
}

#[test]
fn reports_local_actions_and_reusable_workflows() {
    let step = "      - uses: ./.github/actions/setup\n";
    let line = "`uses: ./.github/actions/setup` (line 8)";
    let user = added(CI, &workflow(""), &workflow(step));
    let moved = [
        removed(ACTION_YML, ACTION, ""),
        removed(".github/actions/prepare/action.yml", "", ACTION),
        user.clone(),
    ];
    let change = "moved `.github/actions/setup` to `.github/actions/prepare`";
    assert_found("moved action", &moved, CI, ACTION_DIR, change, line);
    let deleted = [removed(ACTION_YML, ACTION, ""), user.clone()];
    let change = "deleted `.github/actions/setup`";
    assert_found("deleted action", &deleted, CI, ACTION_DIR, change, line);

    // Something is left in the directory: in the merge, or unchanged.
    let left = removed(".github/actions/setup/action.yaml", "", ACTION);
    assert_quiet("other name", &[deleted.to_vec(), vec![left]].concat());
    for path in ["action.yaml", "Dockerfile"] {
        let path = format!("{ACTION_DIR}/{path}");
        let unchanged = [(path.as_str(), "x")];
        let repo = Repo::new(&unchanged);
        for (remover, found) in run(&path, &deleted, Some(&repo)) {
            assert_eq!(found, [], "{path}, {remover:?} removes");
        }
    }

    let called = ".github/workflows/build.yml";
    let build = "on: workflow_call\njobs:\n  a:\n    runs-on: x\n";
    let job = "on: push\njobs:\n  call:\n    uses: ./.github/workflows/build.yml\n";
    let files = [removed(called, build, ""), added(CI, "", job)];
    let line = "`uses: ./.github/workflows/build.yml` (line 4)";
    let change = format!("deleted `{called}`");
    assert_found("reusable", &files, CI, called, &change, line);
}

#[test]
fn says_where_the_file_went() {
    let user = || added("Dockerfile", DOCKER, "FROM alpine\nRUN true\nCOPY scripts/run.sh /\n");
    let line = "`COPY scripts/run.sh /` (line 3)";
    let edited = SCRIPT.replace("set -e", "set -eu");
    let other = "#!/bin/sh\nexit 0 # nothing in common with it\n";
    let to = |path: &str| format!("moved `{OLD}` to `{path}`");
    let gone = format!("deleted `{OLD}`");
    for (name, new, change) in [
        ("plain delete", vec![], gone.clone()),
        ("another file", vec![("x.sh", other)], gone.clone()),
        ("edited", vec![("x.sh", edited.as_str())], to("x.sh")),
        ("same text first", vec![("x.sh", SCRIPT), ("y.sh", &edited)], to("x.sh")),
        ("same name first", vec![("a.sh", SCRIPT), ("bin/run.sh", SCRIPT)], to("bin/run.sh")),
        ("a tie", vec![("a.sh", SCRIPT), ("b.sh", SCRIPT)], gone.clone()),
    ] {
        let mut files = vec![removed(OLD, SCRIPT, ""), user()];
        files.extend(new.iter().map(|(path, text)| removed(path, "", text)));
        assert_found(name, &files, "Dockerfile", OLD, &change, line);
    }
}

#[test]
fn ignores_copies_that_are_not_a_plain_path() {
    for lines in [
        "COPY scripts/*.sh /",
        "COPY scripts/run.s? /",
        "COPY $DIR/run.sh /",
        "COPY ${DIR}scripts/run.sh /",
        "ADD https://example.com/scripts/run.sh /",
        "COPY --from=build scripts/run.sh /",
        "COPY --chown=a --from=build scripts/run.sh /",
        "COPY <<EOF scripts/run.sh\nhi\nEOF",
        "RUN <<EOF\nCOPY scripts/run.sh /\nEOF",
        "RUN echo \\\nCOPY scripts/run.sh /",
        "ONBUILD COPY scripts/run.sh /",
        "# COPY scripts/run.sh /",
        "COPY a.txt scripts/run.sh",
        "COPY [\"scripts/run.sh\", /]",
        "COPY \"scripts/run.sh\" /",
        "COPY scripts/run.sh.bak /",
    ] {
        assert_quiet(lines, &docker(lines));
    }
    let escape = "# escape=`\nFROM alpine\n";
    let user = added("Dockerfile", escape, &format!("{escape}COPY {OLD} /\n"));
    assert_quiet("escape", &moved_and([user]));
}

#[test]
fn ignores_steps_that_may_not_read_the_file() {
    for text in [
        "      - run: bash scripts/run.sh\n        working-directory: app\n",
        "      - run: bash scripts/run.sh\n        shell: python\n",
        "      - run: bash scripts/*.sh\n",
        "      - run: bash $DIR/scripts/run.sh\n",
        "      - run: bash ${{ env.DIR }}scripts/run.sh\n",
        "      - run: bash scripts/run.sh --fast\n",
        "      - run: bash -x scripts/run.sh\n",
        "      - run: bash scripts/run.sh && true\n",
        "      - run: scripts/run.sh\n",
        "      - run: bash scripts/run.sh\n          --fast\n",
        "      - run: |\n          cd app\n          bash scripts/run.sh\n",
        "      - run: |\n          cat <<X\n          - run: bash scripts/run.sh\n          X\n",
        "      - uses: a/b@v1\n        with:\n          run: bash scripts/run.sh\n",
        // The job may create the file, or test for it.
        "      - run: cp a.sh scripts/run.sh\n      - run: bash scripts/run.sh\n",
        "      - if: hashFiles('scripts/run.sh') != ''\n        run: bash scripts/run.sh\n",
        // Not from this commit.
        "      - uses: actions/checkout@v4\n        with:\n          path: x\n      \
         - run: bash scripts/run.sh\n",
        "      - uses: actions/checkout@v4\n        with: {ref: old}\n      \
         - run: bash scripts/run.sh\n",
        "      - uses: ./scripts/run.sh\n",
        "      # - run: bash scripts/run.sh\n",
        "      {% if x %}\n      - run: bash scripts/run.sh\n",
    ] {
        assert_quiet(text, &steps(text));
    }
    let job = "    steps:\n      - run: bash scripts/run.sh\n";
    let defaults = "defaults:\n  run:\n    working-directory: app\n";
    for (name, text) in [
        ("top defaults", format!("on: push\n{defaults}jobs:\n  a:\n{job}")),
        ("late defaults", format!("on: push\njobs:\n  a:\n{job}{defaults}")),
        (
            "job defaults",
            format!(
                "on: push\njobs:\n  a:\n    defaults:\n      run:\n        \
                 working-directory: app\n{job}"
            ),
        ),
    ] {
        assert_quiet(name, &new_workflow(&text));
    }
}

#[test]
fn ignores_a_path_that_is_left_or_never_was() {
    let user = |line: &str| added("Dockerfile", DOCKER, &format!("{DOCKER}{line}\n"));
    // A directory that lost one of its files.
    let left = removed("scripts/other.sh", SCRIPT, "exit 1\n");
    let mut files = moved_and([left, user("COPY scripts /scripts")]);
    assert_quiet("directory", &files);
    files.push(added(CI, "", &workflow("      - uses: ./scripts\n")));
    assert_quiet("action directory", &files);
    assert_quiet("never in base", &docker("COPY dist/app.js /"));
    // The file became a directory, and a directory above it a link.
    let below = removed("scripts/run.sh/a", "", "x\n");
    assert_quiet("now a directory", &moved_and([below, user("COPY scripts/run.sh /")]));
    let link = removed("scripts", "", "tools");
    let gone = removed(OLD, SCRIPT, "");
    assert_quiet("now a link", &[gone.clone(), link, user("COPY scripts/run.sh /")]);
    // No longer tracked: the build creates it.
    let ignore = removed(".gitignore", "", "/scripts/run.sh\n");
    assert_quiet("ignored", &[gone, ignore, user("COPY scripts/run.sh /")]);
    // The merge kept the file, or both sides deleted it.
    let mut kept = docker("COPY scripts/run.sh /");
    kept[0].merged = Some(SCRIPT.to_string());
    assert_quiet("kept", &kept);
    let mut both = docker("COPY scripts/run.sh /");
    both[0].adder.clear();
    assert_quiet("both deleted", &both);
}

#[test]
fn ignores_a_use_that_is_not_new() {
    let used = format!("{DOCKER}COPY {OLD} /\n");
    // Already broken on the removing side, whatever the other adds.
    let more = format!("{used}RUN echo\n");
    assert_quiet("in base", &moved_and([added("Dockerfile", &used, &more)]));
    let twice = format!("{used}COPY {OLD} /b\n");
    assert_quiet("once more", &moved_and([added("Dockerfile", &used, &twice)]));
    let edited = format!("{DOCKER}COPY {OLD} /bin/\n");
    assert_quiet("edited", &moved_and([added("Dockerfile", &used, &edited)]));
    // The remover's own version has the use too.
    let mut both = moved_and([file("Dockerfile", DOCKER, &used, &used)]);
    assert_quiet("both added it", &both);
    // It has it in another file.
    both[2] = added("Dockerfile", DOCKER, &used);
    both.push(removed(CI, "", &workflow("      - run: bash scripts/run.sh\n")));
    assert_quiet("used elsewhere", &both);
    // The use only moved to another workflow.
    let step = workflow("      - run: bash scripts/run.sh\n");
    let from = file(".github/workflows/old.yml", &step, &workflow(""), "");
    let from = File {
        merged: Some(String::new()),
        ..from
    };
    assert_quiet("moved use", &moved_and([from, added(CI, "", &step)]));
    // It was there in a form that isn't read.
    let old = workflow("      - run: bash scripts/run.sh -v\n");
    assert_quiet("other form", &moved_and([added(CI, &old, &step)]));
}

#[test]
fn ignores_changes_of_one_side() {
    let used = format!("{DOCKER}COPY {OLD} /\n");
    let one = moved_and([removed("Dockerfile", DOCKER, &used)]);
    assert_quiet("same side", &one);
    let only_use = [added("Dockerfile", DOCKER, &used)];
    assert_quiet("only the use", &only_use);
}

#[test]
fn ignores_other_files_and_unreadable_ones() {
    let used = format!("{DOCKER}COPY {OLD} /\n");
    for path in ["app/Dockerfile", "Dockerfile.dev", "docs/Dockerfile.md"] {
        assert_quiet(path, &moved_and([added(path, DOCKER, &used)]));
    }
    let step = workflow("      - run: bash scripts/run.sh\n");
    for path in ["ci.yml", ".github/workflows/a/ci.yml", ".github/workflows/ci.txt"] {
        assert_quiet(path, &moved_and([added(path, "", &step)]));
    }
    // Conflict markers.
    let mut files = docker("COPY scripts/run.sh /");
    files[2].merged = Some(format!("<<<<<<< a\n=======\n>>>>>>> b\n{used}"));
    assert_quiet("Dockerfile conflict", &files);
    let mut files = steps("      - run: bash scripts/run.sh\n");
    files[2].merged = Some(format!("<<<<<<< a\n=======\n>>>>>>> b\n{step}"));
    assert_quiet("workflow conflict", &files);
}

/// `""` stands for an emptied file too; ours is looked up. Theirs can't be
/// (see the module's docs).
#[test]
fn ignores_a_file_ours_emptied() {
    let files = docker("COPY scripts/run.sh /");
    let repo = Repo::new(&[(OLD, "")]);
    assert_eq!(run_as("emptied", &files, Some(&repo), MergeSide::Ours), []);
}

#[test]
fn reads_the_repository_only_for_a_finding() {
    let kept = [added("Dockerfile", DOCKER, &format!("{DOCKER}COPY {OLD} /\n"))];
    let no_use = docker("COPY a.txt /");
    for (name, files) in [("nothing deleted", &kept[..]), ("no use added", &no_use)] {
        let repo = Repo::new(&[]);
        run(name, files, Some(&repo));
        assert!(repo.reads.borrow().is_empty(), "{name}: {:?}", repo.reads);
    }
    let repo = Repo::new(&[]);
    run("example", &docker("COPY scripts/run.sh /"), Some(&repo));
    // Only ours can be looked up: one read over both side orders.
    assert_eq!(*repo.reads.borrow(), [[OLD]]);
}

#[test]
fn survives_odd_texts() {
    let odd = [
        "COPY", "COPY [", "COPY \\", "ADD --from", "COPY --", "\\", "#", "# escap\u{e9}", "run: \"",
        "- ", "-", "\u{e9}", "\u{feff}", "jobs:", "jobs:\n  a:", "jobs:\n  a:\n    steps:",
        "jobs:\n  a:\n    steps:\n      -", "jobs:\n  a:\n    steps:\n      - run: \"",
        "jobs:\n    a:\n  b:\n", "jobs:\n  a:\n    steps:\n    - run: |", "jobs:\n- a\n- run: |\n",
        "jobs:\n  a:\n    steps:\n      - run: bash \u{e9}\n     - x",
    ];
    for text in odd {
        for end in ["", "\n", "\r\n", "\\", " scripts/run.sh"] {
            let text = format!("{text}{end}");
            for path in ["Dockerfile", CI] {
                assert_quiet(&text, &moved_and([added(path, "", &text)]));
            }
        }
    }
    // Every prefix of a workflow.
    let whole = workflow("      - name: \u{e9}\n        run: |\n          bash scripts/run.sh\n");
    for (i, _) in whole.char_indices() {
        run("prefix", &new_workflow(&whole[..i]), None);
    }
}
