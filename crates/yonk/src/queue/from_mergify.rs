//! `yonk queue init --from-mergify`: read a Mergify configuration file and say
//! what of it the Yonk queue does.
//!
//! Every key of the file ends up in one of three lists: carried over (with the
//! line it became), done another way, or not possible. A key that this module
//! doesn't know is in the third. The file is only read.

use std::fmt::Write as _;
use std::path::Path;

use anyhow::{bail, Context as _, Result};

use self::yaml::Node;

/// The names Mergify reads, in its order.
/// <https://docs.mergify.com/configuration/file-format/>
const FILES: [&str; 6] = [
    ".mergify.yml",
    ".mergify.yaml",
    ".mergify/config.yml",
    ".mergify/config.yaml",
    ".github/mergify.yml",
    ".github/mergify.yaml",
];

/// What the file says, as far as the workflow and the report need it.
#[derive(Debug, Default)]
pub struct Plan {
    /// The file that was read, as shown to the user.
    pub file: String,
    /// The branch that a `base = ...` condition of the queue names.
    pub main: Option<String>,
    /// The label that queues, if the file names one that a workflow can hold.
    pub label: Option<String>,
    /// Further inputs of the `run` step, such as `max-batch: 5`.
    pub inputs: Vec<(&'static str, String)>,
    /// Checks that a pull request needs, with where the file asks for each.
    pub checks: Vec<(String, String)>,
    pub carried: Vec<String>,
    pub other: Vec<String>,
    pub not: Vec<String>,
}

/// A workflow of the repository, for the checks the file asks for.
pub struct Workflow {
    pub name: String,
    /// The ids and names of its jobs: what GitHub calls its checks.
    pub jobs: Vec<String>,
    /// Whether the queue can start it (`workflow_dispatch`).
    pub startable: bool,
}

/// Read `path`, or else the first of Mergify's files under `root`. `main` is
/// the `--main` flag, which wins over the file's branch.
pub fn load(root: &Path, start: &Path, path: Option<&Path>, main: Option<&str>) -> Result<Plan> {
    let (full, shown) = match path {
        Some(path) => (start.join(path), path.display().to_string()),
        None => {
            let Some(name) = FILES.iter().find(|name| root.join(name).is_file()) else {
                bail!(
                    "no Mergify file: none of {} is in the repository; name it after \
                     --from-mergify",
                    FILES.join(", ")
                );
            };
            (root.join(name), (*name).to_string())
        }
    };
    let text = std::fs::read_to_string(&full).with_context(|| format!("reading {shown}"))?;
    let document = yaml::parse(&text).with_context(|| format!("can't read {shown}"))?;
    let mut plan = translate(&document, main).with_context(|| format!("can't read {shown}"))?;
    plan.file = shown;
    Ok(plan)
}

/// `text` from the file, safe and short enough to print.
fn clean(text: &str) -> String {
    let mut out: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .take(101)
        .collect();
    if out.chars().count() > 100 {
        out.pop();
        out.push('…');
    }
    out
}

/// A value on one line.
fn show(node: &Node) -> String {
    match node {
        Node::Null => "null".into(),
        Node::Scalar(s, _) => clean(s),
        Node::Seq(items) => clean(&format!(
            "[{}]",
            items.iter().map(show).collect::<Vec<_>>().join(", ")
        )),
        Node::Map(entries) => clean(&format!(
            "{{{}}}",
            entries
                .iter()
                .map(|(k, v)| format!("{}: {}", k, show(v)))
                .collect::<Vec<_>>()
                .join(", ")
        )),
    }
}

/// A label that can be written into the workflow's `if`s and shell as it is.
fn plain_label(label: &str) -> bool {
    !label.is_empty()
        && label.len() <= 50
        && label.trim() == label
        && !label.contains(": ")
        && !label.ends_with(':')
        && label
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || " _.:/-".contains(c))
}

impl Plan {
    fn carry(&mut self, path: &str, value: &str, line: &str) {
        self.carried
            .push(format!("{path}: {value}  ->  {line}", path = clean(path)));
    }

    fn instead(&mut self, path: &str, value: &str, how: &str) {
        self.other
            .push(format!("{}: {value}  ->  {how}", clean(path)));
    }

    fn cannot(&mut self, path: &str, value: &str, lost: &str) {
        self.not
            .push(format!("{}: {value}  ->  {lost}", clean(path)));
    }

    /// Set an input of the `run` step once; a second, different value is lost.
    fn input(&mut self, path: &str, value: &str, name: &'static str, set: String) {
        match self.inputs.iter().find(|(n, _)| *n == name) {
            None => {
                self.carry(path, value, &format!("{name}: {set}"));
                self.inputs.push((name, set));
            }
            Some((_, old)) if *old == set => {
                self.carry(path, value, &format!("{name}: {set}"));
            }
            Some((_, old)) => {
                let old = old.clone();
                self.cannot(
                    path,
                    value,
                    &format!("the workflow has one `{name}`, and it is {old}"),
                );
            }
        }
    }

    /// Say what became of each check that the file asks for. Returns the
    /// workflow to test with, when one runs all of them and neither
    /// `--test-workflow` (`given`) nor `--test-cmd` (`command`) chose.
    pub fn place_checks(
        &mut self,
        workflows: &[Workflow],
        given: Option<&str>,
        command: bool,
    ) -> Option<String> {
        if self.checks.is_empty() {
            return None;
        }
        let has = |w: &Workflow, checks: &[(String, String)]| {
            checks.iter().all(|(_, c)| w.jobs.contains(c))
        };
        let chosen = match given {
            Some(given) => workflows
                .iter()
                .find(|w| given.rsplit('/').next() == Some(w.name.as_str())),
            None if command => None,
            None => {
                let mut all = workflows.iter().filter(|w| has(w, &self.checks));
                let first = all.next();
                first
                    .filter(|w| w.startable)
                    .or_else(|| all.find(|w| w.startable))
                    .or(first)
            }
        };
        for (path, check) in std::mem::take(&mut self.checks) {
            let shown = format!("check-success = {}", clean(&check));
            match chosen {
                Some(w) if w.startable && w.jobs.contains(&check) => self.carry(
                    &path,
                    &shown,
                    &format!("test-workflow: {} (its job runs on each merge)", w.name),
                ),
                Some(w) if w.jobs.contains(&check) => self.instead(
                    &path,
                    &shown,
                    &format!(
                        "{} has this job but no `workflow_dispatch` trigger: add it and run \
                         this again to test merges with that workflow",
                        w.name
                    ),
                ),
                _ => self.instead(
                    &path,
                    &shown,
                    "the queue tests each merge itself, with `test-command` or `test-workflow`, \
                     and asks for no check by name: make sure what this one checks runs there",
                ),
            }
        }
        chosen
            .filter(|w| given.is_none() && w.startable)
            .map(|w| w.name.clone())
    }

