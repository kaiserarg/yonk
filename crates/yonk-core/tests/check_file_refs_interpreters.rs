//! New workflow steps that run a Python or Node script the other side moved or
//! deleted (bead yonk-1lp83.158). `check_file_refs.rs` has the other uses.
use std::cell::RefCell;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};

const PY: &str = "scripts/gen.py";
const JS: &str = "scripts/gen.js";
const PY_TEXT: &str = "print(1)\nprint(2)\n";
const JS_TEXT: &str = "1\n2\n";
const CI: &str = ".github/workflows/c.yml";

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
        "on: push\njobs:\n  t:\n    runs-on: ubuntu-latest\n    steps:\n      \
         - uses: actions/checkout@v4\n      - run: echo hi\n{steps}"
    )
}

fn step(command: &str) -> String {
    format!("      - run: {command}\n")
}

/// The move of the script `old` to `new`.
fn moved(old: &str, new: &str) -> Vec<File> {
    let text = if old.ends_with(".py") { PY_TEXT } else { JS_TEXT };
    vec![removed(old, text, ""), removed(new, "", text)]
}

/// Both scripts moved to `tools/`, and `user`.
fn both_moved_and(user: File) -> Vec<File> {
    let mut files = moved(PY, "tools/gen.py");
    files.extend(moved(JS, "tools/gen.js"));
    files.push(user);
    files
}

