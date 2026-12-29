//! A new `npm run`, `npm run-script`, `yarn x` or `pnpm x` of a `package.json`
//! script the other side renamed or removed (beads yonk-1lp83.49 and .59). Every case runs with the removal on either
//! side.
use std::cell::RefCell;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};

const CI: &str = ".github/workflows/ci.yml";
const PACKAGE: &str = "package.json";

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

/// A file only the adding side has.
fn added(path: &str, text: &str) -> File {
    file(path, "", "", text)
}

/// A `package.json` with these scripts, far enough apart to merge.
fn package(scripts: &[(&str, &str)]) -> String {
    package_with(scripts, "")
}

fn package_with(scripts: &[(&str, &str)], more: &str) -> String {
    let lines: Vec<String> = scripts
        .iter()
        .map(|(name, command)| format!("    \"{name}\": \"{command}\""))
        .collect();
    format!(
        "{{\n  \"name\": \"x\",\n{more}  \"scripts\": {{\n{}\n  }}\n}}\n",
        lines.join(",\n")
    )
}

const BUILD: (&str, &str) = ("build", "tsc -p .");
const COMPILE: (&str, &str) = ("compile", "tsc -p .");
const LINT: (&str, &str) = ("lint", "eslint .");
const FMT: (&str, &str) = ("fmt", "prettier .");
const TEST: (&str, &str) = ("test", "vitest");

/// `package.json` at `path`, whose `build` the remover renames.
fn renamed_at(path: &str) -> File {
    let base = package(&[BUILD, LINT, FMT, TEST]);
    file(path, &base, &package(&[COMPILE, LINT, FMT, TEST]), &base)
}

fn renamed() -> File {
    renamed_at(PACKAGE)
}

fn removed() -> File {
    let base = package(&[BUILD, LINT, FMT, TEST]);
    file(PACKAGE, &base, &package(&[LINT, FMT, TEST]), &base)
}

/// A workflow with one job `ci` and these steps (whole lines).
fn flow(steps: &str) -> String {
    format!(
        "name: CI\non: [push]\njobs:\n  ci:\n    runs-on: ubuntu-latest\n    steps:\n      - uses: actions/checkout@v4\n{steps}"
    )
}

fn step(run: &str) -> String {
    format!("      - run: {run}\n")
}

/// The rename, and a new workflow with this text.
fn with_flow(text: &str) -> Vec<File> {
    vec![renamed(), added(CI, text)]
}

fn with_run(run: &str) -> Vec<File> {
    with_flow(&flow(&step(run)))
}

/// Has empty files at `paths`, and records what is read.
#[derive(Default)]
struct Repo {
    paths: Vec<String>,
    reads: RefCell<Vec<String>>,
}

impl RepoFiles for Repo {
    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        self.reads.borrow_mut().extend_from_slice(paths);
        let text = |p| self.paths.contains(p).then(String::new);
        paths.iter().map(text).collect()
    }
}

/// The findings with the removing side as ours, then as theirs. They must be
/// the same without a repository, which is asked for nothing.
fn run(name: &str, files: &[File]) -> [(MergeSide, Vec<Finding>); 2] {
    run_with(name, files, |versions| {
        let repo = Repo::default();
        let found = check_merge_in(versions, &repo);
        assert_eq!(
            found,
            check_merge(versions),
            "{name}: the repository matters"
        );
        let reads = repo.reads.borrow();
        let asked = |p: &String| p.ends_with(PACKAGE) || p.contains("workflows");
        assert!(!reads.iter().any(asked), "{name}: {reads:?}");
        found
    })
}

/// The findings of `check` with the removing side as ours, then as theirs.
fn run_with(
    name: &str,
    files: &[File],
    check: impl Fn(&[FileVersions]) -> Vec<Finding>,
) -> [(MergeSide, Vec<Finding>); 2] {
    [MergeSide::Ours, MergeSide::Theirs].map(|remover| {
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
        (remover, check(&versions))
    })
}

/// Exactly one finding in `path` in both side orders. `{R}` and `{A}` in
/// `message` are the removing and the adding side. `yonk check` exits 2 for
/// every kind but `BothEdited`.
fn assert_found(name: &str, files: &[File], path: &str, message: &str) {
    assert_one(name, run(name, files), path, message);
}

fn assert_one(name: &str, runs: [(MergeSide, Vec<Finding>); 2], path: &str, message: &str) {
    assert_symbol(name, runs, path, "build", message);
}