    /// The three lists.
    pub fn report(&self) -> String {
        let mut out = format!("\nFrom {}:\n", clean(&self.file));
        for (title, list) in [
            ("Carried over", &self.carried),
            ("Done another way in Yonk", &self.other),
            ("Not possible", &self.not),
        ] {
            let _ = writeln!(out, "\n{title} ({}):", list.len());
            for line in list {
                let _ = writeln!(out, "  {line}");
            }
        }
        let _ = write!(
            out,
            "\n{} was only read. Don't let Mergify and Yonk both land on one branch at the \
             same time: before you turn landing on, stop Mergify's queue for it.",
            clean(&self.file)
        );
        out
    }
}

fn translate(document: &Node, main: Option<&str>) -> Result<Plan> {
    let top = match document {
        Node::Map(entries) => entries.as_slice(),
        Node::Null => &[],
        _ => bail!("the file is not a mapping of keys such as `queue_rules`"),
    };
    let mut plan = Plan {
        main: main.map(str::to_string),
        ..Plan::default()
    };
    let defaults = document.get("defaults").and_then(|d| d.get("queue_rule"));
    // First, so that the queue's label and branch win over a rule's elsewhere.
    // `merge_queue` before them: its keys replaced retired ones of the rules.
    if let Some(value) = document.get("merge_queue") {
        each_key(&mut plan, "merge_queue", value, merge_queue);
    }
    let rules = document.get("queue_rules").unwrap_or(&Node::Null);
    if !queue_rules(&mut plan, rules, defaults) {
        if let Some(defaults) = defaults {
            each_key(&mut plan, "defaults.queue_rule", defaults, queue_key);
        }
    }
    for (key, value) in top {
        match key.as_str() {
            "queue_rules" => {}
            "merge_queue" => {}
            "defaults" => defaults_key(&mut plan, value),
            "priority_rules" => each_rule(&mut plan, key, value, priority_rule),
            "pull_request_rules" => each_rule(&mut plan, key, value, pull_request_rule),
            "merge_protections" => each_rule(&mut plan, key, value, protection_rule),
            "merge_protections_settings" => each_key(&mut plan, key, value, protection_setting),
            "scopes" => each_key(&mut plan, key, value, |plan, path, key, value| {
                let value = show(value);
                match key {
                    "source" | "barrier_files" | "merge_queue_scope" => plan.instead(
                        path,
                        &value,
                        "no scopes to set: pull requests that change different functions are \
                         batched together, and `yonk verify` runs only the affected tests",
                    ),
                    "capacities" | "default_capacity" => plan.cannot(
                        path,
                        &value,
                        "no limit per part of the code; `parallel` limits all of it",
                    ),
                    _ => unknown(plan, path, &value),
                }
            }),
            "commands_restrictions" => each_key(&mut plan, key, value, |plan, path, _, value| {
                plan.instead(
                    path,
                    &show(value),
                    "no comment commands: GitHub decides who can add the label, and the queue \
                     lands only what someone who can push labeled",
                );
            }),
            "conflict_resolvers" => plan.instead(
                key,
                &show(value),
                "Yonk merges function by function; for what is left, `fix-command` in the \
                 workflow lets your own agent repair the pull request",
            ),
            "shared" => plan.instead(
                key,
                &show(value),
                "only holds values for anchors, which are read where they are used",
            ),
            "extends" => plan.cannot(
                key,
                &show(value),
                "the other file is not read (no network), so its rules are missing from these \
                 lists; run this again on that file",
            ),
            "partition_rules" => plan.cannot(
                key,
                &show(value),
                "retired by Mergify; Yonk has one queue, not one per part of the code",
            ),
            _ => unknown(&mut plan, key, &show(value)),
        }
    }
    Ok(plan)
}

fn unknown(plan: &mut Plan, path: &str, value: &str) {
    plan.cannot(
        path,
        value,
        "unknown to `yonk queue init`, so nothing was made of it",
    );
}

/// Call `f` on each key of a mapping.
fn each_key(plan: &mut Plan, path: &str, node: &Node, f: impl Fn(&mut Plan, &str, &str, &Node)) {
    match node {
        Node::Map(entries) => {
            for (key, value) in entries {
                f(plan, &format!("{path}.{key}"), key, value);
            }
        }
        Node::Null => {}
        other => unknown(plan, path, &show(other)),
    }
}

/// Call `f` on each rule of a list, named by its `name`.
fn each_rule(plan: &mut Plan, path: &str, node: &Node, f: impl Fn(&mut Plan, &str, &Node)) {
    match node {
        Node::Seq(rules) => {
            for (n, rule) in rules.iter().enumerate() {
                let name = match rule.get("name") {
                    Some(Node::Scalar(name, _)) => name.clone(),
                    _ => n.to_string(),
                };
                let path = format!("{path}[{name}]");
                match rule {
                    Node::Map(_) => f(plan, &path, rule),
                    other => unknown(plan, &path, &show(other)),
                }
            }
        }
        Node::Null => {}
        other => unknown(plan, path, &show(other)),
    }
}

/// The queue rule that the workflow is made from is the one named `default`,
/// else the first. True when it took the values of `defaults.queue_rule`.
fn queue_rules(plan: &mut Plan, node: &Node, defaults: Option<&Node>) -> bool {
    let rules = match node {
        Node::Seq(rules) => rules.as_slice(),
        Node::Null => return false,
        other => {
            unknown(plan, "queue_rules", &show(other));
            return false;
        }
    };
    let chosen = rules
        .iter()
        .position(|r| r.get("name").and_then(Node::text) == Some("default"))
        .unwrap_or(0);
    let mut took_defaults = false;
    // The chosen rule first, then the others.
    let order = std::iter::once(chosen).chain((0..rules.len()).filter(|&n| n != chosen));
    for (n, rule) in order.filter_map(|n| rules.get(n).map(|r| (n, r))) {
        let name = rule
            .get("name")
            .and_then(Node::text)
            .map_or_else(|| n.to_string(), str::to_string);
        let path = format!("queue_rules[{name}]");
        let Node::Map(entries) = rule else {
            unknown(plan, &path, &show(rule));
            continue;
        };
        for (key, value) in entries {
            let path = format!("{path}.{key}");
            if n == chosen {
                queue_key(plan, &path, key, value);
            } else {
                plan.cannot(
                    &path,
                    &show(value),
                    "Yonk has one queue, made from the rule named `default` or else the first; \
                     this rule's settings and conditions don't apply",
                );
            }
        }
        if let (true, Some(Node::Map(entries))) = (n == chosen, defaults) {
            took_defaults = true;
            for (key, value) in entries {
                let path = format!("defaults.queue_rule.{key}");
                if rule.get(key).is_none() {
                    queue_key(plan, &path, key, value);
                } else {
                    plan.instead(&path, &show(value), "the rule sets its own, which counts");
                }
            }
        }
    }
    took_defaults
}

fn defaults_key(plan: &mut Plan, node: &Node) {
    each_key(plan, "defaults", node, |plan, path, key, value| match key {
        // Read with the queue rules, which take its values.
        "queue_rule" => {}
        "actions" => plan.cannot(
            path,
            &show(value),
            "the defaults of automation rules' actions, which the queue doesn't run",
        ),
        _ => unknown(plan, path, &show(value)),
    });
}

