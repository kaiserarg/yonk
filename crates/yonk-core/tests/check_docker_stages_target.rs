//! Bead yonk-1lp83.377: one side renames or removes a build stage of the root
//! `Dockerfile`, the other adds a build of it to a workflow
//! (`docker build --target build .`) or a Compose file (`target: build`). The
//! merge is clean and the build fails. Every case runs with the removal on
//! either side.

use yonk_core::checks::{check_merge, FileVersions, Finding, FindingKind, MergeSide};
use yonk_core::line::{merge_lines, Labels};

const DOCKER: &str = "Dockerfile";
const FLOW: &str = ".github/workflows/c.yml";
const COMPOSE: &str = "compose.yml";
const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

const BASE: &str = "FROM a AS build\nRUN x\n";
const RENAMED: &str = "FROM a AS compile\nRUN x\n";
const HI: &str = "      - run: echo hi\n";
const BUILD: &str = "      - run: docker build --target build .\n";
const SERVICES: &str = "services:\n  a:\n    image: x\n";
const TARGET: &str = "      context: .\n      target: build\n";

const RENAME: &str = "renamed the stage `build` to `compile` in Dockerfile";
const REMOVE: &str = "removed the stage `build` from Dockerfile";
const IN_JOB: &str = "`docker build --target build` to the job `a`";
const IN_SERVICE: &str = "`target: build` to the service `b`";

/// A workflow with the job `a` and these steps (whole lines).
fn flow(steps: &str) -> String {
    format!("on: push\njobs:\n  a:\n    runs-on: ubuntu-latest\n    steps:\n{steps}")
}

/// A Compose file whose new service `b` has these lines in its `build`.
fn compose(build: &str) -> String {
    format!("{SERVICES}  b:\n    build:\n{build}")
}

/// One file: its path, and its base, removing and adding version.
type Change = (String, [String; 3]);

fn change(path: &str, [base, removing, adding]: [&str; 3]) -> Change {
    (path.into(), [base.into(), removing.into(), adding.into()])
}

/// `build` is renamed, and the adding side turns `before` into `after`.
fn renamed(path: &str, before: &str, after: &str) -> Vec<Change> {
    vec![
        change(DOCKER, [BASE, RENAMED, BASE]),
        change(path, [before, before, after]),
    ]
}

/// `build` is renamed and these steps are added.
fn steps(added: &str) -> Vec<Change> {
    renamed(FLOW, &flow(HI), &flow(&format!("{HI}{added}")))
}

/// `build` is renamed and a step with this one-line script is added.
fn line(script: &str) -> Vec<Change> {
    steps(&format!("      - run: {script}\n"))
}

/// `build` is renamed and a step with this script, a `|` block, is added.
fn script(text: &str) -> Vec<Change> {
    let lines: String = text.lines().map(|l| format!("          {l}\n")).collect();
    steps(&format!("      - run: |\n{lines}"))
}

/// `build` is renamed and a service with these `build` lines is added.
fn service(build: &str) -> Vec<Change> {
    renamed(COMPOSE, SERVICES, &compose(build))
}

/// The versions as ours and theirs.
fn sided<'a>([_, removing, adding]: &'a [String; 3], remover: MergeSide) -> (&'a str, &'a str) {
    match remover {
        MergeSide::Ours => (removing, adding),
        MergeSide::Theirs => (adding, removing),
    }
}

fn merged(v: &[String; 3], remover: MergeSide) -> String {
    let (ours, theirs) = sided(v, remover);
    let merge = merge_lines(&v[0], ours, theirs, &Labels::default());
    assert!(merge.is_clean(), "not a clean merge:\n{}", merge.text);
    merge.text
}

