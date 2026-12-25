//! New workflow steps that run a shell script the other side moved, with
//! arguments or in a block of more than one line (bead yonk-1lp83.234).
//! `check_file_refs.rs` has the other uses.
use std::cell::RefCell;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};

const OLD: &str = "scripts/gen.sh";
const NEW: &str = "scripts/generate.sh";
const SCRIPT: &str = "#!/bin/sh\necho one\necho two\necho three\necho four\n";
const CI: &str = ".github/workflows/w.yml";

/// One file: its path, and its text in base, on the side that removes the
/// script and on the side that adds the use (`""`: no such file).
#[derive(Clone)]
struct File {
    path: String,
    base: String,
    remover: String,
    adder: String,
}

fn file(path: &str, base: &str, remover: &str, adder: &str) -> File {
    let [path, base, remover, adder] = [path, base, remover, adder].map(str::to_string);
    File {
        path,
        base,
        remover,
        adder,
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

/// The workflow of the bead's examples, with more steps.
fn workflow(steps: &str) -> String {
    format!(
        "on: push\njobs:\n  a:\n    runs-on: ubuntu-latest\n    steps:\n      \
         - run: echo hi\n{steps}"
    )
}

/// A step that starts on line 7.
fn step(command: &str) -> String {
    format!("      - run: {command}\n")
}

/// A step with a block of the kind `header`: its first line is line 8.
fn block_of(header: &str, lines: &[&str]) -> String {
    let lines: String = lines.iter().map(|l| format!("          {l}\n")).collect();
    format!("      - run: {header}\n{lines}")
}

fn block(lines: &[&str]) -> String {
    block_of("|", lines)
}

/// The script moved, and `user`.
fn moved_and(user: File) -> Vec<File> {
    vec![removed(OLD, SCRIPT, ""), removed(NEW, "", SCRIPT), user]
}

/// The script moved, and new steps in the workflow.
fn steps(steps: &str) -> Vec<File> {
    moved_and(added(CI, &workflow(""), &workflow(steps)))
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
            let m = merge_lines(&f.base, ours, theirs, &Labels::default());
            assert!(m.is_clean(), "{name}: {} conflicts\n{}", f.path, m.text);
            m.text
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
fn assert_found(name: &str, files: &[File], line: &str) {
    let repo = Repo::new(&[]);
    for repo in [None, Some(&repo)] {
        for (remover, found) in run(name, files, repo) {
            let (x, y) = match remover {
                MergeSide::Ours => ("ours", "theirs"),
                MergeSide::Theirs => ("theirs", "ours"),
            };
            let want = Finding {
                path: Some(CI.to_string()),
                kind: FindingKind::BrokenReference,
                symbol: OLD.to_string(),
                side: Some(remover),
                message: format!("{x} moved `{OLD}` to `{NEW}`, but {y} added {line}"),
            };
            assert_eq!(found, [want], "{name}, {remover:?} removes");
        }
    }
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
fn reports_the_beads_examples() {
    for (name, text, line) in [
        (
            "workflow-bash-script",
            step("bash scripts/gen.sh --all"),
            "`run: bash scripts/gen.sh --all` (line 7)",
        ),
        (
            "workflow-script-block",
            block(&["echo start", "./scripts/gen.sh"]),
            "`./scripts/gen.sh` (line 9)",
        ),
    ] {
        assert_found(name, &steps(&text), line);
        assert_eq!(
            run_as(name, &steps(&text), None, MergeSide::Ours)[0].message,
            format!(
                "ours moved `scripts/gen.sh` to `scripts/generate.sh`, but theirs added {line}"
            )
        );
    }
}

#[test]
fn reports_plain_arguments() {
    for command in [
        "bash scripts/gen.sh",
        "bash scripts/gen.sh -v --out=a/b.txt x",
        "sh ./scripts/gen.sh a=b x",
        "./scripts/gen.sh --out=a/b",
        "bash scripts/gen.sh x # why",
        "\"bash scripts/gen.sh x\"",
    ] {
        let line = format!("`run: {command}` (line 7)");
        assert_found(command, &steps(&step(command)), &line);
        if !command.contains(['#', '"']) {
            let line = format!("`{command}` (line 9)");
            assert_found(command, &steps(&block(&["echo a", command])), &line);
        }
    }
}

#[test]
fn reports_a_call_after_harmless_lines() {
    for before in [
        "set -euo pipefail",
        "set -e -x",
        "echo \"Building: x\"",
        "echo 'a, b!'",
        "echo",
        "# make it, $(then) run",
        "mkdir -p out",
        "chmod +x scripts/gen.sh",
        "ls -l",
        "pwd",
        "true",
        ":",
    ] {
        let text = block(&[before, "bash scripts/gen.sh --all"]);
        assert_found(before, &steps(&text), "`bash scripts/gen.sh --all` (line 9)");
    }
    let blank = "      - run: |-\n          echo a\n\n          ./scripts/gen.sh\n";
    assert_found("blank line", &steps(blank), "`./scripts/gen.sh` (line 10)");
    let all = block(&["set -eu", "echo a", "mkdir out", "sh scripts/gen.sh"]);
    assert_found("many", &steps(&all), "`sh scripts/gen.sh` (line 11)");
}

#[test]
fn reports_a_call_before_any_line() {
    for after in ["cd app", "make gen", "git clone x app", "cat <<X", "bash x.sh"] {
        let text = block(&["./scripts/gen.sh", after]);
        assert_found(after, &steps(&text), "`./scripts/gen.sh` (line 8)");
    }
    for between in ["echo b", "make x"] {
        let text = block(&["./scripts/gen.sh a", between, "./scripts/gen.sh b"]);
        assert_found(between, &steps(&text), "`./scripts/gen.sh a` (line 8)");
    }
}

#[test]
fn ignores_commands_that_are_not_only_a_call() {
    for command in [
        // A path that can't be read with certainty.
        "bash $DIR/scripts/gen.sh x",
        "bash ${{ env.D }}/scripts/gen.sh x",
        "bash scripts/*.sh x",
        "bash \"scripts/gen.sh\" x",
        "bash 'scripts/gen.sh' x",
        "./scripts/$X/gen.sh x",
        // Options before the path.
        "bash -c scripts/gen.sh",
        "bash -c \"scripts/gen.sh\"",
        "bash -c './scripts/gen.sh --all'",
        "sh -c scripts/gen.sh",
        "bash -x scripts/gen.sh a",
        "bash +x scripts/gen.sh",
        // More than plain arguments.
        "bash scripts/gen.sh \"$X\"",
        "bash scripts/gen.sh ${{ matrix.x }}",
        "bash scripts/gen.sh *.txt",
        "bash scripts/gen.sh > out",
        "bash scripts/gen.sh a || true",
        "./scripts/gen.sh a || true",
        "./scripts/gen.sh a && x",
        "./scripts/gen.sh a; x",
        "cd app && bash scripts/gen.sh a",
        "X=1 bash scripts/gen.sh a",
        "bash",
    ] {
        assert_quiet(command, &steps(&step(command)));
        assert_quiet(command, &steps(&block(&["echo a", command])));
    }
}

#[test]
fn ignores_steps_that_run_elsewhere() {
    let top = "defaults:\n  run:\n    working-directory: app\n";
    let job = "    defaults:\n      run:\n        working-directory: app\n";
    let checkout = "      - uses: actions/checkout@v4\n        with:\n          path: app\n";
    for run in [
        step("bash scripts/gen.sh --all"),
        step("./scripts/gen.sh --all"),
        block(&["echo start", "./scripts/gen.sh"]),
    ] {
        for text in [
            format!("{run}        working-directory: app\n"),
            format!("{run}        shell: python\n"),
            format!("{checkout}{run}"),
        ] {
            assert_quiet(&text, &steps(&text));
        }
        for (top, job) in [(top, ""), ("", job)] {
            let text = format!("on: push\n{top}jobs:\n  a:\n{job}    steps:\n{run}");
            assert_quiet(&text, &moved_and(added(CI, "", &text)));
        }
    }
}

#[test]
fn ignores_a_call_after_a_line_that_may_matter() {
    for before in [
        "cd app",
        "pushd app",
        "git clone x app",
        "git checkout old",
        "cat <<X",
        "if true; then",
        "cp a scripts/gen.sh",
        "make gen",
        "exit 0",
        "X=1",
        "echo x > scripts/gen.sh",
        "echo x > \"$F\"",
        "echo $(make)",
        "echo `make`",
        "echo a \\",
        "echo \"open",
        "echo \"it's\"",
        "echo a && cd app",
        "echo a; cd app",
        "ls $(make)",
        "mkdir -p app && cd app",
        "set +e",
        "set -n",
        "bash scripts/other.sh",
        "\u{e9}",
    ] {
        for call in ["./scripts/gen.sh", "bash scripts/gen.sh --all"] {
            assert_quiet(before, &steps(&block(&[before, call])));
            assert_quiet(before, &steps(&block(&["echo a", before, "echo b", call])));
        }
    }
    let heredoc = block(&["cat > x <<X", "./scripts/gen.sh", "X"]);
    assert_quiet("here-document", &steps(&heredoc));
    let condition = block(&["if test -f x; then", "  ./scripts/gen.sh", "fi"]);
    assert_quiet("condition", &steps(&condition));
}

/// A `>` block is one command: `echo start ./scripts/gen.sh`.
#[test]
fn ignores_a_folded_block() {
    for header in [">", ">-"] {
        let text = block_of(header, &["echo start", "./scripts/gen.sh"]);
        assert_quiet(header, &steps(&text));
    }
}

#[test]
fn a_doubtful_call_casts_doubt_on_another_step() {
    let call = "bash scripts/gen.sh";
    let text = format!("{}{}", block(&["make gen", call]), step(call));
    assert_quiet("make", &steps(&text));
}

#[test]
fn ignores_what_is_not_broken_by_both_sides() {
    let none = workflow("");
    for run in [
        step("bash scripts/gen.sh --all"),
        block(&["echo start", "./scripts/gen.sh"]),
    ] {
        let used = workflow(&run);
        let more = workflow(&format!("{run}{}", step("echo bye")));
        for (name, user) in [
            ("same side", removed(CI, &none, &used)),
            ("in base", added(CI, &used, &more)),
            ("both added it", file(CI, &none, &used, &used)),
        ] {
            assert_quiet(&format!("{name}: {run}"), &moved_and(user));
        }
        assert_quiet("nothing removed", &[added(CI, &none, &used)]);
        // Already broken: the script was gone before the merge.
        assert_quiet("gone in base", &[removed(NEW, "", SCRIPT), added(CI, &none, &used)]);

        let doubtful = workflow(&block(&["make gen", "./scripts/gen.sh"]));
        let job = format!("{doubtful}  b:\n    runs-on: ubuntu-latest\n    steps:\n{run}");
        assert_quiet("in base, doubtful", &moved_and(added(CI, &doubtful, &job)));
    }
}

#[test]
fn reads_the_repository_only_for_a_finding() {
    let run_block = block(&["echo start", "./scripts/gen.sh"]);
    let kept = [added(CI, &workflow(""), &workflow(&run_block))];
    let no_use = steps(&block(&["echo start", "./scripts/other.sh"]));
    for (name, files) in [("nothing deleted", &kept[..]), ("no use added", &no_use)] {
        let repo = Repo::new(&[]);
        run(name, files, Some(&repo));
        assert!(repo.reads.borrow().is_empty(), "{name}: {:?}", repo.reads);
    }
    // Ours still has the file, so it was emptied, not deleted.
    let repo = Repo::new(&[(OLD, "")]);
    assert_eq!(run_as("emptied", &steps(&run_block), Some(&repo), MergeSide::Ours), []);
    assert_eq!(*repo.reads.borrow(), [[OLD]]);
}

#[test]
fn survives_every_prefix_of_a_workflow() {
    let lines = ["set -e", "echo \"\u{e9}\"", "bash scripts/gen.sh \u{e9}", "./\u{e9}"];
    let whole = workflow(&block(&lines));
    for (i, _) in whole.char_indices() {
        run("prefix", &moved_and(added(CI, "", &whole[..i])), None);
    }
}