/// [`assert_one`] for a lost script called `symbol`.
fn assert_symbol(
    name: &str,
    runs: [(MergeSide, Vec<Finding>); 2],
    path: &str,
    symbol: &str,
    message: &str,
) {
    for (remover, found) in runs {
        let (r, a) = match remover {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: symbol.to_string(),
            side: Some(remover),
            message: message.replace("{R}", r).replace("{A}", a),
        };
        assert_eq!(found, [want], "{name}, {remover:?} removes");
    }
}

fn assert_quiet(name: &str, files: &[File]) {
    for (remover, found) in run(name, files) {
        assert_eq!(found, [], "{name}, {remover:?} removes");
    }
}

const RENAMED: &str = "{R} renamed the script `build` to `compile` in package.json, but {A} added `npm run build` to the job `ci`";
const REMOVED: &str = "{R} removed the script `build` from package.json, but {A} added `npm run build` to the job `ci`";

#[test]
fn reports_a_new_step_that_runs_a_lost_script() {
    let new = flow(&step("npm run build"));
    let old = flow(&step("npm run lint"));
    let more = flow(&format!(
        "{}{}",
        step("npm run lint"),
        step("npm run build")
    ));
    for (package, message) in [(renamed(), RENAMED), (removed(), REMOVED)] {
        let files = [package.clone(), added(CI, &new)];
        assert_found("new workflow", &files, CI, message);
        let files = [package, file(CI, &old, &old, &more)];
        assert_found("new step", &files, CI, message);
    }
}

#[test]
fn reports_another_script_that_runs_a_lost_script() {
    let test = ("test", "npm run build && vitest");
    let base = package(&[BUILD, LINT, FMT, TEST]);
    let adder = package(&[BUILD, LINT, FMT, test]);
    for (first, change) in [
        (Some(COMPILE), "renamed the script `build` to `compile` in"),
        (None, "removed the script `build` from"),
    ] {
        let scripts: Vec<_> = first.into_iter().chain([LINT, FMT, TEST]).collect();
        let files = [file(PACKAGE, &base, &package(&scripts), &adder)];
        let message = format!(
            "{{R}} {change} package.json, but {{A}} added `npm run build` to the script `test`"
        );
        assert_found(change, &files, PACKAGE, &message);
    }
}

#[test]
fn names_a_new_script_only_when_it_is_certain() {
    let base = package(&[BUILD, LINT, FMT, TEST]);
    let new = flow(&step("npm run build"));
    let two = package(&[COMPILE, ("make", BUILD.1), LINT, FMT, TEST]);
    let files = [file(PACKAGE, &base, &two, &base), added(CI, &new)];
    assert_found("two candidates", &files, CI, REMOVED);

    let base = package(&[BUILD, ("old", BUILD.1), LINT, FMT, TEST]);
    let one = package(&[COMPILE, LINT, FMT, TEST]);
    let files = [file(PACKAGE, &base, &one, &base), added(CI, &new)];
    assert_found("two lost", &files, CI, REMOVED);
}

#[test]
fn reports_every_form_of_step() {
    for run in [
        "npm run build",
        "npm run build # why",
        "\"npm run build\"",
        "'npm run build'",
        "npm run --silent build",
        "npm -s run build",
        "npm ci && npm run build",
        "npm ci; npm run build | tee log",
        "npm run build 2>&1 | tee log",
        "NODE_ENV=${{ matrix.env }} npm run build",
        "npm run build -- --if-present $X",
        "\"npm run 'build'\"",
        "|\n          npm ci\n\n          # then\n          npm run build",
        "|-\n          npm ci &&\n          npm run build",
        "|\n          V=$(node -p 'f(1)')\n          npm run \\\n            build",
        ">-\n          npm ci &&\n          npm run\n          build",
        ">\n          npm ci\n\n          npm run build",
        "npm run build\n        shell: bash",
        "npm run build\n        continue-on-error: false",
        "npm run build\n        working-directory: ./",
    ] {
        assert_found(run, &with_run(run), CI, RENAMED);
    }
}

#[test]
fn reports_every_layout_of_a_workflow() {
    let text = flow(&step("npm run build"));
    let same_indent = text
        .replace("      - ", "    - ")
        .replace("[push]", "\n  push:\n    branches:\n    - main");
    let named = flow("      -\n        name: Build it\n        run: npm run build\n");
    for (name, text) in [
        ("same indent", same_indent),
        ("lone dash", named),
        ("document start", format!("---\n# CI\n{text}")),
        ("no final newline", text.trim_end().to_string()),
        (
            "two jobs",
            format!("{text}  z:\n    runs-on: x\n    steps:\n      - run: ls\n"),
        ),
    ] {
        assert_found(name, &with_flow(&text), CI, RENAMED);
    }
    let mut files = with_flow(&text);
    for f in &mut files {
        for text in [&mut f.base, &mut f.remover, &mut f.adder] {
            *text = text.replace('\n', "\r\n");
        }
    }
    assert_found("CRLF", &files, CI, RENAMED);
}

