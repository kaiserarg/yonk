//! What `yonk verify` selects, step by step, for an extension that runs another
//! choice of pytest tests (see [`crate::Extension`]).

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::Arc;

use anyhow::{Context, Result};
use serde_json::Value;
use yonk_core::verify::flaky::{FlakyPolicy, FlakyTest};
use yonk_core::verify::{ChangedEntity, Framework, TestFile, TestMap};
use yonk_core::Language;

use super::{FlakyLog, Mode, Plan, RunCmd, TestCommand};

/// The selection of `yonk verify` for the worktree, before anything runs.
pub struct Selection {
    root: PathBuf,
    map: Arc<TestMap>,
    plan: Plan,
}

/// A path that differs between a commit and the worktree.
pub struct Changed {
    /// Repo-relative, with `/` separators.
    pub path: String,
    /// The file at the commit; `None` if it is not there.
    pub before: Option<Vec<u8>>,
    /// The file in the worktree; `None` if it is not there.
    pub after: Option<Vec<u8>>,
    /// `yonk verify` takes a change to this path for one that no test can see
    /// (documentation, say).
    pub inert: bool,
}

impl Selection {
    /// What `yonk verify --base <base>` selects in the current directory's repository.
    pub fn new(base: Option<&str>) -> Result<Selection> {
        let cwd = std::env::current_dir().context("reading current directory")?;
        Self::at(&cwd, base)
    }

    /// [`Selection::new`] in the repository that `dir` is in.
    fn at(dir: &Path, base: Option<&str>) -> Result<Selection> {
        let root = PathBuf::from(super::git(dir, &["rev-parse", "--show-toplevel"])?.trim());
        let base = super::merge_base(&root, base)?;
        let map = crate::daemon::test_map(&root)
            .with_context(|| format!("building the test map for {}", root.display()))?;
        let plan = super::plan_with_map(&root, &base, &map)?;
        Ok(Selection { root, map, plan })
    }

    /// The top directory of the repository.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The commit the worktree is compared with.
    pub fn base(&self) -> &str {
        &self.plan.base
    }

    /// The selected test files.
    pub fn tests(&self) -> &[TestFile] {
        &self.plan.tests
    }

    /// Every test file of the repository.
    pub fn all_tests(&self) -> Vec<TestFile> {
        self.map.tests()
    }

    /// Whether everything runs, and not only [`tests`](Self::tests).
    pub fn is_full(&self) -> bool {
        self.plan.mode == Mode::Full
    }

    /// One line on what was selected and why.
    pub fn summary(&self) -> String {
        super::summary(&self.plan)
    }

    /// The id a test file is listed under.
    pub fn id(&self, test: &TestFile) -> String {
        super::test_id(&self.root, test)
    }

    /// What `--json` prints, without the envelope ([`stamp`](Self::stamp)).
    pub fn json(&self) -> Value {
        let commands = super::commands(&self.root, &self.plan);
        let flaky = self.flaky(&FlakyLog::load(&self.root), &commands, None);
        super::plan_json(&self.root, &self.plan, &flaky)
    }

    /// Adds the schema's name and version to a `--json` document.
    pub fn stamp(document: Value) -> Value {
        crate::json_out::stamp("verify", document)
    }

    /// Each framework's whole suite, as [`full_test_commands`](super::full_test_commands).
    pub fn full_commands(&self) -> Vec<TestCommand> {
        super::whole_suites(&self.root, &self.map)
    }

    /// What differs between `commit` and the worktree.
    pub fn changed_since(&self, commit: &str) -> Result<Vec<Changed>> {
        let paths = super::changed_paths(&self.root, commit)?;
        let changed = paths.into_iter().map(|path| Changed {
            before: super::git_bytes(
                &self.root,
                &["cat-file", "blob", &format!("{commit}:{path}")],
            ),
            after: std::fs::read(self.root.join(&path)).ok(),
            inert: super::is_inert(&path),
            path,
        });
        Ok(changed.collect())
    }

