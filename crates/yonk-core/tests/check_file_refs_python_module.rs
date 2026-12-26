//! New workflow steps that run `python -m p.tool` after the other side moved
//! or deleted `p/tool.py` (bead yonk-1lp83.385). `check_file_refs.rs` has the
//! other uses.
use std::cell::RefCell;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};

const TOOL: &str = "p/tool.py";
const MAIN: &str = "p/tool/__main__.py";
const GEN: &str = "p/gen.py";
const TEXT: &str = "print(1)\n";
const CI: &str = ".github/workflows/ci.yml";
const CALL: &str = "python -m p.tool";
const HEAD: &str = "on: push\njobs:\n  a:\n    runs-on: ubuntu-latest\n    steps:\n";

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

/// The workflow of the bead's example, with more steps.
fn workflow(steps: &str) -> String {
    format!("{HEAD}      - run: echo hi\n{steps}")
}

/// A step that starts on line 7.
fn step(command: &str) -> String {
    format!("      - run: {command}\n")
}

/// A step with a block: its first line is line 8.
fn block(lines: &[&str]) -> String {
    let lines: String = lines.iter().map(|l| format!("          {l}\n")).collect();
    format!("      - run: |\n{lines}")
}

/// `text` as the new workflow of the adding side.
fn ci(text: &str) -> File {
    added(CI, &workflow(""), text)
}

/// `p/tool.py` deleted, and new steps in the workflow.
fn deleted_and(steps: &str) -> Vec<File> {
    vec![removed(TOOL, TEXT, ""), ci(&workflow(steps))]
}

/// `p/tool.py` moved to `p/gen.py`, and new steps in the workflow.
fn moved_and(steps: &str) -> Vec<File> {
    let mut files = deleted_and(steps);
    files.push(removed(GEN, "", TEXT));
    files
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
        assert_quiet_in(name, files, repo);
    }
}

fn assert_quiet_in(name: &str, files: &[File], repo: Option<&Repo>) {
    for (remover, found) in run(name, files, repo) {
        assert_eq!(found, [], "{name}, {remover:?} removes");
    }
}

/// Asserts that the new steps are quiet after `p/tool.py` was deleted.
fn assert_quiet_steps(name: &str, steps: &str) {
    assert_quiet(name, &deleted_and(steps));
}

#[test]
fn reports_the_beads_example() {
    let files = moved_and(&step(CALL));
    let found = run_as("py-m-module", &files, None, MergeSide::Ours);
    assert_eq!(
        found[0].message,
        "ours moved `p/tool.py` to `p/gen.py`, but theirs added `run: python -m p.tool` (line 7)"
    );
    assert_found(
        "py-m-module",
        &files,
        TOOL,
        "moved `p/tool.py` to `p/gen.py`",
        "`run: python -m p.tool` (line 7)",
    );
}

#[test]
fn reports_calls_of_a_deleted_module() {
    let change = "deleted `p/tool.py`";
    for command in [
        CALL,
        "python3 -m p.tool",
        "python -m p.tool --out=a/b.txt x",
        "python -m p.tool # why",
        "\"python -m p.tool\"",
    ] {
        let line = format!("`run: {command}` (line 7)");
        assert_found(command, &deleted_and(&step(command)), TOOL, change, &line);
    }
    let text = block(&["echo a", CALL]);
    let line = "`python -m p.tool` (line 9)";
    assert_found("block", &deleted_and(&text), TOOL, change, line);
    let text = block(&[CALL, "make x", CALL]);
    let line = "`python -m p.tool` (line 8)";
    assert_found("two calls", &deleted_and(&text), TOOL, change, line);
}

#[test]
fn reports_other_modules() {
    for (path, module) in [
        (MAIN, "p.tool"),
        ("a/b/c.py", "a.b.c"),
        ("scripts/gen.py", "scripts.gen"),
        ("_p/t_2.py", "_p.t_2"),
    ] {
        let command = format!("python -m {module}");
        let files = [removed(path, TEXT, ""), ci(&workflow(&step(&command)))];
        let line = format!("`run: {command}` (line 7)");
        assert_found(path, &files, path, &format!("deleted `{path}`"), &line);
    }
}

#[test]
fn reports_a_package_without_main() {
    let init = "p/tool/__init__.py";
    let mut files = deleted_and(&step(CALL));
    files.push(removed(init, "", TEXT));
    let change = format!("moved `{TOOL}` to `{init}`");
    let line = "`run: python -m p.tool` (line 7)";
    assert_found("package", &files, TOOL, &change, line);
}

const BY_PATH_IN_B: &str = "`run: python p/tool.py` (line 11)";

/// `p/tool.py` deleted, a new step that runs the module, and a later job that
/// runs the file by its path.
fn both_spellings() -> Vec<File> {
    let text = format!(
        "{}  b:\n    runs-on: ubuntu-latest\n    steps:\n      - run: python p/tool.py\n",
        workflow(&step(CALL))
    );
    vec![removed(TOOL, TEXT, ""), ci(&text)]
}

