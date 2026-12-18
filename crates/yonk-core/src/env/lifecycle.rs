//! Hook reconciliation. The caller holds the repository file lock across loading,
//! reconciliation and saving both registries, including after partial failures.
use super::{
    compose::{project_name, PortRegistry},
    postgres::database_name,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet},
    path::PathBuf,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvRecord {
    pub env_key: String,
    pub branch: String,
    pub worktree: PathBuf,
    pub base: String,
    pub project: String,
    pub databases: Vec<String>,
}

#[derive(Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct EnvState {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub envs: BTreeMap<String, EnvRecord>,
    // Keep a merged checkout dormant until it moves or disappears.
    #[serde(default)]
    pub retired: BTreeMap<String, String>,
    #[serde(default)]
    pub pending_cleanup: BTreeSet<String>,
}

#[derive(Debug)]
pub struct Worktree {
    pub path: PathBuf,
    pub branch: Option<String>,
    pub tip: String,
}

#[derive(Debug, Default)]
pub struct GitSnapshot {
    /// Linked worktrees only. Exclude the primary checkout and target branch.
    pub worktrees: Vec<Worktree>,
    pub branch_tips: BTreeMap<String, String>,
    pub merged_into_target: BTreeSet<String>,
    pub repo: String,
    /// Common Git directory as rendered by Path::display in yonk env up.
    pub clone_id: String,
    pub postgres: bool,
}

#[derive(Debug, thiserror::Error)]
pub enum LifecycleError {
    #[error("invalid post-checkout arguments")]
    InvalidCheckout,
    #[error("{0}")]
    Runtime(String),
}

pub trait Runtime {
    /// Provision idempotently. Validate template exclusions with postgres::plan.
    fn create(&mut self, r: &EnvRecord) -> Result<(), LifecycleError>;
    /// Drop owned databases first, then compose down -v --remove-orphans.
    /// Missing resources count as success. Never drop a template.
    fn destroy(&mut self, r: &EnvRecord) -> Result<(), LifecycleError>;
    /// Return only projects owned by this clone, including unregistered ones.
    fn list_projects(&self) -> Result<Vec<String>, LifecycleError>;
}

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    Create(EnvRecord),
    Destroy(String),
}

fn active(git: &GitSnapshot) -> BTreeMap<&str, &Worktree> {
    git.worktrees
        .iter()
        .filter_map(|w| {
            let branch = w.branch.as_deref()?;
            (git.branch_tips.get(branch) == Some(&w.tip)).then_some((branch, w))
        })
        .collect()
}

pub fn plan_actions(state: &EnvState, git: &GitSnapshot) -> Vec<Action> {
    let live = active(git);
    let mut actions = Vec::new();
    let mut replace = BTreeSet::new();
    for (key, r) in &state.envs {
        let worktree = live.get(r.branch.as_str());
        let merged =
            worktree.is_some_and(|w| git.merged_into_target.contains(&r.branch) && w.tip != r.base);
        if merged
            || worktree.is_none()
            || state.pending_cleanup.contains(key)
            || worktree.is_some_and(|w| w.path != r.worktree)
        {
            if !merged && worktree.is_some() {
                replace.insert(key);
            }
            actions.push(Action::Destroy(key.clone()));
        }
    }
    for (branch, w) in live {
        let key = format!("{}#{branch}", git.clone_id);
        if (state.envs.contains_key(&key) && !replace.contains(&key))
            || state.retired.get(&key) == Some(&w.tip)
        {
            continue;
        }
        actions.push(Action::Create(EnvRecord {
            env_key: key.clone(),
            branch: branch.into(),
            worktree: w.path.clone(),
            base: w.tip.clone(),
            databases: git
                .postgres
                .then(|| database_name(&key))
                .into_iter()
                .collect(),
            project: project_name(&git.repo, branch, &git.clone_id),
        }));
    }
    actions
}

#[derive(Debug, Default)]
pub struct Report {
    pub created: Vec<String>,
    pub destroyed: Vec<String>,
    pub errors: Vec<(String, LifecycleError)>,
}

