//! Bead yonk-1lp83.227: one side renames or removes a feature in the
//! `Cargo.toml` at the root, the other adds a workflow step
//! `cargo build --features fast` or the feature list `full = ["fast"]`. The
//! merge is clean and cargo stops. Every case runs with the removal on either
//! side.

use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};

const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

const MANIFEST: &str = "Cargo.toml";
const FLOW: &str = ".github/workflows/w.yml";

const PACKAGE: &str = "[package]\nname = \"m\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n";
const FAST: &str = "[features]\nfast = []\nz = []\n";
const SPEED: &str = "[features]\nspeed = []\nz = []\n";
const HEAD: &str = "on: push\njobs:\n  a:\n    runs-on: ubuntu-latest\n    steps:\n";
const HI: &str = "      - run: echo hi\n";
const BUILD: &str = "      - run: cargo build --features fast\n";

const RENAMED: &str = "{R} renamed the feature `fast` to `speed` in Cargo.toml, \
    but {A} added `cargo build --features fast` to the job `a` (line 7)";
const LISTED: &str = "{R} renamed the feature `fast` to `speed` in Cargo.toml, \
    but {A} added it to the feature `full`";

/// One file: its path, and its base, removing and adding version.
type Case = (&'static str, [String; 3]);

fn file(path: &'static str, texts: [&str; 3]) -> Case {
    (path, texts.map(String::from))
}

/// The root manifest, each version with the package above it.
fn manifest(texts: [&str; 3]) -> Case {
    (MANIFEST, texts.map(|t| format!("{PACKAGE}{t}")))
}

fn renamed() -> Case {
    manifest([FAST, SPEED, FAST])
}

/// The bead's manifest with `more` at the end of each version.
fn renamed_with(more: &str) -> Case {
    let texts = [FAST, SPEED, FAST].map(|t| format!("{t}\n{more}"));
    manifest(texts.each_ref().map(String::as_str))
}

/// A workflow whose adding side has `added` at its end.
fn flow(added: &str) -> Case {
    let base = format!("{HEAD}{HI}");
    file(FLOW, [&base, &base, &format!("{base}{added}")])
}

fn step(run: &str) -> Case {
    flow(&format!("      - run: {run}\n"))
}

fn script(lines: &[&str]) -> Case {
    let body: String = lines.iter().map(|l| format!("          {l}\n")).collect();
    flow(&format!("      - run: |\n{body}"))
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

fn found(cases: &[Case], side: MergeSide) -> Vec<Finding> {
    let texts: Vec<String> = cases.iter().map(|(_, c)| merged(c, side)).collect();
    let files: Vec<FileVersions> = cases
        .iter()
        .zip(&texts)
        .map(|((path, [base, removing, adding]), text)| {
            versions(path, [base, removing, adding, text], side)
        })
        .collect();
    check_merge(&files)
}

/// Exactly one finding, for `fast` in the file `path`, in both side orders.
/// `message` has `{R}` and `{A}` for the removing and the adding side.
fn reports_in(path: &str, name: &str, cases: &[Case], message: &str) {
    for side in SIDES {
        let (r, a) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: "fast".to_string(),
            side: Some(side),
            message: message.replace("{R}", r).replace("{A}", a),
        };
        assert_eq!(found(cases, side), [want], "{name}, removed by {r}");
    }
}

fn reports(name: &str, cases: &[Case], message: &str) {
    reports_in(FLOW, name, cases, message);
}

/// The renamed feature is reported for `command` at `line`.
fn reports_command(cases: &[Case], command: &str, line: usize) {
    let message = RENAMED
        .replace("cargo build --features fast", command)
        .replace("line 7", &format!("line {line}"));
    reports(command, cases, &message);
}

fn silent(name: &str, cases: &[Case]) {
    for side in SIDES {
        assert_eq!(found(cases, side), [], "{name}, {side:?}");
    }
}

fn silent_step(run: &str) {
    silent(run, &[renamed(), step(run)]);
}

#[test]
fn a_renamed_feature_is_reported() {
    reports("bead", &[renamed(), flow(BUILD)], RENAMED);
    reports("other order", &[flow(BUILD), renamed()], RENAMED);
    let crlf = |(path, texts): Case| (path, texts.map(|t| t.replace('\n', "\r\n")));
    reports("CRLF", &[crlf(renamed()), crlf(flow(BUILD))], RENAMED);
    let text = format!("{HEAD}{BUILD}");
    let message = RENAMED.replace("line 7", "line 6");
    reports("new workflow", &[renamed(), new_flow(&text)], &message);
    // Two steps are one finding.
    let twice = format!("{BUILD}{BUILD}");
    reports("twice", &[renamed(), flow(&twice)], RENAMED);
    // The adding side edits the manifest too.
    let more = format!("{FAST}\n[dependencies]\nx = \"1\"\n");
    let both = manifest([FAST, SPEED, &more]);
    reports("both edit it", &[both, flow(BUILD)], RENAMED);
}

#[test]
fn a_removed_feature_is_reported() {
    let message = "{R} removed the feature `fast` from Cargo.toml, \
        but {A} added `cargo build --features fast` to the job `a` (line 7)";
    let removed = manifest([FAST, "[features]\nz = []\n", FAST]);
    reports("removed", &[removed, flow(BUILD)], message);
    let none = manifest([FAST, "", FAST]);
    reports("no table left", &[none, flow(BUILD)], message);
    // Which of the two it became can't be told.
    let two = manifest([FAST, "[features]\nspeed = []\nquick = []\nz = []\n", FAST]);
    reports("two new ones", &[two, flow(BUILD)], message);
    // Another list is another feature.
    let other = manifest([FAST, "[features]\nspeed = [\"z\"]\nz = []\n", FAST]);
    reports("another list", &[other, flow(BUILD)], message);
}

#[test]
fn every_form_of_the_options_is_reported() {
    for command in [
        "cargo build --features=fast",
        "cargo build --features z,fast",
        "cargo build --features z --features fast",
        "cargo build -F fast",
        "cargo build -Ffast",
        "cargo build -F=fast",
        "cargo build -F z,fast",
        "cargo +nightly build --features fast",
        "cargo build --release --locked -vv -j4 -r -q --features fast",
        "cargo build -j 4 --target x86_64-unknown-linux-gnu --features fast",
        "cargo build --no-default-features --features fast",
        "cargo check --features fast",
        "cargo test name --features fast",
        "cargo t -F fast -- --nocapture",
        "cargo run --bin m --features fast -- x",
        "cargo run --features fast x",
        "cargo doc --no-deps --features fast",
        "cargo clippy --features fast -- -D warnings",
        "cargo build -p m --features fast",
        "cargo build --package=m --features fast",
        "cargo build --manifest-path Cargo.toml --features fast",
        "cargo build --manifest-path=./Cargo.toml --features fast",
    ] {
        reports_command(&[renamed(), step(command)], command, 7);
    }
    for (run, command) in [
        ("cargo build --features 'fast'", "cargo build --features fast"),
        (
            "cargo build --features \"z fast\"",
            "cargo build --features \"z fast\"",
        ),
        (
            "cargo build --features=\"fast,z\"",
            "cargo build --features=fast,z",
        ),
        (
            "\"cargo build --features fast\"",
            "cargo build --features fast",
        ),
        (
            "cargo fetch && cargo build --features fast",
            "cargo build --features fast",
        ),
    ] {
        reports_command(&[renamed(), step(run)], command, 7);
    }
    let build = "cargo build --features fast";
    for (lines, line) in [
        (&["set -eu", "cargo fetch", build][..], 10),
        (&["cargo build \\", "  --features fast"], 8),
        (&["# first", build, "echo \"$X\""], 9),
    ] {
        reports_command(&[renamed(), script(lines)], build, line);
    }
}

#[test]
fn a_feature_list_is_reported() {
    let texts = |t: &str| format!("{t}a = []\nb = []\n");
    let (base, speed) = (texts(FAST), texts(SPEED));
    let new = format!("{base}full = [\"fast\"]\n");
    let case = manifest([&base, &speed, &new]);
    reports_in(MANIFEST, "new list", &[case], LISTED);
    let long = format!("{base}full = [\n  \"z\", # both\n  'fast',\n]\n");
    let case = manifest([&base, &speed, &long]);
    reports_in(MANIFEST, "several lines", &[case], LISTED);

    let with = |t: &str, list: &str| format!("{}full = {list}\n", texts(t));
    let (base, speed) = (with(FAST, "[\"z\"]"), with(SPEED, "[\"z\"]"));
    let case = manifest([&base, &speed, &with(FAST, "[\"z\", \"fast\"]")]);
    reports_in(MANIFEST, "existing list", &[case], LISTED);

    // One finding for the feature, not one per list.
    let (base, speed) = (texts(FAST), texts(SPEED));
    let two = format!("{base}full = [\"fast\"]\nmore = [\"fast\"]\n");
    let case = manifest([&base, &speed, &two]);
    reports_in(MANIFEST, "two lists", &[case], LISTED);

    for list in ["dep:fast", "fast/x", "fast?/x", "m/fast", "faster"] {
        let other = format!("{base}full = [\"{list}\"]\n");
        silent(list, &[manifest([&base, &speed, &other])]);
    }
}

#[test]
fn a_feature_list_that_the_merge_did_not_break_is_silent() {
    let texts = |t: &str, end: &str| format!("{t}a = []\nb = []\n{end}");
    let full = "full = [\"fast\"]\n";
    let (base, used) = (texts(FAST, ""), texts(FAST, full));
    let speed = texts(SPEED, "");
    // The list was there, and the removing side left it broken.
    let broken = texts(SPEED, full);
    let edited = format!("{used}c = []\n");
    silent("broken before", &[manifest([&used, &broken, &edited])]);
    silent("one side", &[manifest([&base, &broken, &base])]);
    silent("both add it", &[manifest([&base, &broken, &used])]);
    // The resolution put the feature back, or left the list out.
    for side in SIDES {
        for merged in [&used, &speed] {
            let texts = [&base, &speed, &used, merged].map(|t| format!("{PACKAGE}{t}"));
            let texts = texts.each_ref().map(String::as_str);
            assert_eq!(check_merge(&[versions(MANIFEST, texts, side)]), []);
        }
    }
}

#[test]
fn a_workspace_needs_the_name_of_the_package() {
    for table in [
        "[workspace]\nmembers = [\"sub\"]\n",
        "[workspace.package]\nedition = \"2021\"\n",
        "[[workspace.metadata.x]]\ny = 1\n",
    ] {
        let named = "cargo build -p m --features fast";
        reports_command(&[renamed_with(table), step(named)], named, 7);
        for run in [
            "cargo build --features fast",
            "cargo build -p other --features fast",
            "cargo build -p m -p other --features fast",
            "cargo build --workspace --features fast",
            "cargo build --manifest-path sub/Cargo.toml --features fast",
        ] {
            silent(run, &[renamed_with(table), step(run)]);
        }
    }
    let member = |(path, texts): Case| {
        let member = "edition = \"2021\"\nworkspace = \"..\"\n";
        (path, texts.map(|t| t.replace("edition = \"2021\"\n", member)))
    };
    silent("package.workspace", &[member(renamed()), flow(BUILD)]);

    let texts = [FAST, SPEED, FAST].map(|t| format!("[workspace]\n\n{t}a = []\nb = []\n"));
    let [base, speed, _] = &texts;
    let full = format!("{base}full = [\"fast\"]\n");
    silent("list in a workspace", &[manifest([base, speed, &full])]);
}

#[test]
fn another_package_is_silent() {
    for options in [
        "-p other",
        "-pother",
        "--package other",
        "--package=other",
        "-p m@0.1.0",
        "-p m -p other",
        "--manifest-path sub/Cargo.toml",
        "--manifest-path=sub/Cargo.toml",
        "--workspace",
        "--all",
        "--exclude x",
        "--all-features",
        "-C sub",
        "-Z unstable-options",
        "--config x.toml",
        "--help",
        "-h",
        "-rF fast",
        "-p",
    ] {
        silent_step(&format!("cargo build {options} --features fast"));
        silent_step(&format!("cargo build --features fast {options}"));
    }
    let sub = |(_, texts): Case| ("sub/Cargo.toml", texts);
    silent("sub/Cargo.toml", &[sub(renamed()), flow(BUILD)]);
}

#[test]
fn an_optional_dependency_is_silent() {
    for table in [
        "[dependencies]\nfast = { version = \"1\", optional = true }\n",
        "[dependencies.fast]\nversion = \"1\"\noptional = true\n",
        "[dependencies]\nfast.version = \"1\"\nfast.optional = true\n",
        "[build-dependencies]\nfast = { version = \"1\", optional = true }\n",
        "[target.'cfg(unix)'.dependencies]\nfast = { version = \"1\", optional = true }\n",
    ] {
        // The removing side made it one.
        let speed = format!("{SPEED}\n{table}");
        silent(table, &[manifest([FAST, &speed, FAST]), flow(BUILD)]);
    }
    for table in [
        "[dependencies]\nfast = \"1\"\n",
        "[dependencies]\nfast = { version = \"1\", optional = false }\n",
        "[dependencies]\nother = { version = \"1\", optional = true }\n",
    ] {
        reports(table, &[renamed_with(table), flow(BUILD)], RENAMED);
    }
}

#[test]
fn another_feature_is_silent() {
    for run in [
        "cargo build --features dep:fast",
        "cargo build --features fast/x",
        "cargo build --features m/fast",
        "cargo build --features faster,z",
        "cargo build --features z",
        "cargo build --features",
        "cargo build fast",
    ] {
        silent_step(run);
    }
    let default = |t: &str| t.replace("fast", "default");
    let texts = [FAST, SPEED, FAST].map(default);
    let run = step("cargo build --features default");
    silent("default", &[manifest(texts.each_ref().map(String::as_str)), run]);
}

#[test]
fn an_unclear_command_is_silent() {
    for run in [
        "cargo test -- --features fast",
        "cargo run x --features fast",
        "cargo rustc x --features fast",
        "cargo build --features fast || true",
        "cargo build --features fast; true",
        "cargo build --features fast | tee log",
        "cargo build --features fast &",
        "cargo build --features $X,fast",
        "cargo build --features \"$X fast\"",
        "cargo build --features ${{ matrix.x }},fast",
        "cargo build --features \"fast",
        "cd sub && cargo build --features fast",
        "test -f x && cargo build --features fast",
        "echo cargo build --features fast",
        "cargo install --path . --features fast",
        "cargo nextest run --features fast",
        "cargo --locked build --features fast",
        "cargo",
        "cross build --features fast",
        "git checkout x && cargo build --features fast",
        "cargo add x && cargo build --features fast",
    ] {
        silent_step(run);
    }
    let build = "cargo build --features fast";
    for before in [
        "cd sub",
        "pushd sub",
        "set +e",
        "exit 0",
        "if [ -f x ]; then",
        "cat <<EOF",
        "git -c x=y checkout other",
        "git stash",
        "gh pr checkout 1",
        "git clone x .",
        "cargo init",
        "patch -p1 -i x.diff",
        "cp other.toml Cargo.toml",
        "sed -i s/speed/fast/ \"Cargo.toml\"",
    ] {
        silent(before, &[renamed(), script(&[before, build])]);
    }
    silent("comment", &[renamed(), script(&["# cargo build --features fast"])]);
}

#[test]
fn an_unclear_step_is_silent() {
    let checkout = |with: &str| {
        format!("      - uses: actions/checkout@v4\n        with:\n          {with}\n{BUILD}")
    };
    for added in [
        format!("{BUILD}        working-directory: sub\n"),
        format!("{BUILD}        continue-on-error: true\n"),
        format!("{BUILD}        if: false\n"),
        format!("{BUILD}        shell: pwsh\n"),
        "      - run: >\n          cargo build\n          --features fast\n".to_string(),
        "      - {run: cargo build --features fast}\n".to_string(),
        "      - name: cargo build --features fast\n".to_string(),
        checkout("path: sub"),
        checkout("ref: x"),
        checkout("repository: a/b"),
        format!("      - run: git checkout other\n{BUILD}"),
        format!("      - run: cp x/Cargo.toml .\n{BUILD}"),
    ] {
        silent(&added, &[renamed(), flow(&added)]);
    }
    // These change nothing.
    let other = "      - uses: actions/checkout@v4\n        with:\n          fetch-depth: 0\n";
    let build = "cargo build --features fast";
    reports_command(&[renamed(), flow(&format!("{other}{BUILD}"))], build, 10);
    let sub = "      - run: cargo build --manifest-path sub/Cargo.toml\n";
    reports_command(&[renamed(), flow(&format!("{sub}{BUILD}"))], build, 8);
}

#[test]
fn an_unclear_workflow_is_silent() {
    let text = format!("{HEAD}{BUILD}");
    for (from, to) in [
        ("on: push", "on: workflow_call"),
        ("on: push", "on: push\ndefaults:\n  run:\n    working-directory: sub"),
        ("on: push", "on: push\non: push"),
        ("  a:\n", "  a:\n    if: false\n"),
        ("  a:\n", "  a:\n    continue-on-error: true\n"),
        ("  a:\n", "  {% x %}:\n"),
        ("on: push", "<<<<<<< ours\non: push\n=======\n>>>>>>> theirs"),
    ] {
        let changed = text.replacen(from, to, 1);
        assert_ne!(changed, text);
        silent(to, &[renamed(), new_flow(&changed)]);
    }
    for path in [
        ".github/workflows/sub/w.yml",
        ".github/w.yml",
        ".github/workflows/w.txt",
    ] {
        silent(path, &[renamed(), (path, flow(BUILD).1)]);
    }
}

#[test]
fn an_unclear_manifest_is_silent() {
    for more in [
        "[package.metadata]\nx = \"\"\"\ny\n\"\"\"\n",
        "[[features]]\nx = 1\n",
        "[features.x]\ny = 1\n",
        "[dependencies]\nx = {\n",
    ] {
        silent(more, &[renamed_with(more), flow(BUILD)]);
    }
    let twice = [FAST, SPEED, FAST].map(|t| format!("{t}z = []\n"));
    let twice = manifest(twice.each_ref().map(String::as_str));
    silent("a feature twice", &[twice, flow(BUILD)]);
    let virtual_ = file(MANIFEST, [FAST, SPEED, FAST]);
    silent("no package", &[virtual_, flow(BUILD)]);
    let (path, [base, speed, adding]) = renamed();
    let speed = speed.replace("name = \"m\"", "name = \"n\"");
    silent("renamed package", &[(path, [base, speed, adding]), flow(BUILD)]);
}

#[test]
fn what_the_merge_did_not_cause_is_silent() {
    let base = format!("{HEAD}{HI}");
    let used = format!("{base}{BUILD}");
    let steps = |texts: [&str; 3]| file(FLOW, texts);
    silent("one side", &[renamed(), steps([&base, &used, &base])]);
    silent("both add it", &[renamed(), steps([&base, &used, &used])]);
    silent("already in base", &[renamed(), steps([&used, &used, &used])]);
    let more = format!("{used}      - run: echo more\n");
    silent("only near it", &[renamed(), steps([&used, &used, &more])]);
    silent("both renamed it", &[manifest([FAST, SPEED, SPEED]), flow(BUILD)]);
    silent("never there", &[manifest([SPEED, SPEED, SPEED]), flow(BUILD)]);
    // The removing side still turns it on in a list.
    let speed = format!("{SPEED}full = [\"fast\"]\n");
    silent("list left", &[manifest([FAST, &speed, FAST]), flow(BUILD)]);

    // The removing side uses it in another workflow, in any form.
    for left in [
        "      - run: cargo test --features fast\n",
        "      - run: cargo test -rFfast\n",
        "      - run: cargo test --features m/fast\n",
        "      - uses: x/cargo@v1\n        with:\n          features: fast\n",
        "    strategy:\n      matrix:\n        x:\n          - fast\n",
    ] {
        let left = format!("{base}{left}");
        let other = file(".github/workflows/x.yml", [&base, &left, &base]);
        silent("remover uses it", &[renamed(), flow(BUILD), other]);
    }
    // The adding side moved the step here.
    let moved = file(".github/workflows/x.yml", [&used, &base, &base]);
    silent("moved", &[renamed(), flow(BUILD), moved]);

    // The resolution put the feature back, or left the step out.
    let [fast, speed] = [FAST, SPEED].map(|t| format!("{PACKAGE}{t}"));
    for side in SIDES {
        for (toml, steps) in [(&fast, &used), (&speed, &base)] {
            let files = [
                versions(MANIFEST, [&fast, &speed, &fast, toml], side),
                versions(FLOW, [&base, &base, &used, steps], side),
            ];
            assert_eq!(check_merge(&files), []);
        }
    }
}

#[test]
fn cut_text_never_panics() {
    let odd = "      - name: \"é ü\"\n        run: |\n          cargo b \\\n            -F 'é' && ü\n";
    for newline in ["\n", "\r\n"] {
        let own = |t: String| t.replace('\n', newline);
        let list = "é = { \"ü\" = [ 'x' ] }\nfull = [\"fast\"]\n";
        let more = "\n[target.'cfg(é)'.dependencies]\nx = { optional = true }\n";
        let toml = |t: &str, list: &str| own(format!("# é\n{PACKAGE}{t}{list}{more}"));
        let toml = [
            toml(FAST, ""),
            toml(SPEED, ""),
            toml(FAST, list),
            toml(SPEED, list),
        ];
        let base = format!("{HEAD}{HI}");
        let used = format!("{base}{odd}{BUILD}");
        let steps = [&base, &base, &used, &used].map(|t| own(t.clone()));
        let full = [toml, steps];
        for f in 0..2 {
            for v in 0..4 {
                for (i, _) in full[f][v].char_indices() {
                    let mut cut = full.each_ref().map(|t| t.each_ref().map(String::as_str));
                    cut[f][v] = &full[f][v][..i];
                    check_merge(&[
                        versions(MANIFEST, cut[0], MergeSide::Ours),
                        versions(FLOW, cut[1], MergeSide::Ours),
                    ]);
                }
            }
        }
    }
}
