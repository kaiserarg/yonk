//! Bead yonk-1lp83.201: one side renames or removes a service of the root
//! Compose file, the other adds a workflow step that names it
//! (`docker compose up db`). The merge is clean and the step fails. Every case
//! runs with the removal on either side.

use std::cell::RefCell;
use yonk_core::checks::{
    check_merge, check_merge_in, FileVersions, Finding, FindingKind, MergeSide, RepoFiles,
};
use yonk_core::line::{merge_lines, Labels};

const COMPOSE: &str = "compose.yaml";
const FLOW: &str = ".github/workflows/w.yml";
const SIDES: [MergeSide; 2] = [MergeSide::Ours, MergeSide::Theirs];

const BASE: &str = "services:\n  db:\n    image: x\n  z:\n    image: y\n";
const RENAMED: &str = "services:\n  pg:\n    image: x\n  z:\n    image: y\n";
const REMOVED: &str = "services:\n  z:\n    image: y\n";
const HI: &str = "      - run: echo hi\n";
const UP: &str = "      - run: docker compose up -d db\n";

/// A workflow with the job `a` and these steps (whole lines).
fn flow(steps: &str) -> String {
    format!("on: push\njobs:\n  a:\n    runs-on: ubuntu-latest\n    steps:\n{steps}")
}

/// [`HI`], then a `|` block with these lines.
fn block(script: &str) -> String {
    let lines: String = script.lines().map(|l| format!("          {l}\n")).collect();
    format!("{HI}      - run: |\n{lines}")
}

/// One file: its path, and its base, removing and adding version.
type Change = (String, [String; 3]);

fn change(path: &str, [base, removing, adding]: [&str; 3]) -> Change {
    (path.into(), [base.into(), removing.into(), adding.into()])
}

/// `db` is renamed; the workflow goes from `before` to `after`.
fn renamed(before: &str, after: &str) -> Vec<Change> {
    vec![
        change(COMPOSE, [BASE, RENAMED, BASE]),
        change(FLOW, [before, before, after]),
    ]
}

/// `db` is renamed and these steps are added.
fn steps(added: &str) -> Vec<Change> {
    renamed(&flow(HI), &flow(&format!("{HI}{added}")))
}

/// `db` is renamed and a step with this one-line script is added.
fn line(script: &str) -> Vec<Change> {
    steps(&format!("      - run: {script}\n"))
}