/// A whole number of at least `min`.
fn number(node: &Node, min: u64) -> Option<u64> {
    node.text()?.parse().ok().filter(|&n| n >= min)
}

/// `10 m`, `1 hour`, `90` (seconds) and the like, in seconds.
fn seconds(text: &str) -> Option<u64> {
    let mut total: u64 = 0;
    let mut rest = text.trim();
    while !rest.is_empty() {
        let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
        let n: u64 = rest[..digits].parse().ok()?;
        rest = rest[digits..].trim_start();
        let letters = rest.len()
            - rest
                .trim_start_matches(|c: char| c.is_ascii_alphabetic())
                .len();
        let unit = match &rest[..letters] {
            "" | "s" | "sec" | "secs" | "second" | "seconds" => 1,
            "m" | "min" | "mins" | "minute" | "minutes" => 60,
            "h" | "hour" | "hours" => 3600,
            "d" | "day" | "days" => 86400,
            _ => return None,
        };
        total = total.checked_add(n.checked_mul(unit)?)?;
        rest = rest[letters..].trim_start();
    }
    (total > 0).then_some(total)
}

fn queue_key(plan: &mut Plan, path: &str, key: &str, value: &Node) {
    let shown = show(value);
    let bad = |plan: &mut Plan| {
        plan.cannot(
            path,
            &show(value),
            "not a value that `yonk queue init` can read",
        )
    };
    match key {
        "name" => plan.instead(path, &shown, "Yonk has one queue, which has no name"),
        "queue_conditions" | "merge_conditions" | "conditions" | "routing_conditions" => {
            conditions(plan, path, value, true);
        }
        "merge_method" => merge_method(plan, path, value),
        "batch_size" => match value {
            Node::Map(entries) => {
                let max = value.get("max").and_then(|n| number(n, 1));
                match max {
                    Some(max) => {
                        plan.input(path, &shown, "max-batch", max.to_string());
                        plan.input(path, &shown, "adaptive-batch", "true".into());
                    }
                    None => bad(plan),
                }
                for (key, value) in entries {
                    match key.as_str() {
                        "max" => {}
                        "min" => plan.instead(
                            &format!("{path}.min"),
                            &show(value),
                            "`adaptive-batch` makes batches smaller while tests often fail; \
                             it has no floor to set",
                        ),
                        _ => unknown(plan, &format!("{path}.{key}"), &show(value)),
                    }
                }
            }
            _ => match number(value, 1) {
                Some(n) => plan.input(path, &shown, "max-batch", n.to_string()),
                None => bad(plan),
            },
        },
        // The old name of `merge_queue.max_parallel_checks`.
        "speculative_checks" => parallel(plan, path, value),
        "checks_timeout" => match value.text().and_then(seconds) {
            Some(secs) => plan.input(path, &shown, "test-timeout", secs.to_string()),
            None if *value == Node::Null || value.text() == Some("auto") => plan.instead(
                path,
                &shown,
                "no limit unless you set `test-timeout` (seconds) in the workflow",
            ),
            None => bad(plan),
        },
        "max_checks_retries" => match number(value, 0) {
            Some(n) => plan.input(path, &shown, "retries", n.to_string()),
            None => bad(plan),
        },
        "batch_max_wait_time" => plan.cannot(
            path,
            &shown,
            "no waiting for a batch to fill: a run takes what is queued when it starts",
        ),
        "batch_max_failure_resolution_attempts" => plan.instead(
            path,
            &shown,
            "a failed batch is always split until the pull request at fault is found",
        ),
        "update_method"
        | "allow_inplace_checks"
        | "queue_branch_prefix"
        | "allow_queue_branch_edit" => plan.instead(
            path,
            &shown,
            "nothing to set: the queue merges and tests in a worktree of its own, and the \
             pull request's branch stays as it is",
        ),
        "draft_bot_account" | "merge_bot_account" | "update_bot_account" => plan.instead(
            path,
            &shown,
            "the queue acts with the workflow's token, or lands as your organization's GitHub \
             App (`--app-client-id`, see the guide), not as a user",
        ),
        "branch_protection_injection_mode" | "require_branch_protection" => plan.instead(
            path,
            &shown,
            "the queue asks for the approvals that the branch requires; required status \
             checks are up to your tests",
        ),
        "commit_message_template" | "commit_message_format" => plan.cannot(
            path,
            &shown,
            "the commits have Yonk's own messages, which can't be set",
        ),
        "queue_branch_merge_method" => plan.cannot(
            path,
            &shown,
            "main gets merge or squash commits, not a fast-forward of a queue branch",
        ),
        "allow_checks_interruption" | "disallow_checks_interruption_from_queues" => plan.instead(
            path,
            &shown,
            "a batch that is being tested is not interrupted for another pull request",
        ),
        "priority_rules" => each_rule(plan, path, value, priority_rule),
        "autosquash" => plan.cannot(
            path,
            &shown,
            "`fixup!` commits are not folded; `method: squash` folds the whole pull request",
        ),
        "autoqueue" => plan.cannot(
            path,
            &shown,
            "nothing is queued by itself: a person or a workflow adds the label",
        ),
        "allow_merging_configuration_change" => plan.instead(
            path,
            &shown,
            "`ci-changes: send-back` in the workflow keeps changes to workflows out of the \
             queue; other files are tested like any other",
        ),
        _ => unknown(plan, path, &shown),
    }
}

fn merge_method(plan: &mut Plan, path: &str, value: &Node) {
    let shown = show(value);
    match value.text() {
        Some(method @ ("merge" | "squash")) => {
            plan.input(path, &shown, "method", method.to_string());
        }
        None if *value == Node::Null => {
            plan.instead(
                path,
                &shown,
                "`method` is `merge` unless the workflow says so",
            );
        }
        _ => plan.cannot(
            path,
            &shown,
            "the queue lands with merge commits or squash commits only; the workflow has `merge`",
        ),
    }
}

fn parallel(plan: &mut Plan, path: &str, value: &Node) {
    match number(value, 1) {
        Some(n) => plan.input(path, &show(value), "parallel", n.to_string()),
        None => plan.cannot(path, &show(value), "not a number of checks"),
    }
}

fn merge_queue(plan: &mut Plan, path: &str, key: &str, value: &Node) {
    let shown = show(value);
    match key {
        "max_parallel_checks" => parallel(plan, path, value),
        "mode" if value.text() == Some("serial") => plan.instead(
            path,
            &shown,
            "how the queue works anyway: each batch is tested on the one before it",
        ),
        "mode" => plan.cannot(
            path,
            &shown,
            "no separate queues per scope: pull requests that change different functions are \
             batched together, in one queue",
        ),
        "reset_on_external_merge" if value.text() != Some("never") => plan.instead(
            path,
            &shown,
            "always so: main moves only if it is still the commit the batch was tested on",
        ),
        "reset_on_external_merge" => plan.cannot(
            path,
            &shown,
            "a batch is tested again when main moved by other means",
        ),
        "skip_intermediate_results" => plan.instead(
            path,
            &shown,
            "nothing to set: each batch that lands was tested itself",
        ),
        "status_comments" | "queue_controls_comment" => plan.instead(
            path,
            &shown,
            "one comment per pull request, updated in place; the label queues, and there are \
             no checkboxes",
        ),
        "checking_label" | "queued_label" | "dequeued_label" if *value == Node::Null => {
            plan.instead(path, &shown, "the queue adds no labels");
        }
        "checking_label" | "queued_label" | "dequeued_label" => plan.cannot(
            path,
            &shown,
            "the queue adds no label for this state; the pull request's comment says it",
        ),
        _ => unknown(plan, path, &shown),
    }
}

