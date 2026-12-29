//! A new `concurrently "npm run build"`, whose script the other side renamed or
//! removed in `package.json` (bead yonk-1lp83.238). Every case runs with the
//! removal on either side.
use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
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
}

fn file(path: &str, base: &str, remover: &str, adder: &str) -> File {
    let [base, remover, adder] = [base, remover, adder].map(str::to_string);
    File {
        path: path.to_string(),
        base,
        remover,
        adder,
    }
}

/// A file only the adding side has.
fn added(path: &str, text: &str) -> File {
    file(path, "", "", text)
}

/// A `package.json` with these scripts, far enough apart to merge.
fn package(scripts: &[(&str, &str)]) -> String {
    let lines: Vec<String> = scripts
        .iter()
        .map(|(name, command)| format!("    \"{name}\": {}", serde_json::json!(command)))
        .collect();
    format!(
        "{{
  \"name\": \"x\",
  \"scripts\": {{
{}
  }}
}}
",
        lines.join(",
")
    )
}

const BUILD: (&str, &str) = ("build", "tsc -p .");
const COMPILE: (&str, &str) = ("compile", "tsc -p .");
const LINT: (&str, &str) = ("lint", "eslint .");
const FMT: (&str, &str) = ("fmt", "prettier .");
const TEST: (&str, &str) = ("test", "vitest");

/// `package.json`, whose `build` the remover renames.
fn renamed() -> File {
    let base = package(&[BUILD, LINT, FMT, TEST]);
    let gone = package(&[COMPILE, LINT, FMT, TEST]);
    file(PACKAGE, &base, &gone, &base)
}

/// The rename, and `test` changed to `command` by the adder.
fn with_script(command: &str) -> Vec<File> {
    let mut package_json = renamed();
    package_json.adder = package(&[BUILD, LINT, FMT, ("test", command)]);
    vec![package_json]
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

/// A step with `run` as a block, so that YAML changes nothing in it.
fn block(run: &str) -> String {
    step(&format!("|\n          {run}"))
}

fn with_run(run: &str) -> Vec<File> {
    vec![renamed(), added(CI, &flow(&block(run)))]
}

/// The findings with the removing side as ours, then as theirs.
fn run(
    name: &str,
    files: &[File],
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
        (remover, check_merge(&versions))
    })
}