/// The findings, with the text of `resolved` in place of the real merge.
fn check(changes: &[Change], remover: MergeSide, resolved: Option<[&str; 2]>) -> Vec<Finding> {
    let texts: Vec<String> = changes
        .iter()
        .map(|(path, v)| match resolved {
            Some([p, text]) if p == path => text.to_string(),
            _ => merged(v, remover),
        })
        .collect();
    let files: Vec<FileVersions> = changes
        .iter()
        .zip(&texts)
        .map(|((path, v), merged)| {
            let (ours, theirs) = sided(v, remover);
            FileVersions {
                path,
                base: &v[0],
                ours,
                theirs,
                merged,
            }
        })
        .collect();
    check_merge(&files)
}

/// Exactly one finding in both side orders, in the last file. `change` and
/// `used` are the two halves of its message.
fn reports(changes: &[Change], change: &str, used: &str) {
    for side in SIDES {
        let (r, a) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: changes.last().map(|(path, _)| path.clone()),
            kind: FindingKind::BrokenReference,
            symbol: "build".to_string(),
            side: Some(side),
            message: format!("{r} {change}, but {a} added {used}"),
        };
        assert_eq!(check(changes, side, None), [want], "{changes:?}");
    }
}

fn silent(name: &str, changes: &[Change]) {
    for side in SIDES {
        assert_eq!(check(changes, side, None), [], "{name}, {side:?}");
    }
}

/// Silent as a one-line script and as a block.
fn silent_command(command: &str) {
    silent(command, &line(command));
    silent(command, &script(command));
}

#[test]
fn a_build_of_a_renamed_or_removed_stage_is_reported() {
    for (bead, used) in [(steps(BUILD), IN_JOB), (service(TARGET), IN_SERVICE)] {
        reports(&bead, RENAME, used);

        let with = |docker: [&str; 3]| vec![change(DOCKER, docker), bead[1].clone()];
        let two = "FROM a AS build\nRUN x\n\nFROM b AS last\nRUN y\n";
        reports(&with([two, "FROM b AS last\nRUN y\n", two]), REMOVE, used);

        // Both sides edit the Dockerfile.
        let ours = two.replace("AS build", "AS compile");
        let theirs = two.replace("RUN y", "RUN z");
        reports(&with([two, &ours, &theirs]), RENAME, used);

        let crlf = |(path, v): &Change| (path.clone(), v.clone().map(|s| s.replace('\n', "\r\n")));
        let crlf: Vec<Change> = bead.iter().map(crlf).collect();
        reports(&crlf, RENAME, used);

        // A new file.
        let (path, [.., after]) = &bead[1];
        reports(&renamed(path, "", after), RENAME, used);
    }
    for path in ["compose.yaml", "docker-compose.yml", "docker-compose.yaml"] {
        reports(&renamed(path, SERVICES, &compose(TARGET)), RENAME, IN_SERVICE);
    }
}

#[test]
fn a_use_in_the_dockerfile_and_one_outside_are_both_reported() {
    let base = "FROM a AS build\nRUN x\n\nFROM b\nRUN y\nRUN z\n";
    let adding = format!("{base}COPY --from=build /x /x\n");
    let removing = base.replace("AS build", "AS compile");
    let mut both = steps(BUILD);
    both[0] = change(DOCKER, [base, &removing, &adding]);
    for side in SIDES {
        let paths: Vec<_> = check(&both, side, None).into_iter().map(|f| f.path).collect();
        assert_eq!(paths, [Some(FLOW.to_string()), Some(DOCKER.to_string())]);
    }
}