fn priority_rule(plan: &mut Plan, path: &str, rule: &Node) {
    let Node::Map(entries) = rule else {
        return unknown(plan, path, &show(rule));
    };
    for (key, value) in entries {
        let path = format!("{path}.{key}");
        match key.as_str() {
            "name" | "conditions" | "priority" => plan.cannot(
                &path,
                &show(value),
                "no priorities: pull requests go in the order they were queued, and only a \
                 person can put one first, with `yonk queue enqueue --front`",
            ),
            "allow_checks_interruption" => plan.instead(
                &path,
                &show(value),
                "a batch that is being tested is not interrupted",
            ),
            _ => unknown(plan, &path, &show(value)),
        }
    }
}

fn protection_rule(plan: &mut Plan, path: &str, rule: &Node) {
    let Node::Map(entries) = rule else {
        return unknown(plan, path, &show(rule));
    };
    for (key, value) in entries {
        let path = format!("{path}.{key}");
        match key.as_str() {
            "name" | "description" => {
                plan.instead(&path, &show(value), "only describes the protection");
            }
            "if" | "success_conditions" => plan.cannot(
                &path,
                &show(value),
                "the queue adds no check of its own to pull requests: ask for this with a \
                 GitHub ruleset, or a `review` or `deny` rule in .yonk/policy.json",
            ),
            _ => unknown(plan, &path, &show(value)),
        }
    }
}

fn protection_setting(plan: &mut Plan, path: &str, key: &str, value: &Node) {
    match key {
        "auto_merge_conditions" => match value {
            Node::Seq(_) => conditions(plan, path, value, true),
            _ => plan.cannot(
                path,
                &show(value),
                "nothing is queued by itself: a person or a workflow adds the label",
            ),
        },
        "post_comment" => plan.instead(
            path,
            &show(value),
            "the queue always comments on the pull requests it handles",
        ),
        "reporting_method" => plan.cannot(
            path,
            &show(value),
            "the queue reports in comments, with no check run or deployment",
        ),
        _ => unknown(plan, path, &show(value)),
    }
}

/// An automation rule. The ones that queue or merge say which label and branch.
fn pull_request_rule(plan: &mut Plan, path: &str, rule: &Node) {
    let Node::Map(entries) = rule else {
        return unknown(plan, path, &show(rule));
    };
    let queues = match rule.get("actions") {
        Some(Node::Map(actions)) => actions.iter().any(|(a, _)| a == "queue" || a == "merge"),
        _ => false,
    };
    for (key, value) in entries {
        let path = format!("{path}.{key}");
        match key.as_str() {
            "name" | "description" => {
                plan.instead(&path, &show(value), "only describes the rule");
            }
            "conditions" if queues => conditions(plan, &path, value, true),
            "conditions" => plan.cannot(
                &path,
                &show(value),
                "the conditions of a rule that the queue doesn't run",
            ),
            "actions" => each_key(plan, &path, value, action),
            "disabled" => plan.instead(&path, &show(value), "leave out what is disabled"),
            _ => unknown(plan, &path, &show(value)),
        }
    }
}

fn action(plan: &mut Plan, path: &str, action: &str, value: &Node) {
    match action {
        "queue" | "merge" => {
            let options = match value {
                Node::Map(options) => options.as_slice(),
                _ => &[],
            };
            plan.instead(
                path,
                &show(value),
                "the label queues a pull request; add it by hand, or with a workflow of your own",
            );
            for (key, value) in options {
                let path = format!("{path}.{key}");
                match key.as_str() {
                    "method" | "merge_method" => merge_method(plan, &path, value),
                    "name" => plan.instead(&path, &show(value), "Yonk has one queue"),
                    _ => unknown(plan, &path, &show(value)),
                }
            }
        }
        "delete_head_branch" => plan.instead(
            path,
            &show(value),
            "turn on GitHub's setting \"Automatically delete head branches\"",
        ),
        "label" | "assign" | "comment" | "request_reviews" | "review" | "dismiss_reviews"
        | "edit" | "close" | "backport" | "copy" | "rebase" | "update" | "squash"
        | "post_check" | "github_actions" => plan.cannot(
            path,
            &show(value),
            "the queue only queues, tests and lands; you lose this action unless a workflow \
             of your own does it",
        ),
        _ => unknown(plan, path, &show(value)),
    }
}

/// One line for each condition. `queue` says that a label or branch among them
/// is one of the queue's.
fn conditions(plan: &mut Plan, path: &str, node: &Node, queue: bool) {
    let Node::Seq(items) = node else {
        if *node != Node::Null {
            unknown(plan, path, &show(node));
        }
        return;
    };
    for item in items {
        match item {
            Node::Scalar(text, _) => condition(plan, path, text, queue),
            // `and:` asks for all of them, as the list does.
            Node::Map(entries) if entries.len() == 1 && entries[0].0 == "and" => {
                conditions(plan, path, &entries[0].1, queue);
            }
            other => plan.cannot(
                path,
                &show(other),
                "the queue has no `or` or `not` of conditions",
            ),
        }
    }
}

/// `name = value` with its operator, such as `base`, `=`, `main`.
fn split_condition(text: &str) -> (bool, &str, &str, &str) {
    let text = text.trim();
    let (negated, text) = match text.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, text),
    };
    let end = text
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '#' | '.')))
        .unwrap_or(text.len());
    let (name, rest) = text.split_at(end);
    let rest = rest.trim_start();
    for op in ["~=", ">=", "<=", "!=", "==", "=", ">", "<", ":"] {
        if let Some(value) = rest.strip_prefix(op) {
            let value = value.trim();
            let value = value
                .strip_prefix('"')
                .and_then(|v| v.strip_suffix('"'))
                .unwrap_or(value);
            return (negated, name, op, value);
        }
    }
    (negated, name, "", rest)
}