#[test]
fn reports_both_spellings_once() {
    let files = both_spellings();
    assert_found("both", &files, TOOL, "deleted `p/tool.py`", BY_PATH_IN_B);
}

/// A module use that is no finding must not hide the broken call by path.
#[test]
fn reports_a_path_beside_a_module_that_may_run() {
    let change = "deleted `p/tool.py`";
    let files = both_spellings();
    let mut package = files.clone();
    package.push(removed("p/__init__.py", TEXT, ""));
    assert_found("package", &package, TOOL, change, BY_PATH_IN_B);
    let mut main_added = files.clone();
    main_added.push(removed(MAIN, "", "print(2)\n"));
    assert_found("main added", &main_added, TOOL, change, BY_PATH_IN_B);
    // `p/tool/__main__.py` is unchanged in the repository.
    let unchanged = [(MAIN, TEXT)];
    for (remover, found) in run("main", &files, Some(&Repo::new(&unchanged))) {
        assert_eq!(found.len(), 1, "{remover:?} removes: {found:?}");
        assert!(found[0].message.ends_with(BY_PATH_IN_B), "{found:?}");
    }
}

/// The name of a module says nothing in a line that doesn't run it.
#[test]
fn reports_a_path_that_replaces_an_unrelated_line() {
    let line = "`COPY r.txt app.py /app/` (line 2)";
    let docker = |copy: &str| format!("FROM python:3\nCOPY {copy} /app/\n");
    let files = [
        removed("app.py", TEXT, ""),
        added("Dockerfile", &docker("r.txt"), &docker("r.txt app.py")),
    ];
    for (remover, found) in run("app.py", &files, None) {
        assert_eq!(found.len(), 1, "{remover:?} removes: {found:?}");
        assert_eq!(found[0].symbol, "app.py");
        assert!(found[0].message.ends_with(line), "{found:?}");
    }
    for (path, before) in [
        ("run.py", "echo hi"),
        (TOOL, "pytest --cov p.tool"),
        (TOOL, "cd app && python -m p.tool"),
    ] {
        let command = format!("python {path}");
        let files = [
            removed(path, TEXT, ""),
            added(
                CI,
                &format!("{HEAD}{}", step(before)),
                &format!("{HEAD}{}", step(&command)),
            ),
        ];
        let line = format!("`run: {command}` (line 6)");
        let change = format!("deleted `{path}`");
        assert_found(before, &files, path, &change, &line);
    }
}

/// The remover updated its call of the module, so the call by path is the only
/// broken one.
#[test]
fn reports_a_path_after_the_module_call_was_updated() {
    let tail = "      - run: echo a\n      - run: echo b\n";
    let with = |module: &str, end: &str| {
        format!("{HEAD}{}{tail}{end}", step(&format!("python -m {module}")))
    };
    let files = [
        removed(TOOL, TEXT, ""),
        removed(GEN, "", TEXT),
        file(
            CI,
            &with("p.tool", ""),
            &with("p.gen", ""),
            &with("p.tool", &step("python p/tool.py")),
        ),
    ];
    let change = "moved `p/tool.py` to `p/gen.py`";
    let line = "`run: python p/tool.py` (line 9)";
    assert_found("updated", &files, TOOL, change, line);
}

#[test]
fn ignores_modules_that_are_not_in_base() {
    for command in [
        "python -m pip install x",
        "python -m pytest",
        "python -m json.tool",
        "python -m p.other",
        "python -m p.tool.sub",
    ] {
        assert_quiet_steps(command, &step(command));
    }
}

#[test]
fn ignores_calls_from_another_directory() {
    assert_quiet_steps("cd before", &block(&["cd app", CALL]));
    assert_quiet_steps("cd &&", &step("cd app && python -m p.tool"));
    let nested = format!("{}        working-directory: app\n", step(CALL));
    assert_quiet_steps("step", &nested);
    let defaults = "defaults:\n  run:\n    working-directory: app\n";
    let top = format!("{defaults}{}", workflow(&step(CALL)));
    let in_job: String = defaults.lines().map(|l| format!("    {l}\n")).collect();
    let job = workflow(&step(CALL)).replace("    steps:\n", &format!("{in_job}    steps:\n"));
    for text in [top, job] {
        assert_quiet(&text, &[removed(TOOL, TEXT, ""), ci(&text)]);
    }
}

#[test]
fn ignores_workflows_with_another_module_path() {
    let call = step(CALL);
    for name in ["PYTHONPATH", "PYTHONSAFEPATH"] {
        for text in [
            format!("env:\n  {name}: src\n{}", workflow(&call)),
            workflow(&call).replace(
                "    steps:\n",
                &format!("    env:\n      {name}: src\n    steps:\n"),
            ),
            workflow(&format!("{call}        env:\n          {name}: src\n")),
            workflow(&step(&format!("{name}=src python -m p.tool"))),
            workflow(&block(&[&format!("export {name}=src"), CALL])),
            workflow(&format!(
                "{}{call}",
                step(&format!("echo \"{name}=src\" >> $GITHUB_ENV"))
            )),
        ] {
            assert_quiet(&text, &[removed(TOOL, TEXT, ""), ci(&text)]);
        }
    }
    // It says nothing about a call by path, and a comment sets nothing.
    let env = "        env:\n          PYTHONPATH: src\n";
    let by_path = format!("{}{env}", step("python p/tool.py"));
    let change = "deleted `p/tool.py`";
    let line = "`run: python p/tool.py` (line 7)";
    assert_found("by path", &deleted_and(&by_path), TOOL, change, line);
    let comment = format!("{call}      # no PYTHONPATH here\n");
    let line = "`run: python -m p.tool` (line 7)";
    assert_found("comment", &deleted_and(&comment), TOOL, change, line);
}