    /// The test files selected when these are the only changes; every one when that is
    /// a full run. A path that is no source file counts as changed whatever its entity.
    pub fn selected_by(&self, changes: Vec<ChangedEntity>) -> Vec<TestFile> {
        let paths: BTreeSet<String> = changes.iter().map(|c| c.path.clone()).collect();
        let paths: Vec<String> = paths.into_iter().filter(|p| !super::is_inert(p)).collect();
        if paths.is_empty() {
            return Vec::new();
        }
        let changes = changes
            .into_iter()
            .filter(|c| !super::is_inert(&c.path))
            .map(|c| match Language::from_path(Path::new(&c.path)) {
                Some(_) => c,
                None => ChangedEntity::file(c.path),
            })
            .collect();
        super::plan_changes(&self.root, self.base(), &self.map, &paths, changes).tests
    }

    /// The shortest chain of dependencies from each change to the test file at `test`.
    pub fn chains(&self, changes: &[ChangedEntity], test: &str) -> Vec<String> {
        let all = changes.iter().flat_map(|c| self.map.explain_all(c));
        all.filter(|e| e.test.path == test)
            .map(|e| super::chain(&e))
            .collect()
    }

    /// Runs the selection, as `yonk verify` does after it printed the
    /// [`summary`](Self::summary). With `pytest`, the pytest part of it is these test
    /// files and these single tests (node ids) instead.
    pub fn run(&self, pytest: Option<(&[String], &[String])>) -> Result<ExitCode> {
        let commands = self.commands(pytest);
        let mut log = FlakyLog::load(&self.root);
        let flaky = self.flaky(&log, &commands, pytest.map(|(files, _)| files));
        super::warn_flaky(&flaky);
        super::run_tests(&self.root, commands, &mut log, &flaky)
    }

    /// What [`run`](Self::run) runs.
    fn commands(&self, pytest: Option<(&[String], &[String])>) -> Vec<RunCmd> {
        let mut commands = super::commands(&self.root, &self.plan);
        if let Some((files, ids)) = pytest {
            let first = commands.iter().position(|c| c.program == "pytest");
            commands.retain(|c| c.program != "pytest");
            if !(files.is_empty() && ids.is_empty()) {
                let at = first.unwrap_or(commands.len());
                commands.insert(at, pytest_command(files, ids));
            }
        }
        commands
    }

    /// The known flaky tests among the selected ones, which `commands` run. With
    /// `pytest`, these files take the place of the selected pytest files.
    fn flaky(
        &self,
        log: &FlakyLog,
        commands: &[RunCmd],
        pytest: Option<&[String]>,
    ) -> Vec<FlakyTest> {
        let kept = |t: &&TestFile| pytest.is_none() || t.framework != Framework::Pytest;
        let selected = self.plan.tests.iter().filter(kept).map(|t| self.id(t));
        let ids: BTreeSet<String> = selected
            .chain(pytest.unwrap_or_default().iter().cloned())
            .collect();
        let ids: Vec<String> = ids.into_iter().collect();
        log.history
            .flaky_among(&super::flaky_ids(&ids, commands), &FlakyPolicy::default())
    }
}