#[test]
fn reports_every_runner() {
    for runner in ["npm", "pnpm", "yarn"] {
        let message = RENAMED.replace("npm run", &format!("{runner} run"));
        let files = with_run(&format!("{runner} run build"));
        assert_found(runner, &files, CI, &message);
    }
    // Bun also runs files, so the repository must say that there are none.
    let message = RENAMED.replace("npm run", "bun run");
    let files = with_run("bun run build");
    assert_one("bun", run_in(&files, &[]), CI, &message);
    let other = [
        "src/build.ts",
        "build.json",
        "build.sh",
        "build/x.ts",
        "build.d.ts",
    ];
    assert_one("other files", run_in(&files, &other), CI, &message);
    for (_, found) in run_with("no repository", &files, check_merge) {
        assert_eq!(found, [], "no repository");
    }
}

/// The findings in a repository that also has `paths`.
fn run_in(files: &[File], paths: &[&str]) -> [(MergeSide, Vec<Finding>); 2] {
    run_with("repository", files, |versions| {
        let repo = Repo {
            paths: paths.iter().map(|p| p.to_string()).collect(),
            ..Repo::default()
        };
        check_merge_in(versions, &repo)
    })
}

#[test]
fn quiet_when_bun_may_run_a_file() {
    let quiet = |name: &str, files: &[File], paths: &[&str]| {
        for (remover, found) in run_in(files, paths) {
            assert_eq!(found, [], "{name}, {remover:?} removes");
        }
    };
    let step_of = |name: &str| flow(&step(&format!("bun run {name}")));
    // The script's command names the file, or it doesn't.
    for command in [
        "bun build.ts",
        "bun run build.ts",
        "bun ./build.ts",
        "tsc -p .",
    ] {
        let base = package(&[("build", command), LINT, FMT, TEST]);
        for scripts in [
            &[("compile", command), LINT, FMT, TEST][..],
            &[LINT, FMT, TEST],
        ] {
            let lost = file(PACKAGE, &base, &package(scripts), &base);
            let files = [lost, added(CI, &step_of("build"))];
            quiet(command, &files, &["build.ts"]);
        }
    }
    let files = with_run("bun run build");
    for ext in ["ts", "tsx", "js", "jsx", "mjs", "cjs", "mts", "cts"] {
        for path in [format!("build.{ext}"), format!("build/index.{ext}")] {
            quiet(&path, &files, &[&path]);
        }
    }
    for path in ["build", "build/package.json"] {
        quiet(path, &files, &[path]);
    }

    // The use is in another script.
    let base = package(&[BUILD, LINT, FMT, TEST]);
    let test = ("test", "bun run build && vitest");
    let adder = package(&[BUILD, LINT, FMT, test]);
    let own = [file(
        PACKAGE,
        &base,
        &package(&[COMPILE, LINT, FMT, TEST]),
        &adder,
    )];
    quiet("another script", &own, &["build.ts"]);
    let message = RENAMED
        .replace("npm run", "bun run")
        .replace("job `ci`", "script `test`");
    assert_one("another script", run_in(&own, &[]), PACKAGE, &message);

    // The file is beside the package.json that lost the script.
    let app = "packages/app/package.json";
    let text = format!(
        "{}        working-directory: packages/app\n",
        step_of("build")
    );
    let nested = [renamed_at(app), added(CI, &text)];
    quiet("nested", &nested, &["packages/app/build.ts"]);
    let message = RENAMED
        .replace("npm run", "bun run")
        .replace("package.json", app);
    assert_one("nested", run_in(&nested, &["build.ts"]), CI, &message);

    // Names that can stand for other files, and paths that can't be read.
    for name in ["build.js", "./build"] {
        let base = package(&[(name, "tsc -p ."), LINT, FMT]);
        let lost = file(PACKAGE, &base, &package(&[LINT, FMT]), &base);
        quiet(name, &[lost, added(CI, &step_of(name))], &[]);
    }
    let spaced = text.replace("packages/app", "my app");
    let files = [renamed_at("my app/package.json"), added(CI, &spaced)];
    quiet("a space in the path", &files, &[]);
}

