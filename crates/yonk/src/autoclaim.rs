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
//! Without `--from-hook`, the targets are file paths (default: every file
//! changed since `HEAD`, untracked ones included) and errors are reported.
//!
//! The owner is `--agent`, else `$YONK_AGENT_ID`, else `$YONK_AGENT`, else
//! the worktree path.

use std::collections::BTreeSet;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use anyhow::{bail, Context, Result};
use clap::Args;
use yonk_core::claims::{self, Board, Target};
use yonk_core::radar::{entity_changes, EntityChange};
use yonk_core::{EntityKind, Language};

use crate::claims_cmd::ClaimArgs;

/// Hook payloads are a few KB; anything past this is not a payload.
const MAX_PAYLOAD: u64 = 16 * 1024 * 1024;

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
        let sync = args.sync.sync || args.sync.remote.is_some();
        if let Some(opts) = crate::claim_board::sync_options(sync, args.sync.remote.as_deref())? {
            match crate::claim_board::publish(&repo.board(), &opts, claims::now_secs()) {
                None => println!("synced claims with {}", opts.remote),
                Some(w) => eprintln!("warning: {w}"),
            }
        }
    }
    Ok(ExitCode::SUCCESS)
}

/// The hook path: parse the payload and claim the edited file's entities.
fn from_hook(input: &[u8], args: &ClaimArgs) -> Result<Outcome> {
    let file = hook_file(input).context("no file in the hook payload")?;
    let dir = file
        .parent()
        .filter(|p| p.is_dir())
        .context("the edited file's directory does not exist")?;
    let repo = Repo::open(dir)?;
    claim_files(&repo, &[file], args)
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
    let agent = agent_id(args.agent.clone(), &repo.top);
    let mut targets = BTreeSet::new();
    for file in files {
        let rel = repo.relative(file)?;
        let base = repo.head_blob(&rel);
        let work = match std::fs::read(file) {
            Ok(b) => Some(b),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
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

/// `flag`, else `$YONK_AGENT_ID`, else `$YONK_AGENT`, else the worktree path
/// (empty values count as unset).
pub(crate) fn agent_id(flag: Option<String>, top: &Path) -> String {
    pick_agent([
        flag,
        std::env::var("YONK_AGENT_ID").ok(),
        std::env::var("YONK_AGENT").ok(),
    ])
    .unwrap_or_else(|| top.to_string_lossy().into_owned())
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
    /// itself may be gone (a deletion); its directory must exist.
    pub(crate) fn relative(&self, file: &Path) -> Result<String> {
        let name = file
            .file_name()
            .with_context(|| format!("not a file: {}", file.display()))?;
        let parent = file.parent().unwrap_or(Path::new("."));
        let parent = parent
            .canonicalize()
            .with_context(|| format!("no such directory: {}", parent.display()))?;
        let abs = parent.join(name);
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
        git(&self.top, &["show", &format!("HEAD:{rel}")]).ok()
    }

    /// Repo-relative paths changed since `HEAD`, untracked files included.
    fn changed_files(&self) -> Result<Vec<String>> {
        let tracked = git(&self.top, &["diff", "--name-only", "-z", "HEAD", "--"])
            .or_else(|_| git(&self.top, &["ls-files", "-z", "--cached"]))?;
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
    fn agent_precedence_and_empty_means_unset() {
        let s = |v: &str| Some(v.to_string());
        assert_eq!(pick_agent([s("f"), s("id"), s("a")]), s("f"));
        assert_eq!(pick_agent([s(""), s("id"), s("a")]), s("id"));
        assert_eq!(pick_agent([None, s(""), s("a")]), s("a"));
        assert_eq!(pick_agent([None, None, s("")]), None);
    }
}