fn condition(plan: &mut Plan, path: &str, text: &str, queue: bool) {
    let shown = clean(text);
    let (negated, name, op, value) = split_condition(text);
    let equals = matches!(op, "=" | "==" | ":") && !negated && !value.is_empty();
    match name {
        "base" if equals && queue => match &plan.main {
            Some(main) if main != value => {
                let main = main.clone();
                plan.cannot(
                    path,
                    &shown,
                    &format!("one queue has one branch, and it is {}", clean(&main)),
                );
            }
            _ => {
                plan.main = Some(value.to_string());
                plan.carry(path, &shown, &format!("main: {}", clean(value)));
            }
        },
        "label" if equals && queue => match &plan.label {
            None if plain_label(value) => {
                plan.label = Some(value.to_string());
                plan.carry(
                    path,
                    &shown,
                    &format!("label: {value} queues a pull request"),
                );
            }
            None => plan.cannot(
                path,
                &shown,
                "the workflow can't hold this label's name; the label `queue` queues instead",
            ),
            Some(label) if label == value => {
                plan.carry(path, &shown, &format!("label: {value}"));
            }
            Some(label) => {
                let label = label.clone();
                plan.cannot(
                    path,
                    &shown,
                    &format!("one label queues, `{label}`; this one is not asked for"),
                );
            }
        },
        "label" if negated => plan.instead(
            path,
            &shown,
            "not asked for: don't add the queue's label to such a pull request, or take it off",
        ),
        "check-success" | "status-success" | "check-success-or-neutral" if equals => {
            // Placed by `place_checks`, which knows the repository's workflows.
            plan.checks.push((path.to_string(), value.to_string()));
        }
        "#approved-reviews-by" => plan.instead(
            path,
            &shown,
            "require approvals on the branch (GitHub ruleset), which the queue asks for, or \
             add a `review` rule to .yonk/policy.json",
        ),
        "conflict" if negated => plan.instead(
            path,
            &shown,
            "a pull request that conflicts is sent back by the queue",
        ),
        "closed" | "merged" if negated => {
            plan.instead(path, &shown, "the queue takes only open pull requests");
        }
        "draft" if negated => plan.cannot(
            path,
            &shown,
            "a draft with the label is queued like any other",
        ),
        "schedule" => plan.cannot(
            path,
            &shown,
            "no times of day: stop and start landing with `yonk queue pause` and `resume`",
        ),
        _ => plan.cannot(
            path,
            &shown,
            "the queue doesn't ask this of a pull request before it lands",
        ),
    }
}

/// A small YAML reader for configuration files: block and flow collections,
/// quoted, plain and block scalars, anchors, aliases and `<<`. What it doesn't
/// read is an error, never a guess.
mod yaml {
    use anyhow::{bail, Result};
    use std::collections::HashMap;

    /// Deepest nesting, and most values after aliases are filled in.
    const MAX_DEPTH: usize = 64;
    const MAX_NODES: usize = 100_000;

    #[derive(Debug, Clone, PartialEq)]
    pub enum Node {
        Null,
        /// The text, and whether it was quoted.
        Scalar(String, bool),
        Seq(Vec<Node>),
        Map(Vec<(String, Node)>),
    }

    impl Node {
        pub fn get(&self, key: &str) -> Option<&Node> {
            match self {
                Node::Map(entries) => entries.iter().find(|(k, _)| k == key).map(|(_, v)| v),
                _ => None,
            }
        }
        pub fn text(&self) -> Option<&str> {
            match self {
                Node::Scalar(text, _) => Some(text),
                _ => None,
            }
        }
        fn size(&self) -> usize {
            match self {
                Node::Seq(items) => 1 + items.iter().map(Node::size).sum::<usize>(),
                Node::Map(entries) => 1 + entries.iter().map(|(_, v)| v.size()).sum::<usize>(),
                _ => 1,
            }
        }
    }

    struct Reader {
        chars: Vec<char>,
        at: usize,
        anchors: HashMap<String, Node>,
        nodes: usize,
        depth: usize,
    }

    pub fn parse(text: &str) -> Result<Node> {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut r = Reader {
            chars: text.replace("\r\n", "\n").chars().collect(),
            at: 0,
            anchors: HashMap::new(),
            nodes: 0,
            depth: 0,
        };
        r.skip()?;
        if r.marker("---") {
            r.at += 3;
        }
        let node = r.block(-1, false)?;
        r.skip()?;
        if r.peek().is_some() {
            return r.fail("this doesn't belong here (bad indentation, or a second document)");
        }
        Ok(node)
    }

    impl Reader {
        fn peek(&self) -> Option<char> {
            self.chars.get(self.at).copied()
        }

        fn ahead(&self, n: usize) -> Option<char> {
            self.chars.get(self.at + n).copied()
        }

        fn fail<T>(&self, what: &str) -> Result<T> {
            let line = 1 + self.chars[..self.at.min(self.chars.len())]
                .iter()
                .filter(|&&c| c == '\n')
                .count();
            bail!("line {line}: {what}")
        }

        fn column(&self) -> isize {
            let start = self.chars[..self.at]
                .iter()
                .rposition(|&c| c == '\n')
                .map_or(0, |n| n + 1);
            isize::try_from(self.at - start).unwrap_or(isize::MAX)
        }

        fn blank_after(&self, n: usize) -> bool {
            matches!(self.ahead(n), None | Some(' ' | '\n' | '\t'))
        }

        fn marker(&self, marker: &str) -> bool {
            self.column() == 0
                && marker
                    .chars()
                    .enumerate()
                    .all(|(n, c)| self.ahead(n) == Some(c))
                && self.blank_after(3)
        }

        /// Past spaces, comments and line breaks, to the next content.
        fn skip(&mut self) -> Result<()> {
            while let Some(c) = self.peek() {
                match c {
                    ' ' | '\n' => self.at += 1,
                    '\t' => {
                        let line = &self.chars[..self.at];
                        if line
                            .iter()
                            .rev()
                            .take_while(|&&c| c != '\n')
                            .all(|&c| c == ' ')
                        {
                            let rest = self.chars[self.at..]
                                .iter()
                                .find(|&&c| c != '\t' && c != ' ');
                            if !matches!(rest, None | Some('\n' | '#')) {
                                return self.fail("a tab can't indent");
                            }
                        }
                        self.at += 1;
                    }
                    '#' => self.skip_line(),
                    _ => break,
                }
            }
            Ok(())
        }

        fn skip_line(&mut self) {
            while self.peek().is_some_and(|c| c != '\n') {
                self.at += 1;
            }
        }

        /// Spaces and a comment on this line; true at its end.
        fn rest_is_empty(&mut self) -> bool {
            while matches!(self.peek(), Some(' ' | '\t')) {
                self.at += 1;
            }
            if self.peek() == Some('#') {
                self.skip_line();
            }
            matches!(self.peek(), None | Some('\n'))
        }

        fn word(&mut self) -> String {
            let start = self.at;
            while self
                .peek()
                .is_some_and(|c| !matches!(c, ' ' | '\n' | '\t' | ',' | '[' | ']' | '{' | '}'))
            {
                self.at += 1;
            }
            self.chars[start..self.at].iter().collect()
        }

        fn count(&mut self, n: usize) -> Result<()> {
            self.nodes += n;
            if self.nodes > MAX_NODES {
                return self.fail("too many values, counting what aliases repeat");
            }
            Ok(())
        }

        fn alias(&mut self) -> Result<Node> {
            self.at += 1;
            let name = self.word();
            let Some(node) = self.anchors.get(&name).cloned() else {
                return self.fail(&format!("no anchor `&{name}` before this alias"));
            };
            self.count(node.size())?;
            Ok(node)
        }

