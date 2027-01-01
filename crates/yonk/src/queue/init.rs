//! `yonk queue init`: write the GitHub Actions workflow that runs the merge
//! queue (bead yonk-1lp83.55).
//!
//! The workflow is the one in `docs/guides/merge-queue.md`, with this
//! repository's main branch, toolchains and test command. The queue tests each
//! merge in a fresh worktree, so the installs are part of the test command,
//! joined with `&&`: a failed install fails the test. Everything taken from the
//! repository enters the YAML through [`quote`] and the shell through
//! [`sh_quote`].
//!
//! With `--test-workflow` the queue starts the repository's own CI workflow
//! instead. That file is the team's: it is only read, by the small YAML reader
//! at the end of this module (the triggers and each job's `if`, no more).
//!
//! With `--app-client-id` as well, the `run` job pushes as a GitHub App of the
//! organization, with a token that it gets for its own OIDC token: no key is
//! stored. No code of a pull request may run in that job, so it needs
//! `--test-workflow`.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{bail, Context as _, Result};
use clap::Args;
use yonk_core::queue::git::{sh_quote, Git};

use super::from_mergify::{self, Plan, Workflow};
use crate::ci_init::{
    js_install, python_install, quote, test_commands, toolchain_steps, write_workflow,
};
use crate::verify_cmd::RunCmd;

/// The workflow file, relative to the repository root.
const WORKFLOW_PATH: &str = ".github/workflows/yonk-queue.yml";

/// The action that trades the job's OIDC token for the App's, v3.5.0: the first
/// version that needs no private key. Pinned, because it sees that token.
const APP_TOKEN_ACTION: &str =
    "actions/create-github-app-token@acaece7d8da19e4b5d04e168913c70a76932682e # v3.5.0";

/// The first release whose Yonk has `queue run --watch-only`. The Action stops
/// an older one, and installs an older one unless the workflow names a version.
const WATCH_ONLY_SINCE: &str = "0.0.1-beta.2";

/// Allows the workflow's events in a public repository, where GitHub blocks
/// `pull_request_target` unless a policy allows it. The rule lists every event
/// the file may start on, so keep it in step with [`render`]'s `on:`. The same
/// command is in `docs/guides/merge-queue.md`; `tests/queue_init.rs` checks
/// both. `gh` fills in `{owner}` and `{repo}`.
const PUBLIC_POLICY: &str = r#"gh api --method POST 'repos/{owner}/{repo}/actions/policies' \
  -H 'X-GitHub-Api-Version: 2026-03-10' --input - <<'EOF'
{
  "name": "Yonk queue",
  "enforcement": "active",
  "conditions": {
    "workflow_path": { "include": [".github/workflows/yonk-queue.yml"], "exclude": [] }
  },
  "rules": [
    {
      "type": "restrict_action_events",
      "parameters": { "allowed_events": ["pull_request_target", "push", "workflow_dispatch"] }
    }
  ]
}
EOF"#;

#[derive(Args, Debug)]
pub struct InitArgs {
    /// Replace the workflow if there is one.
    #[arg(long)]
    pub force: bool,
    /// Shell command that tests a merge, instead of the installs this
    /// repository needs and `yonk verify`. It runs in a fresh worktree, so it
    /// must install what the tests need.
    #[arg(long, value_name = "CMD")]
    pub test_cmd: Option<String>,
    /// Test each merge with this workflow of the repository, such as `ci.yml`,
    /// instead of a command: the job that can push to main then runs no pull
    /// request code. It needs a `workflow_dispatch` trigger.
    #[arg(long, value_name = "FILE", conflicts_with = "test_cmd")]
    pub test_workflow: Option<String>,
    /// Land as this GitHub App of your organization, with no stored key: the
    /// workflow gets the App's token with its own OIDC token (in GitHub's
    /// public preview). For a protected main; needs `--test-workflow`.
    #[arg(long, value_name = "ID")]
    pub app_client_id: Option<String>,
    /// Write a trial: each pull request's comment says what would have happened,
    /// and nothing lands.
    // A trial pushes nothing to main, so it has no use for the App's token.
    #[arg(long, conflicts_with = "app_client_id")]
    pub watch_only: bool,
    /// Write the queue that a Mergify configuration file asks for, as a trial,
    /// and list what is carried over, done another way and not possible. Reads
    /// PATH, or else Mergify's own file in the repository.
    #[arg(long, value_name = "PATH", conflicts_with = "app_client_id")]
    pub from_mergify: Option<Option<PathBuf>>,
    /// Set by the global `--dry-run`: print the workflow, write nothing.
    #[arg(skip)]
    pub dry_run: bool,
}