/// A file of the merge counts as the merge leaves it.
#[test]
fn bun_files_of_the_merge() {
    let message = RENAMED.replace("npm run", "bun run");
    let source = "console.log(1)\n";
    let with = |f: File| {
        let mut files = with_run("bun run build");
        files.push(f);
        files
    };
    for (name, f) in [
        ("the adder adds it", added("build.ts", source)),
        ("the remover adds it", file("build.ts", "", source, "")),
        (
            "a side changes it",
            file("build.ts", source, source, "console.log(2)\n"),
        ),
    ] {
        for (_, found) in run_in(&with(f), &[]) {
            assert_eq!(found, [], "{name}");
        }
    }
    let deleted = with(file("build.ts", source, "", source));
    assert_one("deleted", run_in(&deleted, &["build.ts"]), CI, &message);
}

/// An `npm run` beside a `bun run` that finds a file is still reported, and
/// only a lost script that Bun runs costs a read.
#[test]
fn bun_files_do_not_hide_or_cost_other_uses() {
    let both = format!("{}{}", step("bun run build"), step("npm run build"));
    let runs = run_in(&with_flow(&flow(&both)), &["build.ts"]);
    assert_one("npm too", runs, CI, RENAMED);
    for (command, reads) in [
        ("npm run build", false),
        ("bun run lint", false),
        ("bun run build", true),
    ] {
        run_with(command, &with_run(command), |versions| {
            let repo = Repo::default();
            let found = check_merge_in(versions, &repo);
            let asked = repo.reads.borrow().iter().any(|p| p == "build.ts");
            assert_eq!(asked, reads, "{command}");
            found
        });
    }
}

#[test]
fn reports_a_step_in_the_directory_of_the_package() {
    let app = "packages/app/package.json";
    let message = RENAMED.replace("package.json", app);
    let run = step("npm run build");
    let defaults = "defaults:\n  run:\n    working-directory: packages/app\n";
    let of_job = "    defaults:\n      run:\n        working-directory: packages/app\n";
    for (name, text) in [
        (
            "step",
            flow(&format!(
                "{run}        working-directory: ./packages/app/\n"
            )),
        ),
        (
            "workflow",
            flow(&run).replace("jobs:", &format!("{defaults}jobs:")),
        ),
        (
            "job",
            flow(&run).replace("    steps:", &format!("{of_job}    steps:")),
        ),
    ] {
        assert_found(name, &[renamed_at(app), added(CI, &text)], CI, &message);
        assert_quiet(name, &with_flow(&text));
    }
    let files = [renamed_at(app), added(CI, &flow(&run))];
    assert_quiet("a step at the root", &files);
}

#[test]
fn reports_a_new_use_beside_one_the_remover_updated() {
    let [a, b] = ["npm run build", "npm run compile"].map(step);
    let rest = format!("{}{}{}", step("ls"), step("npm ci"), step("npm test"));
    let new = step("npm run build");
    let files = [
        renamed(),
        file(
            CI,
            &flow(&format!("{a}{rest}")),
            &flow(&format!("{b}{rest}")),
            &flow(&format!("{a}{rest}{new}")),
        ),
    ];
    assert_found("own use updated", &files, CI, RENAMED);
}

#[test]
fn one_finding_per_file() {
    let twice = flow(&format!("{0}{0}", step("npm run build")));
    assert_found("twice", &with_flow(&twice), CI, RENAMED);
}