fn script(text: &str) -> Vec<Change> {
    renamed(&flow(HI), &flow(&block(text)))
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

/// The findings, with `merged` in place of the real merge where given.
fn check(
    changes: &[Change],
    remover: MergeSide,
    repo: Option<&Repo>,
    resolved: Option<[&str; 2]>,
) -> Vec<Finding> {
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
        .map(|((path, [base, removing, adding]), merged)| {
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
        })
        .collect();
    match repo {
        Some(repo) => check_merge_in(&files, repo),
        None => check_merge(&files),
    }
}

/// Exactly one finding in both side orders. `change` and `command` are the
/// two halves of its message.
fn reports(changes: &[Change], change: &str, command: &str) {
    for side in SIDES {
        let (r, a) = match side {
            MergeSide::Ours => ("ours", "theirs"),
            MergeSide::Theirs => ("theirs", "ours"),
        };
        let want = Finding {
            path: Some(FLOW.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: "db".to_string(),
            side: Some(side),
            message: format!("{r} {change}, but {a} added `{command}` to the job `a`"),
        };
        let got = check(changes, side, None, None);
        assert_eq!(got, [want], "{:?}", changes.last());
    }
}

const RENAME: &str = "renamed the service `db` to `pg` in compose.yaml";

fn silent(name: &str, changes: &[Change]) {
    for side in SIDES {
        assert_eq!(check(changes, side, None, None), [], "{name}, {side:?}");
    }
}

/// The unchanged files of a repository, and how often it was asked.
#[derive(Default)]
struct Repo {
    files: Vec<(&'static str, String)>,
    /// `files_under` can't list.
    unlisted: bool,
    calls: RefCell<usize>,
}

impl Repo {
    fn with(path: &'static str, text: &str) -> Self {
        Repo {
            files: vec![(path, text.to_string())],
            ..Repo::default()
        }
    }
}

impl RepoFiles for Repo {
    fn files_under(&self, dir: &str) -> Option<Vec<String>> {
        assert_eq!(dir, "");
        *self.calls.borrow_mut() += 1;
        let paths = self.files.iter().map(|(p, _)| p.to_string()).collect();
        (!self.unlisted).then_some(paths)
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        *self.calls.borrow_mut() += 1;
        let text = |p: &String| self.files.iter().find(|(path, _)| path == p);
        paths
            .iter()
            .map(|p| text(p).map(|(_, t)| t.clone()).filter(|t| t != "unreadable"))
            .collect()
    }
}

fn count_in(changes: &[Change], repo: &Repo) -> [usize; 2] {
    SIDES.map(|side| check(changes, side, Some(repo), None).len())
}

#[test]
fn a_step_that_names_a_renamed_or_removed_service_is_reported() {
    let bead = steps(UP);
    reports(&bead, RENAME, "docker compose up db");

    let mut removal = bead.clone();
    removal[0] = change(COMPOSE, [BASE, REMOVED, BASE]);
    let gone = "removed the service `db` from compose.yaml";
    reports(&removal, gone, "docker compose up db");

    // Not the same service under a new name.
    let other = RENAMED.replace("image: x", "image: other");
    removal[0] = change(COMPOSE, [BASE, &other, BASE]);
    reports(&removal, gone, "docker compose up db");

    // Both sides changed the Compose file.
    let edited = BASE.replace("image: y", "image: y2");
    let spaced = |s: &str| s.replace("  z:", "  mid:\n    image: m\n  k:\n    image: k\n  z:");
    let mut both = bead.clone();
    both[0] = change(COMPOSE, [&spaced(BASE), &spaced(RENAMED), &spaced(&edited)]);
    reports(&both, RENAME, "docker compose up db");

    let crlf = |(path, v): &Change| (path.clone(), v.clone().map(|s| s.replace('\n', "\r\n")));
    let crlf: Vec<Change> = bead.iter().map(crlf).collect();
    reports(&crlf, RENAME, "docker compose up db");

    // A new workflow file.
    reports(&renamed("", &flow(UP)), RENAME, "docker compose up db");
}

#[test]
fn every_subcommand_and_program_is_read() {
    for program in ["docker compose", "docker-compose"] {
        for (sub, args) in [
            ("up", "-d --wait --timeout=5 db"),
            ("up", "z db -d"),
            ("run", "--rm -T db true"),
            ("exec", "-it db psql -U x"),
            ("build", "--no-cache db"),
            ("logs", "--no-color db"),
            ("restart", "db"),
        ] {
            let command = format!("{program} {sub} db");
            reports(&line(&format!("{program} {sub} {args}")), RENAME, &command);
        }
    }
}

#[test]
fn every_readable_script_is_read() {
    for text in [
        "docker compose up -d db",
        "echo a\ndocker compose up -d db # start\necho 'b'",
        "echo a && docker compose up db; echo b",
        "docker compose up db > log.txt",
        "docker compose up db \"$X\"",
        "docker compose pull | cat\ndocker compose up db",
    ] {
        reports(&script(text), RENAME, "docker compose up db");
    }
    for added in [
        "      - name: db\n        run: \"docker compose up db\"\n",
        "      - run: docker compose up db\n        shell: bash\n        working-directory: ./\n",
        "      - run: docker compose up db\n        if: github.ref == 'x'\n        continue-on-error: false\n",
        "      - uses: actions/checkout@v4\n        with:\n          fetch-depth: 0\n      - run: docker compose up db\n",
    ] {
        reports(&steps(added), RENAME, "docker compose up db");
    }
}

#[test]
fn one_finding_per_workflow_and_name() {
    let twice = script("docker compose up -d db\ndocker compose logs db");
    reports(&twice, RENAME, "docker compose up db");
}

#[test]
fn another_file_or_directory_is_silent() {
    for command in [
        "docker compose -f x.yml up db",
        "docker compose --file x.yml up db",
        "docker compose --file=x.yml up db",
        "docker compose -p x up db",
        "docker compose up -f x.yml db",
        "docker compose --profile x up db",
        "docker compose --project-directory x up db",
        "cd x && docker compose up db",
    ] {
        silent(command, &line(command));
        silent(command, &script(command));
    }
    silent("cd", &script("cd app\ndocker compose up db"));
    silent("pushd", &script("pushd app\ndocker compose up db"));
    silent("variable", &script("export COMPOSE_FILE=x.yml\ndocker compose up db"));
    silent("copied", &script("cp ci.yml compose.yaml\ndocker compose up db"));
    silent("commit", &script("git checkout v1\ndocker compose up db"));
    silent("text", &script("${{ inputs.setup }}\ndocker compose up db"));
    for more in [
        "        working-directory: app\n",
        "        shell: pwsh\n",
        "        env:\n          COMPOSE_FILE: x.yml\n",
    ] {
        silent(more, &steps(&format!("{UP}{more}")));
    }
    for with in ["ref: v1", "path: app", "repository: o/r"] {
        let checkout = "      - uses: actions/checkout@v4\n        with:\n";
        silent(with, &steps(&format!("{checkout}          {with}\n{UP}")));
    }
    for (from, to) in [
        ("on: push\n", "on: push\ndefaults:\n  run:\n    working-directory: app\n"),
        ("on: push\n", "on: push\ndefaults: {run: {shell: pwsh}}\n"),
        ("on: push\n", "on: workflow_call\n"),
        ("    steps:\n", "    defaults:\n      run:\n        working-directory: app\n    steps:\n"),
        ("ubuntu-latest", "windows-latest"),
    ] {
        let head = |s: String| s.replace(from, to);
        let changes = renamed(&head(flow(HI)), &head(flow(&format!("{HI}{UP}"))));
        silent(to, &changes);
    }
}

#[test]
fn a_service_of_another_compose_file_is_silent() {
    let bead = steps(UP);
    let defines = "services:\n  db:\n    image: x\n";
    for path in [
        "compose.override.yml",
        "docker-compose.dev.yml",
        "infra/compose.yaml",
        "a/b/docker-compose.ci.yaml",
        "compose.odd-name.yml",
        "compose-dev.yml",
        "docker-compose_ci.yaml",
        "my.compose.yml",
        "infra/compose.staging.yml",
        "infra/docker-compose.production.yaml",
        "infra/compose.development.yml",
        "infra/compose.e2e.yml",
        "infra/docker-compose-dev.yml",
        "infra/compose_test.yaml",
        "compose/db.yml",
        "infra/stack.yml", // known by its `services` key
    ] {
        assert_eq!(count_in(&bead, &Repo::with(path, defines)), [0, 0], "{path}");
        assert_eq!(count_in(&bead, &Repo::with(path, REMOVED)), [1, 1], "{path}");
        assert_eq!(count_in(&bead, &Repo::with(path, "unreadable")), [0, 0], "{path}");

        // The merge changed it: its merged text counts, not the repository's.
        let mut changed = bead.clone();
        changed.push(change(path, [REMOVED, defines, REMOVED]));
        silent(path, &changed);
        assert_eq!(count_in(&changed, &Repo::with(path, REMOVED)), [0, 0], "{path}");
        changed[2] = change(path, [defines, REMOVED, defines]);
        assert_eq!(count_in(&changed, &Repo::with(path, defines)), [1, 1], "{path}");
    }
    // Compose may read a second main file instead, whatever it says.
    let second = "docker-compose.yml";
    assert_eq!(count_in(&bead, &Repo::with(second, REMOVED)), [0, 0]);
    let mut changed = bead.clone();
    changed.push(change(second, [REMOVED, REMOVED, RENAMED]));
    silent(second, &changed);

    let env = |text| count_in(&bead, &Repo::with(".env", text));
    assert_eq!(env("COMPOSE_FILE=x.yml\n"), [0, 0]);
    assert_eq!(env("db=1\n"), [1, 1]);
    let nested = Repo::with("app/.env", "COMPOSE_FILE=x.yml\n");
    assert_eq!(count_in(&bead, &nested), [1, 1]);
}

#[test]
fn an_unusual_compose_file_name_is_silent() {
    let bead = steps(UP);
    let path = "infra/compose.odd-name.yml";
    let mut changed = bead.clone();
    changed.push(change(path, [REMOVED, BASE, REMOVED]));
    silent(path, &changed);
    for text in [BASE, REMOVED] {
        let mut repo = Repo::with(path, text);
        let want = if text == BASE { [0, 0] } else { [1, 1] };
        assert_eq!(count_in(&bead, &repo), want);
        // An unknown tree is not an empty one.
        repo.unlisted = true;
        assert_eq!(count_in(&bead, &repo), [0, 0]);
    }
    // Known by the `services` key alone, however it is written.
    for text in [
        "\u{feff}services:\n  db:\n    image: x\n",
        "\"services\":\n  db:\n    image: x\n",
        "'services':\n  db:\n    image: x\n",
        "{services: {db: {image: x}}}\n",
    ] {
        assert_eq!(count_in(&bead, &Repo::with("infra/stack.yml", text)), [0, 0], "{text}");
    }
    // Any other YAML file may say `db`.
    for (path, text) in [
        ("config/app.yml", "db:\n  host: x\n"),
        ("k8s/db.yaml", "kind: Service\nspec:\n  services: db\n"),
    ] {
        assert_eq!(count_in(&bead, &Repo::with(path, text)), [1, 1], "{path}");
    }
}

#[test]
fn an_unchanged_workflow_that_uses_the_service_is_silent() {
    let path = ".github/workflows/o.yml";
    let service = "    services:\n      db:\n        image: x\n    steps:\n";
    for (text, want) in [
        (flow("      - run: docker compose logs db\n"), [0, 0]),
        (flow("      - {run: docker compose logs db}\n"), [0, 0]), // not readable
        (flow("      - run: echo db\n"), [1, 1]),
        (flow("      - run: docker compose logs z\n"), [1, 1]),
        (flow(HI).replace("    steps:\n", service), [1, 1]),
    ] {
        assert_eq!(count_in(&steps(UP), &Repo::with(path, &text)), want, "{text}");
    }
}

#[test]
fn include_and_extends_are_silent() {
    let include = "include:\n  - db.yml\n";
    let extends = "    extends:\n      file: c.yml\n      service: s\n";
    let step = change(FLOW, [&flow(HI), &flow(HI), &flow(&format!("{HI}{UP}"))]);
    let with_include = |s: &str| format!("{include}{s}");
    let with_extends = |s: &str| format!("{s}{extends}"); // on `z`
    let lost = BASE.replace("image: x\n", &format!("image: x\n{extends}"));
    for (name, base, removing) in [
        ("include", with_include(BASE), with_include(RENAMED)),
        ("new include", BASE.into(), with_include(RENAMED)),
        ("extends", with_extends(BASE), with_extends(RENAMED)),
        ("new extends", BASE.into(), with_extends(RENAMED)),
        ("lost service extends", lost, RENAMED.into()),
    ] {
        let compose = change(COMPOSE, [&base, &removing, &base]);
        silent(name, &[compose, step.clone()]);
    }
    for path in ["compose.override.yaml", "compose-dev.yml", "infra/docker-compose-x.yml"] {
        assert_eq!(count_in(&steps(UP), &Repo::with(path, include)), [0, 0], "{path}");
    }
    let mut changed = steps(UP);
    changed.push(change("compose-dev.yml", [REMOVED, &with_include(REMOVED), REMOVED]));
    silent("changed variant", &changed);
}

#[test]
fn a_word_that_may_not_be_a_service_is_silent() {
    for command in [
        "docker compose up -t db",
        "docker compose up --scale db=2",
        "docker compose up --scale=db=2 z",
        "docker compose up --attach db z",
        "docker compose up --unknown db",
        "docker compose restart -t db",
        "docker compose logs -n db",
        "docker compose logs -f db",
        "docker compose run z db",
        "docker compose run -e db z",
        "docker compose run --name db z",
        "docker compose exec z db",
        "docker compose exec -u db z sh",
        "docker compose build --build-arg db z",
        "docker compose up --dry-run db",
        "docker compose up --help db",
        "docker compose up $X db",
        "docker compose up db$X",
        "docker compose up db-replica",
        "docker compose up x/db",
        "docker compose pull db",
        "docker compose up z # db",
        "echo docker compose up db",
        "sudo -u x docker compose up db",
        "docker compose version > db",
    ] {
        silent(command, &line(command));
        silent(command, &script(command));
    }
}

#[test]
fn a_command_that_may_not_run_or_fail_the_job_is_silent() {
    for text in [
        "docker compose up db || true",
        "docker compose up db &",
        "docker compose logs db | cat",
        "set +e\ndocker compose up db",
        "if true; then\n  docker compose up db\nfi",
        "[ -f x ] && docker compose up db",
        "test -f x && docker compose up db",
        "command -v foo && docker compose up db",
        "which x && docker compose up db",
        "grep -q x f && docker compose up db",
        "exit 0\ndocker compose up db",
        "exec true\ndocker compose up db",
        "f() {\n  docker compose up db\n}",
        "x=(\n  docker compose up db\n)",
        "cat <<EOF\ndocker compose up db\nEOF",
        "echo \"; docker compose up db\"",
        "echo \"\n  docker compose up db\n\"",
        "echo 'it\n  docker compose up db\n'",
        "# docker compose up db",
        "echo a # ; docker compose up db",
        "echo a \\\n  docker compose up db",
    ] {
        silent(text, &script(text));
    }
    for more in [
        "continue-on-error: true",
        "continue-on-error: ${{ matrix.x }}",
        "if: false",
        "if: ${{ false }}",
        "if: failure()",
        "if: ${{ cancelled() }}",
    ] {
        silent(more, &steps(&format!("{UP}        {more}\n")));
        let job = |s: String| s.replace("    steps:", &format!("    {more}\n    steps:"));
        let changes = renamed(&job(flow(HI)), &job(flow(&format!("{HI}{UP}"))));
        silent(more, &changes);
    }
    silent("folded", &steps("      - run: >\n          docker compose up\n          db\n"));
    silent("plain, two lines", &steps("      - run: docker compose up\n          db\n"));
    silent("not a run", &steps("      - name: docker compose up db\n        run: echo\n"));
}

#[test]
fn what_cannot_be_read_with_certainty_is_silent() {
    let bead = steps(UP);
    let flow_text = &bead[1].1[2];
    let marks = "<<<<<<< ours\n=======\n>>>>>>> theirs\n";
    for side in SIDES {
        for resolved in [
            [FLOW, &format!("{flow_text}{marks}")],
            [COMPOSE, &format!("{RENAMED}{marks}")],
            // The resolution put the service back, or left the step out.
            [COMPOSE, BASE],
            [FLOW, &flow(HI)],
        ] {
            assert_eq!(check(&bead, side, None, Some(resolved)), [], "{resolved:?}");
        }
    }
    silent("anchor", &steps(&format!("{UP}        env: &e\n          A: b\n")));
    silent("flow style", &steps("      - {run: docker compose up db}\n"));
    // Elsewhere than directly in the workflow directory, or not at the root.
    for (at, path) in [(1, "ci/w.yml"), (1, ".github/workflows/x/w.yml"), (0, "app/compose.yaml")] {
        let mut moved = bead.clone();
        moved[at].0 = path.to_string();
        silent(path, &moved);
    }
}

#[test]
fn what_the_merge_did_not_cause_is_silent() {
    let (before, after) = (flow(HI), flow(&format!("{HI}{UP}")));
    let same = change(COMPOSE, [BASE, RENAMED, RENAMED]);
    let step = change(FLOW, [&before, &before, &after]);
    silent("both renamed it", &[same, step.clone()]);
    let compose = change(COMPOSE, [BASE, RENAMED, BASE]);
    let own = change(FLOW, [&before, &after, &before]);
    silent("one side did both", &[compose.clone(), own]);
    let never = change(COMPOSE, [REMOVED, &REMOVED.replace("y", "y2"), REMOVED]);
    silent("never defined", &[never, step.clone()]);

    // An old use that the adding side only kept.
    let old = flow(&format!("{UP}{HI}"));
    let edited = old.replace("echo hi", "echo ho");
    silent("old use", &renamed(&old, &edited));

    // The removing side still uses it, in the same workflow or another.
    for left in [
        UP.to_string(),
        block("docker compose up \\\n  db"),
        "      - run: >\n          docker compose up\n          db\n".to_string(),
        block("docker compose up db || true"),
    ] {
        let old = flow(&left);
        let more = "      - run: echo\n      - run: docker compose logs db\n";
        silent(&left, &renamed(&old, &format!("{old}{more}")));
        let other = change(".github/workflows/o.yml", [&old, &old.replace("push", "pull_request"), &old]);
        silent(&left, &[compose.clone(), step.clone(), other]);
    }
}

#[test]
fn the_repository_is_asked_only_when_something_is_wrong() {
    let unlisted = Repo {
        unlisted: true,
        ..Repo::default()
    };
    assert_eq!(count_in(&steps(UP), &unlisted), [0, 0]);

    let mut nothing_lost = steps(UP);
    nothing_lost[0] = change(COMPOSE, [BASE, &BASE.replace("image: x", "image: x2"), BASE]);
    for changes in [nothing_lost, line("docker compose up z")] {
        let repo = Repo::default();
        assert_eq!(count_in(&changes, &repo), [0, 0]);
        assert_eq!(*repo.calls.borrow(), 0);
    }
}

#[test]
fn cut_off_text_never_panics() {
    let added = block("echo 'é' \"ü\" \\\n  ö\ndocker compose up -d --wait db # é\ndocker compose run db$É");
    let changes = renamed(&flow(HI), &flow(&added));
    for (at, (path, v)) in changes.iter().enumerate() {
        let texts = [&v[0], &v[1], &v[2], &merged(v, MergeSide::Ours)].map(String::clone);
        for (which, full) in texts.iter().enumerate() {
            for (i, _) in full.char_indices() {
                let mut cut = changes.clone();
                let mut resolved = [path.as_str(), texts[3].as_str()];
                match which {
                    3 => resolved[1] = &full[..i],
                    _ => cut[at].1[which] = full[..i].to_string(),
                }
                // The other file must still merge cleanly; this one is given.
                check(&cut, MergeSide::Ours, None, Some(resolved));
                check(&cut, MergeSide::Theirs, None, Some(resolved));
            }
        }
    }
}