/// pytest on whole test files and on single tests of others.
fn pytest_command(files: &[String], ids: &[String]) -> RunCmd {
    let file = |id: &String| id.split("::").next().unwrap_or(id).to_string();
    let mut whole: BTreeSet<String> = files.iter().cloned().collect();
    let mut single = ids.to_vec();
    // Such a path is no argument (see `pytest_args`), so its tests can't be named.
    if whole
        .iter()
        .cloned()
        .chain(ids.iter().map(file))
        .any(|f| f.contains('['))
    {
        whole.extend(single.drain(..).map(|id| file(&id)));
    }
    single.retain(|id| !whole.contains(&file(id)));
    let files: Vec<String> = whole.into_iter().collect();
    let by_pattern = files.iter().any(|f| f.contains('['));
    let mut args = super::pytest_args(&files);
    let exact = single.is_empty() && !by_pattern;
    args.extend(single);
    RunCmd {
        dir: String::new(),
        program: "pytest".into(),
        args,
        // Single tests say nothing of their file: they have no flaky history.
        tests: files,
        exact,
        funcs: Vec::new(),
        run_ids: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;
    use std::process::Command;
    use yonk_core::verify::flaky::Outcome;

    fn git(dir: &Path, args: &[&str]) {
        let ok = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(["-c", "commit.gpgsign=false"])
            .args(args)
            .current_dir(dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_WORK_TREE")
            .status()
            .unwrap()
            .success();
        assert!(ok, "git {args:?}");
    }

    /// Two Python modules with a test file each, and a Go package with a test.
    fn repo(tag: &str) -> TempDir {
        let dir = TempDir::new(tag);
        for (path, text) in [
            (
                "a.py",
                "def f():\n    return 1\n\n\ndef g():\n    return 1\n",
            ),
            ("b.py", "def h():\n    return 1\n"),
            (
                "test_a.py",
                "from a import f\n\n\ndef test_f():\n    assert f()\n",
            ),
            (
                "test_b.py",
                "from b import h\n\n\ndef test_h():\n    assert h()\n",
            ),
            ("go.mod", "module x\n"),
            (
                "x_test.go",
                "package x\n\nimport \"testing\"\n\nfunc TestX(t *testing.T) {}\n",
            ),
            ("README.md", "one\n"),
            ("data.bin", "one\n"),
        ] {
            std::fs::write(dir.join(path), text).unwrap();
        }
        git(&dir, &["init", "-q", "-b", "main"]);
        git(&dir, &["add", "-A"]);
        git(&dir, &["commit", "-q", "-m", "init"]);
        dir
    }

    /// Changes `f`, which only `test_a.py` uses.
    fn change_f(dir: &Path) {
        let text = "def f():\n    return 2\n\n\ndef g():\n    return 1\n";
        std::fs::write(dir.join("a.py"), text).unwrap();
    }

    fn paths(tests: &[TestFile]) -> Vec<&str> {
        tests.iter().map(|t| t.path.as_str()).collect()
    }

    fn entity(path: &str, entity: &str) -> ChangedEntity {
        ChangedEntity {
            entity: Some(entity.into()),
            ..ChangedEntity::file(path)
        }
    }

    const ALL: &[&str] = &["test_a.py", "test_b.py", "x_test.go"];

    #[test]
    fn a_selection_is_the_plan_of_yonk_verify() {
        let dir = repo("selection-plan");
        change_f(&dir);
        let s = Selection::at(&dir, Some("main")).unwrap();
        let plan = crate::verify_cmd::plan(s.root(), s.base()).unwrap();
        assert_eq!(
            s.root().canonicalize().unwrap(),
            dir.path().canonicalize().unwrap()
        );
        assert_eq!(s.base().len(), 40);
        assert_eq!(paths(s.tests()), ["test_a.py"]);
        assert_eq!(s.tests(), plan.tests);
        assert_eq!(paths(&s.all_tests()), ALL);
        assert!(!s.is_full());
        assert_eq!(s.summary(), crate::verify_cmd::summary(&plan));
        assert_eq!(s.json(), crate::verify_cmd::plan_json(s.root(), &plan, &[]));
        assert_eq!(
            Selection::stamp(s.json()),
            crate::json_out::stamp("verify", s.json())
        );
        let ids: Vec<String> = s.all_tests().iter().map(|t| s.id(t)).collect();
        assert_eq!(ids, ["test_a.py", "test_b.py", "."]);

        std::fs::write(dir.join("data.bin"), "two\n").unwrap();
        let s = Selection::at(&dir, Some("main")).unwrap();
        assert!(s.is_full());
        assert_eq!(paths(s.tests()), ALL);

        assert!(Selection::at(&dir, Some("nowhere")).is_err());
    }

    #[test]
    fn full_commands_are_those_of_a_full_run() {
        let dir = repo("selection-full");
        let show = |list: Vec<TestCommand>| -> Vec<_> {
            list.into_iter()
                .map(|c| (c.dir, c.program, c.args))
                .collect()
        };
        let s = Selection::at(&dir, Some("main")).unwrap();
        let got = show(s.full_commands());
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!(
            got,
            show(crate::verify_cmd::full_test_commands(&dir).unwrap())
        );
    }

    #[test]
    fn changed_since_reads_both_sides() {
        let dir = repo("selection-changed");
        std::fs::write(dir.join("README.md"), "two\n").unwrap();
        std::fs::write(dir.join("new.py"), "x = 1\n").unwrap();
        std::fs::remove_file(dir.join("data.bin")).unwrap();
        let s = Selection::at(&dir, Some("main")).unwrap();
        let text = |side: &Option<Vec<u8>>| {
            side.as_ref()
                .map(|b| String::from_utf8(b.clone()).unwrap())
                .unwrap_or_else(|| "-".into())
        };
        let got: Vec<_> = s
            .changed_since("HEAD")
            .unwrap()
            .iter()
            .map(|c| (c.path.clone(), text(&c.before), text(&c.after), c.inert))
            .collect();
        let row = |path: &str, before: &str, after: &str, inert| {
            (path.into(), before.into(), after.into(), inert)
        };
        let want: [(String, String, String, bool); 3] = [
            row("README.md", "one\n", "two\n", true),
            row("data.bin", "one\n", "-", false),
            row("new.py", "-", "x = 1\n", false),
        ];
        assert_eq!(got, want);
        assert!(s.changed_since("nowhere").is_err());
    }

    #[test]
    fn selected_by_answers_for_any_changes() {
        let dir = repo("selection-by");
        // The answer is about the changes given, not those of the worktree.
        change_f(&dir);
        let s = Selection::at(&dir, Some("main")).unwrap();
        let table: &[(&[ChangedEntity], &[&str])] = &[
            (&[], &[]),
            (&[entity("a.py", "f")], &["test_a.py"]),
            (&[entity("b.py", "h")], &["test_b.py"]),
            (
                &[entity("a.py", "f"), entity("b.py", "h")],
                &["test_a.py", "test_b.py"],
            ),
            // Documentation reaches nothing, and hides nothing.
            (&[ChangedEntity::file("README.md")], &[]),
            (
                &[ChangedEntity::file("README.md"), entity("b.py", "h")],
                &["test_b.py"],
            ),
            // Full runs: no source file, a file that is gone, code without a test.
            (&[entity("data.bin", "f")], ALL),
            (&[ChangedEntity::file("gone.py"), entity("b.py", "h")], ALL),
            (&[entity("a.py", "g")], ALL),
        ];
        for (changes, want) in table {
            let got = s.selected_by(changes.to_vec());
            assert_eq!(paths(&got), *want, "{changes:?}");
        }
    }

    #[test]
    fn chains_lead_from_a_change_to_the_test() {
        let dir = repo("selection-chains");
        let s = Selection::at(&dir, Some("main")).unwrap();
        let changes = [entity("b.py", "h"), entity("a.py", "f")];
        assert_eq!(
            s.chains(&changes, "test_a.py"),
            ["a.py:f -> test_a.py:test_f"]
        );
        assert!(s.chains(&changes, "x_test.go").is_empty());
    }

    #[test]
    fn a_choice_replaces_only_the_pytest_part() {
        let dir = repo("selection-commands");
        std::fs::write(dir.join("data.bin"), "two\n").unwrap();
        let s = Selection::at(&dir, Some("main")).unwrap();
        assert_eq!(
            s.commands(None),
            crate::verify_cmd::commands(s.root(), &s.plan)
        );
        let owned = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let programs = |files: &[&str], ids: &[&str]| -> Vec<String> {
            let commands = s.commands(Some((&owned(files), &owned(ids))));
            commands.into_iter().map(|c| c.program).collect()
        };
        assert_eq!(programs(&[], &[]), ["go"]);
        let mut both = programs(&["test_b.py"], &["test_a.py::test_f"]);
        both.sort();
        assert_eq!(both, ["go", "pytest"]);

        // Flaky tests are named only when they run.
        let mut log = FlakyLog::load(s.root());
        for run in 0..20 {
            let outcome = [Outcome::Pass, Outcome::Fail][run % 2];
            log.history.record("test_a.py", outcome, "same code");
        }
        let flaky = |files: Option<&[String]>| -> Vec<String> {
            let found = s.flaky(&log, &[], files);
            found.into_iter().map(|f| f.id).collect()
        };
        assert_eq!(flaky(None), ["test_a.py"]);
        assert!(flaky(Some(&owned(&["test_b.py"]))).is_empty());
        assert_eq!(flaky(Some(&owned(&["test_a.py"]))), ["test_a.py"]);
    }

    /// Runs itself again in the repository, with a pytest that logs its arguments:
    /// `new` and `run` look at the current directory and `PATH`.
    #[cfg(unix)]
    #[test]
    fn run_starts_the_runner_and_reports_its_failure() {
        use std::os::unix::fs::PermissionsExt;
        const CHILD: &str = "YONK_TEST_SELECTION_RUN";
        if std::env::var_os(CHILD).is_some() {
            let s = Selection::new(Some("main")).unwrap();
            let failed = |code: ExitCode| format!("{code:?}") == format!("{:?}", ExitCode::from(1));
            assert!(failed(s.run(None).unwrap()));
            let ids = ["test_b.py::test_h".to_string()];
            assert!(failed(s.run(Some((&[], &ids))).unwrap()));
            assert!(!failed(s.run(Some((&[], &[]))).unwrap()));
            return;
        }
        let dir = repo("selection-run");
        change_f(&dir);
        let bin = TempDir::new("selection-run-bin");
        let log = bin.join("log");
        let pytest = bin.join("pytest");
        let script = format!("#!/bin/sh\necho \"$*\" >> '{}'\nexit 1\n", log.display());
        std::fs::write(&pytest, script).unwrap();
        std::fs::set_permissions(&pytest, std::fs::Permissions::from_mode(0o755)).unwrap();
        let path = std::env::var("PATH").unwrap_or_default();
        let name = "verify_cmd::selection::tests::run_starts_the_runner_and_reports_its_failure";
        let out = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", name])
            .current_dir(&*dir)
            .env(CHILD, "1")
            .env("PATH", format!("{}:{path}", bin.display()))
            .env_remove("GIT_DIR")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_WORK_TREE")
            .output()
            .unwrap();
        assert!(out.status.success(), "{out:?}");
        let ran = std::fs::read_to_string(log).unwrap();
        assert_eq!(ran, "test_a.py\ntest_b.py::test_h\n");
    }

    #[test]
    fn pytest_gets_whole_files_then_single_tests() {
        type Case<'a> = (&'a [&'a str], &'a [&'a str], &'a [&'a str], bool);
        let table: &[Case] = &[
            (&["b.py", "a.py"], &[], &["a.py", "b.py"], true),
            (&[], &["a.py::t[1]"], &["a.py::t[1]"], false),
            (
                &["b.py"],
                &["a.py::K::t", "b.py::t"],
                &["b.py", "a.py::K::t"],
                false,
            ),
            // A path with a bracket can only be matched whole.
            (
                &[],
                &["t/[x]/a.py::t", "b.py::t"],
                &[
                    "-o",
                    "python_files='b.py' 't/[[]x]/a.py'",
                    "-o",
                    "norecursedirs=node_modules .git",
                    "b.py",
                    "t",
                ],
                false,
            ),
        ];
        let owned = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        for (files, ids, want, exact) in table {
            let got = pytest_command(&owned(files), &owned(ids));
            assert_eq!(got.args, *want);
            assert_eq!(got.exact, *exact, "{want:?}");
        }
    }

    #[test]
    fn framework_of_the_replaced_command_is_pytest_only() {
        // `run` finds pytest's command by its program.
        for framework in [
            Framework::Vitest,
            Framework::GoTest,
            Framework::CargoTest,
            Framework::Pytest,
        ] {
            let test = TestFile {
                path: "a".into(),
                framework,
            };
            let plan = Plan {
                base: String::new(),
                mode: Mode::Selected,
                reason: None,
                changed: Vec::new(),
                unmapped: Vec::new(),
                total_tests: 1,
                tests: vec![test],
            };
            let commands = super::super::commands(Path::new("/nowhere"), &plan);
            let pytest = commands.iter().all(|c| c.program == "pytest");
            assert_eq!(pytest, framework == Framework::Pytest, "{framework:?}");
        }
    }
}