#[test]
fn quiet_when_the_command_may_not_run_the_script_here() {
    for run in [
        // Another directory or package.
        "npm run build --prefix app",
        "npm run build --prefix=app",
        "npm --prefix app run build",
        "npm run --prefix app build",
        "npm run build -w app",
        "npm run -w app build",
        "npm run build --workspace=app",
        "npm run build --workspaces",
        "npm run build -ws",
        "pnpm --filter app run build",
        "pnpm run --filter app build",
        "pnpm run build --filter app",
        "pnpm -C app run build",
        "pnpm run -C app build",
        "pnpm run build -C app",
        "pnpm run build --dir app",
        "pnpm -r run build",
        "pnpm run build --recursive",
        "yarn --cwd app run build",
        "bun run --cwd app build",
        "npm_config_prefix=app npm run build",
        "export npm_config_if_present=true; npm run build",
        "cd app && npm run build",
        "|\n          cd app\n          npm run build",
        "pushd app; npm run build",
        "(cd app; npm run build)",
        "{ cd app; npm run build; }",
        // It may be missing.
        "npm run build --if-present",
        "npm run --if-present build",
        "npm run build || true",
        "npm run compile || npm run build",
        "npm run build && ls || true",
        "|\n          set +e\n          npm run build",
        "|\n          if [ -f x ]; then\n          npm run build\n          fi",
        "\"[ -f x ] && npm run build\"",
        "test -f x && npm run build",
        // Another name, or no use at all.
        "npm run $X",
        "npm run ${{ matrix.script }}",
        "npm run build${{ matrix.suffix }}",
        "npm run build $FLAGS",
        "npm run build:all",
        "npm build",
        "bun build",
        // The new forms, elsewhere or allowed to fail.
        "yarn --cwd app build",
        "yarn build --cwd app",
        "yarn workspace app build",
        "yarn build || true",
        "cd app && yarn build",
        "yarn build:all",
        "echo yarn build",
        "pnpm --filter app build",
        "pnpm build --filter app",
        "pnpm -C app build",
        "pnpm -r build",
        "pnpm build --if-present",
        "pnpm --if-present build",
        "npm run-script build --prefix app",
        "npm run-script build --if-present",
        "npm run-script build -w app",
        "echo npm run build",
        "echo \"npm run build\"",
        "ls # npm run build",
        "|\n          # npm run build\n          ls",
        "|\n          cat <<X\n          npm run build\n          X",
        "|\n          echo 'usage:\n          npm run build\n          '",
        "|\n          echo 'npm\n          npm run build",
        "\"npm run build\\n\"",
        // The step's settings.
        "npm run build\n        continue-on-error: true",
        "npm run build\n        shell: cmd",
        "npm run build\n        working-directory: app",
        "npm run build\n        working-directory: ${{ matrix.dir }}",
        "npm run build\n        working-directory: ../x",
        "npm run build\n        working-directory: /tmp",
        "npm run build\n        env:\n          npm_config_if_present: true",
        // Not certain to be YAML that means this.
        "npm run build\n          --if-present",
        "\"npm run build",
        "'npm run build' x",
        "*build\n      - run: npm run build",
        "npm run build\n        run: npm run build",
        "npm run build\n\tx: y",
        // The files of an earlier or later step.
        "npm run build\n      - run: git checkout v1",
        "npm pkg set scripts.build=x\n      - run: npm run build",
        "npm run build\n      - uses: actions/checkout@v4\n        with:\n          path: x",
        "npm run build\n      - uses: actions/checkout@v4\n        with:\n          repository: a/b",
        "npm run build\n      - uses: actions/checkout@v4\n        with:\n          ref: v1",
    ] {
        assert_quiet(run, &with_run(run));
    }
}

#[test]
fn quiet_when_the_workflow_says_otherwise() {
    let text = flow(&step("npm run build"));
    let job = |more: &str| text.replace("    steps:", &format!("{more}    steps:"));
    let top = |more: &str| text.replace("jobs:", &format!("{more}jobs:"));
    for (name, text) in [
        ("job directory", job("    defaults:\n      run:\n        working-directory: app\n")),
        ("workflow directory", top("defaults:\n  run:\n    working-directory: app\n")),
        ("templated directory", top("defaults:\n  run:\n    working-directory: ${{ x }}\n")),
        ("inline defaults", top("defaults: { run: { working-directory: app } }\n")),
        ("workflow shell", top("defaults:\n  run:\n    shell: cmd\n")),
        ("job may fail", job("    continue-on-error: ${{ matrix.x }}\n")),
        ("reusable", text.replace("[push]", "\n  workflow_call:")),
        ("template", format!("# {{% if x %}}\n{text}")),
        ("templated job", text.replace("  ci:", "  \"{{ name }}\":")),
        ("inline step", flow("      - { run: npm run build }\n")),
        (
            "text of another key",
            flow("      - uses: a/b@v1\n        with:\n          script: |\n            - run: npm run build\n"),
        ),
        (
            "a list that is not steps",
            "on: push\njobs:\n  ci:\n    x:\n      - run: npm run build\n".to_string(),
        ),
    ] {
        assert_quiet(name, &with_flow(&text));
    }
    let new = flow(&step("npm run build"));
    for path in [
        "ci.yml",
        ".github/workflows/x/ci.yml",
        "app/.github/workflows/ci.yml",
    ] {
        assert_quiet(path, &[renamed(), added(path, &new)]);
    }
}