/// Both scripts moved, and new steps in the workflow.
fn steps(steps: &str) -> Vec<File> {
    both_moved_and(added(CI, &workflow(""), &workflow(steps)))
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
fn assert_found(name: &str, files: &[File], symbol: &str, change: &str, line: &str) {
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
                symbol: symbol.to_string(),
                side: Some(remover),
                message: format!("{x} {change}, but {y} added {line}"),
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
    for (old, new, command) in [
        (PY, "tools/gen.py", "python scripts/gen.py"),
        (JS, "tools/gen.js", "node scripts/gen.js"),
    ] {
        let mut files = moved(old, new);
        files.push(added(CI, &workflow(""), &workflow(&step(command))));
        let change = format!("moved `{old}` to `{new}`");
        let line = format!("`run: {command}` (line 8)");
        assert_found(command, &files, old, &change, &line);
        assert_eq!(
            run_as(command, &files, None, MergeSide::Ours)[0].message,
            format!("ours moved `{old}` to `{new}`, but theirs added `run: {command}` (line 8)")
        );
    }
}

#[test]
fn reports_every_form_of_call() {
    for command in [
        "python3 scripts/gen.py",
        "python ./scripts/gen.py",
        "python scripts/gen.py --out=a/b.txt x",
        "python scripts/gen.py # why",
        "\"python scripts/gen.py -v\"",
        "node scripts/gen.js --fast",
        "node ./scripts/gen.js a,b",
        "'node scripts/gen.js'",
    ] {
        let (old, new) = match command.contains("node") {
            true => (JS, "tools/gen.js"),
            false => (PY, "tools/gen.py"),
        };
        let change = format!("moved `{old}` to `{new}`");
        let line = format!("`run: {command}` (line 8)");
        assert_found(command, &steps(&step(command)), old, &change, &line);
    }
    let block = steps("      - run: |\n          python scripts/gen.py x\n");
    let change = "moved `scripts/gen.py` to `tools/gen.py`";
    assert_found("block", &block, PY, change, "`python scripts/gen.py x` (line 9)");
}

#[test]
fn reports_a_deleted_script_and_other_node_extensions() {
    for (path, program) in [
        (PY, "python"),
        (JS, "node"),
        ("scripts/gen.mjs", "node"),
        ("scripts/gen.cjs", "node"),
    ] {
        let command = format!("{program} {path}");
        let user = added(CI, &workflow(""), &workflow(&step(&command)));
        let files = [removed(path, JS_TEXT, ""), user];
        let line = format!("`run: {command}` (line 8)");
        assert_found(path, &files, path, &format!("deleted `{path}`"), &line);
    }
}

#[test]
fn ignores_commands_that_are_not_only_a_program_and_a_path() {
    for command in [
        // Options before the path.
        "python -m scripts.gen",
        "python -m scripts/gen.py",
        "python -c \"x\" scripts/gen.py",
        "python -u scripts/gen.py",
        "python3 - scripts/gen.py",
        "node -e \"x\" scripts/gen.js",
        "node --test scripts/gen.js",
        "node -r ./a.js scripts/gen.js",
        "node inspect scripts/gen.js",
        // Another directory.
        "cd app && python scripts/gen.py",
        "cd app && node scripts/gen.js",
        // A path that can't be read with certainty.
        "python $DIR/scripts/gen.py",
        "python ${{ env.D }}/scripts/gen.py",
        "python scripts/*.py",
        "python \"scripts/gen.py\"",
        "python 'scripts/gen.py'",
        "node $DIR/scripts/gen.js",
        "node scripts/*.js",
        "node \"scripts/gen.js\"",
        // More than plain arguments.
        "python scripts/gen.py || true",
        "python scripts/gen.py && x",
        "python scripts/gen.py ; x",
        "python scripts/gen.py; x",
        "python scripts/gen.py > out",
        "python scripts/gen.py | cat",
        "python scripts/gen.py \"$X\"",
        "python scripts/gen.py *.txt",
        "node scripts/gen.js || true",
        "node scripts/gen.js $X",
        "FOO=1 python scripts/gen.py",
        // No path, or another program.
        "python",
        "node",
        "ruby scripts/gen.py",
        "node scripts/gen.py",
    ] {
        assert_quiet(command, &steps(&step(command)));
    }
}

#[test]
fn ignores_steps_that_run_elsewhere_or_may_create_the_file() {
    for command in ["python scripts/gen.py", "node scripts/gen.js"] {
        let run = step(command);
        let path = command.split_once(' ').unwrap().1;
        for text in [
            format!("{run}        working-directory: app\n"),
            format!("{run}        shell: python\n"),
            format!("      - run: |\n          cd app\n          {command}\n"),
            format!("{}{run}", step(&format!("python tools/make.py {path}"))),
        ] {
            assert_quiet(&text, &steps(&text));
        }
        let top = "defaults:\n  run:\n    working-directory: app\n";
        let job = "    defaults:\n      run:\n        working-directory: app\n";
        for (top, job) in [(top, ""), ("", job)] {
            let text = format!("on: push\n{top}jobs:\n  t:\n{job}    steps:\n{run}");
            assert_quiet(&text, &both_moved_and(added(CI, "", &text)));
        }
    }
}

/// `node scripts/gen` still finds `scripts/gen.js`.
#[test]
fn ignores_a_node_path_without_extension() {
    let mut files = moved("scripts/gen", "scripts/gen.js");
    files.push(added(CI, &workflow(""), &workflow(&step("node scripts/gen"))));
    assert_quiet("extension", &files);
}

#[test]
fn ignores_a_script_that_may_be_compiled() {
    let user = || added(CI, &workflow(""), &workflow(&step("node scripts/gen.js")));
    for new in ["scripts/gen.ts", "src/gen.ts", "gen.mts", "src/gen.jsx"] {
        let mut files = moved(JS, new);
        files.push(user());
        assert_quiet(new, &files);
    }
    for new in ["scripts/gen.mjs", "src/other.ts"] {
        let mut files = moved(JS, new);
        files.push(user());
        let change = format!("moved `{JS}` to `{new}`");
        assert_found(new, &files, JS, &change, "`run: node scripts/gen.js` (line 8)");
    }
}

#[test]
fn ignores_what_is_not_broken_by_both_sides() {
    let none = workflow("");
    for command in ["python scripts/gen.py", "node scripts/gen.js"] {
        let used = workflow(&step(command));
        let more = workflow(&format!("{}{}", step(command), step("echo bye")));
        let args = workflow(&step(&format!("{command} -v")));
        for (name, user) in [
            ("same side", removed(CI, &none, &used)),
            ("in base", added(CI, &used, &more)),
            ("both added it", file(CI, &none, &used, &used)),
            ("new arguments", added(CI, &args, &used)),
        ] {
            assert_quiet(&format!("{name}: {command}"), &both_moved_and(user));
        }
        assert_quiet(command, &[added(CI, &none, &used)]);
    }
}

#[test]
fn reads_the_repository_only_for_a_finding() {
    let run_step = step("python scripts/gen.py");
    let kept = [added(CI, &workflow(""), &workflow(&run_step))];
    let no_use = steps(&step("python tools/other.py"));
    for (name, files) in [("nothing deleted", &kept[..]), ("no use added", &no_use)] {
        let repo = Repo::new(&[]);
        run(name, files, Some(&repo));
        assert!(repo.reads.borrow().is_empty(), "{name}: {:?}", repo.reads);
    }
    // Ours still has the file, so it was emptied, not deleted.
    let repo = Repo::new(&[(PY, "")]);
    assert_eq!(run_as("emptied", &steps(&run_step), Some(&repo), MergeSide::Ours), []);
    assert_eq!(*repo.reads.borrow(), [[PY]]);
}

#[test]
fn survives_every_prefix_of_a_workflow() {
    for command in ["python scripts/gen.py \u{e9}", "node scripts/gen.js \u{e9}"] {
        let whole = workflow(&format!("      - name: \u{e9}\n        run: {command}\n"));
        for (i, _) in whole.char_indices() {
            run("prefix", &both_moved_and(added(CI, "", &whole[..i])), None);
        }
    }
}