        /// A node whose content is right of `parent`; a sequence under a key
        /// may also be at the key's column (`in_map`). Null if there is none.
        fn block(&mut self, parent: isize, in_map: bool) -> Result<Node> {
            self.depth += 1;
            if self.depth > MAX_DEPTH {
                return self.fail("nested too deeply");
            }
            let node = self.block_inner(parent, in_map);
            self.depth -= 1;
            node
        }

        fn entry(&self) -> bool {
            self.peek() == Some('-') && self.blank_after(1)
        }

        fn present(&self, parent: isize, in_map: bool) -> bool {
            let column = self.column();
            self.peek().is_some()
                && !self.marker("...")
                && !self.marker("---")
                && (column > parent || (in_map && column == parent && self.entry()))
        }

        fn block_inner(&mut self, parent: isize, in_map: bool) -> Result<Node> {
            self.skip()?;
            if !self.present(parent, in_map) {
                return Ok(Node::Null);
            }
            if self.peek() == Some('&') {
                self.at += 1;
                let name = self.word();
                // The value may follow on this line or on the next ones.
                self.rest_is_empty();
                let node = self.block(parent, in_map)?;
                self.anchors.insert(name, node.clone());
                return Ok(node);
            }
            self.count(1)?;
            if self.entry() {
                return self.sequence();
            }
            let column = self.column();
            match self.peek() {
                Some('[' | '{') => {
                    let node = self.flow()?;
                    self.no_key()?;
                    Ok(node)
                }
                Some('*') => {
                    let node = self.alias()?;
                    self.no_key()?;
                    Ok(node)
                }
                Some('|' | '>') => self.block_scalar(parent),
                Some('!' | '%' | '@' | '`' | '?')
                    if self.blank_after(1) || self.peek() != Some('?') =>
                {
                    self.fail("tags, directives and `?` keys are not read")
                }
                _ => {
                    let start = self.at;
                    self.scalar(parent, false, false)?;
                    let is_key = self.at_colon();
                    self.at = start;
                    if is_key {
                        return self.mapping(column);
                    }
                    let node = self.scalar(parent, false, true)?;
                    self.end_of_line()?;
                    Ok(node)
                }
            }
        }

        fn at_colon(&mut self) -> bool {
            while self.peek() == Some(' ') {
                self.at += 1;
            }
            self.peek() == Some(':') && self.blank_after(1)
        }

        fn no_key(&mut self) -> Result<()> {
            if self.at_colon() {
                return self.fail("a list, a mapping or an alias as a key is not read");
            }
            Ok(())
        }

        fn sequence(&mut self) -> Result<Node> {
            let column = self.column();
            let mut items = Vec::new();
            loop {
                self.at += 1;
                self.rest_is_empty();
                items.push(self.block(column, false)?);
                self.skip()?;
                if self.column() != column || !self.entry() {
                    if self.peek().is_some() && self.column() > column {
                        return self.fail("bad indentation");
                    }
                    return Ok(Node::Seq(items));
                }
            }
        }

        fn mapping(&mut self, column: isize) -> Result<Node> {
            let mut entries: Vec<(String, Node)> = Vec::new();
            let mut merged: Vec<(String, Node)> = Vec::new();
            loop {
                let quoted = matches!(self.peek(), Some('"' | '\''));
                if matches!(
                    self.peek(),
                    Some('&' | '*' | '[' | '{' | '!' | '?' | '|' | '>')
                ) {
                    return self.fail("this kind of key is not read");
                }
                let Node::Scalar(key, _) = self.scalar(column, false, false)? else {
                    return self.fail("expected a key");
                };
                if !self.at_colon() {
                    return self.fail("expected `key: value`");
                }
                self.at += 1;
                let value = if self.rest_is_empty() {
                    self.block(column, true)?
                } else {
                    self.inline(column)?
                };
                if key == "<<" && !quoted {
                    self.merge(value, &mut merged)?;
                } else if entries.iter().any(|(k, _)| *k == key) {
                    return self.fail(&format!("the key `{key}` is there twice"));
                } else {
                    entries.push((key, value));
                }
                self.skip()?;
                let here = self.column();
                if self.peek().is_none()
                    || here < column
                    || self.marker("...")
                    || self.marker("---")
                    || (here == column && self.entry())
                {
                    break;
                }
                if here > column {
                    return self.fail("bad indentation");
                }
            }
            // Keys of the mapping itself win over merged ones.
            for (key, value) in merged {
                if !entries.iter().any(|(k, _)| *k == key) {
                    entries.push((key, value));
                }
            }
            Ok(Node::Map(entries))
        }

        fn merge(&self, value: Node, into: &mut Vec<(String, Node)>) -> Result<()> {
            let maps = match value {
                Node::Seq(items) => items,
                other => vec![other],
            };
            for map in maps {
                let Node::Map(entries) = map else {
                    return self.fail("`<<` takes a mapping, or a list of them");
                };
                for (key, value) in entries {
                    if !into.iter().any(|(k, _)| *k == key) {
                        into.push((key, value));
                    }
                }
            }
            Ok(())
        }

        /// The value on the line of its key.
        fn inline(&mut self, parent: isize) -> Result<Node> {
            match self.peek() {
                Some('&') => {
                    self.at += 1;
                    let name = self.word();
                    let node = if self.rest_is_empty() {
                        self.block(parent, true)?
                    } else {
                        self.inline(parent)?
                    };
                    self.anchors.insert(name, node.clone());
                    Ok(node)
                }
                Some('*') => {
                    let node = self.alias()?;
                    self.end_of_line()?;
                    Ok(node)
                }
                Some('[' | '{') => {
                    self.count(1)?;
                    let node = self.flow()?;
                    self.end_of_line()?;
                    Ok(node)
                }
                Some('|' | '>') => {
                    self.count(1)?;
                    self.block_scalar(parent)
                }
                Some('!' | '%' | '@' | '`') => self.fail("tags are not read"),
                _ => {
                    self.count(1)?;
                    let node = self.scalar(parent, false, true)?;
                    self.end_of_line()?;
                    Ok(node)
                }
            }
        }

        fn end_of_line(&mut self) -> Result<()> {
            if !self.rest_is_empty() {
                return self.fail("more text after the value (a `: ` needs quotes)");
            }
            Ok(())
        }

        /// A quoted or plain scalar. Plain ones go on over further lines right
        /// of `parent` when `lines` says so.
        fn scalar(&mut self, parent: isize, flow: bool, lines: bool) -> Result<Node> {
            match self.peek() {
                Some(quote @ ('"' | '\'')) => self.quoted(quote),
                _ => self.plain(parent, flow, lines),
            }
        }