#[test]
fn quiet_when_yarn_or_bun_may_start_a_binary() {
    let deps = |name: &str| format!("  \"devDependencies\": {{\n    \"{name}\": \"1\"\n  }},\n");
    for (lost, command, dep) in [
        ("vitest", "node t.js", "vitest"),
        ("cli", "node t.js", "@x/cli"),
        ("tsc", "tsc -p .", "typescript"),
        ("build", "vite build", "vite"),
    ] {
        let with = |scripts: &[(&str, &str)]| package_with(scripts, &deps(dep));
        let base = with(&[(lost, command), LINT, FMT]);
        let package = file(PACKAGE, &base, &with(&[LINT, FMT]), &base);
        for runner in ["yarn run", "bun run", "yarn", "pnpm"] {
            let text = flow(&step(&format!("{runner} {lost}")));
            assert_quiet(runner, &[package.clone(), added(CI, &text)]);
        }
        for runner in ["npm run", "npm run-script", "pnpm run"] {
            let text = flow(&step(&format!("{runner} {lost}")));
            for (_, found) in run(lost, &[package.clone(), added(CI, &text)]) {
                assert_eq!(found.len(), 1, "{runner} {lost}");
            }
        }
    }
    // The package's own binary: by its key, or by the package's name (`x`).
    for (lost, bin) in [
        ("tool", "  \"bin\": { \"tool\": \"t.js\" },\n"),
        ("x", "  \"bin\": \"t.js\",\n"),
    ] {
        for (more, count) in [(bin, 0), ("", 1)] {
            let base = package_with(&[(lost, "node t.js"), LINT, FMT], more);
            let package = file(PACKAGE, &base, &package_with(&[LINT, FMT], more), &base);
            for runner in ["yarn run", "yarn", "pnpm"] {
                let text = flow(&step(&format!("{runner} {lost}")));
                for (_, found) in run(lost, &[package.clone(), added(CI, &text)]) {
                    assert_eq!(found.len(), count, "{runner} {lost}, {more:?}");
                }
            }
        }
    }
}

/// Yarn finds a script with a colon in its name in any workspace.
#[test]
fn yarn_names_with_a_colon() {
    let lost_in = |path: &str, more: &str| {
        let base = package_with(&[("a:b", "node t.js"), LINT, FMT], more);
        file(path, &base, &package_with(&[LINT, FMT], more), &base)
    };
    let workspaces = "  \"workspaces\": [\"packages/*\"],\n";
    for run_it in ["yarn run a:b", "yarn a:b"] {
        let text = flow(&step(run_it));
        let files = [lost_in(PACKAGE, workspaces), added(CI, &text)];
        assert_quiet("a script of any workspace", &files);

        let nested = format!("{text}        working-directory: packages/app\n");
        let files = [
            lost_in("packages/app/package.json", ""),
            added(CI, &nested),
        ];
        assert_quiet("a package that may be a workspace", &files);

        let files = [lost_in(PACKAGE, ""), added(CI, &text)];
        let message = REMOVED
            .replace("npm run build", run_it)
            .replace("`build`", "`a:b`");
        assert_symbol(run_it, run(run_it, &files), CI, "a:b", &message);
    }
}

/// The two cases of bead yonk-1lp83.59, as they are there.
#[test]
fn reports_the_cases_of_the_bead() {
    let package = |script: &str| {
        format!(
            "{{\n  \"scripts\": {{\n    \"{script}\": \"tsc\",\n    \"test\": \"jest\"\n  }}\n}}\n"
        )
    };
    for (old, new, install, command) in [
        ("build", "compile", "npm ci", "npm run-script build"),
        (
            "build:web",
            "compile:web",
            "yarn install",
            "yarn build:web",
        ),
    ] {
        let base = format!(
            "on: push\njobs:\n  a:\n    runs-on: ubuntu-latest\n    steps:\n{}",
            step(install)
        );
        let path = ".github/workflows/c.yml";
        let files = [
            file(PACKAGE, &package(old), &package(new), &package(old)),
            file("x.sh", "echo\n", "echo\n", "echo\n"),
            file(path, &base, &base, &format!("{base}{}", step(command))),
        ];
        let message = format!(
            "{{R}} renamed the script `{old}` to `{new}` in package.json, but {{A}} added `{command}` to the job `a`"
        );
        assert_symbol(command, run(command, &files), path, old, &message);
    }
}

#[test]
fn reports_run_script_and_shorthand() {
    for (run, named) in [
        ("npm run-script build", "npm run-script build"),
        ("npm run-script --silent build", "npm run-script build"),
        ("npm run-script build -- --if-present", "npm run-script build"),
        ("yarn build", "yarn build"),
        ("yarn -s build", "yarn build"),
        ("yarn install && yarn build", "yarn build"),
        ("yarn build --mode x", "yarn build"),
        ("pnpm build", "pnpm build"),
        ("pnpm install; pnpm build", "pnpm build"),
    ] {
        let message = RENAMED.replace("npm run build", named);
        assert_found(run, &with_run(run), CI, &message);
    }

    let base = package(&[BUILD, LINT, FMT, TEST]);
    let gone = package(&[COMPILE, LINT, FMT, TEST]);
    for command in ["npm run-script build", "yarn build", "pnpm build"] {
        let test = format!("{command} && vitest");
        let adder = package(&[BUILD, LINT, FMT, ("test", &test)]);
        let message = RENAMED
            .replace("npm run build", command)
            .replace("job `ci`", "script `test`");
        let files = [file(PACKAGE, &base, &gone, &adder)];
        assert_found(command, &files, PACKAGE, &message);
    }
}