pub fn reconcile(
    state: &mut EnvState,
    ports: &mut PortRegistry,
    git: &GitSnapshot,
    rt: &mut impl Runtime,
) -> Result<Report, LifecycleError> {
    let mut report = Report::default();
    let live = active(git);
    state.retired.retain(|key, tip| {
        live.iter()
            .any(|(b, w)| w.tip == *tip && format!("{}#{b}", git.clone_id) == *key)
    });
    for action in plan_actions(state, git) {
        match action {
            Action::Destroy(key) => {
                let Some(r) = state.envs.get(&key) else {
                    continue;
                };
                if let Err(e) = rt.destroy(r) {
                    state.pending_cleanup.insert(key.clone());
                    report.errors.push((key, e));
                    continue;
                }
                if let Some(w) = live.get(r.branch.as_str()) {
                    if git.merged_into_target.contains(&r.branch) && w.tip != r.base {
                        state.retired.insert(key.clone(), w.tip.clone());
                    }
                }
                ports.release(&key);
                state.envs.remove(&key);
                state.pending_cleanup.remove(&key);
                report.destroyed.push(key);
            }
            Action::Create(r) => {
                let key = r.env_key.clone();
                // A replacement depends on successful teardown.
                if state.envs.contains_key(&key) {
                    continue;
                }
                match rt.create(&r) {
                    Ok(()) => {
                        report.created.push(key.clone());
                        state.envs.insert(key, r);
                    }
                    Err(e) => {
                        report.errors.push((key.clone(), e));
                        if let Err(cleanup) = rt.destroy(&r) {
                            report.errors.push((key.clone(), cleanup));
                            state.pending_cleanup.insert(key.clone());
                            state.envs.insert(key, r);
                        } else {
                            ports.release(&key);
                        }
                    }
                }
            }
        }
    }
    for project in rt.list_projects()? {
        if !project.starts_with("yonk-") || state.envs.values().any(|r| r.project == project) {
            continue;
        }
        // A Compose name cannot recover the branch ID. Only run Compose
        // teardown here, never guess a database name or port registry key.
        let orphan = EnvRecord {
            env_key: String::new(),
            project: project.clone(),
            branch: String::new(),
            worktree: PathBuf::new(),
            base: String::new(),
            databases: Vec::new(),
        };
        match rt.destroy(&orphan) {
            Ok(()) => report.destroyed.push(project),
            Err(e) => report.errors.push((project, e)),
        }
    }
    Ok(report)
}

#[derive(Debug, PartialEq, Eq)]
pub enum CheckoutEvent {
    Ignore,
    WorktreeAdded,
    BranchSwitch,
}

pub fn parse_post_checkout(args: &[String]) -> Result<CheckoutEvent, LifecycleError> {
    let [prev, next, flag] = args else {
        return Err(LifecycleError::InvalidCheckout);
    };
    if !matches!(prev.len(), 40 | 64)
        || next.len() != prev.len()
        || !prev
            .bytes()
            .chain(next.bytes())
            .all(|b| b.is_ascii_hexdigit())
    {
        return Err(LifecycleError::InvalidCheckout);
    }
    match flag.as_str() {
        "0" => Ok(CheckoutEvent::Ignore),
        "1" if prev.bytes().all(|b| b == b'0') => Ok(CheckoutEvent::WorktreeAdded),
        "1" => Ok(CheckoutEvent::BranchSwitch),
        _ => Err(LifecycleError::InvalidCheckout),
    }
}

#[derive(Debug, Clone, Copy)]
pub enum HookEvent {
    PostCheckout,
    PostMerge,
    ReferenceTransaction,
}
const START: &str = "# >>> yonk env >>>";
const END: &str = "# <<< yonk env <<<";
pub fn hook_block(event: HookEvent) -> String {
    let name = match event {
        HookEvent::PostCheckout => "post-checkout",
        HookEvent::PostMerge => "post-merge",
        HookEvent::ReferenceTransaction => "reference-transaction",
    };
    format!("{START}\nyonk env hook {name} \"$@\" || true\n{END}\n")
}
pub fn install_hook(existing: Option<&str>, event: HookEvent) -> String {
    let source = existing.unwrap_or("#!/bin/sh\n");
    let block = hook_block(event);
    let mut output = String::new();
    let mut lines = source.split_inclusive('\n');
    while let Some(line) = lines.next() {
        if line.trim_end() == START {
            let mut rest = lines.clone();
            if rest.any(|s| s.trim_end() == END) {
                output.push_str(&block);
                output.extend(rest);
                return output;
            }
            // Preserve user lines after an unterminated marker.
            output.push_str(&block);
            output.extend(lines);
            return output;
        }
        output.push_str(line);
    }
    if !output.ends_with('\n') {
        output.push('\n')
    }
    output.push_str(&block);
    output
}

#[cfg(test)]
mod tests {
    use super::*;
    #[derive(Default)]
    struct FakeRuntime {
        containers: BTreeSet<String>,
        databases: BTreeSet<String>,
        fail: bool,
    }
    impl Runtime for FakeRuntime {
        fn create(&mut self, r: &EnvRecord) -> Result<(), LifecycleError> {
            assert!(self.containers.insert(r.project.clone()));
            self.databases.extend(r.databases.clone());
            Ok(())
        }
        fn destroy(&mut self, r: &EnvRecord) -> Result<(), LifecycleError> {
            if std::mem::take(&mut self.fail) {
                return Err(LifecycleError::Runtime("database drop failed".into()));
            }
            for db in &r.databases {
                self.databases.remove(db);
            }
            self.containers.remove(&r.project);
            Ok(())
        }
        fn list_projects(&self) -> Result<Vec<String>, LifecycleError> {
            Ok(self.containers.iter().cloned().collect())
        }
    }
    fn snapshot(tip: &str) -> GitSnapshot {
        GitSnapshot {
            worktrees: vec![Worktree {
                path: "/topic".into(),
                branch: Some("topic".into()),
                tip: tip.into(),
            }],
            branch_tips: BTreeMap::from([("topic".into(), tip.into())]),
            merged_into_target: BTreeSet::from(["topic".into()]),
            clone_id: "/repo/.git".into(),
            postgres: true,
            ..Default::default()
        }
    }