        fn quoted(&mut self, quote: char) -> Result<Node> {
            self.at += 1;
            let mut out = String::new();
            loop {
                let Some(c) = self.peek() else {
                    return self.fail("a quoted value is not closed");
                };
                self.at += 1;
                match c {
                    '\'' if quote == '\'' && self.peek() == Some('\'') => {
                        out.push('\'');
                        self.at += 1;
                    }
                    c if c == quote => return Ok(Node::Scalar(out, true)),
                    '\\' if quote == '"' => self.escape(&mut out)?,
                    '\n' => {
                        out.truncate(out.trim_end_matches([' ', '\t']).len());
                        let mut breaks = 0;
                        while matches!(self.peek(), Some(' ' | '\t' | '\n')) {
                            breaks += usize::from(self.peek() == Some('\n'));
                            self.at += 1;
                        }
                        if breaks == 0 {
                            out.push(' ');
                        } else {
                            out.extend((0..breaks).map(|_| '\n'));
                        }
                    }
                    c => out.push(c),
                }
            }
        }

        fn escape(&mut self, out: &mut String) -> Result<()> {
            let Some(c) = self.peek() else {
                return self.fail("a quoted value is not closed");
            };
            self.at += 1;
            let hex = match c {
                'x' => 2,
                'u' => 4,
                'U' => 8,
                _ => 0,
            };
            if hex > 0 {
                let digits: String = self.chars[self.at..].iter().take(hex).collect();
                let Some(c) = u32::from_str_radix(&digits, 16)
                    .ok()
                    .filter(|_| digits.len() == hex)
                    .and_then(char::from_u32)
                else {
                    return self.fail("bad escape in a quoted value");
                };
                self.at += hex;
                out.push(c);
                return Ok(());
            }
            out.push(match c {
                'n' => '\n',
                't' | '\t' => '\t',
                'r' => '\r',
                '0' => '\0',
                '"' | '\\' | '/' | ' ' => c,
                '\n' => {
                    while matches!(self.peek(), Some(' ' | '\t')) {
                        self.at += 1;
                    }
                    return Ok(());
                }
                _ => return self.fail("unknown escape in a quoted value"),
            });
            Ok(())
        }

        /// One line of a plain scalar.
        fn plain_line(&mut self, flow: bool) -> String {
            let start = self.at;
            while let Some(c) = self.peek() {
                let colon = c == ':'
                    && (self.blank_after(1)
                        || (flow && matches!(self.ahead(1), Some(',' | ']' | '}'))));
                let comment =
                    c == '#' && self.at > 0 && matches!(self.chars[self.at - 1], ' ' | '\t' | '\n');
                if c == '\n' || colon || comment || (flow && ",[]{}".contains(c)) {
                    break;
                }
                self.at += 1;
            }
            let line: String = self.chars[start..self.at].iter().collect();
            line.trim_end().to_string()
        }

        fn plain(&mut self, parent: isize, flow: bool, lines: bool) -> Result<Node> {
            let mut out = self.plain_line(flow);
            if out.is_empty() {
                return self.fail("expected a value");
            }
            while lines && self.peek() == Some('\n') {
                let end = self.at;
                let mut breaks = 0;
                while matches!(self.peek(), Some(' ' | '\t' | '\n')) {
                    breaks += usize::from(self.peek() == Some('\n'));
                    self.at += 1;
                }
                let stops = match self.peek() {
                    None | Some('#') => true,
                    Some(c) if flow => ",[]{}:".contains(c),
                    Some(_) => self.column() <= parent,
                };
                if stops {
                    self.at = end;
                    break;
                }
                let line = self.plain_line(flow);
                if !flow && self.peek() == Some(':') {
                    return self.fail("a `key:` is indented more than the value before it");
                }
                if breaks == 1 {
                    out.push(' ');
                } else {
                    out.extend((1..breaks).map(|_| '\n'));
                }
                out.push_str(&line);
            }
            Ok(match out.as_str() {
                "~" | "null" | "Null" | "NULL" => Node::Null,
                _ => Node::Scalar(out, false),
            })
        }

        /// `|` or `>` and the lines under it.
        fn block_scalar(&mut self, parent: isize) -> Result<Node> {
            let folded = self.peek() == Some('>');
            self.at += 1;
            let (mut chomp, mut indent) = (' ', None);
            while let Some(c) = self.peek() {
                match c {
                    '+' | '-' => chomp = c,
                    '1'..='9' => {
                        let n = isize::try_from(c.to_digit(10).unwrap_or(1)).unwrap_or(1);
                        indent = Some(parent.max(0) + n);
                    }
                    _ => break,
                }
                self.at += 1;
            }
            if !self.rest_is_empty() {
                return self.fail("more text after `|` or `>`");
            }
            let mut lines: Vec<String> = Vec::new();
            while self.peek() == Some('\n') {
                let mut end = self.at + 1;
                while self.chars.get(end).is_some_and(|&c| c != '\n') {
                    end += 1;
                }
                let line: String = self.chars[self.at + 1..end].iter().collect();
                let spaces =
                    isize::try_from(line.len() - line.trim_start_matches(' ').len()).unwrap_or(0);
                if line.trim().is_empty() {
                    lines.push(String::new());
                } else {
                    let indent = *indent.get_or_insert(spaces.max(parent + 1));
                    if spaces < indent {
                        break;
                    }
                    lines.push(line.chars().skip(indent.unsigned_abs()).collect());
                }
                self.at = end;
            }
            while lines.last().is_some_and(String::is_empty) && chomp != '+' {
                lines.pop();
            }
            let mut out = String::new();
            for (n, line) in lines.iter().enumerate() {
                if n > 0 {
                    let folds = folded
                        && !line.is_empty()
                        && !line.starts_with(' ')
                        && !lines[n - 1].is_empty()
                        && !lines[n - 1].starts_with(' ');
                    if folds {
                        out.push(' ');
                    } else if !(folded && lines[n - 1].is_empty() && n > 1) {
                        out.push('\n');
                    }
                }
                out.push_str(line);
            }
            if chomp != '-' && !out.is_empty() {
                out.push('\n');
            }
            Ok(Node::Scalar(out, true))
        }

        /// `[...]` or `{...}`, over as many lines as it takes.
        fn flow(&mut self) -> Result<Node> {
            self.depth += 1;
            if self.depth > MAX_DEPTH {
                return self.fail("nested too deeply");
            }
            let close = if self.peek() == Some('[') { ']' } else { '}' };
            self.at += 1;
            let mut items = Vec::new();
            let mut entries: Vec<(String, Node)> = Vec::new();
            let mut merged = Vec::new();
            loop {
                self.skip()?;
                if self.peek() == Some(close) {
                    self.at += 1;
                    break;
                }
                let quoted = matches!(self.peek(), Some('"' | '\''));
                let node = self.flow_node()?;
                self.skip()?;
                let pair = if self.peek() == Some(':') {
                    self.at += 1;
                    self.skip()?;
                    let value = match self.peek() {
                        Some(',' | ']' | '}') => Node::Null,
                        _ => self.flow_node()?,
                    };
                    let Node::Scalar(key, _) = &node else {
                        return self.fail("this kind of key is not read");
                    };
                    Some((key.clone(), value))
                } else {
                    None
                };
                if close == ']' {
                    items.push(match pair {
                        Some(pair) => Node::Map(vec![pair]),
                        None => node,
                    });
                } else {
                    let (key, value) = match (pair, node) {
                        (Some(pair), _) => pair,
                        (None, Node::Scalar(key, _)) => (key, Node::Null),
                        _ => return self.fail("this kind of key is not read"),
                    };
                    if key == "<<" && !quoted {
                        self.merge(value, &mut merged)?;
                    } else if entries.iter().any(|(k, _)| *k == key) {
                        return self.fail(&format!("the key `{key}` is there twice"));
                    } else {
                        entries.push((key, value));
                    }
                }
                self.skip()?;
                match self.peek() {
                    Some(',') => self.at += 1,
                    Some(c) if c == close => {}
                    _ => return self.fail(&format!("expected `,` or `{close}`")),
                }
            }
            self.depth -= 1;
            if close == ']' {
                return Ok(Node::Seq(items));
            }
            for (key, value) in merged {
                if !entries.iter().any(|(k, _)| *k == key) {
                    entries.push((key, value));
                }
            }
            Ok(Node::Map(entries))
        }