/// `yarn test` and `yarn deploy` run scripts, `pnpm test` and `pnpm deploy`
/// are pnpm's own commands.
#[test]
fn shorthand_of_a_built_in_command() {
    for (runner, name, reported) in [
        ("yarn", "install", false),
        ("yarn", "version", false),
        ("yarn", "test", true),
        ("yarn", "deploy", true),
        ("pnpm", "install", false),
        ("pnpm", "test", false),
        ("pnpm", "deploy", false),
        ("pnpm", "publish", false),
        ("pnpm", "view", false),
    ] {
        let command = format!("{runner} {name}");
        let base = package(&[(name, "node t.js"), LINT, FMT]);
        let files = [
            file(PACKAGE, &base, &package(&[LINT, FMT]), &base),
            added(CI, &flow(&step(&command))),
        ];
        if reported {
            let message = REMOVED
                .replace("npm run build", &command)
                .replace("`build`", &format!("`{name}`"));
            assert_symbol(&command, run(&command, &files), CI, name, &message);
        } else {
            assert_quiet(&command, &files);
        }
    }
    // Another script is lost; these still exist, or are no scripts.
    for command in ["pnpm test", "yarn test", "yarn install", "pnpm install"] {
        assert_quiet(command, &with_run(command));
    }
}

#[test]
fn quiet_when_a_new_form_is_not_a_new_use() {
    let base = package(&[BUILD, LINT, FMT, TEST]);
    let gone = package(&[COMPILE, LINT, FMT, TEST]);
    for command in ["npm run-script build", "yarn build", "pnpm build"] {
        let new = flow(&step(command));
        let files = [file(PACKAGE, &base, &gone, &base), file(CI, "", &new, "")];
        assert_quiet("both changes on one side", &files);

        let old = file(CI, &new, &new, &format!("# CI\n{new}"));
        assert_quiet("the use is in base", &[renamed(), old]);

        let other = ".github/workflows/other.yml";
        let changed = format!("# changed\n{new}");
        let files = [
            renamed(),
            added(CI, &new),
            file(other, &new, &changed, &new),
        ];
        assert_quiet("the remover still uses it", &files);

        for before in ["npm run build", "yarn run build", "pnpm run build"] {
            let old = flow(&step(before));
            let files = [renamed(), file(CI, &old, &old, &new)];
            assert_quiet(&format!("{before} became {command}"), &files);
        }
    }
}

#[test]
fn quiet_when_npm_has_a_fallback() {
    for name in ["start", "restart", "env"] {
        let base = package(&[(name, "node t.js"), LINT, FMT]);
        let files = [
            file(PACKAGE, &base, &package(&[LINT, FMT]), &base),
            added(CI, &flow(&step(&format!("npm run {name}")))),
        ];
        assert_quiet(name, &files);
    }
}

#[test]
fn quiet_when_the_script_is_not_lost_or_the_use_is_not_new() {
    let new = flow(&step("npm run build"));
    let base = package(&[BUILD, LINT, FMT, TEST]);
    let gone = package(&[LINT, FMT, TEST]);

    let mut kept = renamed();
    kept.merged = Some(base.clone());
    assert_quiet("the merge still has it", &[kept, added(CI, &new)]);

    let changed = package(&[("build", "tsc -b"), LINT, FMT, TEST]);
    let files = [file(PACKAGE, &base, &changed, &base), added(CI, &new)];
    assert_quiet("only its command changed", &files);

    let old = file(CI, &new, &new, &format!("# CI\n{new}"));
    assert_quiet("the use is in base", &[renamed(), old]);

    let moved = new.replace("npm run build", "pnpm run build");
    assert_quiet("another runner", &[renamed(), file(CI, &new, &new, &moved)]);

    let files = [file(PACKAGE, &base, &gone, &base), file(CI, "", &new, "")];
    assert_quiet("both changes on one side", &files);
    let files = [file(PACKAGE, &base, &base, &gone), added(CI, &new)];
    assert_quiet("both changes on the other side", &files);

    let files = [file(PACKAGE, &gone, &gone, &gone), added(CI, &new)];
    assert_quiet("never there", &files);
    let files = [file(PACKAGE, &base, &gone, &gone), added(CI, &new)];
    assert_quiet("both removed it", &files);

    let mut resolved = added(CI, &new);
    resolved.merged = Some(flow(&step("npm run compile")));
    assert_quiet("the merge fixed the use", &[renamed(), resolved]);
}

