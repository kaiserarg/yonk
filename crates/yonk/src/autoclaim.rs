//! `yonk claim --auto [--from-hook]`: claim the entities an agent just
//! changed, so `yonk radar` warns the other agents. Bead yonk-dff.19.
//!
//! Each file is diffed against `HEAD` entity by entity
//! (`yonk_core::radar::entity_changes`) and every added, modified or deleted
//! function, class, method, type, constant or keyed statement is claimed with
//! the `--ttl` (default 2h). Re-claiming refreshes this agent's own claims.
//! Imports and edits between entities claim nothing; a file in a language
//! yonk can't split into entities is claimed whole. Entities another agent
//! already holds are skipped (never stolen) unless `--force` is given.
//!
//! `--from-hook` reads a Claude Code `PostToolUse` payload on stdin
//! (`tool_input.file_path`, relative paths resolve against `cwd`) and is
//! silent: it prints nothing and exits 0 on any error, so it never gets in an
//! agent's way. The hook entry is `integrations/claude-code/hooks/autoclaim.json`.
//!
//! `--sync`/`--remote` also publish the claims to the edited file's own
//! repository's remote (`yonk_core::claims_sync`), after the local claim is
//! written, so a slow or missing remote never costs the claim. The hook syncs
//! only when a claim is missing from the last synced board or was last shared
//! [`SYNC_EVERY`] seconds ago or more, so a run of edits to one function does
//! not reach the network each time. `yonk init --sync-claims` installs it so.
//!
//! Without `--from-hook`, the targets are file paths (default: every file
//! changed since `HEAD`, untracked ones included) and errors are reported.
//!
//! The owner is `--agent`, else `$YONK_AGENT_ID`, else `$YONK_AGENT`, else
//! the worktree path plus this clone's random id
//! ([`claim_board::default_agent_id`]). Older versions claimed under the bare
//! path: such claims count as another agent's until they expire (their
//! `--ttl`, 2h by default) or are released with `--agent <path>`.

use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use anyhow::{bail, Context, Result};
use clap::Args;
use yonk_core::claims::{self, Board, Claim, Target};
use yonk_core::claims_sync::{self, SyncOptions};
use yonk_core::radar::{entity_changes, EntityChange};
use yonk_core::{EntityKind, Language};

use crate::claim_board;
use crate::claims_cmd::ClaimArgs;

/// Hook payloads are a few KB; anything past this is not a payload.
const MAX_PAYLOAD: u64 = 16 * 1024 * 1024;

/// Seconds before the hook shares a claim the remote already has again. Far
/// below the default `--ttl`, so a shared claim stays live while its agent works.
const SYNC_EVERY: u64 = 60;

#[derive(Args, Debug)]
pub struct AutoArgs {
    /// Claim the entities changed since HEAD in the given files (default: all
    /// changed files), refreshing this agent's own claims.
    #[arg(long, conflicts_with = "release")]
    pub auto: bool,
    /// With --auto: take the file from a post-edit hook payload (JSON) on
    /// stdin; prints nothing and always exits 0.
    #[arg(long, requires = "auto")]
    pub from_hook: bool,
}

/// What one auto-claim run did.
#[derive(Debug, Default)]
struct Outcome {
    agent: String,
    claimed: Vec<Target>,
    /// Targets held by another agent, with that agent.
    skipped: Vec<(Target, String)>,
}

