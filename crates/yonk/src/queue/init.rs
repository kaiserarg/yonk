//! `yonk queue init`: write the GitHub Actions workflow that runs the merge
//! queue (bead yonk-1lp83.55).
//!
//! The workflow is the one in `docs/guides/merge-queue.md`, with this
//! repository's main branch, toolchains and test command. The queue tests each
//! merge in a fresh worktree, so the installs are part of the test command,
//! joined with `&&`: a failed install fails the test. Everything taken from the
//! repository enters the YAML through [`quote`] and the shell through
//! [`sh_quote`].

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use anyhow::{bail, Context as _, Result};
use clap::Args;
use yonk_core::queue::git::{sh_quote, Git};

use crate::ci_init::{
    js_install, python_install, quote, test_commands, toolchain_steps, write_workflow,
};
use crate::verify_cmd::RunCmd;

/// The workflow file, relative to the repository root.
const WORKFLOW_PATH: &str = ".github/workflows/yonk-queue.yml";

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
    let mut git = Git {
        repo: start.to_path_buf(),
    };
    let top = git
        .run(&["rev-parse", "--show-toplevel"])
        .context("not inside a git repository with a working tree")?;
    let root = PathBuf::from(top.trim_end_matches(['\r', '\n']));
    git.repo.clone_from(&root);

    let main = main_branch(&git, main)?;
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
    let workflow = render(&root, &main, &cmds, &test)?;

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
    notes(&main, &cmds, args.test_cmd.is_some());
    Ok(ExitCode::SUCCESS)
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

fn render(root: &Path, main: &str, cmds: &[RunCmd], test: &str) -> Result<String> {
    // The installs run in the test command, not in the checkout.
    let toolchains: String = toolchain_steps(root, cmds)?
        .into_iter()
        .filter(|step| step.starts_with("      - uses: "))
        .collect();
    let filter = quote(&branch_filter(main))?;
    let main = quote(main)?;
    let test = quote(test).context("the test command can't go in the workflow")?;
    Ok(format!(
        r#"# Lands pull requests labeled `queue` once their merge onto main passes the tests.
# Written by `yonk queue init`; add --force to write it again.
#
# `run` executes the code of the queued pull requests in a job that can write to
# this repository: never queue one from a fork.
name: Yonk queue
on:
  pull_request_target:
    types: [labeled, unlabeled, closed, synchronize, edited]
  push:
    branches:
      - {filter}
  workflow_dispatch:
    inputs:                      # the Yonk GitHub App names the pull request to queue
      pr:
        description: Pull request to queue
      head:
        description: Its head commit
permissions:
  contents: write              # push to main and refs/yonk/queue
  pull-requests: write         # comment on PRs and remove the label
env:
  YONK_APP: 'false'              # 'true' with the Yonk GitHub App: it queues a labelled PR once its required checks and reviews are done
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
      - name: Check that the pull request is as the App saw it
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
    steps:
      - uses: actions/checkout@v4
        with:
          fetch-depth: 0
      # The test command installs into the worktree it tests; Git must not take
      # that for a change.
      - name: Ignore installed files
        run: |
          mkdir -p .git/info
          printf '%s\n' 'node_modules/' '*.egg-info/' >> .git/info/exclude
{toolchains}      - uses: kaiserarg/yonk/action/queue@main
        with:
          command: run
          main: {main}
          # Sends back a PR that `yonk check` finds would break main, even if the tests pass.
          strict-check: true
          test-command: {test}
          # Test up to 4 batches at once (give each its own ports and caches by
          # YONK_QUEUE_SLOT), and make batches smaller while tests often fail.
          # parallel: 4
          # adaptive-batch: true
"#
    ))
}

/// What is left for a person, on stderr: a dry run prints only YAML on stdout.
fn notes(main: &str, cmds: &[RunCmd], own_test_cmd: bool) {
    if own_test_cmd {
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
    eprintln!(
        "\nLeft for you to do:
  1. Commit {WORKFLOW_PATH} to the repository's default branch.
  2. Create the label that queues a pull request:
       gh label create queue --description \"Land this with the merge queue\"
  3. If {main:?} is protected, the workflow's own token can't push to it. Store the token of
     a GitHub App or a person allowed to bypass the protection as a secret, and pass it as
     `token` to `actions/checkout` in the `run` job.
Never queue a pull request from a fork: the `run` job executes its code with a write token."
    );
    eprintln!(
        "
In a public repository, also allow the workflow's events, or the label does nothing: GitHub
blocks `pull_request_target` there by default. Run this once, as an admin of the repository
(private and internal repositories don't need it):

{PUBLIC_POLICY}"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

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