#[test]
fn every_readable_command_is_read() {
    for command in [
        "docker build --target=build .",
        "docker build . --target build",
        "docker build -t x --target build .",
        "docker build --tag=x --build-arg A=b --label c=d --target build --no-cache -q .",
        "docker build --platform linux/amd64 --pull --target build . # the 'stage'",
        "echo a && docker build --target build . && echo b",
        "docker build --target build .; echo \"$X\"",
    ] {
        reports(&line(command), RENAME, IN_JOB);
        reports(&script(command), RENAME, IN_JOB);
    }
    for text in [
        "echo 'a'\ndocker build \\\n  -t x \\\n  --target build \\\n  .\necho b",
        "docker build --target build .\ndocker build --target build -t y .",
        "ls .\ndocker build --target build .",
    ] {
        reports(&script(text), RENAME, IN_JOB);
    }
    let buildx = "`docker buildx build --target build` to the job `a`";
    reports(&line("docker buildx build --push --target build ."), RENAME, buildx);
    // Docker compares the names without case.
    let upper = "`docker build --target BUILD` to the job `a`";
    reports(&line("docker build --target BUILD ."), RENAME, upper);
    let upper = "`target: BUILD` to the service `b`";
    reports(&service(&TARGET.replace("build", "BUILD")), RENAME, upper);
    let quoted = "      target: \"build\"\n      context: '.'\n      args:\n        A: b\n";
    reports(&service(quoted), RENAME, IN_SERVICE);
    let step = "      - name: x\n        shell: bash\n        run: \"docker build --target build .\"\n";
    reports(&steps(step), RENAME, IN_JOB);

    // `test` is a word that a script may not have, except as the target.
    let to_test = |s: &str| s.replace("AS build", "AS test");
    let mut test = line("docker build --target test .");
    test[0] = change(DOCKER, [&to_test(BASE), RENAMED, &to_test(BASE)]);
    for side in SIDES {
        assert_eq!(check(&test, side, None).len(), 1);
    }
}

#[test]
fn another_dockerfile_or_context_is_silent() {
    for command in [
        "docker build -f other --target build .",
        "docker build --file other --target build .",
        "docker build --file=other --target build .",
        "docker build -fother --target build .",
        "docker build --build-context x=y --target build .",
        "docker build --target build ./sub",
        "docker build --target build sub",
        "docker build --target build ..",
        "docker build --target build https://x.test/r.git",
        "docker build --target build -",
        "docker build --target build . sub",
        "docker build --target build",
        "docker build -t --target build .",
    ] {
        silent_command(command);
    }
    for build in [
        "      context: .\n      dockerfile: other\n      target: build\n",
        "      context: .\n      dockerfile_inline: FROM a\n      target: build\n",
        "      context: ./sub\n      target: build\n",
        "      context: ..\n      target: build\n",
        "      context: https://x.test/r.git\n      target: build\n",
        "      context: ${DIR}\n      target: build\n",
        "      target: build\n",
    ] {
        silent(build, &service(build));
    }
    for (at, path) in [(0, "sub/Dockerfile"), (0, "Dockerfile.dev"), (1, "sub/compose.yml")] {
        let mut moved = service(TARGET);
        moved[at].0 = path.to_string();
        silent(path, &moved);
    }
    for (at, path) in [(0, "sub/Dockerfile"), (1, "ci/c.yml"), (1, ".github/workflows/x/c.yml")] {
        let mut moved = steps(BUILD);
        moved[at].0 = path.to_string();
        silent(path, &moved);
    }
}

#[test]
fn a_stage_name_with_a_variable_is_silent() {
    for command in [
        "docker build --target $T .",
        "docker build --target build$T .",
        "docker build --target \"$T\" .",
        "docker build --target ${{ matrix.t }} .",
    ] {
        silent_command(command);
    }
    for target in ["${T}", "build${T}", "${T:-build}", "$T"] {
        silent(target, &service(&format!("      context: .\n      target: {target}\n")));
    }
}

#[test]
fn names_that_differ_only_in_case_are_silent() {
    let upper = BASE.replace("AS build", "AS BUILD");
    let edited = BASE.replace("RUN x", "RUN y");
    for added in [
        steps(BUILD),
        steps(&BUILD.replace("target build", "target BUILD")),
        service(TARGET),
        service(&TARGET.replace("build", "BUILD")),
    ] {
        for removing in [&upper, &edited] {
            let docker = change(DOCKER, [BASE, removing, BASE]);
            silent(removing, &[docker, added[1].clone()]);
        }
    }
}