    #[test]
    fn cleanup_and_retry() {
        let mut removed = snapshot("b");
        removed.worktrees.clear();
        let mut deleted = snapshot("a");
        deleted.branch_tips.clear();
        let mut detached = snapshot("a");
        detached.worktrees[0].branch = None;
        for git in [removed, deleted, detached, snapshot("b")] {
            let mut state = EnvState::default();
            let mut ports = PortRegistry::default();
            let mut rt = FakeRuntime::default();
            let fresh = snapshot("a");
            let report = reconcile(&mut state, &mut ports, &fresh, &mut rt).unwrap();
            let id = "/repo/.git#topic";
            let db = database_name(id);
            assert_eq!(report.created, [id]);
            assert!(rt.databases.contains(&db));
            assert!(rt
                .containers
                .contains(&project_name("", "topic", "/repo/.git")));
            assert_eq!(rt.databases.len(), 1);
            assert_eq!(rt.containers.len(), 1);
            ports.envs.insert(id.into(), vec![]);
            assert!(plan_actions(&state, &fresh).is_empty());
            let json = serde_json::to_string(&state).unwrap();
            assert_eq!(serde_json::from_str::<EnvState>(&json).unwrap(), state);
            rt.fail = true;
            assert_eq!(
                reconcile(&mut state, &mut ports, &git, &mut rt)
                    .unwrap()
                    .errors
                    .len(),
                1
            );
            assert!(ports.envs.contains_key(id));
            assert!(rt.databases.contains(&db));
            assert_eq!(state.envs.len(), 1);
            assert_eq!(
                reconcile(&mut state, &mut ports, &git, &mut rt)
                    .unwrap()
                    .destroyed
                    .len(),
                1
            );
            assert!(plan_actions(&state, &git).is_empty());
            assert!(
                state.envs.is_empty()
                    && ports.envs.is_empty()
                    && rt.containers.is_empty()
                    && rt.databases.is_empty()
            );
        }
        assert!(serde_json::from_str::<EnvState>("garbage").is_err());
    }

    #[test]
    fn moved_worktree_replaced_only_after_successful_cleanup() {
        let mut state = EnvState::default();
        let mut ports = PortRegistry::default();
        let mut rt = FakeRuntime::default();
        let mut git = snapshot("a");
        reconcile(&mut state, &mut ports, &git, &mut rt).unwrap();
        git.worktrees[0].path = "/moved".into();
        rt.fail = true;
        let failed = reconcile(&mut state, &mut ports, &git, &mut rt).unwrap();
        assert!(failed.created.is_empty());
        let retry = reconcile(&mut state, &mut ports, &git, &mut rt).unwrap();
        assert_eq!(retry.created, ["/repo/.git#topic"]);
        assert_eq!(retry.destroyed, retry.created);
        assert!(plan_actions(&state, &git).is_empty());
    }

    #[test]
    fn sweep_only_owned_projects() {
        let mut rt = FakeRuntime::default();
        rt.containers.extend(["yonk-x".into(), "other-proj".into()]);
        let mut ports = PortRegistry::default();
        ports.envs.insert("yonk-x".into(), vec![]);
        rt.databases.insert(database_name("yonk-x"));
        reconcile(
            &mut EnvState::default(),
            &mut ports,
            &GitSnapshot {
                postgres: true,
                ..Default::default()
            },
            &mut rt,
        )
        .unwrap();
        assert!(ports.envs.contains_key("yonk-x"));
        assert!(rt.databases.contains(&database_name("yonk-x")));
        assert_eq!(rt.containers, BTreeSet::from(["other-proj".into()]));
    }

    #[test]
    fn checkout_events() {
        use CheckoutEvent::*;
        for (prev, flag, event) in [
            ("0", "0", Some(Ignore)),
            ("0", "1", Some(WorktreeAdded)),
            ("a", "1", Some(BranchSwitch)),
            ("g", "1", None),
            ("a", "2", None),
        ] {
            assert_eq!(
                parse_post_checkout(&[prev.repeat(40), "b".repeat(40), flag.into()]).ok(),
                event
            );
        }
        assert!(parse_post_checkout(&[]).is_err());
    }
    #[test]
    fn hook_is_replaceable() {
        let event = HookEvent::PostCheckout;
        let original = "#!/bin/sh\necho custom\n";
        let installed = install_hook(Some(original), event);
        assert!(installed.starts_with(original) && installed.contains("|| true"));
        assert_eq!(install_hook(Some(&installed), event), installed);
        let repaired = install_hook(Some(&format!("{START}\necho custom\n")), event);
        assert_eq!(repaired.matches(START).count(), 1);
        assert!(repaired.ends_with("echo custom\n"));
        assert_eq!(installed.matches(START).count(), 1);
    }
}