        fn flow_node(&mut self) -> Result<Node> {
            self.count(1)?;
            match self.peek() {
                Some('[' | '{') => self.flow(),
                Some('*') => self.alias(),
                Some('&') => {
                    self.at += 1;
                    let name = self.word();
                    self.skip()?;
                    let node = self.flow_node()?;
                    self.anchors.insert(name, node.clone());
                    Ok(node)
                }
                Some('!' | '|' | '>' | '%' | '@' | '`') => self.fail("tags are not read"),
                _ => self.scalar(0, true, true),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn durations() {
        for (text, want) in [
            ("90", Some(90)),
            ("10 m", Some(600)),
            ("1 hour 30 minutes", Some(5400)),
            ("2h", Some(7200)),
            ("auto", None),
            ("0", None),
            ("5 fortnights", None),
            ("99999999999999999999 d", None),
        ] {
            assert_eq!(seconds(text), want, "{text}");
        }
    }

    #[test]
    fn yaml_shapes() {
        let text = "a: &x\n- b\n-  c: d\n   e: [f, 'g''s', \"h\\n\"]\n\
                    i: *x\nj: {k: l, <<: {m: n}}\no: |\n  p\n\n  q\nr: >-\n  s\n  t\nu:\nv: one\n  two\n";
        let got = yaml::parse(text).unwrap();
        let s = |t: &str| Node::Scalar(t.into(), false);
        assert_eq!(got.get("i"), got.get("a"));
        assert_eq!(got.get("o").unwrap().text(), Some("p\n\nq\n"));
        assert_eq!(got.get("r").unwrap().text(), Some("s t"));
        assert_eq!(got.get("u"), Some(&Node::Null));
        assert_eq!(got.get("v"), Some(&s("one two")));
        assert_eq!(got.get("j").unwrap().get("m"), Some(&s("n")));
    }

    /// Each is an error with its line, not a guess and not a panic.
    #[test]
    fn broken_yaml_is_an_error() {
        let bomb = format!(
            "a: &a [x,x,x,x,x,x,x,x,x,x]\n{}",
            (1..9)
                .map(|n| {
                    let m = n - 1;
                    let from = if m == 0 {
                        "a".to_string()
                    } else {
                        format!("a{m}")
                    };
                    format!("a{n}: &a{n} [{}]\n", vec![format!("*{from}"); 10].join(","))
                })
                .collect::<String>()
        );
        let deep = "[".repeat(10_000);
        for text in [
            "a: [b",
            "a: {b: c",
            "a: \"b",
            "a: 'b",
            "a: b: c",
            "a:\n  b: c\n d: e",
            "a: 1\n  b: 2",
            "- a\nb: c",
            "a: *nowhere",
            "a: 1\na: 2",
            "a: !tag b",
            "\ta: b",
            "a: 1\n---\nb: 2",
            "? a\n: b",
            "[a]: b",
            "<<: nothing",
            &bomb,
            &deep,
        ] {
            let got = yaml::parse(text);
            assert!(got.is_err(), "{:.60?} was read as {got:?}", text);
        }
    }

    #[test]
    fn odd_text_does_not_panic() {
        let pieces = [
            "a", ":", " ", "\n", "-", "[", "]", "{", "}", "&", "*", "|", ">", "\"", "'", "\\", "#",
            ",", "\t", "?", "<<", "é",
        ];
        let mut seed: u64 = 7;
        for _ in 0..20_000 {
            let text: String = (0..24)
                .map(|_| {
                    seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
                    pieces[usize::try_from(seed >> 33).unwrap_or(0) % pieces.len()]
                })
                .collect();
            if let Ok(node) = yaml::parse(&text) {
                let _ = translate(&node, None);
            }
        }
    }

    /// The reader agrees with PyYAML on the fixtures and on the forms above.
    /// Skipped without PyYAML.
    #[test]
    fn reads_the_fixtures_as_a_real_parser_does() {
        const PARSE: &str = "import sys\ntry:\n  import yaml\nexcept ImportError:\n  sys.exit(3)\n\
             import json\n\
             def f(v):\n  if isinstance(v, dict):\n    d = {k: f(x) for k, x in v.items()}\n    \
             m = d.pop('<<', [])\n    \
             for x in m if isinstance(m, list) else [m]:\n      \
             for k, y in x.items(): d.setdefault(k, y)\n    return d\n  \
             if isinstance(v, list): return [f(x) for x in v]\n  \
             return '' if v in ('null', '~') else v\n\
             print(json.dumps(f(yaml.load(sys.argv[1], yaml.BaseLoader))))";
        fn json(node: &Node) -> serde_json::Value {
            use serde_json::Value;
            match node {
                // The loader above reads every plain scalar as a string.
                Node::Null => Value::String(String::new()),
                Node::Scalar(s, _) => Value::String(s.clone()),
                Node::Seq(items) => Value::Array(items.iter().map(json).collect()),
                Node::Map(entries) => {
                    Value::Object(entries.iter().map(|(k, v)| (k.clone(), json(v))).collect())
                }
            }
        }
        for text in [
            include_str!("../../tests/fixtures/mergify/minimal.yml"),
            include_str!("../../tests/fixtures/mergify/large.yml"),
            include_str!("../../tests/fixtures/mergify/automation.yml"),
            include_str!("../../tests/fixtures/mergify/anchors.yml"),
            "a:\n- b\n-  c: d\n   e: [f, 'g''s', \"h\\n\"]\ni: |\n  p\n\n  q\nr: >-\n  s\n  t\n\nv: one\n  two # x\nw: x#y\n",
            "- - a\n  - b\n-\n  c: d\n- {e: f,\n   g: [h]}\n",
        ] {
            let Ok(out) = std::process::Command::new("python3")
                .args(["-c", PARSE, text])
                .output()
            else {
                return;
            };
            if out.status.code() == Some(3) {
                return;
            }
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            let want: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
            assert_eq!(json(&yaml::parse(text).unwrap()), want, "{text}");
        }
    }
}