#[test]
fn what_the_merge_did_not_cause_is_silent() {
    let docker = change(DOCKER, [BASE, RENAMED, BASE]);
    let old_flow = flow(&format!("{BUILD}{HI}"));
    let more_flow = format!("{old_flow}      - run: docker build -t x --target build .\n");
    let old_compose = compose(TARGET);
    let more_compose = format!("{old_compose}  c:\n    build:\n{TARGET}");
    for (path, plain, old, more) in [
        (FLOW, flow(HI), old_flow, more_flow),
        (COMPOSE, SERVICES.to_string(), old_compose, more_compose),
    ] {
        // The removing side has the use already, in this file or another.
        silent("left behind", &renamed(path, &old, &more));
        let added = change(path, [&plain, &plain, &old]);
        let other = change("ci/other.yaml", [&old, &format!("{old}# x\n"), &old]);
        silent("left in another file", &[docker.clone(), added.clone(), other]);

        // Nothing was added.
        silent("old use", &renamed(path, &old, &format!("{old}# x\n")));
        // One side made both changes, or both sides the same one.
        let own = change(path, [&plain, &old, &plain]);
        silent("one side", &[docker.clone(), own]);
        let same = change(DOCKER, [BASE, RENAMED, RENAMED]);
        silent("both renamed it", &[same, added.clone()]);
        // Never a stage.
        let never = change(DOCKER, [RENAMED, "FROM a AS other\nRUN x\n", RENAMED]);
        silent("never a stage", &[never, added.clone()]);
        // The adding side alone lost it.
        let both = change(DOCKER, [BASE, BASE, RENAMED]);
        silent("the adder renamed it", &[both, added.clone()]);

        let bead = [docker.clone(), added];
        let marks = "<<<<<<< ours\n=======\n>>>>>>> theirs\n";
        for side in SIDES {
            for resolved in [
                // The merge still declares the stage, or lacks the use.
                [DOCKER, BASE],
                [path, &plain],
                [path, &format!("{old}{marks}")],
                [DOCKER, &format!("{RENAMED}{marks}")],
            ] {
                assert_eq!(check(&bead, side, Some(resolved)), [], "{resolved:?}");
            }
        }
    }
}

#[test]
fn a_stage_the_removing_side_takes_for_an_image_is_silent() {
    let base = "FROM a AS build\nRUN x\n\nFROM b\nRUN y\n";
    let removing = "FROM a AS compile\nRUN x\n\nFROM b\nCOPY --from=build /x /x\nRUN y\n";
    let mut image = steps(BUILD);
    image[0] = change(DOCKER, [base, removing, base]);
    silent("image", &image);
}

#[test]
fn a_command_that_is_not_certain_is_silent() {
    for command in [
        "docker build --target build . $ARGS",
        "docker build --target build . \"$ARGS\"",
        "docker build --target build . > log",
        "docker build --target build . || true",
        "docker build --target build . | cat",
        "docker build --target build . &",
        "docker build --target build --target compile .",
        "docker build --target build --unknown .",
        "docker build --target build --check .",
        "docker build --target build-x .",
        "docker buildx bake --target build .",
        "docker --context x build --target build .",
        "echo docker build --target build .",
        "cd x && docker build --target build .",
        ". ./env && docker build --target build .",
        "exec true; docker build --target build .",
        "cp ci.Dockerfile Dockerfile; docker build --target build .",
        "git checkout v1 && docker build --target build .",
    ] {
        silent_command(command);
    }
    for text in [
        "cd x\ndocker build --target build .",
        ". ./env\ndocker build --target build .",
        "if true; then\n  docker build --target build .\nfi",
        "set +e\ndocker build --target build .",
        "docker build --target build . \\\n  $ARGS",
        "docker build --target build .\\\n  sub",
        "docker build --target bu\\\nild .",
        "echo \"\ndocker build --target build .\n\"",
        "cat <<EOF\ndocker build --target build .\nEOF",
    ] {
        silent(text, &script(text));
    }
}