#[test]
fn quiet_when_the_remover_still_uses_the_script() {
    let new = flow(&step("npm run build"));
    let other = ".github/workflows/other.yml";
    let changed = format!("# changed\n{new}");
    let files = [
        renamed(),
        added(CI, &new),
        file(other, &new, &changed, &new),
    ];
    assert_quiet("in a workflow only it changed", &files);

    let test = ("test", "npm run build && vitest");
    let base = package(&[BUILD, LINT, FMT, test]);
    let after = package(&[COMPILE, LINT, FMT, test]);
    let files = [file(PACKAGE, &base, &after, &base), added(CI, &new)];
    assert_quiet("in its package.json", &files);
}

#[test]
fn quiet_when_a_script_exports_npm_settings() {
    let test = ("test", "export npm_config_if_present=true; npm run build");
    let base = package(&[BUILD, LINT, FMT, TEST]);
    let adder = package(&[BUILD, LINT, FMT, test]);
    let files = [file(
        PACKAGE,
        &base,
        &package(&[COMPILE, LINT, FMT, TEST]),
        &adder,
    )];
    assert_quiet("exported --if-present", &files);
}

#[test]
fn quiet_when_a_version_cannot_be_read() {
    let new = flow(&step("npm run build"));
    let marked = |text: &str| format!("<<<<<<< ours\n{text}=======\n>>>>>>> theirs\n");
    for (name, text) in [
        ("conflict markers", marked("{}\n")),
        ("invalid JSON", "{ \"scripts\": {} // none\n}\n".to_string()),
        ("scripts is a list", "{ \"scripts\": [] }\n".to_string()),
        ("no package.json", String::new()),
    ] {
        let mut package = renamed();
        package.merged = Some(text);
        assert_quiet(name, &[package, added(CI, &new)]);
    }
    let mut workflow = added(CI, &new);
    workflow.merged = Some(marked(&new));
    assert_quiet("a conflict in the workflow", &[renamed(), workflow]);
    let big = format!("{new}#{}\n", "x".repeat(1024 * 1024));
    assert_quiet("an oversized workflow", &with_flow(&big));

    // A command that is not text is a script all the same.
    let base = package(&[BUILD, LINT, FMT]);
    let kept = base.replace("\"tsc -p .\"", "1");
    let files = [file(PACKAGE, &base, &kept, &base), added(CI, &new)];
    assert_quiet("a number", &files);
}

/// `run` itself asserts that no workflow or `package.json` is asked for.
#[test]
fn quiet_without_a_lost_script() {
    let base = package(&[BUILD, LINT, FMT]);
    let more = package(&[BUILD, LINT, FMT, TEST]);
    for text in [flow(&step("npm run build")), "jobs: [\n\t'".to_string()] {
        assert_quiet("no package.json", &[added(CI, &text)]);
        let files = [file(PACKAGE, &base, &more, &base), added(CI, &text)];
        assert_quiet("a script was added", &files);
    }
    assert_quiet(
        "a malformed workflow",
        &with_flow("jobs: [\n\t'npm run build"),
    );
}

/// Every cut of the example files, so that no unfinished text panics.
#[test]
fn never_panics() {
    let run =
        "|\n          é=\"$(x 'ü')\" npm run build && `y` ${{ z }} # ñ\n          npm run build\\";
    let text = flow(&format!("{}{}", step(run), step("\"é\\\" npm run build\"")));
    let scripts = package(&[BUILD, LINT, ("é", "npm run build 'ü' \\\\")]);
    let gone = package(&[LINT, ("é", "ü")]);
    let check = |package: &str, workflow: &str| {
        let version = |path, base, ours, theirs, merged| FileVersions {
            path,
            base,
            ours,
            theirs,
            merged,
        };
        check_merge(&[
            version(PACKAGE, &scripts, &gone, package, &gone),
            version(CI, "", "", workflow, workflow),
        ]);
    };
    for (i, _) in text.char_indices() {
        check(&scripts, &text[..i]);
    }
    for (i, _) in scripts.char_indices() {
        check(&scripts[..i], &text);
    }
    // Every cut of a command, in a workflow and a script that are complete.
    let command = "é=\"$(x 'ü' \\\" \\\\)\" npm run build && yarn é; pnpm build && `y` ${{ z }} ${a} 2>&1 | 'ñ' \\é";
    for (i, _) in command.char_indices() {
        let cut = &command[..i];
        let json = serde_json::to_string(cut).unwrap();
        let adder = scripts.replace("\"eslint .\"", &json);
        check(&adder, &flow(&step(&format!("|\n          {cut}"))));
    }
}