/// `main` is the `--main` flag, if given.
pub fn run(start: &Path, main: Option<&str>, args: &InitArgs) -> Result<ExitCode> {
    // Git finds the repository from the directory; a hook's GIT_DIR would point
    // it somewhere else.
    for var in ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"] {
        std::env::remove_var(var);
    }
    let app = args.app_client_id.as_deref();
    if let Some(id) = app {
        if args.test_workflow.is_none() {
            bail!(
                "--app-client-id needs --test-workflow: with a test command, the pull requests' \
                 code runs in the job that can ask for the App's token, and could push anything \
                 to main"
            );
        }
        check_client_id(id)?;
    }
    let mut git = Git {
        repo: start.to_path_buf(),
    };
    let top = git
        .run(&["rev-parse", "--show-toplevel"])
        .context("not inside a git repository with a working tree")?;
    let root = PathBuf::from(top.trim_end_matches(['\r', '\n']));
    git.repo.clone_from(&root);

    let mut plan = match &args.from_mergify {
        Some(path) => Some(from_mergify::load(&root, start, path.as_deref(), main)?),
        None => None,
    };
    // A queue read from another one is tried before it lands anything.
    let trial = args.watch_only || plan.is_some();
    let main = main_branch(&git, main.or(plan.as_ref().and_then(|p| p.main.as_deref())))?;
    let found = plan.as_mut().and_then(|plan| {
        let given = args.test_workflow.as_deref();
        plan.place_checks(&workflows(&root), given, args.test_cmd.is_some())
    });
    let test_workflow = args.test_workflow.clone().or(found);
    let (cmds, workflow, warnings) = match &test_workflow {
        Some(file) => {
            let own = own_workflow(&root, file)?;
            let test = format!("test-workflow: {}", quote(&own.name)?);
            (
                Vec::new(),
                render(&root, &main, &[], &test, app, trial, plan.as_ref())?,
                own.warnings,
            )
        }
        None => {
            let cmds = test_commands(&root)?;
            let test = match &args.test_cmd {
                Some(cmd) if cmd.trim().is_empty() => {
                    bail!("`--test-cmd` is blank; the queue must test what it lands")
                }
                Some(cmd) => cmd.clone(),
                None if cmds.is_empty() => bail!(
                    "no tests found, and a queue that tests nothing would land anything; \
                     pass the command that tests this repository with --test-cmd"
                ),
                None => test_command(&root, &cmds)?,
            };
            let test = quote(&test).context("the test command can't go in the workflow")?;
            let test = format!("test-command: {test}");
            let workflow = render(&root, &main, &cmds, &test, None, trial, plan.as_ref())?;
            (cmds, workflow, Vec::new())
        }
    };

    if args.dry_run {
        print!("{workflow}");
    } else {
        for dir in [".github", ".github/workflows"] {
            let dir = root.join(dir);
            if dir.is_symlink() {
                bail!("{} is a symlink; remove it first", dir.display());
            }
        }
        let path = root.join(WORKFLOW_PATH);
        write_workflow(&path, &workflow, args.force)?;
        println!("wrote {}", path.display());
    }
    for warning in warnings {
        eprintln!("yonk queue init: warning: {warning}");
    }
    if let Some(plan) = &plan {
        eprintln!("{}", plan.report());
    }
    let label = plan.as_ref().and_then(|p| p.label.as_deref());
    notes(
        &main,
        &cmds,
        args,
        trial,
        test_workflow.is_some(),
        label.unwrap_or("queue"),
    );
    if test_workflow.is_none() {
        if let Some(name) = pull_request_workflow(&root) {
            eprintln!(
                "\nyonk queue init: note: to test merges in your own CI, away from the token \
                 that can push, pass --test-workflow {name}"
            );
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// The repository's workflows, other than the queue's, with their jobs.
fn workflows(root: &Path) -> Vec<Workflow> {
    let Ok(dir) = std::fs::read_dir(root.join(WORKFLOWS)) else {
        return Vec::new();
    };
    let mut names: Vec<String> = dir
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| workflow_name(name) && !WORKFLOW_PATH.ends_with(&format!("/{name}")))
        .collect();
    names.sort();
    names
        .into_iter()
        .filter_map(|name| {
            let text = std::fs::read_to_string(root.join(WORKFLOWS).join(&name)).ok()?;
            let startable = triggers(&text)
                .events
                .iter()
                .any(|(event, _)| event == "workflow_dispatch");
            Some(Workflow {
                jobs: job_names(&text),
                name,
                startable,
            })
        })
        .collect()
}

/// Each job's id, and its `name` if it has one.
fn job_names(text: &str) -> Vec<String> {
    let top = entries(&significant(text));
    let Some((_, inline, block)) = top.into_iter().find(|(key, ..)| key == "jobs") else {
        return Vec::new();
    };
    let Yaml::Map(jobs) = value(&inline, &block) else {
        return Vec::new();
    };
    jobs.into_iter()
        .flat_map(|(id, job)| {
            let name = job.get("name").map(|n| n.strings().concat());
            std::iter::once(id).chain(name)
        })
        .collect()
}

/// Refuse what can't be a client ID, above all the App's numeric ID, which
/// GitHub doesn't take without a private key. The value is not repeated: it
/// could be a key that was pasted by mistake.
fn check_client_id(id: &str) -> Result<()> {
    if !id.is_empty() && id.chars().all(|c| c.is_ascii_digit()) {
        bail!(
            "--app-client-id is the App's numeric App ID; pass its Client ID, which is next to \
             it on the App's settings page and starts with `Iv`"
        );
    }
    let plain = |c: char| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-');
    if id.is_empty() || id.len() > 64 || !id.chars().all(plain) {
        bail!(
            "--app-client-id is not a Client ID: copy it from the App's settings page; it \
             starts with `Iv`"
        );
    }
    Ok(())
}

/// The branch PRs land on: the flag, else what the repository says.
fn main_branch(git: &Git, flag: Option<&str>) -> Result<String> {
    let main = match flag {
        Some(main) => main.to_string(),
        None => find_main(git)?
            .context("can't tell which branch pull requests land on; name it with --main")?,
    };
    let full = format!("refs/heads/{main}");
    if main.starts_with('-') || git.run(&["check-ref-format", &full]).is_err() {
        bail!("{main:?} is not a valid branch name; pass another with --main");
    }
    Ok(main)
}

fn find_main(git: &Git) -> Result<Option<String>> {
    const ORIGIN: &str = "refs/remotes/origin/";
    let exists = |name: &str| git.run(&["show-ref", "--verify", "--quiet", name]).is_ok();
    let target = |name: &str| {
        let target = git.run(&["symbolic-ref", "--quiet", name]).ok()?;
        Some(target.trim_end_matches(['\r', '\n']).to_string())
    };
    // origin/HEAD can name a branch that is gone since the clone.
    if let Some(head) = target("refs/remotes/origin/HEAD").filter(|t| exists(t)) {
        if let Some(main) = head.strip_prefix(ORIGIN) {
            return Ok(Some(main.to_string()));
        }
    }
    for name in ["main", "master"] {
        if exists(&format!("{ORIGIN}{name}")) || exists(&format!("refs/heads/{name}")) {
            return Ok(Some(name.to_string()));
        }
    }
    if git.rev_parse("HEAD")?.is_some() {
        return Ok(None);
    }
    // No commits yet: the branch the first one will be on.
    Ok(target("HEAD").and_then(|t| t.strip_prefix("refs/heads/").map(String::from)))
}

/// Installs what `cmds` need, each once, then runs the affected tests.
fn test_command(root: &Path, cmds: &[RunCmd]) -> Result<String> {
    let mut parts: Vec<String> = Vec::new();
    for cmd in cmds {
        let (dir, install) = match cmd.program.as_str() {
            "npx" => {
                let (dir, install) = js_install(root, &cmd.dir);
                (dir, install.to_string())
            }
            "pytest" => (cmd.dir.as_str(), python_install(&root.join(&cmd.dir))?),
            _ => continue,
        };
        let part = match dir {
            "" => install,
            dir => format!("(cd {} && {install})", sh_quote(&format!("./{dir}"))),
        };
        if !parts.contains(&part) {
            parts.push(part);
        }
    }
    parts.push(r#"yonk verify --base "$YONK_QUEUE_BASE""#.into());
    Ok(parts.join(" && "))
}

/// `branch` as a filter that matches only itself. Of the characters a filter
/// gives a meaning, a branch name can only hold `+` and `!`, and `!` has one
/// only at the start.
fn branch_filter(branch: &str) -> String {
    let escaped = branch.replace('+', r"\+");
    match escaped.starts_with('!') {
        true => format!(r"\{escaped}"),
        false => escaped,
    }
}

/// `test` is the `run` step's input that says how a merge is tested. `app` is
/// the client ID of the App that pushes; only with the repository's own workflow.
/// `trial` writes a workflow that lands nothing, never with `app`. `plan` has
/// the label and the inputs of another queue's configuration.
fn render(
    root: &Path,
    main: &str,
    cmds: &[RunCmd],
    test: &str,
    app: Option<&str>,
    trial: bool,
    plan: Option<&Plan>,
) -> Result<String> {
    let own_ci = test.starts_with("test-workflow:");
    // The installs run in the test command, not in the checkout.
    let toolchains: String = toolchain_steps(root, cmds)?
        .into_iter()
        .filter(|step| step.starts_with("      - uses: "))
        .collect();
    let (warning, actions, install) = if own_ci {
        (
            "# The queued pull requests are tested by your own workflow, so no job here runs\n\
             # their code next to the token that can push.",
            "\n  actions: write               # start the workflow that tests a merge\
             \n  checks: read                 # see that a job ran past its time limit",
            String::new(),
        )
    } else {
        (
            "# `run` executes the code of the queued pull requests in a job that can write to\n\
             # this repository: never queue one from a fork.",
            "",
            format!(
                r#"      # The test command installs into the worktree it tests; Git must not take
      # that for a change.
      - name: Ignore installed files
        run: |
          mkdir -p .git/info
          printf '%s\n' 'node_modules/' '*.egg-info/' >> .git/info/exclude
{toolchains}"#
            ),
        )
    };
    let title = match trial {
        false => {
            "# Lands pull requests labeled `queue` once their merge onto main passes the tests."
        }
        true => {
            "# A trial: tests pull requests labeled `queue` and comments what would have\n\
             # happened. Nothing lands."
        }
    };
    // The trial's `run` job pushes nothing, unless the queue has to push the
    // branch that the repository's own workflow tests.
    let warning = match trial && !own_ci {
        false => warning,
        true => {
            "# `run` executes the code of the queued pull requests in a job that can comment on\n\
             # them: never queue one from a fork."
        }
    };
    let trial_inputs = match trial {
        true => format!(
            "          # A trial: nothing lands. `false` starts landing.\n          \
             watch-only: true\n          \
             version: {WATCH_ONLY_SINCE}        # the first with `watch-only`\n"
        ),
        false => String::new(),
    };
    let trial_comment = match trial {
        true => String::new(),
        false => format!(
            "\n          # Only try the queue, and land nothing (needs `version: {WATCH_ONLY_SINCE}`).\
             \n          # watch-only: true"
        ),
    };
    let set = plan.map_or(&[][..], |p| &p.inputs);
    let has = |name: &str| set.iter().any(|(n, _)| *n == name);
    let set_inputs: String = set
        .iter()
        .map(|(name, value)| format!("          {name}: {value}\n"))
        .collect();
    // What is set already is not offered again.
    let mut offered = String::new();
    for (name, value) in [("parallel", "4"), ("adaptive-batch", "true")] {
        if !has(name) {
            let _ = write!(offered, "\n          # {name}: {value}");
        }
    }
    let about = match offered.is_empty() {
        true => "",
        false => {
            "          # Test up to 4 batches at once (give each its own ports and caches by\n          \
             # YONK_QUEUE_SLOT), and make batches smaller while tests often fail."
        }
    };
    // A job's `permissions` replace the workflow's, so they name all it needs.
    // The App's token does the pushing: the job's own only has to read.
    let (rights, app_step, app_token, app_limit) = match app {
        Some(id) => (
            r#"    permissions:
      contents: read             # the App pushes, not this job's own token
      pull-requests: write       # comment on PRs and remove the label
      actions: write             # start the workflow that tests a merge, and this one again
      id-token: write            # get the App's token; no key is stored
"#,
            format!(
                r#"      # Trades this job's OIDC token for the App's. It lasts one hour.
      - id: app-token
        uses: {APP_TOKEN_ACTION}
        with:
          client-id: {}
          permission-contents: write
          # If pull requests may change workflows; the App needs it too.
          # permission-workflows: write
"#,
                quote(id)?
            ),
            "\n          token: ${{ steps.app-token.outputs.token }}",
            "          # 50 minutes: no new batch after that, so that the last one still lands
          # while the App's token works. Then this workflow starts itself again.
          stop-after: 3000
",
        ),
        None if trial && !own_ci => (
            r#"    permissions:                 # a trial; to land, `contents: write` and `watch-only: false`
      contents: read             # this job can't push to main
      pull-requests: write       # comment on PRs
"#,
            String::new(),
            "",
            "",
        ),
        None => ("", String::new(), "", ""),
    };
    let filter = quote(&branch_filter(main))?;
    let main = quote(main)?;
    let written = format!(
        r#"{title}
# Written by `yonk queue init`; add --force to write it again.
#
{warning}
name: Yonk queue
on:
  pull_request_target:
    types: [labeled, unlabeled, closed, synchronize, edited]
  push:
    branches:
      - {filter}
  workflow_dispatch:
    inputs:                      # a run started for one pull request
      pr:
        description: Pull request to queue
      head:
        description: Its head commit
permissions:
  contents: write              # push to main and refs/yonk/queue
  pull-requests: write         # comment on PRs and remove the label{actions}
env:
  YONK_APP: 'false'              # 'true': the label queues nothing; a run started for the pull request does
jobs:
  entry:                       # label added: enqueue; removed, PR closed, new commits or new base: dequeue
    if: inputs.pr != '' || github.event.action == 'closed' || github.event.label.name == 'queue' || ((github.event.action == 'synchronize' || (github.event.action == 'edited' && github.event.changes.base)) && contains(github.event.pull_request.labels.*.name, 'queue'))
    runs-on: ubuntu-latest
    concurrency: yonk-queue-pr-${{{{ github.event.pull_request.number || inputs.pr }}}}
    steps:
      - name: Refuse a pull request from a fork
        if: github.event.action == 'labeled' && github.event.pull_request.head.repo.full_name != github.repository
        run: |
          echo "::error::The merge queue does not take pull requests from forks."
          exit 1
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0
      - name: Check that the pull request is as it was when this run was asked for
        if: env.YONK_APP == 'true' && inputs.pr != ''
        env:
          GH_TOKEN: ${{{{ github.token }}}}
          PR: ${{{{ inputs.pr }}}}
          HEAD: ${{{{ inputs.head }}}}
        run: |
          now=$(gh pr view "$PR" --repo "$GITHUB_REPOSITORY" --json state,headRefOid,baseRefName,isCrossRepository,labels --jq '[.state, .headRefOid, .baseRefName, .isCrossRepository, any(.labels[]; .name | ascii_downcase == "queue")] | @tsv')
          if [ "$now" != "$(printf 'OPEN\t%s\t%s\tfalse\ttrue' "$HEAD" "$GITHUB_REF_NAME")" ]; then
            echo "::error::#$PR is closed, unlabelled, from a fork or has moved since it was checked: not queued."
            exit 1
          fi
      - if: (env.YONK_APP == 'true' && inputs.pr != '') || (env.YONK_APP != 'true' && github.event.action == 'labeled')
        uses: kaiserarg/yonk/action/queue@main
        with:
          command: enqueue
          main: {main}
          pr: ${{{{ github.event.pull_request.number || inputs.pr }}}}
          head: ${{{{ github.event.pull_request.head.sha || inputs.head }}}}
      - if: github.event_name == 'pull_request_target' && github.event.action != 'labeled'
        uses: kaiserarg/yonk/action/queue@main
        with:
          command: dequeue
          main: {main}
          pr: ${{{{ github.event.pull_request.number }}}}
  run:                         # after an enqueue, a push to main or by hand
    needs: entry
    if: ${{{{ !failure() && !cancelled() && (github.event_name != 'pull_request_target' || (github.event.action == 'labeled' && github.event.label.name == 'queue')) }}}}
    runs-on: ubuntu-latest
    concurrency: yonk-queue    # one run at a time
{rights}    steps:
{app_step}      - uses: actions/checkout@v4
        with:
          fetch-depth: 0{app_token}
{install}      - uses: kaiserarg/yonk/action/queue@main
        with:
          command: run
          main: {main}
          # Sends back a PR that `yonk check` finds would break main, even if the tests pass.
          strict-check: true
          {test}
{set_inputs}{trial_inputs}{app_limit}{about}{offered}
          # record: true               # keep an audit entry for each landing, with who queued it{trial_comment}
"#
    );
    Ok(match plan.and_then(|p| p.label.as_deref()) {
        Some(label) if label != "queue" => relabel(&written, label)?,
        _ => written,
    })
}

/// The workflow with `label` instead of `queue` as the label that queues.
/// `label` holds no quote, `#` or `: ` (see `plain_label`).
fn relabel(workflow: &str, label: &str) -> Result<String> {
    // GitHub's `==` ignores case, and `jq` is given the name in lower case.
    let lower = label.to_ascii_lowercase();
    let input = format!("          label: {}\n", quote(label)?);
    let mut out = workflow
        .replace("labeled `queue`", &format!("labeled `{label}`"))
        .replace("label.name == 'queue'", &format!("label.name == '{label}'"))
        .replace(
            "labels.*.name, 'queue')",
            &format!("labels.*.name, '{label}')"),
        )
        .replace("== \"queue\")", &format!("== \"{lower}\")"));
    for command in ["enqueue", "dequeue", "run"] {
        let line = format!("          command: {command}\n");
        out = out.replace(&line, &format!("{line}{input}"));
    }
    Ok(out)
}

/// What is left for a person, on stderr: a dry run prints only YAML on stdout.
fn notes(main: &str, cmds: &[RunCmd], args: &InitArgs, trial: bool, own_ci: bool, label: &str) {
    let app = args.app_client_id.is_some();
    if args.test_cmd.is_some() {
        eprintln!(
            "yonk queue init: note: --test-cmd runs in a fresh worktree of each merge, so it \
             must install the dependencies itself"
        );
    }
    if cmds.iter().any(|c| c.program == "bun") {
        eprintln!(
            "yonk queue init: note: some tests run with Bun, which the workflow doesn't set up; \
             add an `oven-sh/setup-bun` step to the `run` job, and `bun install` to the start of \
             `test-command` if they have dependencies"
        );
    }
    // A trial pushes nothing to main.
    let when = match trial {
        true => "Not needed for the trial, only to land: ",
        false => "",
    };
    let key = if app {
        format!(
            "Let the App push to {main:?}. This is in GitHub's public preview, and only for
     organizations:
     a. In the organization's settings, make a GitHub App that can be installed only on this
        account, with the repository permission Contents: Read and write. If pull requests may
        change workflows, also give it Workflows: Read and write, and take the `# ` off
        `permission-workflows` in the file. Don't make a private key.
     b. Install the App on this repository only.
     c. In the App's settings, under Workload federation, add a policy: this repository, the
        workflow file {WORKFLOW_PATH}, the repository's default branch, and
        the events pull_request_target, push and workflow_dispatch.
     d. In the repository's rulesets, add the App as a bypass actor, with the mode Exempt, to
        the one that restricts updates of {main:?}. Keep reviews and checks in a second ruleset
        that the App doesn't bypass.
     The App's token lasts one hour. The queue starts no new batch after 50 minutes, and starts
     its workflow again for the pull requests that are left."
        )
    } else {
        format!(
            "{when}If {main:?} is protected, the workflow's own token can't push to it. Store the token of
     a GitHub App or a person allowed to bypass the protection as a secret, and pass it as
     `token` to `actions/checkout` in the `run` job."
        )
    };
    let fork = match (own_ci, trial) {
        (true, _) => {
            "no job of this workflow runs its code, but your own workflow does, with your secrets."
        }
        (false, true) => "the `run` job executes its code.",
        (false, false) => "the `run` job executes its code with a write token.",
    };
    let (result, landing) = if trial {
        // With its own workflow the job already has the rights to land.
        let change = match own_ci {
            true => "change `watch-only: true` to `watch-only: false` in the `run` job",
            false => {
                "in the `run` job, change `watch-only: true` to `watch-only: false`, and
`contents: read` to `contents: write` (or write the file again without --watch-only, with
--force)"
            }
        };
        (
            "Its comment says \"Trial: this would have landed\" or \"Trial: this would have been
     sent back\", and why; the run's log is in the Actions tab. Nothing lands.",
            format!(
                "The `run` step asks for Yonk {WATCH_ONLY_SINCE}. If that release isn't out yet, no
release has `watch-only`: the run then fails, and nothing lands.
To start landing, first take the label off the pull requests that should not land yet, then
{change}."
            ),
        )
    } else {
        (
            "Its comment says that it landed, or why it was sent back; the run's log is in the
     Actions tab.",
            "A pull request that passes lands right away. To only try the queue first, write the
workflow again with --watch-only and --force."
                .to_string(),
        )
    };
    let create = match label.contains(' ') {
        true => sh_quote(label),
        false => label.to_string(),
    };
    eprintln!(
        "\nLeft for you to do:
  1. Commit {WORKFLOW_PATH} to the repository's default branch.
  2. Create the label that queues a pull request:
       gh label create {create} --description \"Land this with the merge queue\"
  3. {key}
  4. Add the label `{label}` to a pull request. {result}
{landing}
Never queue a pull request from a fork: {fork}"
    );
    eprintln!(
        "
In a public repository, also allow the workflow's events, or the label does nothing: GitHub
blocks `pull_request_target` there by default. Run this once, as an admin of the repository
(private and internal repositories don't need it):

{PUBLIC_POLICY}"
    );
}

const WORKFLOWS: &str = ".github/workflows/";

/// What `--test-workflow` needs from the workflow it names.
struct OwnWorkflow {
    /// The file's name, as the Action takes it.
    name: String,
    warnings: Vec<String>,
}

/// Whether the Action takes `name` as `test-workflow`.
fn workflow_name(name: &str) -> bool {
    (name.ends_with(".yml") || name.ends_with(".yaml"))
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// Read `file` (a name in `.github/workflows`, or its path from the root) and
/// check that the queue can start it. Nothing is written.
fn own_workflow(root: &Path, file: &str) -> Result<OwnWorkflow> {
    let name = file.strip_prefix(WORKFLOWS).unwrap_or(file);
    if name.contains('/') || name.contains('\\') {
        bail!("{file:?} is not in {WORKFLOWS}, the only place GitHub runs workflows from");
    }
    if !workflow_name(name) {
        bail!(
            "{name:?} is not a name the queue takes: letters, digits, `_`, `.` and `-`, \
             ending in .yml or .yaml"
        );
    }
    let path = format!("{WORKFLOWS}{name}");
    if path == WORKFLOW_PATH {
        bail!("{path} is the queue's own workflow; name the one that runs your tests");
    }
    let full = root.join(&path);
    if !full.is_file() {
        bail!("there is no {path}; --test-workflow names a workflow of this repository");
    }
    let text = std::fs::read_to_string(&full).with_context(|| format!("reading {path}"))?;
    let on = triggers(&text);
    if !on
        .events
        .iter()
        .any(|(event, _)| event == "workflow_dispatch")
    {
        bail!(
            "{path} has no `workflow_dispatch` trigger, so the queue can't start it. \
             Nothing was changed. {}\nPut that on the default branch, then run this again.",
            on.lines_to_add()
        );
    }

    let mut warnings = Vec::new();
    for job in pull_request_only_jobs(&text) {
        warnings.push(format!(
            "job `{job}` of {path} has `if: github.event_name == 'pull_request'`: it is skipped \
             when the queue starts the workflow, and a skipped job doesn't fail the merge"
        ));
    }
    if on
        .events
        .iter()
        .any(|(e, filters)| e == "push" && runs_on_queue_branches(filters))
    {
        warnings.push(format!(
            "the `push` trigger of {path} isn't limited to branches: with an app or personal \
             token in `actions/checkout`, the queue's temporary branch starts it a second time. \
             Add `branches: [<your main branch>]` under `push:`"
        ));
    }
    Ok(OwnWorkflow {
        name: name.to_string(),
        warnings,
    })
}

/// The first workflow by name, other than the queue's, that runs on pull
/// requests. Only for a hint, so what can't be read is passed over.
fn pull_request_workflow(root: &Path) -> Option<String> {
    let mut names: Vec<String> = std::fs::read_dir(root.join(WORKFLOWS))
        .ok()?
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| workflow_name(name) && !WORKFLOW_PATH.ends_with(&format!("/{name}")))
        .collect();
    names.sort();
    names.into_iter().find(|name| {
        std::fs::read_to_string(root.join(WORKFLOWS).join(name)).is_ok_and(|text| {
            triggers(&text)
                .events
                .iter()
                .any(|(event, _)| event == "pull_request")
        })
    })
}

/// Whether a `push` trigger with these filters also runs on `yonk-queue/**`.
fn runs_on_queue_branches(filters: &Yaml) -> bool {
    let names = |key| filters.get(key).map(Yaml::strings);
    match (names("branches"), names("branches-ignore")) {
        (Some(only), _) => only
            .iter()
            .any(|b| *b == "**" || b.starts_with("yonk-queue")),
        (None, Some(ignored)) => !ignored
            .iter()
            .any(|b| *b == "**" || b.starts_with("yonk-queue")),
        // Only tags: no branch starts it.
        (None, None) => filters.get("tags").is_none() && filters.get("tags-ignore").is_none(),
    }
}

/// The jobs whose `if` asks for a pull request event and not for the queue's.
fn pull_request_only_jobs(text: &str) -> Vec<String> {
    let top = entries(&significant(text));
    let Some((_, inline, block)) = top.into_iter().find(|(key, ..)| key == "jobs") else {
        return Vec::new();
    };
    let Yaml::Map(jobs) = value(&inline, &block) else {
        return Vec::new();
    };
    jobs.into_iter()
        .filter(|(_, job)| {
            job.get("if").map(Yaml::strings).is_some_and(|cond| {
                let cond: String = cond.concat().split_whitespace().collect();
                let cond = cond.replace('"', "'");
                cond.contains("github.event_name=='pull_request'")
                    && !cond.contains("workflow_dispatch")
            })
        })
        .map(|(name, _)| name)
        .collect()
}

/// How `on:` is written, which decides what to add to it.
enum Form {
    Missing,
    One(String),
    FlowList(Vec<String>),
    BlockList,
    FlowMap,
    BlockMap,
}

struct Triggers {
    /// Each event with its filters.
    events: Vec<(String, Yaml)>,
    form: Form,
}

impl Triggers {
    fn lines_to_add(&self) -> String {
        const ADD: &str = "workflow_dispatch";
        const NOTE: &str = "# lets the merge queue start it";
        match &self.form {
            Form::Missing => format!("Add:\n\non:\n  {ADD}:  {NOTE}"),
            Form::One(event) => {
                format!("Replace `on: {event}` with:\n\non:\n  {event}:\n  {ADD}:  {NOTE}")
            }
            Form::FlowList(events) => format!(
                "Add it to the list:\n\non: [{}]",
                events
                    .iter()
                    .map(String::as_str)
                    .chain([ADD])
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
            Form::BlockList => format!("Add under `on:`:\n\n  - {ADD}  {NOTE}"),
            Form::FlowMap => format!("Add `{ADD}: {{}}` inside the braces of `on:`."),
            Form::BlockMap => format!("Add under `on:`:\n\n  {ADD}:  {NOTE}"),
        }
    }
}

fn triggers(text: &str) -> Triggers {
    let top = entries(&significant(text));
    let Some((_, inline, block)) = top.into_iter().find(|(key, ..)| key == "on") else {
        return Triggers {
            events: Vec::new(),
            form: Form::Missing,
        };
    };
    let flow = inline.starts_with(['[', '{']);
    let node = value(&inline, &block);
    let none = || Yaml::Map(Vec::new());
    let (events, form) = match node {
        Yaml::Scalar(event) if !event.is_empty() => {
            (vec![(event.clone(), none())], Form::One(event))
        }
        Yaml::Scalar(_) => (Vec::new(), Form::Missing),
        Yaml::List(items) => {
            let names: Vec<String> = items
                .iter()
                .flat_map(Yaml::strings)
                .map(String::from)
                .collect();
            let events = names.iter().map(|n| (n.clone(), none())).collect();
            let form = if flow {
                Form::FlowList(names)
            } else {
                Form::BlockList
            };
            (events, form)
        }
        Yaml::Map(events) => (events, if flow { Form::FlowMap } else { Form::BlockMap }),
    };
    Triggers { events, form }
}

/// The part of YAML a workflow's triggers and job conditions are written in:
/// block and flow collections, quoted and plain scalars, block scalars.
/// Anchors and aliases are not followed.
#[derive(Debug, PartialEq)]
enum Yaml {
    Scalar(String),
    List(Vec<Yaml>),
    Map(Vec<(String, Yaml)>),
}

impl Yaml {
    fn get(&self, key: &str) -> Option<&Yaml> {
        match self {
            Yaml::Map(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    /// The scalar itself, or the scalars of a list.
    fn strings(&self) -> Vec<&str> {
        match self {
            Yaml::Scalar(s) => vec![s],
            Yaml::List(items) => items.iter().flat_map(Yaml::strings).collect(),
            Yaml::Map(_) => Vec::new(),
        }
    }
}

/// The lines that say something: no blank lines, comments or document marks.
fn significant(text: &str) -> Vec<&str> {
    text.trim_start_matches('\u{feff}')
        .lines()
        .filter(|line| {
            let t = line.trim();
            !t.is_empty() && !t.starts_with('#') && *line != "---"
        })
        .collect()
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

fn is_item(line: &str) -> bool {
    let t = line.trim_start();
    t == "-" || t.starts_with("- ")
}

/// `text` without a comment outside quotes.
fn uncommented(text: &str) -> &str {
    let mut quote = None;
    let mut before = ' ';
    for (i, c) in text.char_indices() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == '#' && before.is_whitespace() => return text[..i].trim_end(),
            // A quote only opens a scalar, it can't be inside a plain one.
            None if matches!(c, '"' | '\'') && !before.is_alphanumeric() => quote = Some(c),
            None => {}
        }
        before = c;
    }
    text.trim_end()
}

fn unquoted(text: &str) -> String {
    let text = text.trim();
    for quote in ['"', '\''] {
        if let Some(inner) = text.strip_prefix(quote).and_then(|t| t.strip_suffix(quote)) {
            return inner.replace("''", "'");
        }
    }
    text.to_string()
}

/// `key: rest` as `(key, rest)`.
fn key_value(text: &str) -> Option<(String, &str)> {
    let text = text.trim();
    let (key, rest) = text
        .match_indices(':')
        .map(|(i, _)| (&text[..i], &text[i + 1..]))
        .find(|(_, rest)| rest.is_empty() || rest.starts_with(char::is_whitespace))?;
    Some((unquoted(key), uncommented(rest.trim_start())))
}

/// The keys of a block mapping, each with what follows on its line and the
/// lines that belong to it.
fn entries<'a>(lines: &[&'a str]) -> Vec<(String, String, Vec<&'a str>)> {
    let Some(at) = lines.first().map(|l| indent(l)) else {
        return Vec::new();
    };
    let mut out: Vec<(String, String, Vec<&str>)> = Vec::new();
    for &line in lines {
        // A list may sit at the indentation of its key.
        let own = indent(line) <= at && !is_item(line);
        match (own, key_value(line)) {
            (true, Some((key, rest))) => out.push((key, rest.to_string(), Vec::new())),
            _ => {
                if let Some(last) = out.last_mut() {
                    last.2.push(line);
                }
            }
        }
    }
    out
}

/// The value written as `inline` after a key or `-`, with its `block` below.
fn value(inline: &str, block: &[&str]) -> Yaml {
    let rest = || block.iter().map(|l| uncommented(l.trim()));
    if inline.starts_with(['[', '{']) {
        let text: Vec<&str> = [inline].into_iter().chain(rest()).collect();
        return flow(&mut text.join(" ").chars().peekable());
    }
    if inline.starts_with(['|', '>']) {
        let text: Vec<&str> = block.iter().map(|l| l.trim()).collect();
        return Yaml::Scalar(text.join(" "));
    }
    // A plain or quoted scalar, which may go on over more lines.
    if !inline.is_empty() && !inline.starts_with(['&', '!']) {
        let text: Vec<&str> = [inline].into_iter().chain(rest()).collect();
        return Yaml::Scalar(unquoted(&text.join(" ")));
    }
    let Some(first) = block.first() else {
        return Yaml::Scalar(String::new());
    };
    if is_item(first) {
        let at = indent(first);
        let mut items: Vec<Vec<&str>> = Vec::new();
        for &line in block {
            if indent(line) <= at && is_item(line) {
                items.push(vec![line]);
            } else if let Some(item) = items.last_mut() {
                item.push(line);
            }
        }
        return Yaml::List(
            items
                .iter()
                .map(|item| {
                    let head = uncommented(item[0].trim_start()[1..].trim_start());
                    value(head, &item[1..])
                })
                .collect(),
        );
    }
    if key_value(first).is_none() {
        // A scalar or flow collection that starts on the line below its key.
        let head = uncommented(first.trim());
        return value(head, &block[1..]);
    }
    Yaml::Map(
        entries(block)
            .into_iter()
            .map(|(key, inline, block)| (key, value(&inline, &block)))
            .collect(),
    )
}

/// One flow value: `[a, b]`, `{k: v}` or a scalar.
fn flow(chars: &mut std::iter::Peekable<std::str::Chars<'_>>) -> Yaml {
    while chars.next_if(|c| c.is_whitespace()).is_some() {}
    let Some(open) = chars.next_if(|c| matches!(c, '[' | '{')) else {
        let mut text = String::new();
        let mut quote = None;
        while let Some(&c) = chars.peek() {
            match quote {
                Some(q) if c == q => quote = None,
                Some(_) => {}
                None if matches!(c, ',' | ']' | '}') => break,
                // `key: value` ends the key; `refs:x` does not.
                None if c == ':' => {
                    let mut after = chars.clone();
                    after.next();
                    if text.ends_with(['\'', '"'])
                        || after.peek().map_or(true, |n| n.is_whitespace())
                    {
                        break;
                    }
                }
                None if matches!(c, '"' | '\'') && text.trim().is_empty() => quote = Some(c),
                None => {}
            }
            text.push(c);
            chars.next();
        }
        return Yaml::Scalar(unquoted(&text));
    };
    let (mut list, mut map) = (Vec::new(), Vec::new());
    loop {
        while chars.next_if(|c| c.is_whitespace() || *c == ',').is_some() {}
        match chars.peek() {
            None => break,
            Some(']' | '}') => {
                chars.next();
                break;
            }
            Some(_) => {}
        }
        if open == '[' {
            list.push(flow(chars));
        } else {
            let Yaml::Scalar(key) = flow(chars) else {
                break;
            };
            while chars.next_if(|c| c.is_whitespace()).is_some() {}
            let value = match chars.next_if_eq(&':') {
                Some(_) => flow(chars),
                None => Yaml::Scalar(String::new()),
            };
            map.push((key, value));
        }
    }
    if open == '[' {
        Yaml::List(list)
    } else {
        Yaml::Map(map)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_form_of_on_names_its_events() {
        for (text, events) in [
            ("on: push\n", &["push"][..]),
            ("\"on\": 'push' # c\n", &["push"]),
            (
                "on: [push, \"pull_request\"] # c\n",
                &["push", "pull_request"],
            ),
            (
                "on: [push,\n  workflow_dispatch]\n",
                &["push", "workflow_dispatch"],
            ),
            (
                "on:\n  - push\n  - workflow_dispatch\n",
                &["push", "workflow_dispatch"],
            ),
            ("on:\n- push\njobs: {}\n", &["push"]),
            (
                "---\non:\n  push:\n    branches: [main]\n  # c\n  workflow_dispatch:\n",
                &["push", "workflow_dispatch"],
            ),
            (
                "on: {push: {branches: [main]}, workflow_dispatch: {}}\n",
                &["push", "workflow_dispatch"],
            ),
            (
                "on: {push, workflow_dispatch}\n",
                &["push", "workflow_dispatch"],
            ),
            ("on:\n  [push]\n", &["push"]),
            (
                "name: workflow_dispatch\n# on: push\njobs:\n  on:\n    x: 1\n",
                &[],
            ),
        ] {
            let got: Vec<String> = triggers(text).events.into_iter().map(|e| e.0).collect();
            assert_eq!(got, events, "{text:?}");
        }
    }

    #[test]
    fn push_filters_that_let_the_queue_branches_through() {
        for (push, runs) in [
            ("", true),
            ("    paths: [src]\n", true),
            ("    branches: [main]\n", false),
            ("    branches:\n      - main\n      - 'release/*'\n", false),
            ("    branches: ['**']\n", true),
            ("    branches-ignore: [wip]\n", true),
            ("    branches-ignore: ['yonk-queue/**']\n", false),
            ("    tags: ['v*']\n", false),
        ] {
            let on = triggers(&format!("on:\n  push:\n{push}"));
            assert_eq!(runs_on_queue_branches(&on.events[0].1), runs, "{push:?}");
        }
    }

    #[test]
    fn jobs_that_only_run_for_a_pull_request() {
        let text = "on: push
jobs:
  plain:
    runs-on: x
    steps:
      - if: github.event_name == 'pull_request'
        run: |
          if: github.event_name == 'pull_request'
  a:
    if: github.event_name == 'pull_request'
  b:
    if: ${{ github.event_name==\"pull_request\" && true }} # c
  c:
    if: >-
      github.event_name ==
      'pull_request'
  d:
    if: github.event_name == 'pull_request' || github.event_name == 'workflow_dispatch'
  e:
    if: github.event_name == 'pull_request_target'
";
        assert_eq!(pull_request_only_jobs(text), ["a", "b", "c"]);
    }

    /// Any text is read or passed over; none is a panic.
    #[test]
    fn odd_text_does_not_panic() {
        for text in [
            "",
            "on:",
            "on: [",
            "on: {",
            "on: {[a]: 1}",
            "on: {a: [}",
            "on: ]",
            "on: '",
            "- a\n",
            "on:\n  -\n",
            "on:\n    a: 1\n  b: 2\n",
            "jobs: x",
            "jobs:\n  a: [",
            "é: é # é",
            "on: {\"a\":1}",
            ": :",
            "on: &a\n  push:\n",
        ] {
            triggers(text);
            pull_request_only_jobs(text);
        }
    }

    #[test]
    fn branch_filters_match_only_the_branch() {
        for (branch, want) in [
            ("main", "main"),
            ("release/1.x", "release/1.x"),
            ("a+b+", r"a\+b\+"),
            ("!a!+", r"\!a!\+"),
        ] {
            assert_eq!(branch_filter(branch), want);
        }
    }
}