pub fn run(args: &ClaimArgs) -> Result<ExitCode> {
    if args.auto.from_hook {
        let mut input = Vec::new();
        let read = std::io::stdin().take(MAX_PAYLOAD).read_to_end(&mut input);
        if read.is_ok() {
            // Silent by design: a post-edit hook must never disturb the agent.
            let _ = from_hook(&input, args);
        }
        return Ok(ExitCode::SUCCESS);
    }
    let cwd = std::env::current_dir().context("reading the current directory")?;
    let repo = Repo::open(&cwd)?;
    let files: Vec<PathBuf> = if args.targets.is_empty() {
        repo.changed_files()?
            .into_iter()
            .map(|rel| repo.top.join(rel))
            .collect()
    } else {
        let mut files = Vec::new();
        for t in &args.targets {
            if t.contains("::") {
                bail!("--auto takes file paths, not symbols: {t}");
            }
            files.push(cwd.join(t));
        }
        files
    };
    let out = claim_files(&repo, &files, args)?;
    for t in &out.claimed {
        println!("claimed {t} as {}", out.agent);
    }
    for (t, holder) in &out.skipped {
        eprintln!("skipped {t}: held by {holder} (use --force to claim anyway)");
    }
    if out.claimed.is_empty() && out.skipped.is_empty() {
        println!("nothing to claim: no changed entities since HEAD");
    }
    if !out.claimed.is_empty() {
        if let Some(opts) = sync_options(&repo, args)? {
            match claim_board::publish(&repo.board(), &opts, claims::now_secs()) {
                None => println!("synced claims with {}", opts.remote),
                Some(w) => eprintln!("warning: {w}"),
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// Sync options when `--sync` or `--remote` was given, for `repo`'s remote:
/// the hook may run in another repository than the edited file's, and one
/// repository's claims must never reach another's remote.
fn sync_options(repo: &Repo, args: &ClaimArgs) -> Result<Option<SyncOptions>> {
    let enabled = args.sync.sync || args.sync.remote.is_some();
    let opts = claim_board::sync_options(enabled, args.sync.remote.as_deref())?;
    Ok(opts.map(|mut opts| {
        opts.repo = repo.top.clone();
        opts
    }))
}

/// Whether `agent`'s claims on all of `claimed` were shared less than
/// [`SYNC_EVERY`] seconds ago, going by the last synced board `remote`. A
/// failed sync leaves that board as it was, so the next edit tries again.
fn recently_shared(remote: &[Claim], agent: &str, claimed: &[Target], now: u64) -> bool {
    claimed.iter().all(|t| {
        remote.iter().any(|c| {
            c.agent == agent
                && c.path == t.path
                && c.symbol == t.symbol
                && now.abs_diff(c.created_at) < SYNC_EVERY
        })
    })
}

/// The hook path: parse the payload, claim the edited file's entities, then
/// share the claims when asked to.
fn from_hook(input: &[u8], args: &ClaimArgs) -> Result<Outcome> {
    let file = hook_file(input).context("no file in the hook payload")?;
    let dir = file
        .parent()
        .filter(|p| p.is_dir())
        .context("the edited file's directory does not exist")?;
    let repo = Repo::open(dir)?;
    let out = claim_files(&repo, &[file], args)?;
    if !out.claimed.is_empty() {
        if let Some(opts) = sync_options(&repo, args)? {
            let (board, now) = (repo.board(), claims::now_secs());
            let remote = claims_sync::cached_remote(&board, now);
            if !recently_shared(&remote, &out.agent, &out.claimed, now) {
                // The warning is dropped: the hook is silent, and the claims
                // are on the local board for the next sync.
                let _ = claim_board::publish(&board, &opts, now);
            }
        }
    }
    Ok(out)
}

/// The absolute path of the file named by a `PostToolUse` payload's
/// `tool_input.file_path`, resolved against the payload's `cwd` (else the
/// process's) when relative.
fn hook_file(input: &[u8]) -> Option<PathBuf> {
    let v: serde_json::Value = serde_json::from_slice(input).ok()?;
    let path = v
        .get("tool_input")?
        .get("file_path")?
        .as_str()
        .filter(|p| !p.is_empty())?;
    let path = PathBuf::from(path);
    if path.is_absolute() {
        return Some(path);
    }
    let base = match v
        .get("cwd")
        .and_then(|c| c.as_str())
        .filter(|c| !c.is_empty())
    {
        Some(c) => PathBuf::from(c),
        None => std::env::current_dir().ok()?,
    };
    Some(base.join(path))
}

/// Claim the changed entities of `files` (absolute paths inside `repo`).
fn claim_files(repo: &Repo, files: &[PathBuf], args: &ClaimArgs) -> Result<Outcome> {
    let ttl = claims::parse_duration(&args.ttl)?;
    let agent = agent_id(args.agent.clone(), repo);
    let mut targets = BTreeSet::new();
    for file in files {
        let rel = repo.relative(file)?;
        let base = repo.head_blob(&rel);
        let work = match std::fs::read(file) {
            Ok(b) => Some(b),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            // Deleted too: a directory took the file's place, or its own
            // directory is gone (or is a file now).
            Err(_) if file.is_dir() && base.is_some() => None,
            Err(_) if !file.parent().is_some_and(Path::is_dir) => None,
            Err(e) => return Err(e).with_context(|| format!("reading {}", file.display())),
        };
        let changes = entity_changes(&rel, base.as_deref(), work.as_deref(), None);
        targets.extend(targets_for(&rel, &changes));
    }
    let mut out = Outcome {
        agent: agent.clone(),
        ..Outcome::default()
    };
    if targets.is_empty() {
        return Ok(out);
    }
    let board = repo.board();
    let now = claims::now_secs();
    let mut keep: Vec<Target> = targets.into_iter().map(|t| t.0).collect();
    if !args.force {
        let live = board.who(None, now)?;
        keep.retain(|t| {
            let holder = live
                .iter()
                .find(|c| c.agent != agent && c.target().overlaps(t));
            if let Some(c) = holder {
                out.skipped.push((t.clone(), c.agent.clone()));
            }
            holder.is_none()
        });
    }
    if keep.is_empty() {
        return Ok(out);
    }
    let report = board.claim(&agent, &repo.branch(), &keep, ttl, args.force, now)?;
    if report.written {
        out.claimed = keep;
    } else {
        // Another agent claimed one of them since the check above.
        for c in report.conflicts {
            out.skipped.push((c.target(), c.agent));
        }
    }
    Ok(out)
}

/// `Target` ordered by its display form, for a stable, de-duplicated set.
#[derive(PartialEq, Eq)]
struct Ordered(Target);

impl PartialOrd for Ordered {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for Ordered {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        (&self.0.path, &self.0.symbol).cmp(&(&other.0.path, &other.0.symbol))
    }
}

/// The claim targets for one file's changes: each named entity except
/// imports, and the whole file only when its language has no entity parser.
fn targets_for(rel: &str, changes: &[EntityChange]) -> Vec<Ordered> {
    let supported = Language::from_path(Path::new(rel)).is_some();
    let mut out = Vec::new();
    for c in changes {
        match (&c.name, c.kind) {
            (_, Some(EntityKind::Import | EntityKind::Interstitial)) => {}
            (Some(name), _) => out.push(Ordered(Target {
                path: rel.to_string(),
                symbol: Some(name.clone()),
            })),
            (None, _) if !supported => out.push(Ordered(Target {
                path: rel.to_string(),
                symbol: None,
            })),
            (None, _) => {}
        }
    }
    out
}

/// `flag`, else `$YONK_AGENT_ID`, else `$YONK_AGENT` (empty values count as
/// unset), else [`claim_board::default_agent_id`].
pub(crate) fn agent_id(flag: Option<String>, repo: &Repo) -> String {
    pick_agent([
        flag,
        std::env::var("YONK_AGENT_ID").ok(),
        std::env::var("YONK_AGENT").ok(),
    ])
    .unwrap_or_else(|| claim_board::default_agent_id(&repo.top.to_string_lossy(), &repo.common_dir))
}

fn pick_agent(candidates: [Option<String>; 3]) -> Option<String> {
    candidates.into_iter().flatten().find(|a| !a.is_empty())
}

/// The worktree holding the edited files.
pub(crate) struct Repo {
    /// Top-level directory, as git prints it.
    pub(crate) top: PathBuf,
    /// `top`, canonicalized, for making paths relative.
    canonical_top: PathBuf,
    common_dir: PathBuf,
}

impl Repo {
    pub(crate) fn open(dir: &Path) -> Result<Self> {
        let top = PathBuf::from(
            git_text(dir, &["rev-parse", "--show-toplevel"])
                .context("not inside a git repository")?,
        );
        let common = git_text(
            dir,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )
        .or_else(|_| git_text(dir, &["rev-parse", "--git-common-dir"]))?;
        let mut common_dir = PathBuf::from(common);
        if common_dir.is_relative() {
            common_dir = dir.join(common_dir);
        }
        let canonical_top = top.canonicalize().unwrap_or_else(|_| top.clone());
        Ok(Repo {
            top,
            canonical_top,
            common_dir,
        })
    }

    pub(crate) fn board(&self) -> Board {
        Board::for_git_dir(&self.common_dir)
    }

    fn branch(&self) -> String {
        git_text(&self.top, &["rev-parse", "--abbrev-ref", "HEAD"]).unwrap_or_default()
    }

    /// `file`'s path relative to the worktree, with `/` separators. The file
    /// itself may be gone (a deletion), and so may its directories.
    pub(crate) fn relative(&self, file: &Path) -> Result<String> {
        let name = file
            .file_name()
            .with_context(|| format!("not a file: {}", file.display()))?;
        let mut dir = file.parent().unwrap_or(Path::new("."));
        if dir.as_os_str().is_empty() {
            dir = Path::new(".");
        }
        // Resolve the nearest existing directory, then append the missing
        // ones. A missing `..` has no `file_name` and is refused.
        let mut missing = Vec::new();
        while !dir.is_dir() {
            let no_dir = || format!("no such directory: {}", dir.display());
            missing.push(dir.file_name().with_context(no_dir)?);
            dir = dir.parent().with_context(no_dir)?;
            if dir.as_os_str().is_empty() {
                dir = Path::new(".");
            }
        }
        let mut abs = dir
            .canonicalize()
            .with_context(|| format!("no such directory: {}", dir.display()))?;
        abs.extend(missing.iter().rev());
        abs.push(name);
        let rel = abs
            .strip_prefix(&self.canonical_top)
            .with_context(|| format!("{} is outside the repository", file.display()))?;
        let rel = rel.to_string_lossy().replace('\\', "/");
        if rel.is_empty() || rel == ".git" || rel.starts_with(".git/") {
            bail!("not a source file: {}", file.display());
        }
        Ok(rel)
    }

    /// The file's bytes at `HEAD`, or `None` when it is new (or there is no
    /// commit yet).
    fn head_blob(&self, rel: &str) -> Option<Vec<u8>> {
        // Not `git show`: it also lists a directory, and takes a missing
        // `a?.ts` for a pathspec and succeeds.
        git(&self.top, &["cat-file", "blob", &format!("HEAD:{rel}")]).ok()
    }

    /// Repo-relative paths changed since `HEAD`, untracked files included.
    /// A rename is both its paths: the old one's definitions are deleted.
    fn changed_files(&self) -> Result<Vec<String>> {
        let diff = ["diff", "--name-only", "--no-renames", "-z", "HEAD", "--"];
        let tracked =
            git(&self.top, &diff).or_else(|_| git(&self.top, &["ls-files", "-z", "--cached"]))?;
        let untracked = git(
            &self.top,
            &["ls-files", "-z", "--others", "--exclude-standard"],
        )?;
        let mut out = BTreeSet::new();
        for chunk in tracked
            .split(|b| *b == 0)
            .chain(untracked.split(|b| *b == 0))
        {
            if !chunk.is_empty() {
                out.insert(String::from_utf8_lossy(chunk).into_owned());
            }
        }
        // Git also lists nested repositories, submodules and symlinks to
        // directories: nothing to claim, unless a file was there at `HEAD`.
        out.retain(|rel| !self.top.join(rel).is_dir() || self.head_blob(rel).is_some());
        Ok(out.into_iter().collect())
    }
}

fn git(dir: &Path, args: &[&str]) -> Result<Vec<u8>> {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .stdin(Stdio::null())
        .output()
        .context("running git")?;
    if !out.status.success() {
        bail!(
            "git {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(out.stdout)
}

fn git_text(dir: &Path, args: &[&str]) -> Result<String> {
    Ok(String::from_utf8_lossy(&git(dir, args)?).trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use yonk_core::radar::ChangeKind;

    fn change(name: Option<&str>, kind: Option<EntityKind>) -> EntityChange {
        EntityChange {
            name: name.map(str::to_string),
            kind,
            label: kind.map(yonk_core::radar::kind_name),
            change: ChangeKind::Modified,
            theirs: None,
        }
    }

    fn shown(v: Vec<Ordered>) -> Vec<String> {
        v.into_iter().map(|t| t.0.to_string()).collect()
    }

    #[test]
    fn targets_skip_imports_and_claim_unsupported_files_whole() {
        let changes = [
            change(Some("foo"), Some(EntityKind::Function)),
            change(Some("import:x"), Some(EntityKind::Import)),
            change(None, None),
        ];
        assert_eq!(shown(targets_for("src/a.ts", &changes)), ["src/a.ts::foo"]);
        assert_eq!(
            shown(targets_for("notes.txt", &[change(None, None)])),
            ["notes.txt"]
        );
    }

    #[test]
    fn hook_file_reads_file_path_and_resolves_against_cwd() {
        let cases: &[(&str, Option<&str>)] = &[
            (
                r#"{"tool_input":{"file_path":"/r/src/a.ts"}}"#,
                Some("/r/src/a.ts"),
            ),
            (
                r#"{"cwd":"/r","tool_input":{"file_path":"src/a.ts"}}"#,
                Some("/r/src/a.ts"),
            ),
            (r#"{"tool_input":{"file_path":""}}"#, None),
            (r#"{"tool_input":{}}"#, None),
            (r#"{"tool_input":"x"}"#, None),
            ("not json", None),
            ("", None),
        ];
        for (input, want) in cases {
            assert_eq!(
                hook_file(input.as_bytes()),
                want.map(PathBuf::from),
                "{input}"
            );
        }
    }

    #[test]
    fn recently_shared_table() {
        let now = 10_000;
        let target = |symbol: &str| Target {
            path: "a.ts".into(),
            symbol: Some(symbol.into()),
        };
        let shared = |agent: &str, symbol: &str, created_at| Claim {
            agent: agent.into(),
            branch: "main".into(),
            path: "a.ts".into(),
            symbol: Some(symbol.into()),
            intent: claims::Intent::Replace,
            created_at,
            ttl_secs: 7200,
        };
        let f = [target("f")];
        let both = [target("f"), target("g")];
        // (case, last synced board, claimed, want)
        let cases: &[(&str, Vec<Claim>, &[Target], bool)] = &[
            ("fresh", vec![shared("me", "f", now - 59)], &f, true),
            ("60s old", vec![shared("me", "f", now - 60)], &f, false),
            ("other agent", vec![shared("bob", "f", now)], &f, false),
            ("other symbol", vec![shared("me", "g", now)], &f, false),
            ("one missing", vec![shared("me", "f", now)], &both, false),
            (
                "one stale",
                vec![shared("me", "f", now), shared("me", "g", now - 60)],
                &both,
                false,
            ),
            (
                "far in the future",
                vec![shared("me", "f", now + 60)],
                &f,
                false,
            ),
            ("never synced", vec![], &f, false),
        ];
        for (case, remote, claimed, want) in cases {
            assert_eq!(recently_shared(remote, "me", claimed, now), *want, "{case}");
        }
    }

    #[test]
    fn agent_precedence_and_empty_means_unset() {
        let s = |v: &str| Some(v.to_string());
        assert_eq!(pick_agent([s("f"), s("id"), s("a")]), s("f"));
        assert_eq!(pick_agent([s(""), s("id"), s("a")]), s("id"));
        assert_eq!(pick_agent([None, s(""), s("a")]), s("a"));
        assert_eq!(pick_agent([None, None, s("")]), None);
    }
}

/// Property tests. A small model of each file says which definitions changed;
/// it never asks the parser. Every repo is a scratch one: see [`Scratch`].
#[cfg(test)]
mod props {
    use super::*;
    use crate::test_support::TempDir;
    use clap::Parser;
    use proptest::{
        prelude::*,
        sample::Index,
        test_runner::{Config, RngSeed, TestRunner},
    };
    use serde_json::json;
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::io::Write;
    use yonk_core::claims::Intent;

    fn config() -> Config {
        let env = Config::default();
        Config {
            cases: env.cases.max(256),
            rng_seed: match env.rng_seed {
                RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
                fixed => fixed,
            },
            failure_persistence: None,
            ..env
        }
    }

    /// 64 cases unless `PROPTEST_CASES` asks for more: every case builds a
    /// real repo and runs dozens of gits, or starts three processes.
    fn config_for_repos() -> Config {
        let cases = match std::env::var_os("PROPTEST_CASES") {
            Some(_) => Config::default().cases.max(64),
            None => 64,
        };
        Config { cases, ..config() }
    }

    /// How often each interesting case came up, so no test passes vacuously.
    #[derive(Default)]
    struct Counts(RefCell<BTreeMap<String, usize>>);

    impl Counts {
        fn hit_if(&self, cond: bool, name: &str) {
            if cond {
                *self.0.borrow_mut().entry(name.to_string()).or_default() += 1;
            }
        }

        fn at_least(&self, floor: usize, names: &[&str]) {
            let counts = self.0.borrow();
            for name in names {
                let n = counts.get(*name).copied().unwrap_or(0);
                assert!(n >= floor, "{name}: {n} < {floor} in {counts:?}");
            }
        }
    }

    // --- The model (trimmed from yonk-core's tests/property_radar.rs) ---

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Lang {
        Ts,
        Py,
        Go,
    }
    use Lang::*;

    impl Lang {
        /// A path, and where a rename moves it.
        fn paths(self) -> [&'static str; 2] {
            match self {
                Ts => ["src/a.ts", "lib/moved.ts"],
                Py => ["pkg/b.py", "pkg/moved.py"],
                Go => ["c.go", "cmd/moved.go"],
            }
        }
    }

    /// A function, a class with members, or a member. Ids are unique in a
    /// file, and an edit always raises a version, so it never undoes one.
    #[derive(Debug, Clone)]
    struct Def {
        id: usize,
        is_class: bool,
        sig: u8,
        body: u8,
        /// Version of the comment after the definition; 0 is no comment.
        note: u8,
        kids: Vec<Def>,
    }

    #[derive(Debug, Clone)]
    struct Model {
        lang: Lang,
        defs: Vec<Def>,
        next: usize,
    }

    #[derive(Debug, Clone)]
    enum Op {
        /// Edit a body (a class: its header).
        Body(Index),
        Sig(Index),
        Delete(Index),
        Move(Index, Index),
        Note(Index),
        Add(Index, bool, usize),
    }

    impl Model {
        fn new(lang: Lang, defs: &[(bool, usize)]) -> Model {
            let mut m = Model {
                lang,
                defs: Vec::new(),
                next: 0,
            };
            for (is_class, members) in defs {
                let d = m.make(*is_class, *members);
                m.defs.push(d);
            }
            m
        }

        fn make(&mut self, is_class: bool, members: usize) -> Def {
            self.next += 1;
            let id = self.next;
            // Never an empty class: without members its header is all of it.
            let members = if is_class { members.max(1) } else { 0 };
            Def {
                id,
                is_class,
                sig: 0,
                body: 0,
                note: 0,
                kids: (0..members).map(|_| self.make(false, 0)).collect(),
            }
        }

        fn function(&self, d: &Def, class: Option<usize>) -> String {
            let Def { id, sig, body, .. } = *d;
            let pad = match class {
                Some(_) if self.lang != Go => "    ",
                _ => "",
            };
            let head = match (self.lang, class) {
                (Ts, None) => format!("function f{id}(p{sig}: number) {{"),
                (Ts, Some(_)) => format!("m{id}(p{sig}: number) {{"),
                (Py, None) => format!("def f{id}(p{sig}):"),
                (Py, Some(_)) => format!("def m{id}(self, p{sig}):"),
                (Go, None) => format!("func f{id}(p{sig} int) {{"),
                (Go, Some(c)) => format!("func (r *K{c}) m{id}(p{sig} int) {{"),
            };
            let close = match self.lang {
                Py => String::new(),
                _ => format!("{pad}}}\n"),
            };
            format!("{pad}{head}\n{pad}    step({id}, {body})\n{close}\n")
        }

        /// A blank line after every item, so no comment touches the
        /// definition after it (it would belong to that definition).
        fn render(&self) -> Vec<u8> {
            let comment = |d: &Def, pad: &str| match (d.note, self.lang) {
                (0, _) => String::new(),
                (v, Py) => format!("{pad}# note {} {v}\n\n", d.id),
                (v, _) => format!("{pad}// note {} {v}\n\n", d.id),
            };
            let mut s = String::from(if self.lang == Go { "package p\n\n" } else { "" });
            for d in &self.defs {
                if d.is_class {
                    let (id, sig) = (d.id, d.sig);
                    s += &match self.lang {
                        Ts => format!("class K{id} extends B{id}v{sig} {{\n\n"),
                        Py => format!("class K{id}(B{id}v{sig}):\n\n"),
                        Go => format!("type K{id} struct{{ B{id}v{sig} int }}\n\n"),
                    };
                    for k in &d.kids {
                        s += &self.function(k, Some(id));
                        s += &comment(k, if self.lang == Go { "" } else { "    " });
                    }
                    if self.lang == Ts {
                        s += "}\n\n";
                    }
                } else {
                    s += &self.function(d, None);
                }
                s += &comment(d, "");
            }
            s.into_bytes()
        }

        /// The versions of every definition by its name.
        fn names(&self) -> BTreeMap<String, (u8, u8)> {
            let mut out = BTreeMap::new();
            for d in &self.defs {
                let prefix = if d.is_class { "K" } else { "f" };
                out.insert(format!("{prefix}{}", d.id), (d.sig, d.body));
                for k in &d.kids {
                    out.insert(format!("K{}.m{}", d.id, k.id), (k.sig, k.body));
                }
            }
            out
        }

        fn apply(&mut self, op: &Op) {
            if let Op::Add(at, is_class, members) = op {
                let new = self.make(*is_class, *members);
                let mut classes: Vec<_> = self.defs.iter_mut().filter(|d| d.is_class).collect();
                // A plain function joins a class half of the time.
                if !new.is_class && at.index(2) == 0 && !classes.is_empty() {
                    let n = classes.len();
                    let kids = &mut classes[at.index(n)].kids;
                    kids.insert(at.index(kids.len() + 1), new);
                } else {
                    self.defs.insert(at.index(self.defs.len() + 1), new);
                }
                return;
            }
            // Every (list, position): `None` is the top level, `Some` a class.
            let mut all: Vec<(Option<usize>, usize)> = Vec::new();
            for (i, d) in self.defs.iter().enumerate() {
                all.push((None, i));
                all.extend((0..d.kids.len()).map(|k| (Some(i), k)));
            }
            let (Op::Body(at) | Op::Sig(at) | Op::Delete(at) | Op::Move(at, _) | Op::Note(at)) = op
            else {
                return;
            };
            if all.is_empty() {
                return;
            }
            let (class, i) = all[at.index(all.len())];
            let list = match class {
                None => &mut self.defs,
                Some(c) => &mut self.defs[c].kids,
            };
            match op {
                Op::Body(_) if !list[i].is_class => list[i].body += 1,
                Op::Body(_) | Op::Sig(_) => list[i].sig += 1,
                Op::Delete(_) if class.is_none() || list.len() > 1 => {
                    list.remove(i);
                }
                Op::Move(_, to) => {
                    let d = list.remove(i);
                    list.insert(to.index(list.len() + 1), d);
                }
                // Python: only top-level comments; an indented one could
                // belong to the function above it.
                Op::Note(_) if class.is_none() || self.lang != Py => list[i].note += 1,
                _ => {}
            }
        }
    }

    /// Names added, modified and deleted from `base` to `tip`; order and
    /// comments don't count.
    fn changed(base: Option<&Model>, tip: Option<&Model>) -> [BTreeSet<String>; 3] {
        let [old, new] = [base, tip].map(|m| m.map(Model::names).unwrap_or_default());
        let mut out = [(); 3].map(|()| BTreeSet::new());
        for name in old.keys().chain(new.keys()) {
            let which = match (old.get(name), new.get(name)) {
                (None, _) => 0,
                (_, None) => 2,
                (a, b) if a != b => 1,
                _ => continue,
            };
            out[which].insert(name.clone());
        }
        out
    }

    fn defs() -> impl Strategy<Value = Vec<(bool, usize)>> {
        prop::collection::vec((any::<bool>(), 1usize..4), 1..=4)
    }

    fn ops() -> impl Strategy<Value = Vec<Op>> {
        let at = any::<Index>;
        let quiet = || {
            prop_oneof![
                (at(), at()).prop_map(|(i, to)| Op::Move(i, to)),
                at().prop_map(Op::Note),
            ]
        };
        let op = prop_oneof![
            1 => at().prop_map(Op::Body),
            1 => at().prop_map(Op::Sig),
            1 => at().prop_map(Op::Delete),
            2 => quiet(),
            1 => (at(), any::<bool>(), 1usize..4).prop_map(|(i, c, m)| Op::Add(i, c, m)),
        ];
        prop_oneof![
            4 => prop::collection::vec(op, 1..=5),
            1 => prop::collection::vec(quiet(), 1..=3),
        ]
    }

    /// Two versions of a file; `None` where it does not exist.
    fn pair() -> impl Strategy<Value = (Lang, Option<Model>, Option<Model>)> {
        let missing = prop_oneof![6 => Just(2u8), 1 => Just(0), 1 => Just(1)];
        let lang = prop::sample::select(vec![Ts, Py, Go]);
        (lang, defs(), ops(), missing).prop_map(|(lang, defs, ops, missing)| {
            let base = Model::new(lang, &defs);
            let mut tip = base.clone();
            ops.iter().for_each(|op| tip.apply(op));
            (
                lang,
                (missing != 0).then_some(base),
                (missing != 1).then_some(tip),
            )
        })
    }

    /// A target as a set element.
    type Key = (String, Option<String>);

    fn key(t: &Target) -> Key {
        (t.path.clone(), t.symbol.clone())
    }

    fn target(k: &Key) -> Target {
        Target {
            path: k.0.clone(),
            symbol: k.1.clone(),
        }
    }

    // --- Pure properties ---

    #[test]
    fn targets_equal_model() {
        let counts = Counts::default();
        TestRunner::new(config())
            .run(&pair(), |(lang, base, tip)| {
                let rel = lang.paths()[0];
                let [old, new] = [&base, &tip].map(|m| m.as_ref().map(Model::render));
                let parts = changed(base.as_ref(), tip.as_ref());
                let want: BTreeSet<Key> = parts
                    .iter()
                    .flatten()
                    .map(|n| (rel.to_string(), Some(n.clone())))
                    .collect();
                let both = base.is_some() && tip.is_some();
                for (part, name) in parts.iter().zip(["added", "modified", "deleted"]) {
                    counts.hit_if(both && !part.is_empty(), name);
                }
                counts.hit_if(!want.is_empty(), &format!("{lang:?}"));
                counts.hit_if(
                    want.iter().any(|k| k.1.as_ref().unwrap().contains('.')),
                    "member",
                );
                counts.hit_if(!both, "missing side");
                counts.hit_if(want.is_empty() && old != new, "nothing to claim");

                let changes = entity_changes(rel, old.as_deref(), new.as_deref(), None);
                let got: BTreeSet<Ordered> = targets_for(rel, &changes).into_iter().collect();
                let got: BTreeSet<Key> = got.iter().map(|t| key(&t.0)).collect();
                prop_assert_eq!(got, want);
                Ok(())
            })
            .unwrap();
        counts.at_least(20, &["added", "modified", "deleted", "Ts", "Py", "Go"]);
        counts.at_least(20, &["member", "missing side", "nothing to claim"]);
    }

    #[derive(Debug, Clone)]
    enum Damage {
        None,
        /// At any byte, also inside a token.
        Truncate(Index),
        Insert(Index, Vec<u8>),
        Replace(Vec<u8>),
    }

    fn damage() -> impl Strategy<Value = Damage> {
        let bytes = |n| prop::collection::vec(any::<u8>(), n);
        prop_oneof![
            4 => Just(Damage::None),
            3 => any::<Index>().prop_map(Damage::Truncate),
            1 => (any::<Index>(), bytes(1..6)).prop_map(|(i, b)| Damage::Insert(i, b)),
            1 => bytes(0..60).prop_map(Damage::Replace),
        ]
    }

    #[test]
    fn garbage_never_panics() {
        let counts = Counts::default();
        let input = (pair(), damage(), damage(), any::<bool>());
        TestRunner::new(config())
            .run(&input, |((lang, base, tip), left, right, supported)| {
                let rel = if supported {
                    lang.paths()[0]
                } else {
                    "notes.txt"
                };
                let [old, new] = [(base, left), (tip, right)].map(|(m, how)| {
                    let mut b = m?.render();
                    let n = b.len() + 1;
                    match how {
                        Damage::None => {}
                        Damage::Truncate(at) => b.truncate(at.index(n)),
                        Damage::Insert(at, extra) => {
                            let at = at.index(n);
                            b.splice(at..at, extra);
                        }
                        Damage::Replace(with) => b = with,
                    }
                    Some(b)
                });
                let changes = entity_changes(rel, old.as_deref(), new.as_deref(), None);
                let got = targets_for(rel, &changes);
                prop_assert!(got.iter().all(|t| t.0.path == rel));
                if supported {
                    prop_assert!(got.iter().all(|t| t.0.symbol.is_some()));
                } else {
                    let whole = usize::from(old != new);
                    prop_assert_eq!(got.len(), whole);
                    prop_assert!(got.iter().all(|t| t.0.symbol.is_none()));
                }
                counts.hit_if(supported && !got.is_empty(), "claims");
                counts.hit_if(supported && got.is_empty() && old != new, "claims nothing");
                counts.hit_if(!supported && !got.is_empty(), "whole file");
                Ok(())
            })
            .unwrap();
        counts.at_least(20, &["claims", "claims nothing", "whole file"]);
    }

    /// What a hook sends on stdin.
    #[derive(Debug, Clone)]
    enum Payload {
        Absolute,
        RelativeWithCwd,
        RelativeNoCwd,
        MissingFile,
        MissingDir,
        Outside,
        GitConfig,
        Directory,
        DotDot,
        Nul,
        /// Any text as the path.
        AnyPath(String),
        WrongType(usize),
        Truncated(Index),
        Random(Vec<u8>),
    }

    const PAYLOADS: [&str; 14] = [
        "Absolute",
        "RelativeWithCwd",
        "RelativeNoCwd",
        "MissingFile",
        "MissingDir",
        "Outside",
        "GitConfig",
        "Directory",
        "DotDot",
        "Nul",
        "AnyPath",
        "WrongType",
        "Truncated",
        "Random",
    ];

    impl Payload {
        fn name(&self) -> String {
            let s = format!("{self:?}");
            s.split('(').next().unwrap_or_default().to_string()
        }

        /// The payload's `file_path` and `cwd`, or `None` for a broken one.
        fn path(&self, root: &Path, outside: &Path) -> Option<(String, Option<String>)> {
            let at = |dir: &Path, rel: &str| format!("{}/{rel}", dir.display());
            let cwd = Some(root.display().to_string());
            Some(match self {
                Payload::Absolute => (at(root, "src/a.ts"), None),
                Payload::RelativeWithCwd => ("src/a.ts".into(), cwd),
                Payload::RelativeNoCwd => ("src/a.ts".into(), None),
                Payload::MissingFile => (at(root, "src/gone.ts"), cwd),
                Payload::MissingDir => (at(root, "gone/deep/a.ts"), cwd),
                Payload::Outside => (at(outside, "a.ts"), cwd),
                Payload::GitConfig => (at(root, ".git/config"), cwd),
                Payload::Directory => (at(root, "src"), cwd),
                Payload::DotDot => ("../../..".into(), cwd),
                Payload::Nul => (at(root, "src/a\0.ts"), cwd),
                Payload::AnyPath(p) => (p.clone(), cwd),
                Payload::WrongType(_) | Payload::Truncated(_) | Payload::Random(_) => return None,
            })
        }

        fn bytes(&self, root: &Path, outside: &Path) -> Vec<u8> {
            let good = |(file, cwd): (String, Option<String>)| {
                let mut v = json!({"tool_name": "Edit", "tool_input": {"file_path": file}});
                if let Some(cwd) = cwd {
                    v["cwd"] = json!(cwd);
                }
                v.to_string().into_bytes()
            };
            match self {
                Payload::WrongType(i) => {
                    let all = [
                        json!({"tool_input": {"file_path": 7}}),
                        json!({"tool_input": {"file_path": null}}),
                        json!({"tool_input": {"file_path": ["src/a.ts"]}}),
                        json!({"tool_input": {"file_path": {"a": "src/a.ts"}}}),
                        json!({"tool_input": "src/a.ts"}),
                        json!({"tool_input": {}, "file_path": "src/a.ts"}),
                        json!(["tool_input", "file_path"]),
                        json!(null),
                    ];
                    all[i % all.len()].to_string().into_bytes()
                }
                Payload::Truncated(at) => {
                    let mut b = good((format!("{}/src/a.ts", root.display()), None));
                    b.truncate(at.index(b.len()));
                    b
                }
                Payload::Random(b) => b.clone(),
                _ => good(self.path(root, outside).unwrap_or_default()),
            }
        }
    }

    fn payload() -> impl Strategy<Value = Payload> {
        use Payload::*;
        let fixed = [
            Absolute,
            RelativeWithCwd,
            RelativeNoCwd,
            MissingFile,
            MissingDir,
            Outside,
            GitConfig,
            Directory,
            DotDot,
            Nul,
        ];
        prop_oneof![
            10 => prop::sample::select(fixed.to_vec()),
            1 => prop::collection::vec(any::<char>(), 0..12)
                .prop_map(|c| AnyPath(c.into_iter().collect())),
            1 => (0usize..8).prop_map(WrongType),
            1 => any::<Index>().prop_map(Truncated),
            1 => prop::collection::vec(any::<u8>(), 0..60).prop_map(Random),
        ]
    }

    #[test]
    fn hook_file_never_panics() {
        let counts = Counts::default();
        let root = std::env::temp_dir().join("r");
        let outside = std::env::temp_dir().join("o");
        TestRunner::new(config())
            .run(&prop::collection::vec(payload(), 3), |payloads| {
                for p in payloads {
                    let want = p
                        .path(&root, &outside)
                        .filter(|(file, _)| !file.is_empty())
                        .map(|(file, cwd)| match cwd {
                            Some(c) => Path::new(&c).join(file),
                            None => std::env::current_dir().unwrap().join(file),
                        });
                    prop_assert_eq!(hook_file(&p.bytes(&root, &outside)), want, "{:?}", p);
                    counts.hit_if(true, &p.name());
                }
                Ok(())
            })
            .unwrap();
        counts.at_least(20, &PAYLOADS);
    }

    // --- Scratch repos ---

    fn setup_git(dir: &Path, args: &[&str]) {
        let mut cmd = Command::new("git");
        for var in GIT_VARS {
            cmd.env_remove(var);
        }
        let out = cmd
            .args(["-c", "commit.gpgsign=false", "-c", "core.autocrlf=false"])
            .args(args)
            .current_dir(dir)
            .env("GIT_AUTHOR_NAME", "Tester")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "Tester")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .output()
            .expect("git is installed");
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "git {args:?}: {err}");
    }

    const GIT_VARS: [&str; 3] = ["GIT_DIR", "GIT_WORK_TREE", "GIT_INDEX_FILE"];

    /// A temp repo, removed on drop.
    struct Scratch(TempDir);

    impl Scratch {
        fn new() -> Scratch {
            let s = Scratch(TempDir::new("autoclaim-props"));
            setup_git(&s.0, &["init", "-q", "-b", "main"]);
            s
        }

        fn write(&self, rel: &str, bytes: impl AsRef<[u8]>) {
            let file = self.0.join(rel);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, bytes).unwrap();
        }

        /// Delete a file, and its directory if that is empty now.
        fn remove(&self, rel: &str) {
            std::fs::remove_file(self.0.join(rel)).unwrap();
            self.prune(rel);
        }

        fn prune(&self, rel: &str) {
            if let Some((dir, _)) = rel.rsplit_once('/') {
                let _ = std::fs::remove_dir(self.0.join(dir));
            }
        }

        fn git(&self, args: &[&str]) {
            setup_git(&self.0, args);
        }

        fn commit(&self) {
            self.git(&["add", "-A"]);
            self.git(&["commit", "-q", "--allow-empty", "-m", "base"]);
        }

        /// Open the repo, and make sure it is this one (an inherited
        /// `GIT_DIR` would name another): no test may touch a real board.
        fn open(&self) -> Repo {
            let repo = Repo::open(&self.0).unwrap();
            let root = self.0.canonicalize().unwrap();
            let common = repo.common_dir.canonicalize().unwrap();
            assert!(common.starts_with(&root), "{common:?} is not in {root:?}");
            repo
        }
    }

    #[derive(Parser)]
    struct Cli {
        #[command(flatten)]
        claim: ClaimArgs,
    }

    /// Always with `--agent`, so the environment doesn't matter.
    fn args(extra: &[&str]) -> ClaimArgs {
        let base = ["yonk", "--auto", "--agent", "me"];
        Cli::try_parse_from(base.iter().chain(extra)).unwrap().claim
    }

    /// Claim everything changed, as `yonk claim --auto` does.
    fn claim_changed(repo: &Repo) -> Result<BTreeSet<Key>> {
        let files = repo.changed_files()?;
        let files: Vec<PathBuf> = files.iter().map(|f| repo.top.join(f)).collect();
        let out = claim_files(repo, &files, &args(&[]))?;
        Ok(out.claimed.iter().map(key).collect())
    }

    fn keys(all: &[(&str, Option<&str>)]) -> BTreeSet<Key> {
        let own = |(p, s): &(&str, Option<&str>)| (p.to_string(), s.map(str::to_string));
        all.iter().map(own).collect()
    }

    const F: &str = "function f() {\n  return 1;\n}\n";
    const G: &str = "function g() {\n  return 1;\n}\n";

    #[test]
    fn relative_stays_inside() {
        let s = Scratch::new();
        s.write("src/a.ts", F);
        let repo = s.open();
        let root = s.0.canonicalize().unwrap();
        let counts = Counts::default();
        let part = prop::sample::select(vec![
            "src", "src", "a.ts", "..", ".", "", "missing", "é", "x\0y", ".git", "config",
        ]);
        let base = prop::sample::select(vec!["root", "root", "root", "absolute", "relative"]);
        let input = (base, prop::collection::vec(part, 0..5));
        TestRunner::new(config())
            .run(&input, |(base, parts)| {
                let tail = parts.join("/");
                let file = match base {
                    "root" => root.join(tail.trim_start_matches('/')),
                    "absolute" => PathBuf::from(format!("/{tail}")),
                    _ => PathBuf::from(&tail),
                };
                let got = repo.relative(&file);
                counts.hit_if(got.is_err(), "refused");
                let names: Vec<&str> = parts
                    .iter()
                    .copied()
                    .filter(|p| !matches!(*p, "" | "."))
                    .collect();
                let plain = !names.iter().any(|n| *n == ".." || n.contains('\0'));
                if base == "root" && plain && !names.is_empty() && names[0] != ".git" {
                    let want = names.join("/");
                    prop_assert_eq!(got.as_ref().ok(), Some(&want), "{:?}", file);
                    let gone = !file.parent().is_some_and(Path::is_dir);
                    counts.hit_if(gone, "missing directory");
                }
                let Ok(rel) = got else { return Ok(()) };
                counts.hit_if(true, "inside");
                prop_assert!(!rel.is_empty() && !Path::new(&rel).is_absolute(), "{rel:?}");
                prop_assert!(rel.split('/').all(|p| p != ".."), "{rel:?}");
                prop_assert!(rel.split('/').next() != Some(".git"), "{rel:?}");
                Ok(())
            })
            .unwrap();
        counts.at_least(20, &["inside", "refused", "missing directory"]);
    }

    // --- Regressions ---

    /// `git diff` names only a rename's new path by default, so the old
    /// path's definitions were never claimed.
    #[test]
    fn a_rename_claims_both_paths() {
        let s = Scratch::new();
        s.write("a.ts", F);
        s.commit();
        s.git(&["mv", "a.ts", "b.ts"]);
        let want = keys(&[("a.ts", Some("f")), ("b.ts", Some("f"))]);
        assert_eq!(claim_changed(&s.open()).unwrap(), want);
    }

    /// One file deleted with its directory failed the whole run.
    #[test]
    fn a_deleted_directory_claims_its_definitions() {
        let s = Scratch::new();
        s.write("a.ts", F);
        s.write("gone/deep/b.ts", F);
        // Its directory becomes a file.
        s.write("dir/c.ts", F);
        // The file becomes a directory.
        s.write("d.ts", F);
        s.commit();
        s.write("a.ts", G);
        std::fs::remove_dir_all(s.0.join("gone")).unwrap();
        std::fs::remove_dir_all(s.0.join("dir")).unwrap();
        s.write("dir", "x\n");
        std::fs::remove_file(s.0.join("d.ts")).unwrap();
        s.write("d.ts/e.ts", G);
        let want = keys(&[
            ("a.ts", Some("f")),
            ("a.ts", Some("g")),
            ("gone/deep/b.ts", Some("f")),
            ("dir/c.ts", Some("f")),
            ("dir", None),
            ("d.ts", Some("f")),
            ("d.ts/e.ts", Some("g")),
        ]);
        assert_eq!(claim_changed(&s.open()).unwrap(), want);
    }

    /// Git lists a nested repository or a symlink to a directory as one
    /// path; reading it failed the whole run.
    #[test]
    fn nested_repos_and_directory_links_are_skipped() {
        let s = Scratch::new();
        s.write("a.ts", F);
        s.commit();
        s.write("a.ts", G);
        s.write("nested/b.ts", F);
        setup_git(&s.0.join("nested"), &["init", "-q", "-b", "main"]);
        setup_git(&s.0.join("nested"), &["add", "-A"]);
        setup_git(&s.0.join("nested"), &["commit", "-q", "-m", "nested"]);
        #[cfg(unix)]
        std::os::unix::fs::symlink("nested", s.0.join("link")).unwrap();
        let repo = s.open();
        let want = keys(&[("a.ts", Some("f")), ("a.ts", Some("g"))]);
        assert_eq!(claim_changed(&repo).unwrap(), want);
        // Staged, the nested repository is a gitlink.
        s.git(&["-c", "advice.addEmbeddedRepo=false", "add", "-A"]);
        assert_eq!(claim_changed(&repo).unwrap(), want);
        // Naming a directory is still an error.
        assert!(claim_files(&repo, &[s.0.join("nested")], &args(&[])).is_err());
    }

    /// Found by `from_hook_is_silent`: `git show HEAD:?` succeeds, so a file
    /// that never existed was claimed as deleted.
    #[test]
    fn a_missing_file_with_a_glob_name_claims_nothing() {
        let s = Scratch::new();
        s.write("a.ts", F);
        s.commit();
        let repo = s.open();
        for name in ["?", "*", "[id].txt"] {
            let out = claim_files(&repo, &[s.0.join(name)], &args(&[])).unwrap();
            assert!(out.claimed.is_empty(), "{name}: {out:?}");
        }
    }

    // --- Whole runs in a repo ---

    #[derive(Debug, Clone)]
    enum Fate {
        Same,
        Edit(Vec<Op>),
        Added,
        Deleted,
        Renamed(Vec<Op>),
    }

    fn fate() -> impl Strategy<Value = Fate> {
        prop_oneof![
            1 => Just(Fate::Same),
            4 => ops().prop_map(Fate::Edit),
            1 => Just(Fate::Added),
            1 => Just(Fate::Deleted),
            1 => prop_oneof![Just(Vec::new()), ops()].prop_map(Fate::Renamed),
        ]
    }

    /// A claim on the board before the run.
    #[derive(Debug, Clone)]
    struct Seed {
        agent: &'static str,
        /// 0 to 3: a changed target; 4: its whole file; else any definition,
        /// changed or not.
        pick: u8,
        at: Index,
        intent: Intent,
        expired: bool,
    }

    fn seed() -> impl Strategy<Value = Seed> {
        (
            prop::sample::select(vec!["me", "bob", "carol", "bob"]),
            0u8..8,
            any::<Index>(),
            prop::sample::select(vec![
                Intent::Replace,
                Intent::Extend,
                Intent::Remove,
                Intent::Read,
            ]),
            prop::bool::weighted(0.3),
        )
            .prop_map(|(agent, pick, at, intent, expired)| Seed {
                agent,
                pick,
                at,
                intent,
                expired,
            })
    }

    #[derive(Debug, Clone, Copy, PartialEq)]
    enum Route {
        Changed,
        Explicit,
        HookAbsolute,
        HookRelative,
    }

    type CodeFile = Option<(Vec<(bool, usize)>, Fate, bool)>;

    #[derive(Debug, Clone)]
    struct Case {
        /// Definitions, fate and whether the change is staged, per language.
        code: [CodeFile; 3],
        /// `notes.txt`, which has no entities; an edit's ops don't matter.
        notes: Option<(Fate, bool)>,
        seeds: Vec<Seed>,
        route: Route,
        force: bool,
    }

    fn case() -> impl Strategy<Value = Case> {
        let file = || prop::option::weighted(0.7, (defs(), fate(), any::<bool>()));
        (
            [file(), file(), file()],
            prop::option::of((fate(), any::<bool>())),
            prop::collection::vec(seed(), 0..7),
            prop::sample::select(vec![
                Route::Changed,
                Route::Explicit,
                Route::HookAbsolute,
                Route::HookRelative,
            ]),
            prop::bool::weighted(0.25),
        )
            .prop_map(|(code, notes, seeds, route, force)| Case {
                code,
                notes,
                seeds,
                route,
                force,
            })
    }

    /// One file of a case, worked out: its versions and what they claim.
    struct Planned {
        path: &'static str,
        moved: Option<&'static str>,
        base: Option<Vec<u8>>,
        tip: Option<Vec<u8>>,
        staged: bool,
    }

    /// What a case's files should claim, and every definition in them.
    #[derive(Default)]
    struct Expected {
        files: Vec<Planned>,
        targets: BTreeSet<Key>,
        all: BTreeSet<Key>,
    }

    fn plan(case: &Case, counts: &Counts) -> Expected {
        let mut out = Expected::default();
        for (lang, file) in [Ts, Py, Go].into_iter().zip(&case.code) {
            let Some((defs, fate, staged)) = file else {
                continue;
            };
            let [path, to] = lang.paths();
            let base = Model::new(lang, defs);
            let mut tip = base.clone();
            if let Fate::Edit(ops) | Fate::Renamed(ops) = fate {
                ops.iter().for_each(|op| tip.apply(op));
            }
            // (path, before, after)
            let sides = match fate {
                Fate::Added => vec![(path, None, Some(&tip))],
                Fate::Deleted => vec![(path, Some(&base), None)],
                Fate::Renamed(_) => vec![(path, Some(&base), None), (to, None, Some(&tip))],
                Fate::Same | Fate::Edit(_) => vec![(path, Some(&base), Some(&tip))],
            };
            for (path, old, new) in sides {
                let parts = changed(old, new);
                for (part, name) in parts.iter().zip(["added", "modified", "deleted"]) {
                    counts.hit_if(!part.is_empty(), name);
                }
                let of = |n: String| (path.to_string(), Some(n));
                out.targets.extend(parts.into_iter().flatten().map(of));
                for m in old.iter().chain(&new) {
                    out.all.extend(m.names().into_keys().map(of));
                }
            }
            let renamed = matches!(fate, Fate::Renamed(_));
            counts.hit_if(renamed, "renamed");
            out.files.push(Planned {
                path,
                moved: renamed.then_some(to),
                base: (!matches!(fate, Fate::Added)).then(|| base.render()),
                tip: (!matches!(fate, Fate::Deleted)).then(|| tip.render()),
                staged: *staged,
            });
        }
        if let Some((fate, staged)) = &case.notes {
            let (path, to) = ("notes.txt", "docs/notes.txt");
            let renamed = matches!(fate, Fate::Renamed(_));
            let (old, new) = (b"one\n".to_vec(), b"one\ntwo\n".to_vec());
            let tip = match fate {
                Fate::Deleted => None,
                Fate::Same | Fate::Renamed(_) => Some(old.clone()),
                _ => Some(new),
            };
            out.all.insert((path.to_string(), None));
            if !matches!(fate, Fate::Same) {
                out.targets.insert((path.to_string(), None));
                counts.hit_if(true, "whole file");
            }
            if renamed {
                out.targets.insert((to.to_string(), None));
            }
            out.files.push(Planned {
                path,
                moved: renamed.then_some(to),
                base: (!matches!(fate, Fate::Added)).then_some(old),
                tip,
                staged: *staged,
            });
        }
        out
    }

    /// Commit every base, then bring the worktree to every tip.
    fn build(s: &Scratch, files: &[Planned]) {
        for f in files {
            if let Some(b) = &f.base {
                s.write(f.path, b);
            }
        }
        s.commit();
        for f in files {
            if let Some(to) = f.moved {
                std::fs::create_dir_all(s.0.join(to).parent().unwrap()).unwrap();
                s.git(&["mv", f.path, to]);
                s.prune(f.path);
            }
            match &f.tip {
                Some(b) => s.write(f.moved.unwrap_or(f.path), b),
                None => s.remove(f.path),
            }
            if f.staged {
                s.git(&["add", "-A", "--", f.moved.unwrap_or(f.path)]);
            }
        }
    }

    /// Fill the board. Live claims go first and expired ones last, at a time
    /// when both are live: every write prunes what has expired by then.
    fn seed_board(board: &Board, case: &Case, want: &Expected, now: u64) {
        let mut any: Vec<Key> = want.all.iter().cloned().collect();
        any.extend(keys(&[("other.ts", Some("f1")), ("src/a.ts", Some("no"))]));
        let targets: Vec<Key> = want.targets.iter().cloned().collect();
        for expired in [false, true] {
            for s in case.seeds.iter().filter(|s| s.expired == expired) {
                let pool = if s.pick > 4 || targets.is_empty() {
                    &any
                } else {
                    &targets
                };
                let mut k = pool[s.at.index(pool.len())].clone();
                if s.pick == 4 {
                    k.1 = None;
                }
                let (at, ttl) = if expired { (1000, 10) } else { (now, 3600) };
                board
                    .claim_with_intent(s.agent, "b", &[target(&k)], s.intent, ttl, true, at)
                    .unwrap();
            }
        }
    }

    /// Whether `c` is another agent's hold on `k`. Written out here, not
    /// taken from `Target::overlaps`.
    fn holds(c: &Claim, k: &Key) -> bool {
        c.agent != "me" && c.path == k.0 && (c.symbol.is_none() || k.1.is_none() || c.symbol == k.1)
    }

    /// The targets claimed, and those skipped with a holder.
    type Ran = (BTreeSet<Key>, BTreeSet<(Key, String)>);

    /// Run one route.
    fn go(s: &Scratch, repo: &Repo, case: &Case, files: &[Planned]) -> Result<Ran> {
        let args = args(if case.force { &["--force"] } else { &[] });
        let paths = files.iter().flat_map(|f| [Some(f.path), f.moved]).flatten();
        let mut outs = Vec::new();
        match case.route {
            Route::Changed => {
                let files = repo.changed_files()?;
                let files: Vec<_> = files.iter().map(|f| repo.top.join(f)).collect();
                outs.push(claim_files(repo, &files, &args)?);
            }
            Route::Explicit => {
                let files: Vec<_> = paths.map(|p| s.0.join(p)).collect();
                outs.push(claim_files(repo, &files, &args)?);
            }
            Route::HookAbsolute | Route::HookRelative => {
                for p in paths {
                    let file = s.0.join(p);
                    let input = if case.route == Route::HookAbsolute {
                        json!({"tool_input": {"file_path": file}})
                    } else {
                        json!({"cwd": s.0.path(), "tool_input": {"file_path": p}})
                    };
                    let out = from_hook(input.to_string().as_bytes(), &args);
                    // The hook follows an edit, so it wants the directory.
                    if file.parent().is_some_and(Path::is_dir) {
                        outs.push(out?);
                    } else {
                        assert!(out.is_err(), "{p}: {out:?}");
                        outs.push(claim_files(repo, &[file], &args)?);
                    }
                }
            }
        }
        let claimed = outs
            .iter()
            .flat_map(|o| o.claimed.iter().map(key))
            .collect();
        let skipped = outs
            .iter()
            .flat_map(|o| o.skipped.iter().map(|(t, a)| (key(t), a.clone())))
            .collect();
        Ok((claimed, skipped))
    }

    /// The whole board, expired claims too, apart from times.
    fn timeless(board: &Board) -> Vec<Claim> {
        let mut all = board.who(None, 0).unwrap();
        all.iter_mut().for_each(|c| c.created_at = 0);
        all.sort_by(|a, b| (&a.agent, &a.path, &a.symbol).cmp(&(&b.agent, &b.path, &b.symbol)));
        all
    }

    #[test]
    fn claims_are_changed_minus_held() {
        let counts = Counts::default();
        TestRunner::new(config_for_repos())
            .run(&case(), |case| {
                let want = plan(&case, &counts);
                let s = Scratch::new();
                build(&s, &want.files);
                let repo = s.open();
                let board = repo.board();
                let now = claims::now_secs();
                seed_board(&board, &case, &want, now);
                let before = board.who(None, now).unwrap();
                let stale = board.who(None, 0).unwrap();

                let is_held = |k: &&Key| before.iter().any(|c| holds(c, k));
                let held: BTreeSet<Key> = want.targets.iter().filter(is_held).cloned().collect();
                let free: BTreeSet<Key> = want.targets.difference(&held).cloned().collect();
                let holders = || {
                    let hits = |c: &&Claim| held.iter().any(|k| holds(c, k));
                    before.iter().filter(hits)
                };
                let gone = |f: &Planned| !s.0.join(f.path).parent().unwrap().is_dir();
                counts.hit_if(want.files.iter().any(gone), "directory gone");
                counts.hit_if(holders().any(|c| c.symbol.is_some()), "held by symbol");
                counts.hit_if(holders().any(|c| c.symbol.is_none()), "held by whole file");
                counts.hit_if(holders().any(|c| c.intent == Intent::Read), "held to read");
                let lapsed = |k: &Key| stale.iter().any(|c| c.is_expired(now) && holds(c, k));
                counts.hit_if(free.iter().any(lapsed), "expired");
                counts.hit_if(!held.is_empty() && !free.is_empty(), "held in part");
                counts.hit_if(case.force && !held.is_empty(), "forced");
                counts.hit_if(!want.targets.is_empty(), &format!("{:?}", case.route));

                let first = go(&s, &repo, &case, &want.files);
                prop_assert!(first.is_ok(), "{first:?}");
                let (claimed, skipped) = first.unwrap();
                let after = board.who(None, now).unwrap();
                if case.force {
                    prop_assert_eq!(&claimed, &want.targets);
                    prop_assert!(skipped.is_empty(), "{skipped:?}");
                } else {
                    prop_assert_eq!(&claimed, &free);
                    let names: BTreeSet<Key> = skipped.iter().map(|(k, _)| k.clone()).collect();
                    prop_assert_eq!(&names, &held);
                    for (k, agent) in &skipped {
                        let real = before.iter().any(|c| c.agent == *agent && holds(c, k));
                        prop_assert!(real, "{agent} does not hold {k:?}");
                    }
                    let others = |all: &[Claim]| -> Vec<Claim> {
                        all.iter().filter(|c| c.agent != "me").cloned().collect()
                    };
                    prop_assert_eq!(others(&after), others(&before));
                }
                // This agent has the new claims, and its other ones as before.
                let (new, old): (Vec<&Claim>, Vec<&Claim>) = after
                    .iter()
                    .filter(|c| c.agent == "me")
                    .partition(|c| claimed.contains(&key(&c.target())));
                prop_assert_eq!(new.len(), claimed.len());
                for c in new {
                    prop_assert_eq!((c.intent, c.ttl_secs), (Intent::Replace, 7200));
                    prop_assert!(c.created_at >= now);
                }
                let kept: Vec<&Claim> = before
                    .iter()
                    .filter(|c| c.agent == "me" && !claimed.contains(&key(&c.target())))
                    .collect();
                prop_assert_eq!(old, kept);

                let once = timeless(&board);
                let second = go(&s, &repo, &case, &want.files);
                prop_assert_eq!(second.ok(), Some((claimed, skipped)));
                prop_assert_eq!(timeless(&board), once);
                Ok(())
            })
            .unwrap();
        counts.at_least(
            5,
            &["added", "modified", "deleted", "renamed", "whole file"],
        );
        counts.at_least(5, &["held by symbol", "held by whole file", "held to read"]);
        counts.at_least(5, &["directory gone", "expired", "held in part", "forced"]);
        counts.at_least(5, &["Changed", "Explicit", "HookAbsolute", "HookRelative"]);
    }

    // --- The hook as a process ---

    /// Set for the child; holds extra `claim` arguments, space-separated.
    const CHILD: &str = "YONK_AUTOCLAIM_CHILD";
    const BEGIN: &str = "<<begin>>\n";
    const END: &str = "<<end>>";

    /// The child of `from_hook_is_silent`; does nothing in a normal run.
    #[test]
    fn hook_child() {
        let Ok(extra) = std::env::var(CHILD) else {
            return;
        };
        let mut flags = vec!["--from-hook"];
        flags.extend(extra.split_whitespace());
        print!("{BEGIN}");
        eprint!("{BEGIN}");
        let code = run(&args(&flags));
        println!("{END}{code:?}");
        eprintln!("{END}");
    }

    /// Run `claim --auto --from-hook` in `dir`, in a process of its own (this
    /// test binary: a unit test has no `CARGO_BIN_EXE_yonk`). Returns what it
    /// printed on stdout and stderr, and its result.
    fn hook_process(dir: &Path, input: &[u8], extra: &str) -> (String, String, String) {
        let (_, module) = module_path!().split_once("::").unwrap();
        let mut cmd = Command::new(std::env::current_exe().unwrap());
        for var in GIT_VARS {
            cmd.env_remove(var);
        }
        let mut child = cmd
            .args(["--exact", &format!("{module}::hook_child")])
            .args(["--nocapture", "--test-threads=1"])
            .env(CHILD, extra)
            .env("GIT_CEILING_DIRECTORIES", dir.parent().unwrap())
            .current_dir(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(input).unwrap();
        let out = child.wait_with_output().unwrap();
        let split = |b: &[u8]| {
            let s = String::from_utf8_lossy(b).into_owned();
            let inner = s.split_once(BEGIN).and_then(|(_, s)| s.split_once(END));
            let (printed, rest) = inner.unwrap_or_else(|| panic!("did not finish: {out:?}"));
            let code = rest.lines().next().unwrap_or_default();
            (printed.to_string(), code.to_string())
        };
        let (stdout, code) = split(&out.stdout);
        (stdout, split(&out.stderr).0, code)
    }

    #[test]
    fn from_hook_is_silent() {
        let s = Scratch::new();
        s.write("src/a.ts", F);
        s.commit();
        s.write("src/a.ts", G);
        let outside = TempDir::new("autoclaim-outside");
        std::fs::write(outside.join("a.ts"), F).unwrap();
        let root = s.0.canonicalize().unwrap();
        let board = s.open().board();
        let success = format!("{:?}", anyhow::Ok(ExitCode::SUCCESS));
        let counts = Counts::default();
        let input = prop::collection::vec((payload(), prop::bool::weighted(0.2)), 3);
        TestRunner::new(config_for_repos())
            .run(&input, |runs| {
                for (p, corrupt) in runs {
                    let _ = std::fs::remove_file(board.path());
                    if corrupt {
                        std::fs::create_dir_all(board.path().parent().unwrap()).unwrap();
                        std::fs::write(board.path(), "{not json").unwrap();
                    }
                    let (stdout, stderr, code) = hook_process(&root, &p.bytes(&root, &outside), "");
                    prop_assert_eq!((stdout.as_str(), stderr.as_str()), ("", ""), "{:?}", p);
                    prop_assert_eq!(&code, &success, "{:?}", p);
                    counts.hit_if(true, &p.name());
                    counts.hit_if(corrupt, "corrupt board");
                    if corrupt {
                        let left = std::fs::read(board.path()).unwrap();
                        prop_assert_eq!(left, b"{not json");
                        continue;
                    }
                    let valid = matches!(
                        p,
                        Payload::Absolute | Payload::RelativeWithCwd | Payload::RelativeNoCwd
                    );
                    let want = match valid {
                        true => keys(&[("src/a.ts", Some("f")), ("src/a.ts", Some("g"))]),
                        false => BTreeSet::new(),
                    };
                    let got = board.who(None, claims::now_secs()).unwrap();
                    let got: BTreeSet<Key> = got.iter().map(|c| key(&c.target())).collect();
                    prop_assert_eq!(got, want, "{:?}", p);
                    counts.hit_if(valid, "claims");
                }
                Ok(())
            })
            .unwrap();
        counts.at_least(3, &PAYLOADS);
        counts.at_least(5, &["claims", "corrupt board"]);
    }

    // --- Sharing claims with a remote ---

    /// A repo whose `a.ts` changed (`f` deleted, `g` added), with a bare
    /// `origin`. Both live in temp directories.
    struct Shared {
        repo: Scratch,
        remote: TempDir,
    }

    impl Shared {
        fn new() -> Shared {
            let remote = TempDir::new("autoclaim-remote");
            setup_git(&remote, &["init", "-q", "--bare"]);
            let repo = Self::clone_of(&remote);
            Shared { repo, remote }
        }

        fn clone_of(remote: &TempDir) -> Scratch {
            let s = Scratch::new();
            s.write("a.ts", F);
            s.commit();
            s.write("a.ts", G);
            s.git(&["remote", "add", "origin", remote.path().to_str().unwrap()]);
            s
        }

        /// The claims on the remote as (agent, symbol), or `None` without a ref.
        fn claims(&self) -> Option<BTreeSet<(String, String)>> {
            let spec = format!("{}:claims.json", claims_sync::CLAIMS_REF);
            let blob = git(&self.remote, &["cat-file", "blob", &spec]).ok()?;
            let v: serde_json::Value = serde_json::from_slice(&blob).unwrap();
            let text = |c: &serde_json::Value, k: &str| c[k].as_str().unwrap().to_string();
            let all = v["claims"].as_array().unwrap().iter();
            Some(all.map(|c| (text(c, "agent"), text(c, "symbol"))).collect())
        }
    }

    fn payload_for(s: &Scratch) -> Vec<u8> {
        let input = json!({"tool_input": {"file_path": s.0.join("a.ts")}});
        input.to_string().into_bytes()
    }

    fn pairs(all: &[(&str, &str)]) -> Option<BTreeSet<(String, String)>> {
        let own = |(a, s): &(&str, &str)| (a.to_string(), s.to_string());
        Some(all.iter().map(own).collect())
    }

    #[test]
    fn the_hook_shares_claims_only_with_sync() {
        for (flags, shared) in [
            (&[][..], false),
            (&["--sync"][..], true),
            (&["--remote", "origin"][..], true),
        ] {
            let w = Shared::new();
            w.repo.open();
            let out = from_hook(&payload_for(&w.repo), &args(flags)).unwrap();
            assert_eq!(out.claimed.len(), 2, "{flags:?}");
            let want = if shared {
                pairs(&[("me", "f"), ("me", "g")])
            } else {
                None
            };
            assert_eq!(w.claims(), want, "{flags:?}");
        }
    }

    /// The hook runs in the session's directory, which may be another
    /// repository than the edited file's.
    #[test]
    fn claims_go_to_the_edited_files_own_remote() {
        let (here, there) = (Shared::new(), Shared::new());
        let cwd = here.repo.0.canonicalize().unwrap();
        hook_process(&cwd, &payload_for(&there.repo), "--sync");
        assert_eq!(there.claims(), pairs(&[("me", "f"), ("me", "g")]));
        assert_eq!(here.claims(), None);
    }

    #[test]
    fn a_failed_sync_is_silent_and_keeps_the_local_claim() {
        let success = format!("{:?}", anyhow::Ok(ExitCode::SUCCESS));
        for missing in ["no origin", "remote deleted"] {
            let w = Shared::new();
            if missing == "no origin" {
                w.repo.git(&["remote", "remove", "origin"]);
            } else {
                std::fs::remove_dir_all(w.remote.path()).unwrap();
            }
            let cwd = w.repo.0.canonicalize().unwrap();
            let got = hook_process(&cwd, &payload_for(&w.repo), "--sync");
            assert_eq!(got, (String::new(), String::new(), success.clone()));
            let board = w.repo.open().board();
            let local = board.who(None, claims::now_secs()).unwrap();
            assert_eq!(local.len(), 2, "{missing}");
        }
    }

    /// A second edit right away stays off the network; a new entity does not
    /// wait, and neither does an edit after a failed sync.
    #[test]
    fn the_hook_syncs_again_only_when_there_is_news() {
        let w = Shared::new();
        let input = payload_for(&w.repo);
        let sync = args(&["--sync"]);
        let url = w.remote.path().to_str().unwrap();
        w.repo
            .git(&["remote", "set-url", "origin", "/nonexistent/yonk"]);
        from_hook(&input, &sync).unwrap();
        assert_eq!(w.claims(), None);
        w.repo.git(&["remote", "set-url", "origin", url]);
        from_hook(&input, &sync).unwrap();
        assert_eq!(w.claims(), pairs(&[("me", "f"), ("me", "g")]));

        // Drop the ref: only a run that syncs brings it back.
        setup_git(&w.remote, &["update-ref", "-d", claims_sync::CLAIMS_REF]);
        from_hook(&input, &sync).unwrap();
        assert_eq!(w.claims(), None, "synced again within SYNC_EVERY");
        w.repo.write("a.ts", format!("{G}\nfunction h() {{}}\n"));
        from_hook(&input, &sync).unwrap();
        assert_eq!(w.claims(), pairs(&[("me", "f"), ("me", "g"), ("me", "h")]));
    }

    /// Two machines editing one function both show on the remote, which is
    /// what lets each see the collision.
    #[test]
    fn two_clones_share_both_claims_on_one_function() {
        let w = Shared::new();
        let other = Shared::clone_of(&w.remote);
        from_hook(&payload_for(&w.repo), &args(&["--sync"])).unwrap();
        let mut bob = args(&["--sync"]);
        bob.agent = Some("bob".into());
        from_hook(&payload_for(&other), &bob).unwrap();
        let want = pairs(&[("bob", "f"), ("bob", "g"), ("me", "f"), ("me", "g")]);
        assert_eq!(w.claims(), want);
        // The later clone has the earlier one's claims at hand.
        let board = other.open().board();
        let seen = claims_sync::cached_remote(&board, claims::now_secs());
        assert_eq!(seen.iter().filter(|c| c.agent == "me").count(), 2);
    }
}