#[test]
fn ignores_a_module_that_is_still_there() {
    for (old, new) in [
        (TOOL, MAIN),
        (MAIN, TOOL),
        (TOOL, "src/p/tool.py"),
        (TOOL, "src/p/tool/__main__.py"),
    ] {
        let name = format!("{old} to {new}");
        let files = [
            removed(old, TEXT, ""),
            removed(new, "", TEXT),
            ci(&workflow(&step(CALL))),
        ];
        assert_quiet(&name, &files);
    }
    // Unchanged in the repository, even if empty.
    for text in [TEXT, ""] {
        for (lost, left) in [(TOOL, MAIN), (MAIN, TOOL)] {
            let files = [removed(lost, TEXT, ""), ci(&workflow(&step(CALL)))];
            let unchanged = [(left, text)];
            assert_quiet_in(left, &files, Some(&Repo::new(&unchanged)));
        }
    }
}

#[test]
fn ignores_a_package_that_was_deleted() {
    for text in [TEXT, ""] {
        let mut files = deleted_and(&step(CALL));
        files.push(removed("p/__init__.py", text, ""));
        assert_quiet("whole package", &files);
    }
}

#[test]
fn ignores_uses_that_are_not_new() {
    let (none, call) = (workflow(""), workflow(&step(CALL)));
    let by_path = workflow(&step("python p/tool.py"));
    let with_arguments = workflow(&step("python -m p.tool -v"));
    let more = |text: &str| format!("{text}      - run: echo b\n");
    for (name, base, remover, adder) in [
        ("in base", &call, &call, &more(&call)),
        ("remover only", &none, &call, &none),
        ("both", &none, &call, &call),
        ("remover, by path", &none, &by_path, &none),
        ("arguments", &call, &call, &with_arguments),
        ("to module", &by_path, &by_path, &call),
        ("to path", &call, &call, &by_path),
    ] {
        let files = [removed(TOOL, TEXT, ""), file(CI, base, remover, adder)];
        assert_quiet(name, &files);
    }
    // Moved to another workflow.
    let files = [
        removed(TOOL, TEXT, ""),
        added(CI, &call, &none),
        added(".github/workflows/b.yml", "", &call),
    ];
    assert_quiet("moved", &files);
}

#[test]
fn ignores_unclear_calls() {
    for command in [
        "python -m",
        "python -m .p",
        "python -m p..tool",
        "python -m p.tool.",
        "python -m p/tool.py",
        "python -m $X.tool",
        "python -m \"p.tool\"",
        "python -mp.tool",
        "python -u -m p.tool",
        "python -m p.tool || true",
        "python -m p.tool > out",
        "bash -m p.tool",
        "node -m p.tool",
        "python3.12 -m p.tool",
    ] {
        assert_quiet_steps(command, &step(command));
    }
    // An installed module may have a single name.
    let files = [
        removed("tool.py", TEXT, ""),
        ci(&workflow(&step("python -m tool"))),
    ];
    assert_quiet("single name", &files);
    // An earlier step may create it.
    for before in ["cp x p/tool.py", "make p/tool", "make p.tool"] {
        let steps = format!("{}{}", step(before), step(CALL));
        assert_quiet_steps(before, &steps);
    }
}

#[test]
fn reads_the_repository_only_for_a_new_use() {
    let repo = Repo::new(&[]);
    let kept = [ci(&workflow(&step(CALL)))];
    let unused = [removed(TOOL, TEXT, ""), ci(&workflow(&step("echo b")))];
    assert_quiet_in("nothing deleted", &kept, Some(&repo));
    assert_quiet_in("no use", &unused, Some(&repo));
    assert!(repo.reads.borrow().is_empty());
    // Ours emptied the file and didn't delete it.
    let files = deleted_and(&step(CALL));
    let emptied = [(TOOL, "")];
    let found = run_as("", &files, Some(&Repo::new(&emptied)), MergeSide::Ours);
    assert_eq!(found, []);
    // Our tree still has what theirs deleted.
    let left = [(TOOL, TEXT)];
    let found = run_as("", &files, Some(&Repo::new(&left)), MergeSide::Theirs);
    assert_eq!(found.len(), 1);
}

#[test]
fn never_panics_on_a_cut_workflow() {
    let text = workflow(&step("python -m p.tool \u{e9}"));
    for end in (0..=text.len()).filter(|&end| text.is_char_boundary(end)) {
        let files = [removed(TOOL, TEXT, ""), added(CI, "", &text[..end])];
        run("cut", &files, None);
    }
}