#[test]
fn a_step_that_is_not_certain_is_silent() {
    for more in [
        "working-directory: app",
        "shell: pwsh",
        "continue-on-error: true",
        "if: false",
        "if: failure()",
        "env: {BUILDKIT_SYNTAX: x}",
    ] {
        silent(more, &steps(&format!("{BUILD}        {more}\n")));
    }
    for with in ["ref: v1", "path: app", "repository: o/r"] {
        let checkout = "      - uses: actions/checkout@v4\n        with:\n";
        silent(with, &steps(&format!("{checkout}          {with}\n{BUILD}")));
    }
    let write = "      - run: echo FROM a AS build > Dockerfile\n";
    silent("writes it", &steps(&format!("{write}{BUILD}")));
    silent("anchor", &steps(&format!("{BUILD}        env: &e\n          A: b\n")));
    silent("folded", &steps("      - run: >\n          docker build\n          --target build .\n"));
    silent("flow style", &steps("      - {run: docker build --target build .}\n"));
    silent("not a run", &steps("      - name: docker build --target build .\n        run: x\n"));
    for (from, to) in [
        ("on: push\n", "on: push\ndefaults:\n  run:\n    working-directory: app\n"),
        ("on: push\n", "on: workflow_call\n"),
        ("ubuntu-latest", "windows-latest"),
        ("    steps:\n", "    continue-on-error: true\n    steps:\n"),
    ] {
        let head = |s: String| s.replace(from, to);
        let after = head(flow(&format!("{HI}{BUILD}")));
        silent(to, &renamed(FLOW, &head(flow(HI)), &after));
    }
}

#[test]
fn a_service_that_is_not_certain_is_silent() {
    let extends = "    extends:\n      file: c.yml\n      service: s\n";
    for (name, after) in [
        ("extends", format!("{}{extends}", compose(TARGET))),
        ("include", format!("include:\n  - c.yml\n{}", compose(TARGET))),
        ("anchor", compose(TARGET).replace("build:\n", "build: &b\n")),
        ("flow map", format!("{SERVICES}  b:\n    build: {{context: ., target: build}}\n")),
        ("unknown key", compose(&format!("{TARGET}      additional_contexts:\n        x: y\n"))),
        ("args", compose(&format!("{TARGET}      args:\n        BUILDKIT_SYNTAX: x\n"))),
    ] {
        silent(name, &renamed(COMPOSE, SERVICES, &after));
    }
    // Another file that Compose reads with this one, or instead of it.
    for path in ["compose.override.yml", "docker-compose.override.yaml", "compose.yaml"] {
        let mut more = service(TARGET);
        more.push(change(path, [SERVICES, &SERVICES.replace("image: x", "image: y"), SERVICES]));
        silent(path, &more);
    }
}

#[test]
fn a_dockerfile_that_cannot_be_read_is_silent() {
    for more in ["RUN <<EOF\nx\nEOF\n", "{{ template }}\n"] {
        for added in [steps(BUILD), service(TARGET)] {
            let [base, removing] = [BASE, RENAMED].map(|s| format!("{s}{more}"));
            let docker = change(DOCKER, [&base, &removing, &base]);
            silent(more, &[docker, added[1].clone()]);
        }
    }
}

#[test]
fn cut_off_text_never_panics() {
    let text = "echo 'é' \"ü\" \\\n  ö\ndocker build --target build . # é\ndocker build --target é";
    let after = format!("{}    target:é\n", compose(TARGET));
    for changes in [script(text), renamed(COMPOSE, SERVICES, &after)] {
        for (at, (path, v)) in changes.iter().enumerate() {
            let whole = merged(v, MergeSide::Ours);
            let texts = [&v[0], &v[1], &v[2], &whole];
            for (which, full) in texts.into_iter().enumerate() {
                for (i, _) in full.char_indices() {
                    let mut cut = changes.clone();
                    let mut resolved = [path.as_str(), whole.as_str()];
                    match which {
                        3 => resolved[1] = &full[..i],
                        _ => cut[at].1[which] = full[..i].to_string(),
                    }
                    for side in SIDES {
                        check(&cut, side, Some(resolved));
                    }
                }
            }
        }
    }
}