/// Exactly one finding in `path` in both side orders. `{R}` and `{A}` in
/// `message` are the removing and the adding side. `yonk check` exits 2 for
/// every kind but `BothEdited`.
fn assert_found(name: &str, files: &[File], path: &str, message: &str) {
    for (remover, found) in run(name, files) {
        let (r, a) = match remover {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: "build".to_string(),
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

/// Quiet as a workflow step and as a script of `package.json`.
fn assert_all_quiet(commands: &[&str]) {
    for command in commands {
        assert_quiet(command, &with_run(command));
        assert_quiet(command, &with_script(command));
    }
}

const RENAMED: &str = "{R} renamed the script `build` to `compile` in package.json, but {A} added `npm run build` to the job `ci`";
const QUOTED: &str = r#"concurrently "npm run build" "npm run lint""#;

/// The case of the bead, as it is there, and with the script removed.
#[test]
fn reports_the_case_of_the_bead() {
    let package = |first: &str| {
        format!(
            r#"{{
  "name": "x",
  "private": true,
  "scripts": {{
{first}    "lint": "echo l",
    "test": "echo t"
  }},
  "devDependencies": {{
    "npm-run-all": "4.1.5"
  }}
}}
"#
        )
    };
    let base = package("    \"build\": \"echo b\",\n");
    let path = ".github/workflows/w.yml";
    let old = "on: push\njobs:\n  a:\n    runs-on: ubuntu-latest\n    steps:\n      - run: echo hi\n";
    let new = format!("{old}{}", step(&format!("npx {QUOTED}")));
    for (gone, change) in [
        (
            "    \"compile\": \"echo b\",\n",
            "renamed the script `build` to `compile` in",
        ),
        ("", "removed the script `build` from"),
    ] {
        let files = [
            file(PACKAGE, &base, &package(gone), &base),
            file(path, old, old, &new),
        ];
        let message =
            format!("{{R}} {change} package.json, but {{A}} added `npm run build` to the job `a`");
        assert_found(change, &files, path, &message);
    }
}

#[test]
fn reports_every_form() {
    for command in [
        QUOTED,
        r#"npx concurrently "npm run build" "npm run lint""#,
        r#"npx -y concurrently "npm run lint" "npm run build""#,
        r#"npx --yes concurrently@9 "npm run build""#,
        "concurrently 'npm run build' 'npm run lint'",
        r#"concurrently -k -n a,b -c "red,blue" "npm run build" "npm run lint""#,
        r#"concurrently --names=a,b "npm run build" "npm run lint""#,
        r#"concurrently "npm run build" "npm run lint" --kill-others-on-fail"#,
        r#"concurrently "npm run lint && npm run build""#,
        r#"concurrently "PORT=1 npm run build""#,
        r#"NODE_ENV=x concurrently "npm run build""#,
        r#"npm ci && concurrently "npm run build""#,
        // This `cd` is only for its own command.
        r#"concurrently "cd app && ls" "npm run build""#,
    ] {
        assert_found(command, &with_run(command), CI, RENAMED);
        let message = RENAMED.replace("job `ci`", "script `test`");
        assert_found(command, &with_script(command), PACKAGE, &message);
    }
    let command = r#"concurrently "npm run-script build""#;
    let message = RENAMED.replace("npm run build", "npm run-script build");
    assert_found(command, &with_run(command), CI, &message);
}

#[test]
fn quiet_for_a_wildcard() {
    assert_all_quiet(&[
        r#"concurrently "npm:build*""#,
        r#"concurrently "npm run build*""#,
        r#"concurrently "npm:build""#,
    ]);
}

#[test]
fn quiet_for_a_variable() {
    assert_all_quiet(&[
        r#"concurrently "npm run $X""#,
        r#"concurrently "npm run build $X""#,
        r#"concurrently 'npm run build $X'"#,
        r#"concurrently "$X npm run build""#,
        r#"concurrently $FLAGS "npm run build""#,
        r#"concurrently "npm run build" "`cat x`""#,
        r#"concurrently "npm run build${{ matrix.x }}""#,
    ]);
}

#[test]
fn quiet_after_cd() {
    assert_all_quiet(&[
        r#"concurrently "cd app && npm run build""#,
        r#"cd app && concurrently "npm run build""#,
    ]);
}

#[test]
fn quiet_in_another_directory() {
    assert_all_quiet(&[
        r#"concurrently "npm --prefix app run build""#,
        r#"concurrently "npm run build --prefix app""#,
        r#"concurrently "npm run build -w app""#,
    ]);
    let text = flow(&format!(
        "{}        working-directory: app\n",
        step(QUOTED)
    ));
    assert_quiet("working-directory", &[renamed(), added(CI, &text)]);
}

#[test]
fn quiet_for_another_program() {
    assert_all_quiet(&[
        r#"echo "npm run build""#,
        r#"echo concurrently "npm run build""#,
        r#"npm-run-all "npm run build""#,
        r#"sh -c "npm run build""#,
        r#"start-server-and-test "npm run build" 3000 "npm run lint""#,
        r#"wait-on x "npm run build""#,
        r#"npx wait-on x "npm run build""#,
        r#"npx concurrently-x "npm run build""#,
    ]);
}

#[test]
fn quiet_in_doubt() {
    assert_all_quiet(&[
        // Options that change what runs, or what counts as a failure.
        r#"concurrently -s first "npm run build" "npm run lint""#,
        r#"concurrently "npm run build" "npm run lint" --success=last"#,
        r#"concurrently --teardown "npm run build" "npm run lint""#,
        r#"concurrently -P "npm run build" -- x"#,
        r#"concurrently "npm run build" -- x"#,
        r#"concurrently --unknown "npm run build""#,
        r#"concurrently --raw=false "npm run build""#,
        // The value of an option is no command.
        r#"concurrently -n "npm run build" "npm run lint""#,
        r#"concurrently --names="npm run build" "npm run lint""#,
        r#"concurrently "npm run build" -n"#,
        r#"concurrently -n -s "npm run build""#,
        // The failure may be meant or hidden.
        r#"concurrently "npm run build" || true"#,
        r#"concurrently "npm run build || true""#,
        r#"concurrently "npm run build; true""#,
        r#"concurrently "npm run build &""#,
        r#"concurrently "npm run build | cat""#,
        r#"concurrently "npm run build --if-present""#,
        r#"CONCURRENTLY_SUCCESS=first concurrently "npm run build""#,
        // Not one quoted `npm run`.
        "concurrently npm run build",
        r#"concurrently "yarn build""#,
        r#"concurrently "echo npm run build""#,
        r#"concurrently "(npm run build)""#,
        r#"concurrently "npm run build"#,
        r#"concurrently "npm run 'build""#,
    ]);
    let text = flow(&format!(
        "{}        env:\n          CONCURRENTLY_SUCCESS: first\n",
        step(QUOTED)
    ));
    assert_quiet("env", &[renamed(), added(CI, &text)]);
}

#[test]
fn quiet_when_not_new() {
    let new = flow(&step(QUOTED));
    let base = package(&[BUILD, LINT, FMT, TEST]);
    let gone = package(&[COMPILE, LINT, FMT, TEST]);

    let files = [file(PACKAGE, &base, &gone, &base), file(CI, "", &new, "")];
    assert_quiet("both changes on one side", &files);
    let files = [
        file(PACKAGE, &base, &base, &gone),
        file(CI, "", "", &new),
    ];
    assert_quiet("both changes on the other side", &files);

    let old = file(CI, &new, &new, &format!("# CI\n{new}"));
    assert_quiet("the use is in base", &[renamed(), old]);

    let other = ".github/workflows/other.yml";
    let files = [
        renamed(),
        added(CI, &new),
        file(other, &new, &format!("# changed\n{new}"), &new),
    ];
    assert_quiet("the remover still uses it", &files);

    let before = flow(&step("npm run build"));
    let files = [renamed(), file(CI, &before, &before, &new)];
    assert_quiet("npm run build became concurrently", &files);
}

/// Any prefix of a command is read without a panic.
#[test]
fn never_panics() {
    let command = r#"npx -y concurrently@9 -n "é,b" --names=é "é=1 npm run build -- 'é' \\ \"é\"" 'npm run lint' -c é"#;
    for (at, _) in command.char_indices() {
        let cut = &command[..at];
        run(cut, &with_run(cut));
        run(cut, &with_script(cut));
    }
}
