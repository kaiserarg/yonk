//! Claude Code and Codex also report unresolved conflicts after Bash sync commands.
//! Heads-up hooks scan successful edits and deliver notes on the next turn.
//! `yonk init`: adopt Yonk in one command. Bead yonk-dff.6.
//!
//! Always registers the merge driver (the same git config and `.gitattributes`
//! block as `yonk setup`) and the git hooks that run `yonk check` on every
//! merge before it is committed (`--no-merge-check` skips them). With `--agent` it also detects the coding-agent
//! harnesses the repository is set up for (Claude Code, Codex, Cursor,
//! OpenCode, Grok Build, Gemini CLI) from their config files, and installs
//! what Yonk ships for each under `integrations/`: the pre-edit radar hook, the skill or
//! instruction file, and the MCP server entry. For Claude Code it also adds
//! the post-edit auto-claim hook (`yonk claim --auto --from-hook`, from
//! `integrations/claude-code/hooks/autoclaim.json`), which claims the
//! entities each edit changed so the other agents' radar sees them, and the
//! pre-edit drift radar hook (`yonk dupes --from-hook`, from
//! `integrations/claude-code/hooks/dupes.json`), which warns when an edit adds
//! a copy of a function that already exists. Codex gets the same drift radar
//! hook in `.codex/hooks.json` (from `integrations/codex/hooks/dupes.json`) and
//! Grok Build a provisional one in `.grok/hooks/yonk-dupes.json` (from
//! `integrations/grok-build/hooks/dupes.json`). Grok Build also runs the
//! `.claude/settings.json` hooks; both copies are installed anyway, because
//! the hook itself answers a Grok Build call only once (`dupes_hook.rs`,
//! `first_to_answer`). `--orient-hook` (opt-in, implies `--agent`) also adds
//! the `SessionStart` hook that runs `yonk orient` (from
//! `integrations/{claude-code,codex}/hooks/orient.json`) for Claude Code and
//! Codex, and Cursor's `sessionStart` hook (`yonk orient --from-hook cursor`,
//! which answers in the JSON Cursor expects) and Gemini CLI's `SessionStart`
//! hook (`yonk orient --from-hook gemini`, likewise); the other harnesses
//! report that step as skipped. Undo removes it with or without the flag. `--sync-claims` (opt-in, implies `--agent`) makes
//! Claude Code's auto-claim hook `yonk claim --auto --from-hook --sync`, which
//! also shares the claims with other machines through `origin`; a default hook
//! already there is changed in place, one the user wrote is left alone and
//! reported. `yonk init` prints a JSON receipt of
//! every change, with the command that undoes them.
//!
//! Rules:
//! - Idempotent: a second run reports every step `unchanged` and writes nothing.
//! - Only what the repository documents is installed. The radar hook format is
//!   confirmed for Claude Code and Codex (`integrations/README.md`). Cursor
//!   and Grok Build get provisional hooks: Cursor's reads payload fields its
//!   docs do not list yet and lets unknown payloads through, and its
//!   session-start hook depends on Cursor showing the context; Grok Build's
//!   field names come from its source, not its docs
//!   (`integrations/grok-build/README.md`); the receipt says so for both. Gemini
//!   CLI gets the radar hook (`BeforeTool`) only. For OpenCode's pre-edit hook
//!   and Gemini CLI's drift radar and heads-up hooks the step is reported as
//!   skipped, with the reason, instead of a config that does nothing. User-global files
//!   (`~/.codex/config.toml`) are never written; the receipt gives the command.
//! - Config files the user owns (`.claude/settings.json`, `.mcp.json`,
//!   `.codex/hooks.json`, `.cursor/mcp.json`, `opencode.json`,
//!   `.gemini/settings.json`, `AGENTS.md`, `GEMINI.md`)
//!   are edited in place:
//!   only Yonk's entry is added or removed. A file that does not parse is left
//!   alone and the step is skipped, never overwritten.
//! - `--dry-run` computes the same receipt and writes nothing.
//! - A merge driver that was already there (from `yonk setup`, or a committed
//!   `.gitattributes` block) is not `yonk init`'s to remove: the install
//!   receipt says `merge_driver_preexisting` and its undo command adds
//!   `--keep-merge-driver`, so undo leaves the driver in place. Who installed
//!   it is kept in git config (`merge.yonk.installedBy`: `init` or `setup`), so
//!   a repeat `yonk init` still knows a driver it installed itself is its own
//!   to remove; the receipt reports it as `merge_driver_installed_by`.
//!
//! The shipped files are embedded from the crate's `assets/` dir (see
//! `assets`), not `include_str!`-ed from `integrations/`, so the published
//! crate builds on its own. The skill's command table is filled in from the
//! CLI at install time, so adding a subcommand needs no edit here. The Codex,
//! Cursor, OpenCode and Gemini CLI instruction files load in every session, so
//! they carry no table: they stay under 1,000 bytes (`INSTRUCTIONS_BUDGET`), name the
//! few commands an agent reaches for and point at `yonk capabilities --json`.

use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use anyhow::{bail, Context, Result};
use clap::{Args, ValueEnum};
use serde_json::{json, Map, Value};

use crate::setup;

#[derive(Args, Debug, Default)]
pub struct InitArgs {
    /// Also detect coding-agent harnesses (Claude Code, Codex, Cursor, OpenCode,
    /// Grok Build, Gemini CLI) and install Yonk's hook, skill, instructions and
    /// MCP server for each.
    #[arg(long)]
    pub agent: bool,
    /// Set up these harnesses instead of the detected ones (repeatable;
    /// implies --agent).
    #[arg(long = "harness", value_enum, value_name = "NAME")]
    pub harnesses: Vec<Harness>,
    /// Print the receipt of what would change without writing anything.
    #[arg(long)]
    pub dry_run: bool,
    /// Remove what `yonk init` installs (with --agent and no --harness: for
    /// every harness).
    #[arg(long)]
    pub undo: bool,
    /// With --undo, leave the merge driver in place. The install receipt's undo
    /// command adds this when the driver was there before `yonk init` (for
    /// example from `yonk setup`).
    #[arg(long, requires = "undo")]
    pub keep_merge_driver: bool,
    /// Do not install the git hooks that run `yonk check` on every merge
    /// before it is committed.
    #[arg(long, conflicts_with = "undo")]
    pub no_merge_check: bool,
    /// Also install the session-start hook that runs `yonk orient` (Claude
    /// Code, Codex, Cursor and Gemini CLI), so each session opens with a short
    /// brief of where the worktree stands (implies --agent). Opt-in because it adds
    /// context to every session; --undo removes it either way.
    #[arg(long)]
    pub orient_hook: bool,
    /// Make the auto-claim hook share its claims with other machines: after an
    /// edit it pushes them to `origin` (refs/yonk/claims), at most about once a
    /// minute for the same code. Claude Code only; implies --agent. Opt-in
    /// because it writes to the remote and adds network time to edits; --undo
    /// removes the hook either way.
    #[arg(long)]
    pub sync_claims: bool,
}

/// A coding-agent harness `yonk init --agent` knows about.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, ValueEnum)]
pub enum Harness {
    ClaudeCode,
    Codex,
    Cursor,
    Opencode,
    GrokBuild,
    GeminiCli,
}

impl Harness {
    const ALL: [Harness; 6] = [
        Harness::ClaudeCode,
        Harness::Codex,
        Harness::Cursor,
        Harness::Opencode,
        Harness::GrokBuild,
        Harness::GeminiCli,
    ];

    fn name(self) -> &'static str {
        match self {
            Harness::ClaudeCode => "claude-code",
            Harness::Codex => "codex",
            Harness::Cursor => "cursor",
            Harness::Opencode => "opencode",
            Harness::GrokBuild => "grok-build",
            Harness::GeminiCli => "gemini-cli",
        }
    }

    /// Repo-relative files or directories whose presence means the repo is
    /// set up for this harness.
    fn markers(self) -> &'static [&'static str] {
        match self {
            Harness::ClaudeCode => &[".claude", "CLAUDE.md", ".mcp.json"],
            Harness::Codex => &[".codex", "AGENTS.md"],
            Harness::Cursor => &[".cursor", ".cursorrules"],
            Harness::Opencode => &["opencode.json", "opencode.jsonc", ".opencode"],
            Harness::GrokBuild => &[".grok"],
            Harness::GeminiCli => &[".gemini", "GEMINI.md"],
        }
    }
}

impl fmt::Display for Harness {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

pub fn run(args: InitArgs) -> Result<ExitCode> {
    let ctx = Ctx {
        cwd: std::env::current_dir().context("reading the current directory")?,
        env: Vec::new(),
    };
    let refusal = (!args.undo)
        .then(crate::doctor::yonk_missing_later)
        .flatten();
    if let Some(why) = refusal.as_ref().filter(|_| !args.dry_run) {
        bail!("{why}");
    }
    let mut receipt = execute(&args, &ctx)?;
    if let (Some(why), Some(notes)) = (refusal, receipt["notes"].as_array_mut()) {
        notes.push(Value::from(format!("the real run would refuse: {why}")));
    }
    println!("{}", serde_json::to_string_pretty(&receipt)?);
    Ok(ExitCode::SUCCESS)
}

/// Where git runs and which environment overrides it gets (tests isolate
/// `HOME` and the global config here instead of mutating the process env).
struct Ctx {
    cwd: PathBuf,
    env: Vec<(OsString, OsString)>,
}

impl Ctx {
    /// Runs git; returns (exit code, trimmed stdout).
    fn git(&self, args: &[&str]) -> Result<(i32, String)> {
        let out = Command::new("git")
            .args(args)
            .current_dir(&self.cwd)
            .envs(self.env.iter().map(|(k, v)| (k, v)))
            .output()
            .context("running git (is it installed?)")?;
        let code = out.status.code().unwrap_or(-1);
        Ok((code, String::from_utf8_lossy(&out.stdout).trim().to_owned()))
    }

    fn git_ok(&self, args: &[&str]) -> Result<String> {
        let (code, out) = self.git(args)?;
        if code != 0 {
            bail!("`git {}` failed with exit code {code}", args.join(" "));
        }
        Ok(out)
    }
}

/// What happened (or, with `--dry-run`, would happen) to one file or setting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Action {
    Created,
    Updated,
    Unchanged,
    Removed,
    /// Undo found nothing to remove.
    Absent,
}

impl Action {
    fn as_str(self) -> &'static str {
        match self {
            Action::Created => "created",
            Action::Updated => "updated",
            Action::Unchanged => "unchanged",
            Action::Removed => "removed",
            Action::Absent => "absent",
        }
    }

    fn changes(self) -> bool {
        matches!(self, Action::Created | Action::Updated | Action::Removed)
    }
}

/// Collects the receipt while the steps run.
struct Run<'a> {
    root: &'a Path,
    dry_run: bool,
    undo: bool,
    /// Install the `yonk orient` session-start hook (`--orient-hook`).
    orient: bool,
    /// Make the auto-claim hook share its claims (`--sync-claims`).
    sync_claims: bool,
    harness: Option<Harness>,
    changes: Vec<Value>,
    skipped: Vec<Value>,
    /// Harness notes for the receipt (what the user still has to do).
    notes: Vec<String>,
}

impl Run<'_> {
    fn record(&mut self, what: &str, path: &str, action: Action) {
        self.changes.push(json!({
            "harness": self.harness.map_or("repo", Harness::name),
            "what": what,
            "path": path,
            "action": action.as_str(),
        }));
    }

    fn skip(&mut self, what: &str, reason: impl Into<String>) {
        self.skipped.push(json!({
            "harness": self.harness.map_or("repo", Harness::name),
            "what": what,
            "reason": reason.into(),
        }));
    }

    /// Makes `rel` hold exactly `want` (`None`: not exist). Files Yonk owns
    /// whole (hook script, skill, rule) go through here.
    fn put(&mut self, what: &str, rel: &str, want: Option<&[u8]>, exec: bool) -> Result<()> {
        let path = self.root.join(rel);
        let old = read_bytes(&path)?;
        let action = match (old.as_deref(), want) {
            (None, None) => Action::Absent,
            (Some(o), Some(w)) if o == w => Action::Unchanged,
            (None, Some(_)) => Action::Created,
            (Some(_), Some(_)) => Action::Updated,
            (Some(_), None) => Action::Removed,
        };
        if !self.dry_run && action.changes() {
            match want {
                Some(bytes) => write_file(&path, bytes, exec)?,
                None => {
                    std::fs::remove_file(&path)
                        .with_context(|| format!("removing {}", path.display()))?;
                    // Drop the folder Yonk created for the file if it is now empty.
                    if let Some(dir) = path.parent() {
                        if dir != self.root {
                            let _ = std::fs::remove_dir(dir);
                        }
                    }
                }
            }
        }
        self.record(what, rel, action);
        Ok(())
    }

    /// Edits a text file the user owns: `edit` maps the current text (`None`
    /// when missing) to the wanted text (`None`: delete the file).
    fn edit_text(
        &mut self,
        what: &str,
        rel: &str,
        edit: impl FnOnce(Option<&str>) -> Option<String>,
    ) -> Result<()> {
        let path = self.root.join(rel);
        let old = match read_bytes(&path)? {
            None => None,
            Some(bytes) => match String::from_utf8(bytes) {
                Ok(s) => Some(s),
                Err(_) => {
                    self.skip(what, format!("{rel} is not UTF-8 text; left untouched"));
                    return Ok(());
                }
            },
        };
        let want = edit(old.as_deref());
        if old == want {
            let action = if old.is_some() {
                Action::Unchanged
            } else {
                Action::Absent
            };
            self.record(what, rel, action);
            return Ok(());
        }
        self.put(what, rel, want.as_deref().map(str::as_bytes), false)
    }

    /// Edits a JSON config the user owns. `edit` changes the top-level object
    /// and says whether it changed; `Err` is a reason to skip (a key of the
    /// wrong type). A missing file starts from `seed` on install. On undo a
    /// file left with no keys but `$schema` is deleted.
    /// Key order is kept (serde_json `preserve_order`): new keys go last, and
    /// removals use `shift_remove` so the keys after them do not move.
    fn edit_json(
        &mut self,
        what: &str,
        rel: &str,
        seed: Map<String, Value>,
        edit: impl FnOnce(&mut Map<String, Value>) -> std::result::Result<bool, String>,
    ) -> Result<()> {
        let path = self.root.join(rel);
        let old = match read_bytes(&path)? {
            None if self.undo => {
                self.record(what, rel, Action::Absent);
                return Ok(());
            }
            None => None,
            Some(bytes) => Some(bytes),
        };
        let mut obj = match &old {
            None => seed,
            Some(bytes) => match serde_json::from_slice::<Value>(bytes) {
                Ok(Value::Object(map)) => map,
                Ok(_) => {
                    self.skip(what, format!("{rel} is not a JSON object; left untouched"));
                    return Ok(());
                }
                Err(e) => {
                    self.skip(
                        what,
                        format!("{rel} is not plain JSON ({e}); left untouched"),
                    );
                    return Ok(());
                }
            },
        };
        let changed = match edit(&mut obj) {
            Ok(changed) => changed,
            Err(reason) => {
                self.skip(what, format!("{rel}: {reason}; left untouched"));
                return Ok(());
            }
        };
        if old.is_some() && !changed {
            self.record(what, rel, Action::Unchanged);
            return Ok(());
        }
        let empty = obj.keys().all(|k| k == "$schema");
        let want = if self.undo && empty {
            None
        } else {
            let mut text = serde_json::to_string_pretty(&Value::Object(obj))?;
            text.push('\n');
            Some(text)
        };
        self.put(what, rel, want.as_deref().map(str::as_bytes), false)
    }
}

fn read_bytes(path: &Path) -> Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

fn write_file(path: &Path, bytes: &[u8], exec: bool) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    std::fs::write(path, bytes).with_context(|| format!("writing {}", path.display()))?;
    #[cfg(unix)]
    if exec {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
            .with_context(|| format!("making {} executable", path.display()))?;
    }
    #[cfg(not(unix))]
    let _ = exec;
    Ok(())
}

/// Harnesses whose config files exist in `root`, with the files that gave
/// each away.
fn detect(root: &Path) -> Vec<(Harness, Vec<&'static str>)> {
    Harness::ALL
        .iter()
        .filter_map(|&h| {
            let found: Vec<&str> = h
                .markers()
                .iter()
                .copied()
                .filter(|m| root.join(m).exists())
                .collect();
            (!found.is_empty()).then_some((h, found))
        })
        .collect()
}

/// `--agent`, or a flag that implies it.
fn wants_agent(args: &InitArgs) -> bool {
    args.agent || !args.harnesses.is_empty() || args.orient_hook || args.sync_claims
}

fn execute(args: &InitArgs, ctx: &Ctx) -> Result<Value> {
    let (code, top) = ctx.git(&["rev-parse", "--show-toplevel"])?;
    if code != 0 || top.is_empty() {
        bail!("not inside a git repository");
    }
    let root = PathBuf::from(top);
    let agent = wants_agent(args);
    let detected = detect(&root);

    // Which harnesses to process, and why.
    let mut chosen: Vec<Harness> = if !args.harnesses.is_empty() {
        args.harnesses.clone()
    } else if !agent {
        Vec::new()
    } else if args.undo {
        Harness::ALL.to_vec()
    } else {
        detected.iter().map(|(h, _)| *h).collect()
    };
    chosen.sort();
    chosen.dedup();

    let mut run = Run {
        root: &root,
        dry_run: args.dry_run,
        undo: args.undo,
        orient: args.orient_hook && !args.undo,
        sync_claims: args.sync_claims && !args.undo,
        harness: None,
        changes: Vec::new(),
        skipped: Vec::new(),
        notes: Vec::new(),
    };
    let (preexisting, installed_by) = if args.undo && args.keep_merge_driver {
        run.skip(
            "merge-driver",
            "kept (--keep-merge-driver): it was installed before `yonk init`, e.g. by `yonk setup`",
        );
        (false, None)
    } else {
        let driver = merge_driver(&mut run, ctx)?;
        if args.undo || !args.no_merge_check {
            merge_check_hooks(&mut run, ctx)?;
        }
        driver
    };
    for &h in &chosen {
        run.harness = Some(h);
        match h {
            Harness::ClaudeCode => claude_code(&mut run)?,
            Harness::Codex => codex(&mut run)?,
            Harness::Cursor => cursor(&mut run)?,
            Harness::Opencode => opencode(&mut run)?,
            Harness::GrokBuild => grok_build(&mut run)?,
            Harness::GeminiCli => gemini_cli(&mut run)?,
        }
        if run.orient
            && !matches!(
                h,
                Harness::ClaudeCode | Harness::Codex | Harness::Cursor | Harness::GeminiCli
            )
        {
            run.skip("orient-hook", ORIENT_HOOK_UNSUPPORTED);
        }
        if run.sync_claims && h != Harness::ClaudeCode {
            run.skip("sync-claims", SYNC_CLAIMS_UNSUPPORTED);
        }
    }

    let changed = run.changes.iter().any(|c| {
        matches!(
            c["action"].as_str(),
            Some("created" | "updated" | "removed")
        )
    });
    let harnesses: Vec<Value> = chosen
        .iter()
        .map(|h| {
            let by = detected
                .iter()
                .find(|(d, _)| d == h)
                .map(|(_, m)| m.clone())
                .unwrap_or_default();
            json!({ "name": h.name(), "detected_by": by })
        })
        .collect();
    let mut notes: Vec<String> = std::mem::take(&mut run.notes);
    if agent && !args.undo && chosen.is_empty() {
        notes.push(
            "no coding-agent harness detected; only the merge driver was set up. \
             Pass --harness <name> (claude-code, codex, cursor, opencode, grok-build, gemini-cli)."
                .to_owned(),
        );
    }
    let mut receipt = json!({
        "yonk_init": 1,
        "repo": root.display().to_string(),
        "mode": if args.undo { "undo" } else { "install" },
        "dry_run": args.dry_run,
        "harnesses": harnesses,
        "changed": changed,
        "changes": run.changes,
        "skipped": run.skipped,
        "notes": notes,
        "undo": undo_command(args, &chosen, preexisting),
    });
    if !args.undo {
        receipt["orient_hook"] = Value::Bool(args.orient_hook);
        receipt["sync_claims"] = Value::Bool(args.sync_claims);
        receipt["merge_driver_preexisting"] = Value::Bool(preexisting);
        receipt["merge_driver_installed_by"] = installed_by.map_or(Value::Null, Value::from);
    }
    Ok(receipt)
}

/// The command that reverses this run (or, after an undo, reinstalls). A merge
/// driver that was there before this install (`keep_driver`) is kept on undo.
fn undo_command(args: &InitArgs, chosen: &[Harness], keep_driver: bool) -> String {
    let mut cmd = String::from("yonk init");
    if wants_agent(args) {
        cmd.push_str(" --agent");
    }
    // Undo removes the opt-in hooks without their flags; the reinstall
    // command printed after an undo keeps them.
    if args.undo && args.orient_hook {
        cmd.push_str(" --orient-hook");
    }
    if args.undo && args.sync_claims {
        cmd.push_str(" --sync-claims");
    }
    if !args.undo {
        cmd.push_str(" --undo");
        if keep_driver {
            cmd.push_str(" --keep-merge-driver");
        }
    }
    for h in chosen {
        cmd.push_str(" --harness ");
        cmd.push_str(h.name());
    }
    cmd
}

// --- merge driver -----------------------------------------------------------

/// Installs (or, on undo, removes) the merge driver. On install, returns
/// whether it was already there before `yonk init` first installed it, and who
/// installed it (`init`, `setup`, or `None` when unknown).
///
/// The [`setup::INSTALLED_BY_KEY`] marker decides when present: `init` means an
/// earlier `yonk init` installed it, so it is not preexisting. Without a marker,
/// any part already there counts as preexisting: the git config section or
/// Yonk's `.gitattributes` block (an older `yonk setup`, or a committed
/// attributes file). A fresh install by `yonk init` writes the `init` marker.
fn merge_driver(run: &mut Run, ctx: &Ctx) -> Result<(bool, Option<String>)> {
    const CONFIG: &str = "git config merge.yonk (local)";
    if run.undo {
        let (code, _) = ctx.git(&["config", "--local", "--get-regexp", r"^merge\.yonk\."])?;
        let action = if code == 0 {
            if !run.dry_run {
                ctx.git_ok(&["config", "--local", "--remove-section", "merge.yonk"])?;
            }
            Action::Removed
        } else {
            Action::Absent
        };
        run.record("merge-driver", CONFIG, action);
        // Delete the attributes file too if Yonk's block was all it held.
        run.edit_text("merge-driver", ".gitattributes", |old| {
            let old = old?;
            let rest = setup::remove_block(old);
            (!rest.trim().is_empty() || rest == old).then_some(rest)
        })?;
        return Ok((false, None));
    }
    let (code, marker) = ctx.git(&["config", "--local", "--get", setup::INSTALLED_BY_KEY])?;
    let marker = (code == 0 && !marker.is_empty()).then_some(marker);
    let (code, _) = ctx.git(&["config", "--local", "--get-regexp", r"^merge\.yonk\."])?;
    let mut preexisting = code == 0;
    let mut action = Action::Unchanged;
    for (key, value) in [
        ("merge.yonk.name", setup::DRIVER_NAME),
        ("merge.yonk.driver", setup::DRIVER_CMD),
    ] {
        let (code, current) = ctx.git(&["config", "--local", "--get", key])?;
        if code == 0 && current == value {
            continue;
        }
        if action == Action::Unchanged {
            action = if code == 0 {
                Action::Updated
            } else {
                Action::Created
            };
        }
        if !run.dry_run {
            ctx.git_ok(&["config", "--local", key, value])?;
        }
    }
    run.record("merge-driver", CONFIG, action);
    run.edit_text("merge-driver", ".gitattributes", |old| {
        let new = setup::install_block(old.unwrap_or(""));
        if old == Some(new.as_str()) {
            preexisting = true;
        }
        Some(new)
    })?;
    match marker.as_deref() {
        Some(INSTALLED_BY_INIT) => preexisting = false,
        Some(_) => preexisting = true,
        None => {}
    }
    if marker.is_none() && !preexisting && !run.dry_run {
        ctx.git_ok(&[
            "config",
            "--local",
            setup::INSTALLED_BY_KEY,
            INSTALLED_BY_INIT,
        ])?;
    }
    let installed_by = marker.or_else(|| (!preexisting).then(|| INSTALLED_BY_INIT.to_owned()));
    Ok((preexisting, installed_by))
}

/// Installs (or, on undo, removes) the git hooks that run `yonk check` on
/// every merge before it is committed ([`setup::sync_merge_hooks`]). They go
/// with the merge driver: `--keep-merge-driver` keeps them too.
fn merge_check_hooks(run: &mut Run, ctx: &Ctx) -> Result<()> {
    const WHAT: &str = "merge-check-hook";
    let git_path = ctx.git_ok(&["rev-parse", "--git-path", "hooks"])?;
    let dir = setup::resolve_hooks_dir(&ctx.cwd, &git_path);
    for change in setup::sync_merge_hooks(&dir, !run.undo, run.dry_run)? {
        let path = change.path.strip_prefix(run.root).unwrap_or(&change.path);
        let path = path.display().to_string();
        let action = match change.action {
            setup::HookAction::Created => Action::Created,
            setup::HookAction::Updated => Action::Updated,
            setup::HookAction::Unchanged => Action::Unchanged,
            setup::HookAction::Removed => Action::Removed,
            setup::HookAction::Absent => Action::Absent,
            setup::HookAction::Skipped(reason) => {
                run.skip(WHAT, format!("{path}: {reason}"));
                continue;
            }
        };
        run.record(WHAT, &path, action);
    }
    Ok(())
}

/// Value of [`setup::INSTALLED_BY_KEY`] when `yonk init` installed the driver.
const INSTALLED_BY_INIT: &str = "init";

// --- Heads-up hooks ---------------------------------------------------------

const HEADSUP_MARK: &str = "yonk-headsup.py";
const HEADSUP_EVENTS: [&str; 3] = ["PostToolUse", "PreToolUse", "UserPromptSubmit"];
fn add_headsup(
    m: &mut Map<String, Value>,
    local: Option<&Map<String, Value>>,
    config: Value,
) -> std::result::Result<bool, String> {
    let mut changed = false;
    for event in HEADSUP_EVENTS {
        if !local.is_some_and(|l| has_hook(l, event, HEADSUP_MARK)) {
            changed |= add_hook(m, event, HEADSUP_MARK, config["hooks"][event][0].clone())?;
        }
    }
    Ok(changed)
}

fn remove_headsup(m: &mut Map<String, Value>) -> bool {
    let mut changed = false;
    for event in HEADSUP_EVENTS {
        changed |= remove_hook(m, event, HEADSUP_MARK);
    }
    changed
}

fn headsup_group(command: &str, matcher: Option<&str>) -> Value {
    let mut group = json!({});
    if let Some(matcher) = matcher {
        group["matcher"] = json!(matcher);
    }
    group["hooks"] = json!([{"type":"command","command":command,"timeout":10}]);
    group
}

fn claude_headsup() -> Value {
    let cmd = r#"python3 "$CLAUDE_PROJECT_DIR/.claude/hooks/yonk-headsup.py""#;
    json!({"hooks":{
        "PostToolUse": [headsup_group(cmd, Some("Edit|MultiEdit|Write"))],
        "PreToolUse": [headsup_group(cmd, Some("*"))],
        "UserPromptSubmit": [headsup_group(cmd, None)]
    }})
}

fn codex_headsup() -> Value {
    let cmd = r#"python3 "$(git rev-parse --show-toplevel)/.codex/hooks/yonk-headsup.py""#;
    json!({"hooks":{
        "PostToolUse": [headsup_group(cmd, Some("apply_patch"))],
        "PreToolUse": [headsup_group(cmd, None)],
        "UserPromptSubmit": [headsup_group(cmd, None)]
    }})
}

fn cursor_headsup() -> Value {
    let entry = json!({"command":"python3 .cursor/hooks/yonk-headsup.py","timeout":10});
    json!({"version":1,"hooks":{"preToolUse":[entry],"afterFileEdit":[entry]}})
}

fn grok_headsup() -> Value {
    let cmd = r#"python3 "$(git rev-parse --show-toplevel)/.grok/hooks/yonk-headsup.py""#;
    json!({"hooks":{
        "PostToolUse": [headsup_group(cmd, Some("search_replace|hashline_edit|write|edit|apply_patch"))],
        "PreToolUse": [headsup_group(cmd, None)]
    }})
}

// --- Claude Code ------------------------------------------------------------

const HOOK_SCRIPT_PATH: &str = ".claude/hooks/yonk-radar.py";
const CONFLICT_HOOK_MARK: &str = "yonk conflicts --from-hook";

fn conflict_hook_group() -> Value {
    json!({"matcher":"Bash","hooks":[{"type":"command","command":CONFLICT_HOOK_MARK,"timeout":30}]})
}

fn codex_conflict_hook_group() -> Value {
    let mut group = conflict_hook_group();
    group["hooks"][0]["statusMessage"] = json!("Checking for Yonk conflicts");
    group
}

/// Identifies Yonk's radar hook entry in a settings file.
const HOOK_MARK: &str = "yonk-radar.py";
/// Identifies Yonk's auto-claim hook entry in a settings file.
const AUTOCLAIM_MARK: &str = "yonk claim --auto";
/// The command of the auto-claim hook, as in
/// `integrations/claude-code/hooks/autoclaim.json`.
const AUTOCLAIM_COMMAND: &str = "yonk claim --auto --from-hook";
/// The same with `--sync-claims`: also shares the claims through `origin`.
const AUTOCLAIM_SYNC_COMMAND: &str = "yonk claim --auto --from-hook --sync";
/// Why `--sync-claims` skips the harnesses other than Claude Code.
const SYNC_CLAIMS_UNSUPPORTED: &str = "no auto-claim hook is shipped for this harness; \
     its agents share claims with `yonk claim --sync <path>::<symbol>`";
/// Why `--sync-claims` left a hook as it was.
const SYNC_CLAIMS_BY_HAND: &str = "the auto-claim hook already in .claude/settings.json or \
     .claude/settings.local.json was left as it is and does not share claims; add `--sync` \
     to its `yonk claim --auto` command";
/// Receipt note when the auto-claim hook shares claims.
const SYNC_CLAIMS_NOTE: &str = "the auto-claim hook shares claims through `origin`: set a \
     different YONK_AGENT_ID on each machine. The default id is the worktree path \
     plus a random id made once per clone, so only machines started from a copy of one \
     clone look like one agent.";
/// Identifies Yonk's drift radar hook entry in a settings file.
const DUPES_MARK: &str = "yonk dupes --from-hook";
/// Identifies Yonk's `yonk orient` session-start hook entry in a settings file.
const ORIENT_MARK: &str = "yonk orient";
/// The command of the orient session-start hook, as in
/// `integrations/{claude-code,codex}/hooks/orient.json`: fails open (no
/// output, exit 0) without `yonk` or outside a repository.
const ORIENT_COMMAND: &str = "yonk orient --budget 300 2>/dev/null || true";
/// Why `--orient-hook` skips the harnesses other than Claude Code, Codex,
/// Cursor and Gemini CLI.
const ORIENT_HOOK_UNSUPPORTED: &str = "no session-start hook config is shipped for this \
     harness (OpenCode has plugins, not hooks); its instruction file tells the agent to \
     run `yonk orient` itself";
const CLAUDE_SETTINGS: &str = ".claude/settings.json";
const CLAUDE_LOCAL_SETTINGS: &str = ".claude/settings.local.json";

/// The `PreToolUse` matcher group of `integrations/claude-code/hooks/settings.json`.
fn claude_hook_group() -> Value {
    json!({
        "matcher": "Edit|MultiEdit|Write|NotebookEdit",
        "hooks": [
            {
                "type": "command",
                "command": "python3 \"$CLAUDE_PROJECT_DIR/.claude/hooks/yonk-radar.py\"",
                "timeout": 30
            }
        ]
    })
}

/// The `PostToolUse` matcher group of `integrations/claude-code/hooks/autoclaim.json`:
/// after each edit, `yonk claim --auto --from-hook` claims the entities the
/// agent just changed (silent, always exits 0).
fn autoclaim_hook_group() -> Value {
    autoclaim_group(AUTOCLAIM_COMMAND)
}

/// [`autoclaim_hook_group`] that also shares the claims (`--sync-claims`).
fn autoclaim_sync_hook_group() -> Value {
    autoclaim_group(AUTOCLAIM_SYNC_COMMAND)
}

fn autoclaim_group(command: &str) -> Value {
    json!({
        "matcher": "Edit|MultiEdit|Write",
        "hooks": [
            {
                "type": "command",
                "command": command,
                "timeout": 30
            }
        ]
    })
}

/// The `PreToolUse` matcher group of `integrations/claude-code/hooks/dupes.json`:
/// before each edit, `yonk dupes --from-hook` warns when the edit adds a
/// function that duplicates one in this worktree or on another branch
/// (silent, always exits 0).
fn dupes_hook_group() -> Value {
    json!({
        "matcher": "Edit|MultiEdit|Write",
        "hooks": [
            {
                "type": "command",
                "command": "yonk dupes --from-hook",
                "timeout": 30
            }
        ]
    })
}

/// The `SessionStart` matcher group of `integrations/claude-code/hooks/orient.json`:
/// a new, resumed, cleared or compacted session opens with the `yonk orient`
/// brief (installed only with `--orient-hook`).
fn orient_hook_group() -> Value {
    json!({
        "matcher": "startup|resume|clear|compact",
        "hooks": [
            {
                "type": "command",
                "command": ORIENT_COMMAND,
                "timeout": 10
            }
        ]
    })
}

/// The `SessionStart` matcher group of `integrations/codex/hooks/orient.json`.
fn codex_orient_hook_group() -> Value {
    json!({
        "matcher": "startup|resume|clear",
        "hooks": [
            {
                "type": "command",
                "command": ORIENT_COMMAND,
                "statusMessage": "yonk orient: loading the session brief",
                "timeout": 10
            }
        ]
    })
}

/// Yonk's orient hook in `hooks.SessionStart`.
fn has_orient_hook(settings: &Map<String, Value>) -> bool {
    has_hook(settings, "SessionStart", ORIENT_MARK)
}

fn yonk_mcp_server() -> Value {
    json!({ "command": "yonk", "args": ["mcp"] })
}

fn claude_code(run: &mut Run) -> Result<()> {
    if run.undo {
        undo_hooks(
            run,
            &HookUndo {
                what: "hook",
                settings: &[CLAUDE_SETTINGS, CLAUDE_LOCAL_SETTINGS],
                remove: remove_claude_hooks,
                scripts: &[".claude/hooks/yonk-headsup.py", HOOK_SCRIPT_PATH],
                risk: "Claude Code could block every tool call",
                also: "",
            },
        )?;
        run.put("skill", ".claude/skills/yonk/SKILL.md", None, false)?;
        run.put("skill", ".claude/skills/yonk/reference.md", None, false)?;
        return run.edit_json("mcp", ".mcp.json", Map::new(), |m| {
            Ok(remove_entry(m, "mcpServers", "yonk"))
        });
    }
    run.put(
        "hook",
        ".claude/hooks/yonk-headsup.py",
        Some(assets::HEADSUP.as_bytes()),
        true,
    )?;
    run.put(
        "hook",
        HOOK_SCRIPT_PATH,
        Some(assets::HOOK_SCRIPT.as_bytes()),
        true,
    )?;
    // A hook already registered in the personal settings file counts. All
    // hooks go into the shared settings file in one edit, so a dry run
    // reports the same steps as the real run.
    let local = settings_file(run.root, CLAUDE_LOCAL_SETTINGS);
    let want_radar = !local.as_ref().is_some_and(has_claude_hook);
    let sync_claims = run.sync_claims;
    let local_autoclaim = local.as_ref().is_some_and(has_autoclaim_hook);
    let local_synced = local.as_ref().is_some_and(has_synced_autoclaim_hook);
    // With `--sync-claims`, a default hook in the shared file is changed even
    // when the personal file has one too; a second hook is never added.
    let want_autoclaim = !local_autoclaim
        || (sync_claims
            && !local_synced
            && settings_file(run.root, CLAUDE_SETTINGS)
                .as_ref()
                .is_some_and(has_autoclaim_hook));
    let mut synced = local_synced;
    let mut left_unsynced = local_autoclaim && !local_synced;
    let want_dupes = !local.as_ref().is_some_and(has_dupes_hook);
    let want_conflicts = !local
        .as_ref()
        .is_some_and(|l| has_hook(l, "PostToolUse", CONFLICT_HOOK_MARK));
    let want_orient = run.orient && !local.as_ref().is_some_and(has_orient_hook);
    let want_headsup = HEADSUP_EVENTS
        .iter()
        .any(|e| !local.as_ref().is_some_and(|l| has_hook(l, e, HEADSUP_MARK)));
    if want_conflicts || want_headsup || want_radar || want_autoclaim || want_dupes || want_orient {
        run.edit_json("hook", CLAUDE_SETTINGS, Map::new(), |m| {
            let radar = want_radar && add_claude_hook(m)?;
            let autoclaim = want_autoclaim
                && if sync_claims {
                    add_autoclaim_sync_hook(m)?
                } else {
                    add_autoclaim_hook(m)?
                };
            synced |= has_synced_autoclaim_hook(m);
            left_unsynced = !synced;
            let conflicts = want_conflicts
                && add_hook(m, "PostToolUse", CONFLICT_HOOK_MARK, conflict_hook_group())?;
            let dupes = want_dupes && add_dupes_hook(m)?;
            let orient =
                want_orient && add_hook(m, "SessionStart", ORIENT_MARK, orient_hook_group())?;
            let headsup = add_headsup(m, local.as_ref(), claude_headsup())?;
            Ok(conflicts || headsup || radar || autoclaim || dupes || orient)
        })?;
    } else {
        run.record("hook", CLAUDE_LOCAL_SETTINGS, Action::Unchanged);
    }
    if sync_claims && left_unsynced {
        run.skip("sync-claims", SYNC_CLAIMS_BY_HAND);
    } else if sync_claims && synced {
        run.notes.push(SYNC_CLAIMS_NOTE.to_owned());
    }
    run.put(
        "skill",
        ".claude/skills/yonk/SKILL.md",
        Some(assets::SKILL.as_bytes()),
        false,
    )?;
    run.put(
        "skill",
        ".claude/skills/yonk/reference.md",
        Some(render(assets::SKILL_REFERENCE).as_bytes()),
        false,
    )?;
    run.edit_json("mcp", ".mcp.json", Map::new(), |m| {
        add_entry(m, "mcpServers", "yonk", yonk_mcp_server())
    })
}

/// A settings file, when it exists and is a JSON object.
fn settings_file(root: &Path, rel: &str) -> Option<Map<String, Value>> {
    let bytes = std::fs::read(root.join(rel)).ok()?;
    match serde_json::from_slice::<Value>(&bytes).ok()? {
        Value::Object(map) => Some(map),
        _ => None,
    }
}

/// Whether a command in `hooks.<event>[*].hooks[*]` contains `mark`.
fn has_hook(settings: &Map<String, Value>, event: &str, mark: &str) -> bool {
    any_hook(settings, event, |hook| is_hook(hook, mark))
}

fn any_hook(settings: &Map<String, Value>, event: &str, test: impl Fn(&Value) -> bool) -> bool {
    settings
        .get("hooks")
        .and_then(|h| h.get(event))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|group| group.get("hooks").and_then(Value::as_array))
        .flatten()
        .any(test)
}

fn is_hook(hook: &Value, mark: &str) -> bool {
    hook.get("command")
        .and_then(Value::as_str)
        .is_some_and(|c| c.contains(mark))
}

/// Yonk's radar hook in `hooks.PreToolUse`.
fn has_claude_hook(settings: &Map<String, Value>) -> bool {
    has_hook(settings, "PreToolUse", HOOK_MARK)
}

/// Yonk's auto-claim hook in `hooks.PostToolUse`.
fn has_autoclaim_hook(settings: &Map<String, Value>) -> bool {
    has_hook(settings, "PostToolUse", AUTOCLAIM_MARK)
}

/// An auto-claim hook that shares its claims (`--sync` or `--remote`).
fn has_synced_autoclaim_hook(settings: &Map<String, Value>) -> bool {
    any_hook(settings, "PostToolUse", |hook| {
        is_hook(hook, AUTOCLAIM_MARK)
            && hook
                .get("command")
                .and_then(Value::as_str)
                .is_some_and(shares_claims)
    })
}

/// Whether a `yonk claim` shell command passes `--sync` or `--remote`.
fn shares_claims(command: &str) -> bool {
    command
        .split(|c: char| c.is_whitespace() || ";&|()'\"=".contains(c))
        .any(|word| word == "--sync" || word == "--remote")
}

/// Yonk's drift radar hook in `hooks.PreToolUse`.
fn has_dupes_hook(settings: &Map<String, Value>) -> bool {
    has_hook(settings, "PreToolUse", DUPES_MARK)
}

fn add_claude_hook(settings: &mut Map<String, Value>) -> std::result::Result<bool, String> {
    add_hook_group(settings, claude_hook_group())
}

fn add_autoclaim_hook(settings: &mut Map<String, Value>) -> std::result::Result<bool, String> {
    add_hook(
        settings,
        "PostToolUse",
        AUTOCLAIM_MARK,
        autoclaim_hook_group(),
    )
}

/// Makes the auto-claim hook share its claims: a default hook is changed in
/// place, one the user wrote is left alone, and a missing one is added.
fn add_autoclaim_sync_hook(settings: &mut Map<String, Value>) -> std::result::Result<bool, String> {
    if has_synced_autoclaim_hook(settings) {
        return Ok(false);
    }
    let default = settings
        .get_mut("hooks")
        .and_then(|h| h.get_mut("PostToolUse"))
        .and_then(Value::as_array_mut)
        .into_iter()
        .flatten()
        .filter_map(|group| group.get_mut("hooks").and_then(Value::as_array_mut))
        .flatten()
        .filter_map(|hook| hook.get_mut("command"))
        .find(|command| command.as_str() == Some(AUTOCLAIM_COMMAND));
    if let Some(command) = default {
        *command = json!(AUTOCLAIM_SYNC_COMMAND);
        return Ok(true);
    }
    add_hook(
        settings,
        "PostToolUse",
        AUTOCLAIM_MARK,
        autoclaim_sync_hook_group(),
    )
}

fn add_dupes_hook(settings: &mut Map<String, Value>) -> std::result::Result<bool, String> {
    add_hook(settings, "PreToolUse", DUPES_MARK, dupes_hook_group())
}

/// Adds the radar `group` to `hooks.PreToolUse` unless it is already there.
/// Claude Code and Codex share this layout.
fn add_hook_group(
    settings: &mut Map<String, Value>,
    group: Value,
) -> std::result::Result<bool, String> {
    add_hook(settings, "PreToolUse", HOOK_MARK, group)
}

/// Adds `group` to `hooks.<event>` unless a hook matching `mark` is there.
fn add_hook(
    settings: &mut Map<String, Value>,
    event: &str,
    mark: &str,
    group: Value,
) -> std::result::Result<bool, String> {
    if has_hook(settings, event, mark) {
        return Ok(false);
    }
    let hooks = settings
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("`hooks` is not an object")?;
    hooks
        .entry(event)
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or_else(|| format!("`hooks.{event}` is not an array"))?
        .push(group);
    Ok(true)
}

/// Removes the Claude Code hooks: radar, auto-claim, drift radar and the
/// orient session-start hook (whether or not `--orient-hook` added it).
fn remove_claude_hooks(settings: &mut Map<String, Value>) -> std::result::Result<bool, String> {
    let radar = remove_hook(settings, "PreToolUse", HOOK_MARK);
    let autoclaim = remove_hook(settings, "PostToolUse", AUTOCLAIM_MARK);
    let conflicts = remove_hook(settings, "PostToolUse", CONFLICT_HOOK_MARK);
    let dupes = remove_hook(settings, "PreToolUse", DUPES_MARK);
    let orient = remove_hook(settings, "SessionStart", ORIENT_MARK);
    Ok(remove_headsup(settings) || conflicts || radar || autoclaim || dupes || orient)
}

/// Removes the hooks matching `mark` from `hooks.<event>`, then any group,
/// event list or `hooks` object that this leaves empty.
fn remove_hook(settings: &mut Map<String, Value>, event: &str, mark: &str) -> bool {
    if !has_hook(settings, event, mark) {
        return false;
    }
    let Some(hooks) = settings.get_mut("hooks").and_then(Value::as_object_mut) else {
        return false;
    };
    if let Some(groups) = hooks.get_mut(event).and_then(Value::as_array_mut) {
        groups.retain_mut(|group| {
            let Some(list) = group.get_mut("hooks").and_then(Value::as_array_mut) else {
                return true;
            };
            let before = list.len();
            list.retain(|h| !is_hook(h, mark));
            // Drop a group only when Yonk's hook was all it held.
            !(list.is_empty() && before > 0)
        });
        if groups.is_empty() {
            hooks.shift_remove(event);
        }
    }
    if hooks.is_empty() {
        settings.shift_remove("hooks");
    }
    true
}

/// Adds `obj[section][key] = value` unless `key` is already there.
fn add_entry(
    obj: &mut Map<String, Value>,
    section: &str,
    key: &str,
    value: Value,
) -> std::result::Result<bool, String> {
    let map = obj
        .entry(section)
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| format!("`{section}` is not an object"))?;
    if map.contains_key(key) {
        return Ok(false);
    }
    map.insert(key.to_owned(), value);
    Ok(true)
}

/// Removes `obj[section][key]`, and `section` if that leaves it empty.
fn remove_entry(obj: &mut Map<String, Value>, section: &str, key: &str) -> bool {
    let Some(map) = obj.get_mut(section).and_then(Value::as_object_mut) else {
        return false;
    };
    if map.shift_remove(key).is_none() {
        return false;
    }
    if map.is_empty() {
        obj.shift_remove(section);
    }
    true
}

// --- Codex ------------------------------------------------------------------

const SNIPPET_BEGIN: &str = "<!-- yonk: begin";
const SNIPPET_END: &str = "<!-- yonk: end";

// Codex hooks, as documented at https://developers.openai.com/codex/hooks:
// a trusted project's `.codex/hooks.json` holds `hooks.PreToolUse` matcher
// groups (the Claude Code layout); `PreToolUse` fires before `apply_patch`
// (Codex's file-edit tool) with the patch in `tool_input.command`, and exit 2
// with the reason on stderr blocks the call. The docs recommend resolving the
// script from the git root because Codex may start in a subdirectory.
const CODEX_HOOK_SCRIPT: &str = ".codex/hooks/yonk-radar.py";
const CODEX_HOOKS: &str = ".codex/hooks.json";
const CODEX_HOOK_NOTE: &str = "Codex runs a new or changed project hook only after you \
     review and trust it: run `/hooks` in Codex (https://developers.openai.com/codex/hooks)";

/// The `PreToolUse` matcher group of `integrations/codex/hooks/hooks.json`.
fn codex_hook_group() -> Value {
    json!({
        "matcher": "apply_patch",
        "hooks": [
            {
                "type": "command",
                "command": "python3 \"$(git rev-parse --show-toplevel)/.codex/hooks/yonk-radar.py\"",
                "statusMessage": "yonk radar: checking for edits elsewhere",
                "timeout": 30
            }
        ]
    })
}

/// The `PreToolUse` matcher group of `integrations/codex/hooks/dupes.json`:
/// before each `apply_patch`, `yonk dupes --from-hook` warns when the patch
/// adds a function that already exists (never blocks, always exits 0).
fn codex_dupes_hook_group() -> Value {
    json!({
        "matcher": "apply_patch",
        "hooks": [
            {
                "type": "command",
                "command": "yonk dupes --from-hook",
                "statusMessage": "yonk drift radar: looking for existing copies",
                "timeout": 30
            }
        ]
    })
}

/// Adds the Codex radar and drift radar groups, each unless already there.
fn add_codex_hooks(m: &mut Map<String, Value>) -> std::result::Result<bool, String> {
    let radar = add_hook_group(m, codex_hook_group())?;
    let dupes = add_hook(m, "PreToolUse", DUPES_MARK, codex_dupes_hook_group())?;
    let conflicts = add_hook(
        m,
        "PostToolUse",
        CONFLICT_HOOK_MARK,
        codex_conflict_hook_group(),
    )?;
    Ok(conflicts || radar || dupes)
}

/// Removes the Codex hooks installed by Yonk.
fn remove_codex_hooks(m: &mut Map<String, Value>) -> std::result::Result<bool, String> {
    let radar = remove_hook(m, "PreToolUse", HOOK_MARK);
    let conflicts = remove_hook(m, "PostToolUse", CONFLICT_HOOK_MARK);
    let dupes = remove_hook(m, "PreToolUse", DUPES_MARK);
    let orient = remove_hook(m, "SessionStart", ORIENT_MARK);
    Ok(remove_headsup(m) || conflicts || radar || dupes || orient)
}

fn codex(run: &mut Run) -> Result<()> {
    if run.undo {
        undo_hooks(
            run,
            &HookUndo {
                what: "hook",
                settings: &[CODEX_HOOKS],
                remove: remove_codex_hooks,
                scripts: &[".codex/hooks/yonk-headsup.py", CODEX_HOOK_SCRIPT],
                risk: "Codex could block every tool call",
                also: "",
            },
        )?;
        return run.edit_text("instructions", "AGENTS.md", |old| {
            let old = old?;
            let rest = remove_snippet(old);
            (!rest.trim().is_empty() || rest == old).then_some(rest)
        });
    }
    run.put(
        "hook",
        ".codex/hooks/yonk-headsup.py",
        Some(assets::HEADSUP.as_bytes()),
        true,
    )?;
    run.edit_text("instructions", "AGENTS.md", |old| {
        Some(install_snippet(old.unwrap_or(""), assets::CODEX_SNIPPET))
    })?;
    run.put(
        "hook",
        CODEX_HOOK_SCRIPT,
        Some(assets::HOOK_SCRIPT.as_bytes()),
        true,
    )?;
    let orient = run.orient;
    run.edit_json("hook", CODEX_HOOKS, Map::new(), |m| {
        let hooks = add_codex_hooks(m)?;
        let headsup = add_headsup(m, None, codex_headsup())?;
        let orient = orient && add_hook(m, "SessionStart", ORIENT_MARK, codex_orient_hook_group())?;
        Ok(headsup || hooks || orient)
    })?;
    run.notes.push(CODEX_HOOK_NOTE.to_owned());
    run.skip(
        "mcp",
        "Codex reads MCP servers from the user-global ~/.codex/config.toml, which \
         `yonk init` does not write; run `codex mcp add yonk -- yonk mcp` (docs/mcp.md)",
    );
    Ok(())
}

/// Line range (start, end) of Yonk's marked block, end exclusive.
fn snippet_span(text: &str) -> Option<(usize, usize)> {
    let mut offset = 0;
    let mut start = None;
    for line in text.split_inclusive('\n') {
        let t = line.trim_start();
        // The last begin before an end opens the block, so a stray begin
        // line above it is kept as user text.
        if t.starts_with(SNIPPET_BEGIN) {
            start = Some(offset);
        } else if start.is_some() && t.starts_with(SNIPPET_END) {
            return start.map(|s| (s, offset + line.len()));
        }
        offset += line.len();
    }
    None
}

/// `text` with the snippet present and current: replaced in place, or
/// appended after a blank line. When `text` lacks a final newline the snippet
/// starts on the very next line instead: the missing blank line is how
/// [`remove_snippet`] knows to take that newline out again.
fn install_snippet(text: &str, snippet: &str) -> String {
    if let Some((s, e)) = snippet_span(text) {
        return format!("{}{snippet}{}", &text[..s], &text[e..]);
    }
    let mut out = String::with_capacity(text.len() + snippet.len() + 2);
    out.push_str(text);
    if !out.is_empty() {
        out.push('\n');
    }
    out.push_str(snippet);
    out
}

/// `text` without the snippet and the one newline `install_snippet` put before
/// it: the blank line, or the end of a last line that had none. The latter is
/// kept when text follows the block (it would join the line above) and when it
/// is part of a CRLF (the file was converted; a stray `\r` would stay behind).
fn remove_snippet(text: &str) -> String {
    let Some((s, e)) = snippet_span(text) else {
        return text.to_owned();
    };
    let before = &text[..s];
    let ended_last_line = e == text.len() && before.ends_with('\n') && !before.ends_with("\r\n");
    let before = if before.ends_with("\n\n") || ended_last_line {
        &before[..before.len() - 1]
    } else {
        before
    };
    format!("{before}{}", &text[e..])
}

// --- Cursor -----------------------------------------------------------------

// Cursor hooks (https://cursor.com/docs/agent/hooks): `.cursor/hooks.json` is
// `{ "version": 1, "hooks": { "preToolUse": [ { "command", "matcher", ... } ] } }`
// (flat entries, not Claude Code's matcher groups); project hooks run from the
// project root, and exit 2 denies the call. Which `tool_input` field names the
// edited file is not documented yet, so the script reads a PROVISIONAL table
// (`CURSOR_EDIT_FIELDS` in yonk-radar.py; bead yonk-cs6 confirms it) and lets
// any other payload through.
const CURSOR_HOOK_SCRIPT: &str = ".cursor/hooks/yonk-radar.py";
const CURSOR_HOOKS: &str = ".cursor/hooks.json";
const CURSOR_EVENT: &str = "preToolUse";
const CURSOR_HOOK_NOTE: &str = "Cursor's radar hook reads provisional preToolUse \
     fields (tool_input.file_path of Write and Delete; integrations/cursor/README.md): \
     until Cursor documents them, an edit whose payload differs is let through unchecked";
const CURSOR_ORIENT_EVENT: &str = "sessionStart";
/// Fails open like [`ORIENT_COMMAND`]. No `--budget`: the response is one line
/// of JSON, so it cannot be cut.
const CURSOR_ORIENT_COMMAND: &str = "yonk orient --from-hook cursor 2>/dev/null || true";
const CURSOR_ORIENT_NOTE: &str = "Cursor's session-start hook (yonk orient) is provisional: \
     users report Cursor versions that accept its `additional_context` but never show it to \
     the agent; if the brief does not appear, the agent can run `yonk orient` itself";

/// The `preToolUse` entry of `integrations/cursor/hooks/hooks.json`.
fn cursor_hook_entry() -> Value {
    json!({
        "command": "python3 .cursor/hooks/yonk-radar.py",
        "matcher": "Write|Delete",
        "timeout": 30
    })
}

/// The `sessionStart` entry `--orient-hook` adds (`timeout` is in seconds).
fn cursor_orient_entry() -> Value {
    json!({ "command": CURSOR_ORIENT_COMMAND, "timeout": 10 })
}

/// Adds missing Cursor radar and heads-up entries, and with `orient` the
/// session-start one.
fn add_cursor_hooks(m: &mut Map<String, Value>, orient: bool) -> std::result::Result<bool, String> {
    let mut changed = add_cursor_entry(m, CURSOR_EVENT, HOOK_MARK, cursor_hook_entry())?;
    for event in [CURSOR_EVENT, "afterFileEdit"] {
        changed |= add_cursor_entry(
            m,
            event,
            HEADSUP_MARK,
            cursor_headsup()["hooks"][event][0].clone(),
        )?;
    }
    if orient {
        changed |= add_cursor_entry(m, CURSOR_ORIENT_EVENT, ORIENT_MARK, cursor_orient_entry())?;
    }
    Ok(changed)
}

fn add_cursor_entry(
    m: &mut Map<String, Value>,
    event: &str,
    mark: &str,
    entry: Value,
) -> std::result::Result<bool, String> {
    let hooks = m
        .entry("hooks")
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or("`hooks` is not an object")?;
    let list = hooks
        .entry(event)
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or_else(|| format!("`hooks.{event}` is not an array"))?;
    if list.iter().any(|h| is_hook(h, mark)) {
        return Ok(false);
    }
    list.push(entry);
    Ok(true)
}

/// Removes the radar, heads-up and session-start entries (the last whether or
/// not `--orient-hook` added it), then whatever that leaves empty (and the
/// `version` key when nothing else is left, so undo deletes a file init made).
fn remove_cursor_hook(m: &mut Map<String, Value>) -> std::result::Result<bool, String> {
    let mut changed = remove_cursor_entry(m, CURSOR_EVENT, HOOK_MARK)?;
    for event in [CURSOR_EVENT, "afterFileEdit"] {
        changed |= remove_cursor_entry(m, event, HEADSUP_MARK)?;
    }
    changed |= remove_cursor_entry(m, CURSOR_ORIENT_EVENT, ORIENT_MARK)?;
    Ok(changed)
}

fn remove_cursor_entry(
    m: &mut Map<String, Value>,
    event: &str,
    mark: &str,
) -> std::result::Result<bool, String> {
    let Some(hooks) = m.get_mut("hooks").and_then(Value::as_object_mut) else {
        return Ok(false);
    };
    let Some(list) = hooks.get_mut(event).and_then(Value::as_array_mut) else {
        return Ok(false);
    };
    let before = list.len();
    list.retain(|h| !is_hook(h, mark));
    if list.len() == before {
        return Ok(false);
    }
    if list.is_empty() {
        hooks.shift_remove(event);
    }
    if hooks.is_empty() {
        m.shift_remove("hooks");
    }
    if m.len() == 1 && m.contains_key("version") {
        m.shift_remove("version");
    }
    Ok(true)
}

fn cursor(run: &mut Run) -> Result<()> {
    if run.undo {
        undo_hooks(
            run,
            &HookUndo {
                what: "hook",
                settings: &[CURSOR_HOOKS],
                remove: remove_cursor_hook,
                scripts: &[".cursor/hooks/yonk-headsup.py", CURSOR_HOOK_SCRIPT],
                risk: "Cursor could block every tool call",
                also: "",
            },
        )?;
        run.put("instructions", ".cursor/rules/yonk.mdc", None, false)?;
        return run.edit_json("mcp", ".cursor/mcp.json", Map::new(), |m| {
            Ok(remove_entry(m, "mcpServers", "yonk"))
        });
    }
    run.put(
        "hook",
        ".cursor/hooks/yonk-headsup.py",
        Some(assets::HEADSUP.as_bytes()),
        true,
    )?;
    run.put(
        "hook",
        CURSOR_HOOK_SCRIPT,
        Some(assets::HOOK_SCRIPT.as_bytes()),
        true,
    )?;
    let mut seed = Map::new();
    seed.insert("version".into(), json!(1));
    let orient = run.orient;
    run.edit_json("hook", CURSOR_HOOKS, seed, |m| add_cursor_hooks(m, orient))?;
    run.notes.push(CURSOR_HOOK_NOTE.to_owned());
    if orient {
        run.notes.push(CURSOR_ORIENT_NOTE.to_owned());
    }
    run.put(
        "instructions",
        ".cursor/rules/yonk.mdc",
        Some(assets::CURSOR_RULE.as_bytes()),
        false,
    )?;
    run.edit_json("mcp", ".cursor/mcp.json", Map::new(), |m| {
        add_entry(m, "mcpServers", "yonk", yonk_mcp_server())
    })
}

// --- OpenCode ---------------------------------------------------------------

const OPENCODE_INSTRUCTIONS: &str = ".opencode/yonk.md";
const OPENCODE_SCHEMA: &str = "https://opencode.ai/config.json";

fn opencode(run: &mut Run) -> Result<()> {
    let jsonc_only =
        !run.root.join("opencode.json").exists() && run.root.join("opencode.jsonc").exists();
    if run.undo {
        run.put("instructions", OPENCODE_INSTRUCTIONS, None, false)?;
        return run.edit_json("mcp", "opencode.json", Map::new(), |m| {
            let a = remove_instruction(m);
            let b = remove_entry(m, "mcp", "yonk");
            Ok(a || b)
        });
    }
    run.put(
        "instructions",
        OPENCODE_INSTRUCTIONS,
        Some(assets::OPENCODE_INSTRUCTIONS.as_bytes()),
        false,
    )?;
    if jsonc_only {
        run.skip(
            "mcp",
            "the project config is opencode.jsonc, which yonk does not edit (comments); \
             add \".opencode/yonk.md\" to `instructions` and the `yonk` entry of \
             integrations/opencode/opencode.json to `mcp` by hand",
        );
    } else {
        let mut seed = Map::new();
        seed.insert("$schema".into(), json!(OPENCODE_SCHEMA));
        run.edit_json("mcp", "opencode.json", seed, |m| {
            let a = add_instruction(m)?;
            let b = add_entry(
                m,
                "mcp",
                "yonk",
                json!({ "type": "local", "command": ["yonk", "mcp"], "enabled": true }),
            )?;
            Ok(a || b)
        })?;
    }
    run.skip(
        "hook",
        "OpenCode's pre-edit hook format is not confirmed (integrations/README.md); \
         .opencode/yonk.md tells OpenCode to run `yonk radar` itself",
    );
    Ok(())
}

fn add_instruction(m: &mut Map<String, Value>) -> std::result::Result<bool, String> {
    let list = m
        .entry("instructions")
        .or_insert_with(|| json!([]))
        .as_array_mut()
        .ok_or("`instructions` is not an array")?;
    if list.iter().any(|v| v == OPENCODE_INSTRUCTIONS) {
        return Ok(false);
    }
    list.push(json!(OPENCODE_INSTRUCTIONS));
    Ok(true)
}

fn remove_instruction(m: &mut Map<String, Value>) -> bool {
    let Some(list) = m.get_mut("instructions").and_then(Value::as_array_mut) else {
        return false;
    };
    let before = list.len();
    list.retain(|v| v != OPENCODE_INSTRUCTIONS);
    let changed = list.len() != before;
    if changed && list.is_empty() {
        m.shift_remove("instructions");
    }
    changed
}

// --- Grok Build -------------------------------------------------------------

// Grok Build runs `PreToolUse` hooks from `.grok/hooks/*.json` and denies on
// exit 2 (https://docs.grok.com/build/features/hooks); `PreToolUse` hooks time
// out after 5 s unless `timeout` is set, hence the 30 s below. Its edit tool
// names and `toolInput` fields are not in those public docs; bead yonk-fd4k
// confirmed them in Grok Build's source and bundled hook guide (sources in
// `integrations/grok-build/README.md`). They sit in one table in the script
// (`GROK_EDIT_FIELDS`). Which tool set a session loads depends on the model's
// `agent_type` (server catalog or `[model.X]` config; client default
// `grok-build-plan`, with `search_replace`) and on `file_toolset` (hashline),
// so the radar matcher covers the edit tools of every set (bead yonk-whir).
// Not yet seen in a live session, so the hooks stay provisional. A payload
// the script does not recognise lets the edit through silently.
const GROK_HOOK_SCRIPT: &str = ".grok/hooks/yonk-radar.py";
const GROK_HOOKS: &str = ".grok/hooks/yonk.json";
/// The drift radar hook (`yonk dupes --from-hook`), a file Yonk owns whole.
const GROK_DUPES_HOOKS: &str = ".grok/hooks/yonk-dupes.json";
const GROK_HOOK_NOTE: &str = "Grok Build's hooks are provisional: their edit tool names and \
     toolInput fields come from Grok Build's source, not its public docs, and the hooks have \
     not yet been seen firing in a live session (integrations/grok-build/README.md); the radar \
     hook matches the edit tools of every Grok tool set, and an edit a hook does not \
     recognise is let through. Heads-up delivery is advisory. The drift radar answers with \
     hookSpecificOutput.additionalContext, which Grok Build hands the model";

/// `integrations/grok-build/hooks/yonk.json`, a file Yonk owns whole.
fn grok_hook_config() -> Value {
    json!({
        "hooks": {
            "PreToolUse": [
                {
                    "matcher": "search_replace|hashline_edit|write|edit|apply_patch",
                    "hooks": [
                        {
                            "type": "command",
                            "command": "python3 \"$(git rev-parse --show-toplevel)/.grok/hooks/yonk-radar.py\"",
                            "timeout": 30
                        }
                    ]
                }
            ]
        }
    })
}

/// `integrations/grok-build/hooks/dupes.json`, installed whole as
/// [`GROK_DUPES_HOOKS`]: the drift radar (`yonk dupes --from-hook`). Its tool
/// names follow `GROK_TOOLS` in `dupes_hook.rs`; it never blocks an edit and
/// warns through `hookSpecificOutput.additionalContext`, which Grok Build
/// hands the model after the call.
fn grok_dupes_hook_config() -> Value {
    json!({
        "hooks": {
            "PreToolUse": [
                {
                    "matcher": "search_replace|write|edit|apply_patch|Edit|MultiEdit|Write",
                    "hooks": [
                        {
                            "type": "command",
                            "command": "yonk dupes --from-hook",
                            "timeout": 30
                        }
                    ]
                }
            ]
        }
    })
}

/// Pretty JSON with a trailing newline, as the `integrations/` copies are.
fn pretty(config: &Value) -> Result<String> {
    let mut text = serde_json::to_string_pretty(config)?;
    text.push('\n');
    Ok(text)
}

fn grok_build(run: &mut Run) -> Result<()> {
    run.put(
        "hook",
        ".grok/hooks/yonk-headsup.json",
        (!run.undo).then_some(pretty(&grok_headsup())?.as_bytes()),
        false,
    )?;
    run.put(
        "hook",
        ".grok/hooks/yonk-headsup.py",
        (!run.undo).then_some(assets::HEADSUP.as_bytes()),
        true,
    )?;
    if run.undo {
        run.put("hook", GROK_HOOK_SCRIPT, None, false)?;
        run.put("hook", GROK_HOOKS, None, false)?;
        return run.put("hook", GROK_DUPES_HOOKS, None, false);
    }
    run.put(
        "hook",
        GROK_HOOK_SCRIPT,
        Some(assets::HOOK_SCRIPT.as_bytes()),
        true,
    )?;
    run.put(
        "hook",
        GROK_HOOKS,
        Some(pretty(&grok_hook_config())?.as_bytes()),
        false,
    )?;
    run.put(
        "hook",
        GROK_DUPES_HOOKS,
        Some(pretty(&grok_dupes_hook_config())?.as_bytes()),
        false,
    )?;
    run.notes.push(GROK_HOOK_NOTE.to_owned());
    let reason = "no confirmed Grok Build format for instructions or MCP servers \
                  (integrations/README.md); only provisional hooks are installed";
    for what in ["instructions", "mcp"] {
        run.skip(what, reason);
    }
    Ok(())
}

// --- Gemini CLI -------------------------------------------------------------

// Gemini CLI reads MCP servers and hooks from the project's
// `.gemini/settings.json` (hooks in Claude Code's matcher-group layout) and
// loads `GEMINI.md` in every session. Two differences from Claude Code:
// `timeout` is in milliseconds, and lifecycle events compare `matcher` as an
// exact string, so `startup|resume|clear` would never fire. Without a matcher
// the hook runs for every session start.
const GEMINI_INSTRUCTIONS: &str = "GEMINI.md";
const GEMINI_SETTINGS: &str = ".gemini/settings.json";
/// `integrations/gemini-cli/GEMINI.snippet.md`, checked by
/// `gemini_files_match_integrations`: edit both together.
const GEMINI_SNIPPET: &str = "\
<!-- yonk: begin (from integrations/gemini-cli/GEMINI.snippet.md) -->
## Parallel agents: Yonk

[Yonk](https://github.com/kaiserarg/yonk) merges this repository function by
function, so agents editing different functions of one file do not conflict,
and it flags what a clean merge can still break. Git hooks check each merge.
`yonk radar <path>::<name>` shows who else is changing a function. A hook may
block your edit once for that: retry if yours does not overlap.

**At the start of a session**, run `yonk orient` to see where things stand,
unless a session-start hook already put that brief in your context.

Reach for these:

- `yonk conflicts`, then `yonk resolve`: after a merge stops on conflicts.
- `yonk show <path>::<name>`: one function's source.
- `yonk edit replace <path>::<name>`: write code by function.
- `yonk run -- <test command>`: run tests, print only the failures.

For everything else: `yonk capabilities --json`.
<!-- yonk: end -->
";
/// Fails open like [`ORIENT_COMMAND`]. No `--budget`: the response is one line
/// of JSON, so it cannot be cut.
const GEMINI_ORIENT_COMMAND: &str = "yonk orient --from-hook gemini 2>/dev/null || true";
const GEMINI_ORIENT_NOTE: &str = "Gemini CLI ignores project settings, hooks included, in a \
     folder you have not trusted, and warns before it runs a new or changed project hook: \
     trust the folder to get the session-start brief";
/// Why the drift radar and heads-up hooks are not installed.
const GEMINI_HOOK_SKIPPED: &str = "the drift radar and heads-up hooks do not read Gemini \
     CLI's edit tools (write_file, replace) yet; only the radar hook is installed";
const GEMINI_HOOK_SCRIPT: &str = ".gemini/hooks/yonk-radar.py";

/// The `BeforeTool` group of `integrations/gemini-cli/hooks/settings.json`,
/// checked by `gemini_files_match_integrations`.
fn gemini_radar_hook_group() -> Value {
    json!({
        "matcher": "write_file|replace",
        "hooks": [
            {
                "name": "yonk-radar",
                "type": "command",
                "command": "python3 \"$GEMINI_PROJECT_DIR/.gemini/hooks/yonk-radar.py\"",
                "timeout": 30000
            }
        ]
    })
}

/// The `SessionStart` group `--orient-hook` adds.
fn gemini_orient_hook_group() -> Value {
    json!({
        "hooks": [
            {
                "name": "yonk-orient",
                "type": "command",
                "command": GEMINI_ORIENT_COMMAND,
                "timeout": 10000
            }
        ]
    })
}

/// Adds the MCP server, the radar hook and, with `orient`, the session-start
/// hook, each unless already there.
fn add_gemini_settings(
    m: &mut Map<String, Value>,
    orient: bool,
) -> std::result::Result<bool, String> {
    let mut changed = add_entry(m, "mcpServers", "yonk", yonk_mcp_server())?;
    changed |= add_hook(m, "BeforeTool", HOOK_MARK, gemini_radar_hook_group())?;
    if orient {
        changed |= add_hook(m, "SessionStart", ORIENT_MARK, gemini_orient_hook_group())?;
    }
    Ok(changed)
}

/// Removes the radar hook, the session-start hook (whether or not
/// `--orient-hook` added it) and the MCP server.
fn remove_gemini_settings(m: &mut Map<String, Value>) -> std::result::Result<bool, String> {
    let orient = remove_hook(m, "SessionStart", ORIENT_MARK);
    let radar = remove_hook(m, "BeforeTool", HOOK_MARK);
    let server = remove_entry(m, "mcpServers", "yonk");
    Ok(orient || radar || server)
}

fn gemini_cli(run: &mut Run) -> Result<()> {
    if run.undo {
        run.edit_text("instructions", GEMINI_INSTRUCTIONS, |old| {
            let old = old?;
            let rest = remove_snippet(old);
            (!rest.trim().is_empty() || rest == old).then_some(rest)
        })?;
        return undo_gemini_hook(run);
    }
    run.edit_text("instructions", GEMINI_INSTRUCTIONS, |old| {
        Some(install_snippet(old.unwrap_or(""), GEMINI_SNIPPET))
    })?;
    run.put(
        "hook",
        GEMINI_HOOK_SCRIPT,
        Some(assets::HOOK_SCRIPT.as_bytes()),
        true,
    )?;
    // One edit for the server and the hooks: they share the file, and a dry run
    // must report the same steps as the real run.
    let orient = run.orient;
    run.edit_json("mcp", GEMINI_SETTINGS, Map::new(), |m| {
        add_gemini_settings(m, orient)
    })?;
    run.skip("hook", GEMINI_HOOK_SKIPPED);
    if orient {
        run.notes.push(GEMINI_ORIENT_NOTE.to_owned());
    }
    Ok(())
}

fn undo_gemini_hook(run: &mut Run) -> Result<()> {
    undo_hooks(
        run,
        &HookUndo {
            what: "mcp",
            settings: &[GEMINI_SETTINGS],
            remove: remove_gemini_settings,
            scripts: &[GEMINI_HOOK_SCRIPT],
            risk: "Gemini CLI would block every write_file and replace",
            also: " (and `mcpServers.yonk`)",
        },
    )
}

// --- Undoing hooks ----------------------------------------------------------

/// Removes Yonk's entries from the settings it was handed; `Err` is why not.
type RemoveEntries = fn(&mut Map<String, Value>) -> std::result::Result<bool, String>;

/// A harness's hook scripts and the settings files whose hooks may run them.
struct HookUndo<'a> {
    /// The receipt's `what` for the settings edit.
    what: &'a str,
    settings: &'a [&'a str],
    remove: RemoveEntries,
    scripts: &'a [&'a str],
    /// What the harness does when a hook runs a missing script.
    risk: &'a str,
    /// What else to remove by hand from a settings file left untouched.
    also: &'a str,
}

/// What a settings file holds once undo has edited it.
enum SettingsAfter {
    /// It cannot be read, so it cannot be edited either.
    Unreadable(String),
    /// It cannot be edited.
    Untouched(String),
    Edited(Map<String, Value>),
}

/// Removes the settings entries, then each script that no hook may still run:
/// `python3` exits 2 on a missing file, which a harness takes as "block".
fn undo_hooks(run: &mut Run, undo: &HookUndo) -> Result<()> {
    // Decided before the edits, so that a dry run decides the same.
    let after: Vec<(&str, SettingsAfter)> = undo
        .settings
        .iter()
        .filter_map(|&rel| Some((rel, settings_after(&run.root.join(rel), undo.remove)?)))
        .collect();
    for &rel in undo.settings {
        match after.iter().find(|(r, _)| *r == rel) {
            Some((_, SettingsAfter::Unreadable(why))) => {
                run.skip(undo.what, format!("{rel} {why}; left untouched"))
            }
            _ => run.edit_json(undo.what, rel, Map::new(), undo.remove)?,
        }
    }
    for &script in undo.scripts {
        let mark = script.rsplit('/').next().unwrap_or(script);
        let (files, whys): (Vec<&str>, Vec<String>) = after
            .iter()
            .filter_map(|(rel, after)| {
                let why = match after {
                    SettingsAfter::Unreadable(why) | SettingsAfter::Untouched(why) => why.clone(),
                    SettingsAfter::Edited(m) if m.get("hooks").is_some_and(|h| runs(h, mark)) => {
                        "has another hook that runs it".to_owned()
                    }
                    SettingsAfter::Edited(_) => return None,
                };
                Some((*rel, format!("{rel} {why}")))
            })
            .unzip();
        let exists = run.root.join(script).exists();
        if whys.is_empty() {
            run.put("hook", script, None, false)?;
            // The settings went first, so the harness folder held `hooks/` then.
            if let Some((dir, _)) = script.split_once('/') {
                if exists && !run.dry_run {
                    let _ = std::fs::remove_dir(run.root.join(dir));
                }
            }
        } else if exists {
            run.skip(
                "hook",
                format!(
                    "kept {script}: {}, and {} if a hook there ran a missing script. By hand: \
                     remove any hook that runs {mark}{} from {}, then delete {script}",
                    whys.join("; "),
                    undo.risk,
                    undo.also,
                    files.join(" and "),
                ),
            );
        }
    }
    Ok(())
}

/// `None` when there is no settings file at `path`.
fn settings_after(path: &Path, remove: RemoveEntries) -> Option<SettingsAfter> {
    let bytes = match read_bytes(path) {
        Ok(bytes) => bytes?,
        Err(e) => return Some(SettingsAfter::Unreadable(format!("cannot be read ({e:#})"))),
    };
    Some(match serde_json::from_slice::<Value>(&bytes) {
        Ok(Value::Object(mut settings)) => match remove(&mut settings) {
            Ok(_) => SettingsAfter::Edited(settings),
            Err(reason) => SettingsAfter::Untouched(format!("cannot be edited ({reason})")),
        },
        Ok(_) => SettingsAfter::Untouched("is not a JSON object".to_owned()),
        Err(e) => SettingsAfter::Untouched(format!("is not plain JSON ({e})")),
    })
}

/// Whether any string under `hooks` names `mark`: the harnesses nest their
/// commands in different shapes.
fn runs(hooks: &Value, mark: &str) -> bool {
    match hooks {
        Value::String(s) => s.contains(mark),
        Value::Array(list) => list.iter().any(|v| runs(v, mark)),
        Value::Object(map) => map.values().any(|v| runs(v, mark)),
        _ => false,
    }
}

/// The most bytes an always-loaded instruction file (Codex's `AGENTS.md`
/// snippet, Cursor's rule, OpenCode's instructions, Gemini CLI's `GEMINI.md`
/// snippet) may take: the
/// per-session cap (`bench::footprint::CAP_BYTES`, 4,000) less the
/// MCP `tools/list` budget (3,000, `mcp::tests::tools_list_fits_the_footprint_budget`),
/// since those harnesses load both in every session (footprint epic yonk-dff.29).
#[cfg(test)]
const INSTRUCTIONS_BUDGET: usize = 1_000;

/// The most bytes any always-loaded snippet may have, installed or
/// copy-paste (`integrations/agents-md`): about
/// 300 tokens (yonk-dff.29.2). Test-only, like [`INSTRUCTIONS_BUDGET`], so
/// it is not dead code under `-D dead-code` on the MSRV.
#[cfg(test)]
const LEAN_SNIPPET_MAX: usize = 1_200;

/// The files under `integrations/` that `yonk init` installs, kept in the
/// crate's own `assets/` dir so the published crate builds on its own. The
/// skill reference carries an empty command-table block, which [`render`] fills from
/// the CLI at install time; so a new subcommand changes neither these files
/// nor this module. The remaining instruction files
/// have no table and are installed as they are.
///
/// `reference.md` is the source of the skill references under
/// `integrations/`: edit its prose here. Every other file is a copy of the one
/// under `integrations/`: edit it there. The unit test `agent_docs` keeps both
/// directions in step and regenerates the outputs ([`REGENERATE`]).
mod assets {
    /// `integrations/hooks/yonk-headsup.py`
    pub const HEADSUP: &str = include_str!("../assets/yonk-headsup.py");
    /// `integrations/claude-code/hooks/yonk-radar.py`
    pub const HOOK_SCRIPT: &str = include_str!("../assets/yonk-radar.py");
    /// `integrations/claude-code/skills/yonk/SKILL.md`
    pub const SKILL: &str = include_str!("../assets/SKILL.md");
    /// The template of `integrations/claude-{code,plugin}/skills/yonk/reference.md`
    pub const SKILL_REFERENCE: &str = include_str!("../assets/reference.md");
    /// `integrations/codex/AGENTS.snippet.md`
    pub const CODEX_SNIPPET: &str = include_str!("../assets/AGENTS.snippet.md");
    /// `integrations/cursor/rules/yonk.mdc`
    pub const CURSOR_RULE: &str = include_str!("../assets/yonk.mdc");
    /// `integrations/opencode/yonk.md`
    pub const OPENCODE_INSTRUCTIONS: &str = include_str!("../assets/yonk.md");
}

// --- Generated command table ------------------------------------------------

/// The agent docs' command table sits between these marker lines. It is
/// generated from the CLI's subcommands (name, `about` and long flags), never
/// edited by hand.
const COMMANDS_BEGIN: &str = "<!-- yonk:commands:begin -->";
const COMMANDS_END: &str = "<!-- yonk:commands:end -->";

/// Rewrites every generated command table, the skill references from their
/// template in `assets/`, and the `assets/` copies of the other files.
#[cfg(test)]
const REGENERATE: &str = "UPDATE_AGENT_DOCS=1 cargo test -p yonk --bin yonk agent_docs";

/// The command table, one row per visible subcommand in `yonk --help` order.
fn command_table() -> String {
    use clap::CommandFactory;
    let cli = crate::Cli::command();
    let mut out = String::from("| Command | Use |\n|---|---|\n");
    for sub in cli.get_subcommands().filter(|s| !s.is_hide_set()) {
        let name = sub.get_name();
        if name == "help" {
            continue;
        }
        let about = sub.get_about().map(|a| a.to_string()).unwrap_or_default();
        let mut about = about.trim().replace('\n', " ").replace('|', "\\|");
        if !about.is_empty() && !about.ends_with('.') {
            about.push('.');
        }
        let flags: Vec<String> = sub
            .get_arguments()
            .filter(|a| !a.is_hide_set())
            .filter_map(|a| a.get_long())
            .filter(|l| !matches!(*l, "help" | "version"))
            .map(|l| format!("`--{l}`"))
            .filter(|f| !about.contains(f.as_str()))
            .collect();
        out.push_str(&format!("| `yonk {name}` | {about}"));
        if !flags.is_empty() {
            out.push_str(&format!(" Flags: {}.", flags.join(", ")));
        }
        out.push_str(" |\n");
    }
    out
}

/// Byte range of the lines strictly between the command-table markers.
fn table_span(text: &str) -> Option<(usize, usize)> {
    let mut offset = 0;
    let mut start = None;
    for line in text.split_inclusive('\n') {
        let t = line.trim_end();
        if t == COMMANDS_BEGIN && start.is_none() {
            start = Some(offset + line.len());
        } else if t == COMMANDS_END {
            return start.map(|s| (s, offset));
        }
        offset += line.len();
    }
    None
}

/// `text` with the lines between the markers replaced by `table`; `None`
/// when `text` has no complete marker pair.
fn fill_table(text: &str, table: &str) -> Option<String> {
    let (s, e) = table_span(text)?;
    Some(format!("{}{table}{}", &text[..s], &text[e..]))
}

/// An asset ready to install: its command table filled in from the CLI.
fn render(asset: &str) -> String {
    fill_table(asset, &command_table()).unwrap_or_else(|| asset.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A unique temp directory, removed on drop (no tempfile dependency).
    struct TempDir(PathBuf);

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A temp git repo with an isolated HOME and global config.
    fn sandbox() -> (TempDir, Ctx) {
        static N: AtomicU32 = AtomicU32::new(0);
        let base = std::env::temp_dir().join(format!(
            "yonk-init-{}-{}",
            std::process::id(),
            N.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = std::fs::remove_dir_all(&base);
        let repo = base.join("repo");
        let home = base.join("home");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let ctx = Ctx {
            cwd: repo,
            env: vec![
                ("HOME".into(), home.clone().into()),
                ("XDG_CONFIG_HOME".into(), home.join(".config").into()),
                ("GIT_CONFIG_GLOBAL".into(), home.join(".gitconfig").into()),
                ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
                ("GIT_CEILING_DIRECTORIES".into(), base.clone().into()),
            ],
        };
        ctx.git_ok(&["init", "-q"]).unwrap();
        (TempDir(base), ctx)
    }

    fn write(ctx: &Ctx, rel: &str, text: &str) {
        let p = ctx.cwd.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    fn read(ctx: &Ctx, rel: &str) -> Option<String> {
        std::fs::read_to_string(ctx.cwd.join(rel)).ok()
    }

    fn json_of(ctx: &Ctx, rel: &str) -> Value {
        serde_json::from_str(&read(ctx, rel).expect(rel)).expect(rel)
    }

    fn agent() -> InitArgs {
        InitArgs {
            agent: true,
            ..InitArgs::default()
        }
    }

    fn init(ctx: &Ctx, args: &InitArgs) -> Value {
        execute(args, ctx).expect("init succeeds")
    }

    /// Every file under the repo (except `.git/`), with contents.
    fn snapshot(ctx: &Ctx) -> Vec<(PathBuf, Vec<u8>)> {
        fn walk(dir: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let p = e.path();
                if p.file_name().is_some_and(|n| n == ".git") {
                    continue;
                }
                if p.is_dir() {
                    walk(&p, out);
                } else {
                    out.push((p.clone(), std::fs::read(&p).unwrap()));
                }
            }
        }
        let mut out = Vec::new();
        walk(&ctx.cwd, &mut out);
        out.sort();
        out
    }

    fn actions(receipt: &Value) -> Vec<(String, String, String)> {
        receipt["changes"]
            .as_array()
            .unwrap()
            .iter()
            .map(|c| {
                (
                    c["harness"].as_str().unwrap().to_owned(),
                    c["path"].as_str().unwrap().to_owned(),
                    c["action"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    }

    fn skipped_whats(receipt: &Value, harness: &str) -> Vec<String> {
        receipt["skipped"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["harness"] == harness)
            .map(|s| s["what"].as_str().unwrap().to_owned())
            .collect()
    }

    /// Checks the second run is a no-op: same files, every step unchanged.
    fn assert_idempotent(ctx: &Ctx, args: &InitArgs) {
        let before = snapshot(ctx);
        let config = ctx.git_ok(&["config", "--local", "--list"]).unwrap();
        let again = init(ctx, args);
        assert_eq!(again["changed"], false, "{again:#}");
        for (h, p, a) in actions(&again) {
            assert_eq!(a, "unchanged", "{h} {p}");
        }
        assert_eq!(snapshot(ctx), before, "second run changed files");
        assert_eq!(
            ctx.git_ok(&["config", "--local", "--list"]).unwrap(),
            config
        );
    }

    /// Per harness layout: (marker files to create, files that must exist
    /// after init, steps that must be skipped).
    #[test]
    fn each_harness_layout_installs_and_reruns_clean() {
        type Case<'a> = (
            &'a str,
            &'a [(&'a str, &'a str)],
            &'a [&'a str],
            &'a [&'a str],
        );
        let cases: &[Case] = &[
            (
                "claude-code",
                &[("CLAUDE.md", "# project\n")],
                &[
                    ".claude/hooks/yonk-radar.py",
                    ".claude/settings.json",
                    ".claude/skills/yonk/SKILL.md",
                    ".claude/skills/yonk/reference.md",
                    ".mcp.json",
                ],
                &[],
            ),
            (
                "codex",
                &[(".codex/config.toml", "model = \"x\"\n")],
                &[
                    "AGENTS.md",
                    ".codex/hooks/yonk-radar.py",
                    ".codex/hooks.json",
                ],
                &["mcp"],
            ),
            (
                "cursor",
                &[(".cursorrules", "be nice\n")],
                &[
                    ".cursor/rules/yonk.mdc",
                    ".cursor/mcp.json",
                    ".cursor/hooks/yonk-radar.py",
                    ".cursor/hooks.json",
                ],
                &[],
            ),
            (
                "opencode",
                &[("opencode.json", "{\"model\": \"m\"}\n")],
                &[".opencode/yonk.md", "opencode.json"],
                &["hook"],
            ),
            (
                "grok-build",
                &[(".grok/settings.json", "{}\n")],
                &[GROK_HOOK_SCRIPT, GROK_HOOKS],
                &["instructions", "mcp"],
            ),
            (
                "gemini-cli",
                &[(".gemini/settings.json", "{\"theme\": \"x\"}\n")],
                &[GEMINI_INSTRUCTIONS, GEMINI_SETTINGS],
                &["hook"],
            ),
            (
                "gemini-cli",
                &[("GEMINI.md", "# notes\n")],
                &[GEMINI_INSTRUCTIONS, GEMINI_SETTINGS],
                &["hook"],
            ),
        ];
        for (name, markers, files, skips) in cases {
            let (_tmp, ctx) = sandbox();
            for (rel, text) in *markers {
                write(&ctx, rel, text);
            }
            let r = init(&ctx, &agent());
            let names: Vec<&str> = r["harnesses"]
                .as_array()
                .unwrap()
                .iter()
                .map(|h| h["name"].as_str().unwrap())
                .collect();
            assert_eq!(names, vec![*name], "{name}: detection {r:#}");
            assert_eq!(r["changed"], true, "{name}");
            for f in *files {
                assert!(ctx.cwd.join(f).is_file(), "{name}: {f} missing");
                assert!(
                    actions(&r)
                        .iter()
                        .any(|(_, p, a)| p == f && (a == "created" || a == "updated")),
                    "{name}: {f} not reported written: {r:#}"
                );
            }
            assert_eq!(skipped_whats(&r, name), *skips, "{name}");
            // The merge driver is always set up.
            assert_eq!(
                ctx.git_ok(&["config", "--local", "merge.yonk.driver"])
                    .unwrap(),
                setup::DRIVER_CMD
            );
            assert!(read(&ctx, ".gitattributes")
                .unwrap()
                .contains("*.py merge=yonk"));
            assert_eq!(
                r["undo"],
                format!("yonk init --agent --undo --harness {name}"),
                "{name}"
            );
            assert_idempotent(&ctx, &agent());
        }
    }

    #[test]
    fn headsup_configs_match_integrations() {
        assert_eq!(
            pretty(&claude_headsup()).unwrap(),
            include_str!("../../../integrations/claude-code/hooks/headsup.json")
        );
        assert_eq!(
            pretty(&codex_headsup()).unwrap(),
            include_str!("../../../integrations/codex/hooks/headsup.json")
        );
        assert_eq!(
            pretty(&cursor_headsup()).unwrap(),
            include_str!("../../../integrations/cursor/hooks/headsup.json")
        );
        assert_eq!(
            pretty(&grok_headsup()).unwrap(),
            include_str!("../../../integrations/grok-build/hooks/headsup.json")
        );
    }
    #[test]
    fn headsup_hooks_join_user_hooks_and_undo_keeps_them() {
        let (_tmp, ctx) = sandbox();
        let user = json!({"hooks":{"PreToolUse":[{"hooks":[{"type":"command","command":"lint"}]}],"UserPromptSubmit":[{"hooks":[{"type":"command","command":"audit"}]}]}});
        for file in [CLAUDE_SETTINGS, CODEX_HOOKS] {
            write(&ctx, file, &user.to_string());
        }
        init(&ctx, &agent());
        for file in [CLAUDE_SETTINGS, CODEX_HOOKS] {
            let settings = json_of(&ctx, file);
            for event in HEADSUP_EVENTS {
                assert!(has_hook(settings.as_object().unwrap(), event, HEADSUP_MARK));
            }
        }
        init(
            &ctx,
            &InitArgs {
                undo: true,
                ..agent()
            },
        );
        for file in [CLAUDE_SETTINGS, CODEX_HOOKS] {
            assert_eq!(json_of(&ctx, file), user);
        }
    }

    #[test]
    fn all_harnesses_together_and_undo_restores_the_repo() {
        let (_tmp, ctx) = sandbox();
        write(&ctx, "AGENTS.md", "# Agents\n\nBe careful.\n");
        write(&ctx, ".claude/settings.json", "{\"model\": \"opus\"}\n");
        write(
            &ctx,
            ".cursor/mcp.json",
            "{\"mcpServers\": {\"other\": {\"command\": \"o\"}}}\n",
        );
        write(
            &ctx,
            "opencode.json",
            "{\"instructions\": [\"docs/x.md\"]}\n",
        );
        write(&ctx, ".grok/x", "");
        write(&ctx, GEMINI_SETTINGS, "{\"theme\": \"dark\"}\n");
        write(&ctx, ".gitattributes", "*.png binary\n");
        let before = snapshot(&ctx);

        let r = init(&ctx, &agent());
        assert_eq!(r["harnesses"].as_array().unwrap().len(), 6, "{r:#}");
        // User content kept, Yonk's added.
        let agents = read(&ctx, "AGENTS.md").unwrap();
        assert!(agents.starts_with("# Agents\n\nBe careful.\n\n<!-- yonk: begin"));
        let settings = json_of(&ctx, ".claude/settings.json");
        assert_eq!(settings["model"], "opus");
        assert_eq!(
            settings["hooks"]["PreToolUse"],
            json!([
                claude_hook_group(),
                dupes_hook_group(),
                claude_headsup()["hooks"]["PreToolUse"][0]
            ])
        );
        assert_eq!(settings["hooks"]["PostToolUse"][0], autoclaim_hook_group());
        let cursor = json_of(&ctx, ".cursor/mcp.json");
        assert_eq!(cursor["mcpServers"]["other"]["command"], "o");
        assert_eq!(cursor["mcpServers"]["yonk"], yonk_mcp_server());
        let oc = json_of(&ctx, "opencode.json");
        assert_eq!(
            oc["instructions"],
            json!(["docs/x.md", ".opencode/yonk.md"])
        );
        assert_eq!(oc["mcp"]["yonk"]["command"], json!(["yonk", "mcp"]));
        assert_eq!(
            json_of(&ctx, GEMINI_SETTINGS),
            json!({
                "theme": "dark",
                "mcpServers": { "yonk": yonk_mcp_server() },
                "hooks": { "BeforeTool": [gemini_radar_hook_group()] }
            })
        );
        assert_eq!(read(&ctx, GEMINI_INSTRUCTIONS).unwrap(), GEMINI_SNIPPET);
        assert_idempotent(&ctx, &agent());

        let undo_cmd = r["undo"].as_str().unwrap();
        assert!(
            undo_cmd.starts_with("yonk init --agent --undo"),
            "{undo_cmd}"
        );
        let undo = InitArgs {
            agent: true,
            undo: true,
            harnesses: Harness::ALL.to_vec(),
            ..InitArgs::default()
        };
        for harness in ["claude", "codex", "cursor", "grok"] {
            assert_eq!(
                read(&ctx, &format!(".{harness}/hooks/{HEADSUP_MARK}")).as_deref(),
                Some(assets::HEADSUP)
            );
        }
        let u = init(&ctx, &undo);
        assert_eq!(u["changed"], true);
        // JSON files are re-serialized, so compare them as values.
        for (path, bytes) in &before {
            let now = std::fs::read(path).expect("user file kept");
            if path.extension().is_some_and(|e| e == "json") {
                let a: Value = serde_json::from_slice(bytes).unwrap();
                let b: Value = serde_json::from_slice(&now).unwrap();
                assert_eq!(a, b, "{}", path.display());
            } else {
                assert_eq!(&now, bytes, "{}", path.display());
            }
        }
        assert_eq!(snapshot(&ctx).len(), before.len(), "undo leaves no files");
        let (code, _) = ctx
            .git(&["config", "--local", "--get", "merge.yonk.driver"])
            .unwrap();
        assert_ne!(code, 0, "driver config removed");
        // A second undo is a no-op.
        let again = init(&ctx, &undo);
        assert_eq!(again["changed"], false, "{again:#}");
    }

    #[test]
    fn undo_deletes_files_init_created() {
        let (_tmp, ctx) = sandbox();
        write(&ctx, ".claude/.keep", "");
        init(&ctx, &agent());
        assert!(ctx.cwd.join(".mcp.json").exists());
        init(
            &ctx,
            &InitArgs {
                agent: true,
                undo: true,
                ..InitArgs::default()
            },
        );
        for f in [
            ".mcp.json",
            ".claude/settings.json",
            ".claude/hooks/yonk-radar.py",
            ".claude/skills/yonk/SKILL.md",
            ".claude/hooks/yonk-headsup.py",
            ".claude/skills/yonk/reference.md",
            ".gitattributes",
        ] {
            assert!(!ctx.cwd.join(f).exists(), "{f} left behind");
        }
        assert!(ctx.cwd.join(".claude/.keep").exists());
    }

    #[test]
    fn dry_run_writes_nothing_and_matches_the_real_run() {
        let (_tmp, ctx) = sandbox();
        write(&ctx, "CLAUDE.md", "x\n");
        write(&ctx, ".cursor/rules/other.mdc", "x\n");
        let before = snapshot(&ctx);
        let dry = init(
            &ctx,
            &InitArgs {
                agent: true,
                dry_run: true,
                ..InitArgs::default()
            },
        );
        assert_eq!(dry["dry_run"], true);
        assert_eq!(dry["changed"], true);
        assert_eq!(snapshot(&ctx), before, "dry run wrote files");
        let (code, _) = ctx
            .git(&["config", "--local", "--get", "merge.yonk.driver"])
            .unwrap();
        assert_ne!(code, 0, "dry run wrote git config");
        let real = init(&ctx, &agent());
        assert_eq!(actions(&dry), actions(&real));
    }

    #[test]
    fn without_agent_only_the_merge_driver() {
        let (_tmp, ctx) = sandbox();
        write(&ctx, "CLAUDE.md", "x\n");
        let r = init(&ctx, &InitArgs::default());
        assert_eq!(r["harnesses"], json!([]));
        assert!(actions(&r).iter().all(|(h, _, _)| h == "repo"), "{r:#}");
        assert!(!ctx.cwd.join(".claude").exists());
        assert_eq!(r["undo"], "yonk init --undo");
    }

    /// What `yonk setup` leaves in a repo: the local config and the block.
    fn yonk_setup(ctx: &Ctx) {
        ctx.git_ok(&["config", "--local", "merge.yonk.name", setup::DRIVER_NAME])
            .unwrap();
        ctx.git_ok(&["config", "--local", "merge.yonk.driver", setup::DRIVER_CMD])
            .unwrap();
        ctx.git_ok(&["config", "--local", setup::INSTALLED_BY_KEY, "setup"])
            .unwrap();
        write(
            ctx,
            ".gitattributes",
            &setup::install_block("*.png binary\n"),
        );
    }

    fn installed_by(ctx: &Ctx) -> Option<String> {
        let (code, out) = ctx
            .git(&["config", "--local", "--get", setup::INSTALLED_BY_KEY])
            .unwrap();
        (code == 0).then_some(out)
    }

    #[test]
    fn repeat_init_still_owns_the_driver_it_installed() {
        let (_tmp, ctx) = sandbox();
        write(&ctx, "CLAUDE.md", "x\n");
        let first = init(&ctx, &agent());
        assert_eq!(first["merge_driver_preexisting"], false, "{first:#}");
        assert_eq!(first["merge_driver_installed_by"], "init");
        assert_eq!(installed_by(&ctx).as_deref(), Some("init"));

        // The repeat run sees the driver, but knows `yonk init` put it there.
        let again = init(&ctx, &agent());
        assert_eq!(again["changed"], false, "{again:#}");
        assert_eq!(again["merge_driver_preexisting"], false, "{again:#}");
        assert_eq!(again["merge_driver_installed_by"], "init");
        assert_eq!(again["undo"], first["undo"]);
        assert!(!again["undo"]
            .as_str()
            .unwrap()
            .contains("--keep-merge-driver"));

        // So its undo removes the driver, marker included.
        let u = init(
            &ctx,
            &InitArgs {
                agent: true,
                undo: true,
                harnesses: vec![Harness::ClaudeCode],
                ..InitArgs::default()
            },
        );
        assert_eq!(u["changed"], true);
        assert_eq!(driver_config(&ctx), None);
        assert_eq!(installed_by(&ctx), None);
        assert!(!ctx.cwd.join(".gitattributes").exists());
    }

    #[test]
    fn dry_run_does_not_write_the_installed_by_marker() {
        let (_tmp, ctx) = sandbox();
        let r = init(
            &ctx,
            &InitArgs {
                dry_run: true,
                ..InitArgs::default()
            },
        );
        assert_eq!(r["merge_driver_installed_by"], "init");
        assert_eq!(installed_by(&ctx), None);
    }

    #[test]
    fn yonk_setup_after_init_takes_over_the_driver() {
        let (_tmp, ctx) = sandbox();
        init(&ctx, &InitArgs::default());
        // `yonk setup` re-registers the driver and claims it.
        yonk_setup(&ctx);
        let r = init(&ctx, &InitArgs::default());
        assert_eq!(r["merge_driver_preexisting"], true, "{r:#}");
        assert_eq!(r["merge_driver_installed_by"], "setup");
        assert_eq!(r["undo"], "yonk init --undo --keep-merge-driver");
        assert_eq!(installed_by(&ctx).as_deref(), Some("setup"));
    }

    fn driver_config(ctx: &Ctx) -> Option<String> {
        let (code, out) = ctx
            .git(&["config", "--local", "--get", "merge.yonk.driver"])
            .unwrap();
        (code == 0).then_some(out)
    }

    #[test]
    fn undo_keeps_a_merge_driver_yonk_setup_installed_first() {
        let (_tmp, ctx) = sandbox();
        write(&ctx, "CLAUDE.md", "x\n");
        yonk_setup(&ctx);
        let attrs = read(&ctx, ".gitattributes").unwrap();

        let r = init(&ctx, &agent());
        assert_eq!(r["merge_driver_preexisting"], true, "{r:#}");
        assert_eq!(
            r["undo"],
            "yonk init --agent --undo --keep-merge-driver --harness claude-code"
        );
        assert!(ctx.cwd.join(".mcp.json").exists());

        // The receipt's undo command, as the CLI would parse it.
        let undo = InitArgs {
            agent: true,
            undo: true,
            keep_merge_driver: true,
            harnesses: vec![Harness::ClaudeCode],
            ..InitArgs::default()
        };
        let u = init(&ctx, &undo);
        assert_eq!(u["changed"], true);
        assert!(!ctx.cwd.join(".mcp.json").exists(), "harness files removed");
        assert_eq!(read(&ctx, ".gitattributes").unwrap(), attrs, "block kept");
        assert_eq!(driver_config(&ctx).as_deref(), Some(setup::DRIVER_CMD));
        assert!(
            actions(&u).iter().all(|(h, _, _)| h != "repo"),
            "no merge-driver change on undo: {u:#}"
        );
        assert!(skipped_whats(&u, "repo").contains(&"merge-driver".to_owned()));
        assert!(u.get("merge_driver_preexisting").is_none());
    }

    #[test]
    fn merge_driver_preexisting_per_starting_state() {
        // (name, config set before, installedBy marker before,
        //  attributes block committed before, want preexisting, want installed_by)
        let cases = [
            ("fresh repo", false, None, false, false, Some("init")),
            ("yonk setup", true, Some("setup"), true, true, Some("setup")),
            ("older yonk setup, no marker", true, None, true, true, None),
            ("config only", true, None, false, true, None),
            (
                "committed .gitattributes only",
                false,
                None,
                true,
                true,
                None,
            ),
            (
                "earlier yonk init",
                true,
                Some("init"),
                true,
                false,
                Some("init"),
            ),
            (
                "unknown marker",
                true,
                Some("other"),
                true,
                true,
                Some("other"),
            ),
        ];
        for (name, config, marker, block, want, by) in cases {
            let (_tmp, ctx) = sandbox();
            if config {
                ctx.git_ok(&["config", "--local", "merge.yonk.driver", setup::DRIVER_CMD])
                    .unwrap();
            }
            if let Some(m) = marker {
                ctx.git_ok(&["config", "--local", setup::INSTALLED_BY_KEY, m])
                    .unwrap();
            }
            if block {
                write(&ctx, ".gitattributes", &setup::install_block(""));
            }
            for dry_run in [true, false] {
                let r = init(
                    &ctx,
                    &InitArgs {
                        dry_run,
                        ..InitArgs::default()
                    },
                );
                assert_eq!(r["merge_driver_preexisting"], want, "{name} {r:#}");
                assert_eq!(r["merge_driver_installed_by"], json!(by), "{name} {r:#}");
                let keep = r["undo"].as_str().unwrap().contains("--keep-merge-driver");
                assert_eq!(keep, want, "{name}: {}", r["undo"]);
            }
        }
    }

    #[test]
    fn plain_undo_still_removes_a_preexisting_driver() {
        let (_tmp, ctx) = sandbox();
        yonk_setup(&ctx);
        let u = init(
            &ctx,
            &InitArgs {
                undo: true,
                ..InitArgs::default()
            },
        );
        assert_eq!(u["changed"], true);
        assert_eq!(driver_config(&ctx), None);
        assert_eq!(read(&ctx, ".gitattributes").unwrap(), "*.png binary\n");
    }

    #[test]
    fn keep_merge_driver_requires_undo() {
        use clap::Parser;
        #[derive(Parser)]
        struct Cli {
            #[command(flatten)]
            init: InitArgs,
        }
        assert!(Cli::try_parse_from(["yonk", "--keep-merge-driver"]).is_err());
        let cli = Cli::try_parse_from(["yonk", "--undo", "--keep-merge-driver"]).unwrap();
        assert!(cli.init.undo && cli.init.keep_merge_driver);
    }

    #[test]
    fn nothing_detected_says_so_and_harness_flag_forces_one() {
        let (_tmp, ctx) = sandbox();
        let r = init(&ctx, &agent());
        assert_eq!(r["harnesses"], json!([]));
        assert!(r["notes"][0].as_str().unwrap().contains("--harness"));
        let r = init(
            &ctx,
            &InitArgs {
                harnesses: vec![Harness::Cursor],
                ..InitArgs::default()
            },
        );
        assert_eq!(r["harnesses"][0]["name"], "cursor");
        assert_eq!(r["harnesses"][0]["detected_by"], json!([]));
        assert!(ctx.cwd.join(".cursor/rules/yonk.mdc").exists());
    }

    #[test]
    fn existing_hook_in_local_settings_is_respected() {
        // All hooks in the personal file: the shared file is not created.
        let (_tmp, ctx) = sandbox();
        let local = json!({ "hooks": {
            "PreToolUse": [claude_hook_group(), dupes_hook_group(), claude_headsup()["hooks"]["PreToolUse"][0]],
            "PostToolUse": [autoclaim_hook_group(), conflict_hook_group(), claude_headsup()["hooks"]["PostToolUse"][0]],
"UserPromptSubmit":claude_headsup()["hooks"]["UserPromptSubmit"],
        } });
        write(&ctx, CLAUDE_LOCAL_SETTINGS, &local.to_string());
        init(&ctx, &agent());
        assert!(!ctx.cwd.join(CLAUDE_SETTINGS).exists(), "no second hook");
        assert_idempotent(&ctx, &agent());

        // Only the radar hook there: the shared file gets the auto-claim and
        // drift radar hooks.
        let (_tmp, ctx) = sandbox();
        let local = json!({ "hooks": { "PreToolUse": [claude_hook_group()] } });
        write(&ctx, CLAUDE_LOCAL_SETTINGS, &local.to_string());
        init(&ctx, &agent());
        assert_eq!(
            json_of(&ctx, CLAUDE_SETTINGS),
            json!({ "hooks": {
                "PostToolUse": [autoclaim_hook_group(), conflict_hook_group(), claude_headsup()["hooks"]["PostToolUse"][0]],
"UserPromptSubmit":claude_headsup()["hooks"]["UserPromptSubmit"],
                "PreToolUse": [dupes_hook_group(), claude_headsup()["hooks"]["PreToolUse"][0]],
            } })
        );
        assert_idempotent(&ctx, &agent());
        // Undo takes Yonk's hooks out of both files.
        init(
            &ctx,
            &InitArgs {
                agent: true,
                undo: true,
                ..InitArgs::default()
            },
        );
        assert!(!ctx.cwd.join(CLAUDE_SETTINGS).exists());
        assert!(!ctx.cwd.join(CLAUDE_LOCAL_SETTINGS).exists());
    }

    #[test]
    fn init_installs_conflict_hook_and_undo_removes_it() {
        for manual in [false, true] {
            let (_tmp, ctx) = sandbox();
            let theirs = json!({"hooks":{"PostToolUse":[{"matcher":"Bash","hooks":[{"type":"command","command":"fmt"}]}]}});
            let mut settings = theirs.clone();
            if manual {
                settings["hooks"]["PostToolUse"][0]["hooks"]
                    .as_array_mut()
                    .unwrap()
                    .push(json!({"type":"command","command":format!("X=1 {CONFLICT_HOOK_MARK}")}));
            }
            write(&ctx, CLAUDE_SETTINGS, &settings.to_string());
            init(&ctx, &agent());
            assert_idempotent(&ctx, &agent());
            let installed = json_of(&ctx, CLAUDE_SETTINGS).to_string();
            assert_eq!(installed.matches(CONFLICT_HOOK_MARK).count(), 1);
            assert_eq!(installed.contains("X=1 "), manual);
            init(
                &ctx,
                &InitArgs {
                    undo: true,
                    ..agent()
                },
            );
            assert_eq!(json_of(&ctx, CLAUDE_SETTINGS), theirs);
        }
    }

    /// Bead yonk-7sfp: `yonk init --agent` installs the auto-claim
    /// `PostToolUse` hook next to the user's own hooks, and undo removes only it.
    #[test]
    fn init_installs_autoclaim_hook_and_undo_removes_it() {
        let (_tmp, ctx) = sandbox();
        let theirs = json!({
            "model": "opus",
            "hooks": {
                "PostToolUse": [
                    { "matcher": "Write", "hooks": [{ "type": "command", "command": "fmt" }] }
                ]
            }
        });
        write(&ctx, CLAUDE_SETTINGS, &theirs.to_string());
        let r = init(&ctx, &agent());
        let settings = json_of(&ctx, CLAUDE_SETTINGS);
        assert_eq!(settings["model"], "opus");
        assert_eq!(
            settings["hooks"]["PreToolUse"],
            json!([
                claude_hook_group(),
                dupes_hook_group(),
                claude_headsup()["hooks"]["PreToolUse"][0]
            ])
        );
        assert_eq!(
            settings["hooks"]["PostToolUse"],
            json!([
                theirs["hooks"]["PostToolUse"][0],
                autoclaim_hook_group(),
                conflict_hook_group(),
                claude_headsup()["hooks"]["PostToolUse"][0]
            ])
        );
        // One step for the settings file, covering both hooks.
        let steps: Vec<_> = actions(&r)
            .into_iter()
            .filter(|(_, p, _)| p == CLAUDE_SETTINGS)
            .collect();
        assert_eq!(
            steps,
            vec![(
                "claude-code".into(),
                CLAUDE_SETTINGS.into(),
                "updated".into()
            )]
        );
        assert_idempotent(&ctx, &agent());

        init(
            &ctx,
            &InitArgs {
                agent: true,
                undo: true,
                ..InitArgs::default()
            },
        );
        assert_eq!(json_of(&ctx, CLAUDE_SETTINGS), theirs);
    }

    /// A user who already wired the auto-claim hook by hand (any command
    /// containing `yonk claim --auto`) does not get a second one.
    #[test]
    fn autoclaim_hook_edits_are_idempotent_and_keep_other_hooks() {
        let mut m = json!({
            "hooks": {
                "PostToolUse": [
                    { "matcher": "Bash", "hooks": [{ "type": "command", "command": "lint" }] }
                ]
            }
        })
        .as_object()
        .unwrap()
        .clone();
        let orig = m.clone();
        assert_eq!(add_autoclaim_hook(&mut m), Ok(true));
        assert_eq!(add_autoclaim_hook(&mut m), Ok(false));
        assert_eq!(m["hooks"]["PostToolUse"].as_array().unwrap().len(), 2);
        assert_eq!(remove_claude_hooks(&mut m), Ok(true));
        assert_eq!(m, orig);
        assert_eq!(remove_claude_hooks(&mut m), Ok(false));

        let mut by_hand = json!({ "hooks": { "PostToolUse": [
            { "matcher": "Edit", "hooks": [{ "type": "command", "command": "YONK_AGENT=a yonk claim --auto --from-hook" }] }
        ] } })
        .as_object()
        .unwrap()
        .clone();
        assert_eq!(add_autoclaim_hook(&mut by_hand), Ok(false));
        let mut bad = json!({ "hooks": { "PostToolUse": {} } })
            .as_object()
            .unwrap()
            .clone();
        assert_eq!(
            add_autoclaim_hook(&mut bad),
            Err("`hooks.PostToolUse` is not an array".to_owned())
        );
    }

    /// Drift radar: `yonk init --agent` installs the `yonk dupes --from-hook`
    /// `PreToolUse` hook next to the user's own hooks and the radar hook,
    /// once, and undo removes only it.
    #[test]
    fn init_installs_dupes_hook_and_undo_removes_it() {
        let (_tmp, ctx) = sandbox();
        let theirs = json!({
            "hooks": {
                "PreToolUse": [
                    { "matcher": "Bash", "hooks": [{ "type": "command", "command": "guard" }] }
                ]
            }
        });
        write(&ctx, CLAUDE_SETTINGS, &theirs.to_string());
        init(&ctx, &agent());
        let settings = json_of(&ctx, CLAUDE_SETTINGS);
        assert_eq!(
            settings["hooks"]["PreToolUse"],
            json!([
                theirs["hooks"]["PreToolUse"][0],
                claude_hook_group(),
                dupes_hook_group(),
                claude_headsup()["hooks"]["PreToolUse"][0]
            ])
        );
        assert_idempotent(&ctx, &agent());
        init(
            &ctx,
            &InitArgs {
                agent: true,
                undo: true,
                ..InitArgs::default()
            },
        );
        assert_eq!(json_of(&ctx, CLAUDE_SETTINGS), theirs);

        // Only the drift hook is missing from the personal file: the shared
        // file gets just that one.
        let (_tmp, ctx) = sandbox();
        let local = json!({ "hooks": {
            "PreToolUse": [claude_hook_group(), claude_headsup()["hooks"]["PreToolUse"][0]],
            "PostToolUse": [autoclaim_hook_group(), conflict_hook_group(), claude_headsup()["hooks"]["PostToolUse"][0]],
"UserPromptSubmit":claude_headsup()["hooks"]["UserPromptSubmit"],
        } });
        write(&ctx, CLAUDE_LOCAL_SETTINGS, &local.to_string());
        init(&ctx, &agent());
        assert_eq!(
            json_of(&ctx, CLAUDE_SETTINGS),
            json!({ "hooks": { "PreToolUse": [dupes_hook_group()] } })
        );
        assert_idempotent(&ctx, &agent());
    }

    /// A drift hook wired by hand (any command containing
    /// `yonk dupes --from-hook`) is not added twice.
    #[test]
    fn dupes_hook_edits_are_idempotent_and_keep_other_hooks() {
        let mut m = json!({
            "hooks": {
                "PreToolUse": [
                    { "matcher": "Bash", "hooks": [{ "type": "command", "command": "lint" }] }
                ]
            }
        })
        .as_object()
        .unwrap()
        .clone();
        let orig = m.clone();
        assert_eq!(add_dupes_hook(&mut m), Ok(true));
        assert_eq!(add_dupes_hook(&mut m), Ok(false));
        // The radar hook is told apart from the drift hook.
        assert!(!has_claude_hook(&m));
        assert_eq!(add_claude_hook(&mut m), Ok(true));
        assert_eq!(m["hooks"]["PreToolUse"].as_array().unwrap().len(), 3);
        assert_eq!(remove_claude_hooks(&mut m), Ok(true));
        assert_eq!(m, orig);
        assert_eq!(remove_claude_hooks(&mut m), Ok(false));

        let mut by_hand = json!({ "hooks": { "PreToolUse": [
            { "matcher": "Write", "hooks": [{ "type": "command", "command": "YONK_DUPES_HOOK=on yonk dupes --from-hook" }] }
        ] } })
        .as_object()
        .unwrap()
        .clone();
        assert_eq!(add_dupes_hook(&mut by_hand), Ok(false));
        let mut bad = json!({ "hooks": { "PreToolUse": {} } })
            .as_object()
            .unwrap()
            .clone();
        assert_eq!(
            add_dupes_hook(&mut bad),
            Err("`hooks.PreToolUse` is not an array".to_owned())
        );
    }

    #[test]
    fn unparsable_configs_are_skipped_not_overwritten() {
        let (_tmp, ctx) = sandbox();
        let bad = "{ // comment\n \"a\": 1 }\n";
        write(&ctx, ".claude/settings.json", bad);
        write(&ctx, ".cursor/mcp.json", "[1, 2]\n");
        write(&ctx, "opencode.jsonc", "{ // c\n}\n");
        write(&ctx, ".mcp.json", "{\"mcpServers\": 3}\n");
        let r = init(&ctx, &agent());
        assert_eq!(read(&ctx, ".claude/settings.json").unwrap(), bad);
        assert_eq!(read(&ctx, ".cursor/mcp.json").unwrap(), "[1, 2]\n");
        assert_eq!(read(&ctx, ".mcp.json").unwrap(), "{\"mcpServers\": 3}\n");
        assert!(!ctx.cwd.join("opencode.json").exists());
        let reasons: Vec<&str> = r["skipped"]
            .as_array()
            .unwrap()
            .iter()
            .map(|s| s["reason"].as_str().unwrap())
            .collect();
        for want in [
            ".claude/settings.json is not plain JSON",
            ".cursor/mcp.json is not a JSON object",
            "opencode.jsonc",
            "`mcpServers` is not an object",
        ] {
            assert!(
                reasons.iter().any(|r| r.contains(want)),
                "{want}: {reasons:#?}"
            );
        }
        assert_idempotent(&ctx, &agent());
    }

    #[test]
    fn existing_yonk_entries_are_kept() {
        let (_tmp, ctx) = sandbox();
        let mine = "{\"mcpServers\": {\"yonk\": {\"command\": \"/opt/yonk\", \"args\": [\"mcp\", \"--repo\", \".\"]}}}\n";
        write(&ctx, ".mcp.json", mine);
        let r = init(&ctx, &agent());
        assert_eq!(read(&ctx, ".mcp.json").unwrap(), mine);
        assert!(actions(&r).contains(&(
            "claude-code".into(),
            ".mcp.json".into(),
            "unchanged".into()
        )));
    }

    /// An `AGENTS.md` block from before the lean snippets: a full command
    /// table between the begin/end markers.
    fn old_long_codex_block() -> String {
        let old = format!(
            "<!-- yonk: begin (from integrations/codex/AGENTS.snippet.md) -->\n\
             ## Parallel agents: Yonk\n\nOld guidance about `yonk claim`.\n\n\
             ### Command reference\n\n{COMMANDS_BEGIN}\n{COMMANDS_END}\n<!-- yonk: end -->\n"
        );
        fill_table(&old, &command_table()).unwrap()
    }

    #[test]
    fn rerun_over_an_old_long_section_shrinks_it_in_place() {
        let (_tmp, ctx) = sandbox();
        let above = "# Agents\n\nBe careful.\n\n";
        let below = "\n## Release\n\nTag from main only.\n";
        let long = old_long_codex_block();
        assert!(long.len() > 3 * LEAN_SNIPPET_MAX, "{}", long.len());
        let before = format!("{above}{long}{below}");
        write(&ctx, "AGENTS.md", &before);
        let args = InitArgs {
            agent: true,
            harnesses: vec![Harness::Codex],
            ..InitArgs::default()
        };
        let r = init(&ctx, &args);
        assert!(actions(&r).contains(&("codex".into(), "AGENTS.md".into(), "updated".into())));
        let after = read(&ctx, "AGENTS.md").unwrap();
        // Replaced where it was: the text above and below is byte for byte the same.
        assert_eq!(after, format!("{above}{}{below}", assets::CODEX_SNIPPET));
        assert!(after.len() + 2 * LEAN_SNIPPET_MAX < before.len());
        assert!(!after.contains(COMMANDS_BEGIN), "{after}");
        assert_eq!(after.matches("<!-- yonk: begin").count(), 1);
        assert_idempotent(&ctx, &args);
    }

    #[test]
    fn stale_owned_files_and_snippets_are_updated() {
        let (_tmp, ctx) = sandbox();
        write(&ctx, ".claude/hooks/yonk-radar.py", "old\n");
        write(
            &ctx,
            "AGENTS.md",
            "top\n\n<!-- yonk: begin (old) -->\nold\n<!-- yonk: end -->\nbottom\n",
        );
        let r = init(&ctx, &agent());
        assert_eq!(
            read(&ctx, ".claude/hooks/yonk-radar.py").unwrap(),
            assets::HOOK_SCRIPT
        );
        assert_eq!(
            read(&ctx, "AGENTS.md").unwrap(),
            format!("top\n\n{}bottom\n", assets::CODEX_SNIPPET)
        );
        let acts = actions(&r);
        assert!(acts.contains(&(
            "claude-code".into(),
            ".claude/hooks/yonk-radar.py".into(),
            "updated".into()
        )));
        assert!(acts.contains(&("codex".into(), "AGENTS.md".into(), "updated".into())));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(ctx.cwd.join(".claude/hooks/yonk-radar.py"))
                .unwrap()
                .permissions()
                .mode();
            assert_eq!(mode & 0o111, 0o111, "hook script is executable");
        }
    }

    #[test]
    fn snippet_edits_table() {
        let s = "<!-- yonk: begin -->\nX\n<!-- yonk: end -->\n";
        let cases: &[(&str, &str, String)] = &[
            ("empty", "", s.to_owned()),
            ("no newline", "a", format!("a\n{s}")),
            ("trailing newline", "a\n", format!("a\n\n{s}")),
            (
                "unterminated block is not ours",
                "<!-- yonk: begin\n",
                format!("<!-- yonk: begin\n\n{s}"),
            ),
        ];
        for (name, input, want) in cases {
            assert_eq!(&install_snippet(input, s), want, "{name}");
            assert_eq!(&install_snippet(want, s), want, "idempotent: {name}");
        }
        assert_eq!(remove_snippet(&format!("a\n\n{s}")), "a\n");
        assert_eq!(remove_snippet(&format!("a\n\n{s}b\n")), "a\nb\n");
        assert_eq!(remove_snippet(&format!("a\n{s}")), "a");
        assert_eq!(remove_snippet(&format!("a\n{s}b\n")), "a\nb\n");
        assert_eq!(remove_snippet(&format!("a\r\n{s}")), "a\r\n");
        assert_eq!(remove_snippet("no block\n"), "no block\n");
    }

    /// User JSON configs keep their key order: Yonk's entries go last on
    /// install, and undo restores a pretty-printed file byte for byte.
    #[test]
    fn json_edits_keep_key_order() {
        let cases = [
            (
                ".claude/settings.json",
                "{\n  \"model\": \"opus\",\n  \"env\": {\n    \"Z\": \"1\",\n    \"A\": \"2\"\n  },\n  \"alwaysThinkingEnabled\": true\n}\n",
                &["\"model\"", "\"env\"", "\"Z\"", "\"A\"", "\"alwaysThinkingEnabled\"", "\"hooks\""][..],
            ),
            (
                ".cursor/mcp.json",
                "{\n  \"mcpServers\": {\n    \"zeta\": {\n      \"command\": \"z\"\n    },\n    \"alpha\": {\n      \"command\": \"a\"\n    }\n  },\n  \"after\": 1\n}\n",
                &["\"mcpServers\"", "\"zeta\"", "\"alpha\"", "\"yonk\"", "\"after\""][..],
            ),
            (
                "opencode.json",
                "{\n  \"theme\": \"dark\",\n  \"mcp\": {\n    \"zeta\": {\n      \"type\": \"local\"\n    }\n  },\n  \"instructions\": [\n    \"docs/x.md\"\n  ],\n  \"agent\": {}\n}\n",
                &["\"theme\"", "\"mcp\"", "\"zeta\"", "\"yonk\"", "\"instructions\"", "\"agent\""][..],
            ),
            (
                GEMINI_SETTINGS,
                "{\n  \"theme\": \"dark\",\n  \"mcpServers\": {\n    \"zeta\": {\n      \"command\": \"z\"\n    }\n  },\n  \"after\": 1\n}\n",
                &["\"theme\"", "\"mcpServers\"", "\"zeta\"", "\"yonk\"", "\"after\""][..],
            ),
        ];
        let install = InitArgs {
            agent: true,
            harnesses: Harness::ALL.to_vec(),
            ..InitArgs::default()
        };
        let undo = InitArgs {
            agent: true,
            undo: true,
            harnesses: Harness::ALL.to_vec(),
            ..InitArgs::default()
        };
        let (_tmp, ctx) = sandbox();
        for (rel, text, _) in &cases {
            write(&ctx, rel, text);
        }
        init(&ctx, &install);
        for (rel, original, order) in &cases {
            let now = read(&ctx, rel).unwrap();
            assert_ne!(&now, original, "{rel} gained Yonk's entry");
            let at: Vec<usize> = order
                .iter()
                .map(|k| now.find(k).unwrap_or_else(|| panic!("{rel}: {k} in {now}")))
                .collect();
            assert!(
                at.windows(2).all(|w| w[0] < w[1]),
                "{rel} reordered:\n{now}"
            );
        }
        assert_idempotent(&ctx, &install);
        init(&ctx, &undo);
        for (rel, original, _) in &cases {
            assert_eq!(read(&ctx, rel).as_deref(), Some(*original), "{rel}");
        }
    }

    /// Cursor: `yonk init --agent` installs the radar script and its
    /// `preToolUse` entry (the layout of `integrations/cursor/hooks/hooks.json`)
    /// next to the user's own hooks, notes that the fields are provisional, and
    /// undo takes out only Yonk's entry.
    #[test]
    fn cursor_hook_installs_next_to_user_hooks_and_undo_removes_it() {
        let (_tmp, ctx) = sandbox();
        let theirs = json!({ "version": 1, "hooks": {
            "preToolUse": [{ "command": "./audit.sh", "matcher": "Shell" }],
            "afterFileEdit": [{ "command": "./fmt.sh" }]
        } });
        write(&ctx, CURSOR_HOOKS, &theirs.to_string());
        let args = InitArgs {
            harnesses: vec![Harness::Cursor],
            ..InitArgs::default()
        };
        let r = init(&ctx, &args);
        assert_eq!(skipped_whats(&r, "cursor"), Vec::<String>::new(), "{r:#}");
        assert!(
            r["notes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|n| n.as_str().unwrap().contains("provisional")),
            "{r:#}"
        );
        assert_eq!(read(&ctx, CURSOR_HOOK_SCRIPT).unwrap(), assets::HOOK_SCRIPT);
        let hooks = json_of(&ctx, CURSOR_HOOKS);
        assert_eq!(hooks["version"], 1);
        assert_eq!(
            hooks["hooks"]["preToolUse"],
            json!([
                theirs["hooks"]["preToolUse"][0],
                cursor_hook_entry(),
                cursor_headsup()["hooks"]["preToolUse"][0]
            ])
        );
        assert_eq!(
            hooks["hooks"]["afterFileEdit"],
            json!([
                theirs["hooks"]["afterFileEdit"][0],
                cursor_headsup()["hooks"]["afterFileEdit"][0]
            ])
        );
        assert_idempotent(&ctx, &args);

        let undo = InitArgs { undo: true, ..args };
        init(&ctx, &undo);
        assert_eq!(json_of(&ctx, CURSOR_HOOKS), theirs);
        assert!(!ctx.cwd.join(CURSOR_HOOK_SCRIPT).exists());
    }

    #[test]
    fn cursor_hook_edits_table() {
        // (start, add changes?, after add, remove changes?, after remove)
        let entry = cursor_hook_entry();
        let other = json!({ "command": "lint" });
        let cases = [
            (
                json!({}),
                true,
                json!({ "hooks": { "preToolUse": [entry] } }),
                true,
                json!({}),
            ),
            (
                json!({ "version": 1 }),
                true,
                json!({ "version": 1, "hooks": { "preToolUse": [entry] } }),
                true,
                json!({}),
            ),
            (
                json!({ "version": 1, "hooks": { "preToolUse": [other] } }),
                true,
                json!({ "version": 1, "hooks": { "preToolUse": [other, entry] } }),
                true,
                json!({ "version": 1, "hooks": { "preToolUse": [other] } }),
            ),
            // Already there (a hand-written command naming the script counts).
            (
                json!({ "hooks": { "preToolUse": [{ "command": "python3 x/yonk-radar.py" }] } }),
                false,
                json!({ "hooks": { "preToolUse": [{ "command": "python3 x/yonk-radar.py" }] } }),
                true,
                json!({}),
            ),
        ];
        for (start, added, after_add, removed, after_remove) in cases {
            let mut m = start.as_object().unwrap().clone();
            assert_eq!(
                add_cursor_entry(&mut m, CURSOR_EVENT, HOOK_MARK, cursor_hook_entry()),
                Ok(added),
                "{start}"
            );
            assert_eq!(Value::Object(m.clone()), after_add, "{start}");
            assert_eq!(
                add_cursor_entry(&mut m, CURSOR_EVENT, HOOK_MARK, cursor_hook_entry()),
                Ok(false),
                "{start}: idempotent"
            );
            assert_eq!(
                remove_cursor_entry(&mut m, CURSOR_EVENT, HOOK_MARK),
                Ok(removed),
                "{start}"
            );
            assert_eq!(Value::Object(m.clone()), after_remove, "{start}");
            assert_eq!(
                remove_cursor_entry(&mut m, CURSOR_EVENT, HOOK_MARK),
                Ok(false),
                "{start}: twice"
            );
        }
        for bad in [
            json!({ "hooks": [] }),
            json!({ "hooks": { "preToolUse": {} } }),
        ] {
            let mut m = bad.as_object().unwrap().clone();
            assert!(
                add_cursor_entry(&mut m, CURSOR_EVENT, HOOK_MARK, cursor_hook_entry()).is_err(),
                "{bad}"
            );
            assert_eq!(
                remove_cursor_entry(&mut m, CURSOR_EVENT, HOOK_MARK),
                Ok(false),
                "{bad}"
            );
        }
    }

    #[test]
    fn claude_hook_edits_keep_other_hooks() {
        let mut m = json!({
            "hooks": {
                "PreToolUse": [
                    { "matcher": "Bash", "hooks": [{ "type": "command", "command": "lint" }] }
                ],
                "Stop": []
            }
        })
        .as_object()
        .unwrap()
        .clone();
        let orig = m.clone();
        assert_eq!(add_claude_hook(&mut m), Ok(true));
        assert_eq!(add_claude_hook(&mut m), Ok(false));
        assert_eq!(m["hooks"]["PreToolUse"].as_array().unwrap().len(), 2);
        assert!(remove_hook(&mut m, "PreToolUse", HOOK_MARK));
        assert_eq!(m, orig);
        let mut bad = json!({ "hooks": [] }).as_object().unwrap().clone();
        assert!(add_claude_hook(&mut bad).is_err());
    }

    #[test]
    fn codex_hook_joins_existing_hooks_and_undo_restores_them() {
        let (_tmp, ctx) = sandbox();
        let theirs = json!({
            "description": "team hooks",
            "hooks": {
                "PreToolUse": [
                    { "matcher": "Bash", "hooks": [{ "type": "command", "command": "lint" }] }
                ],
                "Stop": [{ "hooks": [{ "type": "command", "command": "done" }] }]
            }
        });
        write(&ctx, CODEX_HOOKS, &theirs.to_string());
        let codex = InitArgs {
            harnesses: vec![Harness::Codex],
            ..InitArgs::default()
        };
        let r = init(&ctx, &codex);
        let hooks = json_of(&ctx, CODEX_HOOKS);
        assert_eq!(hooks["description"], "team hooks");
        assert_eq!(hooks["hooks"]["Stop"], theirs["hooks"]["Stop"]);
        assert_eq!(
            hooks["hooks"]["PreToolUse"],
            json!([
                theirs["hooks"]["PreToolUse"][0],
                codex_hook_group(),
                codex_dupes_hook_group(),
                codex_headsup()["hooks"]["PreToolUse"][0]
            ])
        );
        assert_eq!(
            read(&ctx, CODEX_HOOK_SCRIPT).unwrap(),
            assets::HOOK_SCRIPT,
            "Codex gets the same script as Claude Code"
        );
        assert!(actions(&r).contains(&("codex".into(), CODEX_HOOKS.into(), "updated".into())));
        // The receipt says the hook must be trusted before Codex runs it.
        assert!(
            r["notes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|n| n.as_str().unwrap().contains("/hooks")),
            "{r:#}"
        );
        assert_idempotent(&ctx, &codex);

        let undo = InitArgs {
            undo: true,
            ..codex
        };
        let u = init(&ctx, &undo);
        assert_eq!(json_of(&ctx, CODEX_HOOKS), theirs);
        assert!(!ctx.cwd.join(CODEX_HOOK_SCRIPT).exists());
        assert!(actions(&u).contains(&(
            "codex".into(),
            CODEX_HOOK_SCRIPT.into(),
            "removed".into()
        )));
    }

    #[test]
    fn codex_hook_undo_deletes_the_files_init_created() {
        let (_tmp, ctx) = sandbox();
        write(&ctx, ".codex/config.toml", "model = \"x\"\n");
        init(&ctx, &agent());
        assert_eq!(
            json_of(&ctx, CODEX_HOOKS),
            json!({ "hooks": { "PreToolUse": [codex_hook_group(), codex_dupes_hook_group(), codex_headsup()["hooks"]["PreToolUse"][0]], "PostToolUse":[codex_conflict_hook_group(),codex_headsup()["hooks"]["PostToolUse"][0]],"UserPromptSubmit":codex_headsup()["hooks"]["UserPromptSubmit"] } })
        );
        init(
            &ctx,
            &InitArgs {
                agent: true,
                undo: true,
                ..InitArgs::default()
            },
        );
        assert!(!ctx.cwd.join(CODEX_HOOKS).exists());
        assert!(!ctx.cwd.join(".codex/hooks").exists());
        assert!(ctx.cwd.join(".codex/config.toml").exists());
    }

    #[test]
    fn grok_build_hook_installs_provisionally_and_undo_removes_it() {
        let (_tmp, ctx) = sandbox();
        write(&ctx, ".grok/hooks/team.json", "{\"hooks\": {}}\n");
        let grok = InitArgs {
            harnesses: vec![Harness::GrokBuild],
            ..InitArgs::default()
        };
        let r = init(&ctx, &grok);
        assert_eq!(read(&ctx, GROK_HOOK_SCRIPT).unwrap(), assets::HOOK_SCRIPT);
        assert_eq!(json_of(&ctx, GROK_HOOKS), grok_hook_config());
        assert_eq!(json_of(&ctx, GROK_DUPES_HOOKS), grok_dupes_hook_config());
        // The team's own hook file is left alone.
        assert_eq!(
            read(&ctx, ".grok/hooks/team.json").unwrap(),
            "{\"hooks\": {}}\n"
        );
        // The receipt says the fields are provisional.
        assert!(
            r["notes"]
                .as_array()
                .unwrap()
                .iter()
                .any(|n| n.as_str().unwrap().contains("provisional")),
            "{r:#}"
        );
        assert!(!skipped_whats(&r, "grok-build").contains(&"hook".to_owned()));
        assert_idempotent(&ctx, &grok);

        let u = init(&ctx, &InitArgs { undo: true, ..grok });
        for f in [GROK_HOOK_SCRIPT, GROK_HOOKS, GROK_DUPES_HOOKS] {
            assert!(!ctx.cwd.join(f).exists(), "{f} left behind");
            assert!(actions(&u).contains(&("grok-build".into(), f.into(), "removed".into())));
        }
        assert!(ctx.cwd.join(".grok/hooks/team.json").exists());
    }

    /// yonk-umd4: Codex gets the drift radar (`yonk dupes --from-hook`) in
    /// `.codex/hooks.json` next to the radar; a drift hook wired by hand is not
    /// added twice, a dry run writes nothing, and undo removes only Yonk's.
    #[test]
    fn codex_drift_hook_installs_once_and_undo_removes_it() {
        let codex = InitArgs {
            harnesses: vec![Harness::Codex],
            ..InitArgs::default()
        };
        let (_tmp, ctx) = sandbox();
        let dry = init(
            &ctx,
            &InitArgs {
                dry_run: true,
                harnesses: vec![Harness::Codex],
                ..InitArgs::default()
            },
        );
        assert!(!ctx.cwd.join(CODEX_HOOKS).exists());
        assert!(actions(&dry).contains(&("codex".into(), CODEX_HOOKS.into(), "created".into())));
        init(&ctx, &codex);
        let hooks = json_of(&ctx, CODEX_HOOKS);
        let groups = hooks["hooks"]["PreToolUse"].as_array().unwrap();
        assert_eq!(groups.len(), 3, "{hooks:#}");
        assert_eq!(groups[1], codex_dupes_hook_group());
        assert_eq!(groups[1]["matcher"], "apply_patch");
        assert_idempotent(&ctx, &codex);

        // Wired by hand (any command containing the mark): kept, not doubled.
        let (_tmp, ctx) = sandbox();
        let theirs = json!({ "hooks": { "PreToolUse": [
            { "matcher": "apply_patch", "hooks": [
                { "type": "command", "command": "YONK_DUPES_HOOK=on yonk dupes --from-hook" }
            ] }
        ] } });
        write(&ctx, CODEX_HOOKS, &theirs.to_string());
        init(&ctx, &codex);
        assert_eq!(
            json_of(&ctx, CODEX_HOOKS)["hooks"]["PreToolUse"],
            json!([
                theirs["hooks"]["PreToolUse"][0],
                codex_hook_group(),
                codex_headsup()["hooks"]["PreToolUse"][0]
            ])
        );

        // Only the radar was there (an older `yonk init`): the drift hook is
        // added; undo then takes both out.
        let (_tmp, ctx) = sandbox();
        let older = json!({ "hooks": { "PreToolUse": [codex_hook_group()] } });
        write(&ctx, CODEX_HOOKS, &older.to_string());
        let r = init(&ctx, &codex);
        assert!(actions(&r).contains(&("codex".into(), CODEX_HOOKS.into(), "updated".into())));
        assert_eq!(
            json_of(&ctx, CODEX_HOOKS)["hooks"]["PreToolUse"],
            json!([
                codex_hook_group(),
                codex_dupes_hook_group(),
                codex_headsup()["hooks"]["PreToolUse"][0]
            ])
        );
        init(
            &ctx,
            &InitArgs {
                undo: true,
                ..codex
            },
        );
        assert!(!ctx.cwd.join(CODEX_HOOKS).exists());
    }

    #[test]
    fn codex_hook_edits_tell_the_radar_and_drift_hooks_apart() {
        let mut m = Map::new();
        assert_eq!(add_codex_hooks(&mut m), Ok(true));
        assert_eq!(add_codex_hooks(&mut m), Ok(false));
        assert!(has_claude_hook(&m) && has_dupes_hook(&m));
        assert!(remove_hook(&mut m, "PreToolUse", HOOK_MARK));
        assert!(
            has_dupes_hook(&m),
            "removing the radar keeps the drift hook"
        );
        assert_eq!(add_codex_hooks(&mut m), Ok(true));
        assert_eq!(remove_codex_hooks(&mut m), Ok(true));
        assert!(m.is_empty(), "{m:?}");
        assert_eq!(remove_codex_hooks(&mut m), Ok(false));
        let mut bad = json!({ "hooks": { "PreToolUse": {} } })
            .as_object()
            .unwrap()
            .clone();
        assert!(add_codex_hooks(&mut bad).is_err());
    }

    /// yonk-umd4: Grok Build gets `.grok/hooks/yonk-dupes.json` (the drift
    /// radar), byte for byte its `integrations/` copy; a dry run writes
    /// nothing; undo removes it and keeps the team's own hook files.
    #[test]
    fn grok_build_drift_hook_installs_and_undo_removes_it() {
        let grok = InitArgs {
            harnesses: vec![Harness::GrokBuild],
            ..InitArgs::default()
        };
        let (_tmp, ctx) = sandbox();
        let dry = init(
            &ctx,
            &InitArgs {
                dry_run: true,
                harnesses: vec![Harness::GrokBuild],
                ..InitArgs::default()
            },
        );
        assert!(!ctx.cwd.join(GROK_DUPES_HOOKS).exists());
        assert!(actions(&dry).contains(&(
            "grok-build".into(),
            GROK_DUPES_HOOKS.into(),
            "created".into()
        )));
        let r = init(&ctx, &grok);
        assert!(actions(&r).contains(&(
            "grok-build".into(),
            GROK_DUPES_HOOKS.into(),
            "created".into()
        )));
        assert_eq!(
            read(&ctx, GROK_DUPES_HOOKS).unwrap(),
            include_str!("../../../integrations/grok-build/hooks/dupes.json")
        );
        assert!(r["notes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|n| n.as_str().unwrap().contains("additionalContext")));
        assert_idempotent(&ctx, &grok);

        // A hand-edited copy is Yonk's file: brought back in line, then removed.
        write(&ctx, GROK_DUPES_HOOKS, "{}\n");
        write(&ctx, ".grok/hooks/team.json", "{\"hooks\": {}}\n");
        let r = init(&ctx, &grok);
        assert!(actions(&r).contains(&(
            "grok-build".into(),
            GROK_DUPES_HOOKS.into(),
            "updated".into()
        )));
        init(&ctx, &InitArgs { undo: true, ..grok });
        assert!(!ctx.cwd.join(GROK_DUPES_HOOKS).exists());
        assert!(ctx.cwd.join(".grok/hooks/team.json").exists());
    }

    #[test]
    fn unparsable_codex_hooks_file_is_skipped() {
        let (_tmp, ctx) = sandbox();
        write(&ctx, CODEX_HOOKS, "{\"hooks\": []}\n");
        let r = init(
            &ctx,
            &InitArgs {
                harnesses: vec![Harness::Codex],
                ..InitArgs::default()
            },
        );
        assert_eq!(read(&ctx, CODEX_HOOKS).unwrap(), "{\"hooks\": []}\n");
        assert!(skipped_whats(&r, "codex").contains(&"hook".to_owned()));
    }

    #[test]
    fn outside_a_repo_is_an_error_not_a_panic() {
        let (tmp, mut ctx) = sandbox();
        ctx.cwd = tmp.0.join("home");
        let err = execute(&agent(), &ctx).unwrap_err();
        assert!(err.to_string().contains("not inside a git repository"));
    }

    /// Repo files whose command table is generated, and the prose template in
    /// `assets/` (with an empty table) that the whole file is generated from.
    /// `None`: the file holds its own prose and only its table is generated.
    const GENERATED: &[(&str, Option<&str>)] = &[
        (
            "integrations/claude-code/skills/yonk/reference.md",
            Some("reference.md"),
        ),
        (
            "integrations/claude-plugin/skills/yonk/reference.md",
            Some("reference.md"),
        ),
        ("integrations/grok-build/yonk.md", None),
        ("llms.txt", None),
        ("llms-full.txt", None),
    ];

    /// Always-loaded instruction files: no command table, installed as they
    /// are, so `assets/` holds an exact copy (and `agent_docs` keeps it so).
    const COPIED: &[(&str, &str)] = &[
        ("integrations/hooks/yonk-headsup.py", "yonk-headsup.py"),
        ("integrations/codex/AGENTS.snippet.md", "AGENTS.snippet.md"),
        ("integrations/cursor/rules/yonk.mdc", "yonk.mdc"),
        ("integrations/opencode/yonk.md", "yonk.md"),
        (
            "integrations/claude-code/hooks/yonk-radar.py",
            "yonk-radar.py",
        ),
    ];

    /// Snippets for always-loaded files (`AGENTS.md`, `GEMINI.md`) with no copy
    /// in `assets/`: lean too, no command table. The first is copy-paste only;
    /// `yonk init` installs the second from [`GEMINI_SNIPPET`].
    const COPY_PASTE: &[&str] = &[
        "integrations/agents-md/AGENTS.snippet.md",
        "integrations/gemini-cli/GEMINI.snippet.md",
    ];

    fn repo_file(rel: &str) -> PathBuf {
        crate::test_support::manifest_dir().join("../..").join(rel)
    }

    fn asset_file(name: &str) -> PathBuf {
        crate::test_support::manifest_dir()
            .join("assets")
            .join(name)
    }

    /// `text` split into (outside the table, the table's lines sorted). Two
    /// branches that each add a command append a row at the same place; git
    /// merges the files that carry a table with `merge=union`
    /// (`.gitattributes`), which may leave the rows out of CLI order, so
    /// order is not drift. A row that union brought back or doubled is:
    /// duplicates are kept, and [`repaired`] fixes them.
    fn table_parts(text: &str) -> Option<(String, Vec<&str>)> {
        let (s, e) = table_span(text)?;
        let mut rows: Vec<&str> = text[s..e].lines().collect();
        rows.sort_unstable();
        Some((format!("{}{}", &text[..s], &text[e..]), rows))
    }

    /// Exactly one well-formed marker pair and no conflict markers: the only
    /// shape in which a table can be replaced without guessing.
    fn one_table(text: &str) -> bool {
        let count = |marker: &str| text.lines().filter(|l| l.trim_end() == marker).count();
        count(COMMANDS_BEGIN) == 1
            && count(COMMANDS_END) == 1
            && table_span(text).is_some()
            && !text
                .lines()
                .any(|l| l.starts_with("<<<<<<< ") || l.starts_with(">>>>>>> "))
    }

    /// What to write over `have` when only the rows of its table are wrong,
    /// as after a union merge that brought back a row main had changed or
    /// removed. `None` when there is nothing to fix, or when anything outside
    /// the table differs too: that needs a person.
    fn repaired(have: &str, want: &str) -> Option<String> {
        if !one_table(have) || !one_table(want) {
            return None;
        }
        let (have_text, have_rows) = table_parts(have)?;
        let (want_text, want_rows) = table_parts(want)?;
        (have_text == want_text && have_rows != want_rows).then(|| want.to_owned())
    }

    /// Whether the value of the `CI` variable means this is a CI run.
    fn is_ci(v: Option<&std::ffi::OsStr>) -> bool {
        v.is_some_and(|v| {
            !(v.is_empty() || v == "0" || v.to_string_lossy().eq_ignore_ascii_case("false"))
        })
    }

    /// Every generated table matches the CLI, the skill references match their
    /// template in `assets/`, and the other `assets/` files match
    /// `integrations/`. With `UPDATE_AGENT_DOCS=1` it rewrites the outputs
    /// instead: the one command to run after adding, renaming or describing a
    /// subcommand, or after editing `assets/reference.md` or an installed file
    /// under `integrations/` (see [`assets`] for which side is the source).
    ///
    /// Without it, a file whose table alone is wrong (see [`repaired`]) is
    /// rewritten too, except in CI, but the test still fails: passing would
    /// let the stale committed file be pushed. Other drift is only reported,
    /// because the test can't tell which copy is right.
    #[test]
    fn agent_docs() {
        let update = std::env::var_os("UPDATE_AGENT_DOCS").is_some();
        let ci = is_ci(std::env::var_os("CI").as_deref());
        // Before anything is written, so no rewrite goes unreported.
        // Only the sources: a file with a template is rewritten whole.
        for (rel, template) in GENERATED {
            let (source, path) = match template {
                Some(name) => (format!("crates/yonk/assets/{name}"), asset_file(name)),
                None => (rel.to_string(), repo_file(rel)),
            };
            let text = std::fs::read_to_string(path).unwrap();
            assert!(
                one_table(&text),
                "{source}: needs exactly one {COMMANDS_BEGIN} ... {COMMANDS_END} block and no \
                 conflict markers; fix it by hand"
            );
            assert!(
                template.is_none() || table_span(&text).is_some_and(|(s, e)| s == e),
                "{source}: its command table must stay empty; delete the rows between the markers"
            );
        }
        let table = command_table();
        let mut drift = Vec::new();
        let mut fixed = Vec::new();
        let mut check = |label: String, path: PathBuf, want: String, rows_only: bool| {
            let have = std::fs::read_to_string(&path).unwrap_or_default();
            if have == want {
                return;
            }
            if update {
                // Also puts reordered rows back in CLI order.
                std::fs::write(&path, &want).unwrap();
                return;
            }
            if rows_only {
                let parts = table_parts(&have);
                if parts.is_some() && parts == table_parts(&want) {
                    return;
                }
                if !ci {
                    if let Some(text) = repaired(&have, &want) {
                        if std::fs::write(&path, text).is_ok() {
                            fixed.push(label);
                            return;
                        }
                    }
                }
            }
            drift.push(label);
        };
        let skill =
            std::fs::read_to_string(repo_file("integrations/claude-code/skills/yonk/SKILL.md"))
                .unwrap();
        let plugin = "integrations/claude-plugin/skills/yonk/SKILL.md";
        check(plugin.into(), repo_file(plugin), skill.clone(), false);
        check(
            "crates/yonk/assets/SKILL.md".into(),
            asset_file("SKILL.md"),
            skill,
            false,
        );
        for (rel, template) in GENERATED {
            let (label, source) = match template {
                Some(name) => (
                    format!("{rel} (prose comes from crates/yonk/assets/{name}; edit it there)"),
                    asset_file(name),
                ),
                None => (rel.to_string(), repo_file(rel)),
            };
            let text = std::fs::read_to_string(source).unwrap();
            let filled = fill_table(&text, &table)
                .unwrap_or_else(|| panic!("{rel}: no {COMMANDS_BEGIN} ... {COMMANDS_END} block"));
            check(label, repo_file(rel), filled, true);
        }
        for (rel, name) in COPIED {
            check(
                format!("crates/yonk/assets/{name}"),
                asset_file(name),
                std::fs::read_to_string(repo_file(rel)).unwrap(),
                false,
            );
        }
        let mut report = String::new();
        if !fixed.is_empty() {
            report.push_str(&format!(
                "regenerated the command tables in {fixed:?}: they did not match the CLI, \
                 probably after a union merge.\nCheck `git diff`, commit the files and rerun.\n"
            ));
        }
        if !drift.is_empty() {
            report.push_str(&format!(
                "generated agent docs are out of date: {drift:?}\nRegenerate them with:\n  {REGENERATE}\n"
            ));
        }
        assert!(fixed.is_empty() && drift.is_empty(), "{report}");
    }

    /// A doc with a command table holding `rows`.
    fn table_doc(rows: &[&str]) -> String {
        let rows: String = rows.iter().map(|r| format!("| {r} |\n")).collect();
        format!("intro\n{COMMANDS_BEGIN}\n{rows}{COMMANDS_END}\noutro\n")
    }

    #[test]
    fn union_merge_leftovers_are_repaired() {
        // (case, base, ours, theirs, the row union brings back, the CLI's rows)
        type Rows = &'static [&'static str];
        let cases: &[(&str, Rows, Rows, Rows, &str, Rows)] = &[
            (
                "main changed a row beside the added one",
                &["a", "b old", "z"],
                &["a", "b new", "z"],
                &["a", "b old", "c", "z"],
                "| b old |",
                &["a", "b new", "c", "z"],
            ),
            (
                "main removed a row beside the added one",
                &["a", "b old", "z"],
                &["a", "z"],
                &["a", "b old", "c", "z"],
                "| b old |",
                &["a", "c", "z"],
            ),
        ];
        for (case, base, ours, theirs, back, cli) in cases {
            let (_tmp, ctx) = sandbox();
            write(&ctx, "base", &table_doc(base));
            write(&ctx, "ours", &table_doc(ours));
            write(&ctx, "theirs", &table_doc(theirs));
            // In place: `git_ok` trims what git prints.
            ctx.git_ok(&["merge-file", "--union", "ours", "base", "theirs"])
                .unwrap();
            let merged = read(&ctx, "ours").unwrap();
            assert!(merged.lines().any(|l| l == *back), "{case}: {merged}");
            let want = table_doc(cli);
            assert_eq!(repaired(&merged, &want), Some(want), "{case}");
        }
    }

    /// Union keeps both versions of a sentence that two branches edited. In a
    /// file with a template that is harmless: the template is merged as text,
    /// so the edits conflict there, and the file is rewritten from it.
    #[test]
    fn union_doubled_prose_is_regenerated_from_the_template() {
        let doc = |prose: &str, rows: &[&str]| table_doc(rows).replace("intro", prose);
        let (_tmp, ctx) = sandbox();
        write(&ctx, "base", &doc("old", &["a"]));
        write(&ctx, "ours", &doc("mine", &["a", "b"]));
        write(&ctx, "theirs", &doc("yours", &["a", "c"]));
        ctx.git_ok(&["merge-file", "--union", "ours", "base", "theirs"])
            .unwrap();
        let merged = read(&ctx, "ours").unwrap();
        for prose in ["mine", "yours"] {
            assert!(merged.lines().any(|l| l == prose), "{merged}");
        }
        let want = doc("both", &["a", "b", "c"]);
        // Reported as drift, never quietly rewritten without UPDATE.
        assert_eq!(repaired(&merged, &want), None);

        write(&ctx, "t-base", &doc("old", &[]));
        write(&ctx, "t-ours", &doc("mine", &[]));
        write(&ctx, "t-theirs", &doc("yours", &[]));
        assert!(ctx
            .git_ok(&["merge-file", "t-ours", "t-base", "t-theirs"])
            .is_err());
        let conflicted = read(&ctx, "t-ours").unwrap();
        assert!(conflicted.contains("<<<<<<< "), "{conflicted}");
        // `agent_docs` refuses to generate from it until a person resolves it.
        assert!(!one_table(&conflicted));
        let resolved = doc("both", &[]);
        assert_eq!(fill_table(&resolved, "| a |\n| b |\n| c |\n"), Some(want));
    }

    #[test]
    fn repaired_table() {
        let want = table_doc(&["a", "b"]);
        let cases: &[(&str, String, bool)] = &[
            ("equal", want.clone(), false),
            ("reordered only", table_doc(&["b", "a"]), false),
            ("stale row", table_doc(&["a", "b old", "b"]), true),
            ("duplicate row", table_doc(&["a", "b", "b"]), true),
            ("missing row", table_doc(&["a"]), true),
            (
                "prose differs too",
                table_doc(&["a"]).replace("outro", "outro 2"),
                false,
            ),
            ("no markers", "intro\noutro\n".to_owned(), false),
            (
                "end before begin",
                format!("intro\n{COMMANDS_END}\n{COMMANDS_BEGIN}\noutro\n"),
                false,
            ),
            ("two pairs", table_doc(&["a"]).repeat(2), false),
            (
                "doubled begin",
                table_doc(&["a"]).replace("| a |", COMMANDS_BEGIN),
                false,
            ),
            (
                "conflict markers",
                table_doc(&["a"]).replace("| a |", "<<<<<<< ours\n| a |\n=======\n>>>>>>> theirs"),
                false,
            ),
        ];
        for (case, have, fixes) in cases {
            let expected = fixes.then(|| want.clone());
            assert_eq!(repaired(have, &want), expected, "{case}");
        }
        // Nor is a broken text ever the one written.
        let two = want.repeat(2);
        assert_eq!(repaired(&table_doc(&["a"]), &two), None);
    }

    #[test]
    fn is_ci_table() {
        for (value, want) in [
            (None, false),
            (Some(""), false),
            (Some("0"), false),
            (Some("false"), false),
            (Some("FALSE"), false),
            (Some("1"), true),
            (Some("true"), true),
        ] {
            assert_eq!(is_ci(value.map(std::ffi::OsStr::new)), want, "{value:?}");
        }
    }

    #[test]
    fn embedded_assets_are_the_files_in_assets_dir() {
        for (embedded, name) in [
            (assets::HEADSUP, "yonk-headsup.py"),
            (assets::HOOK_SCRIPT, "yonk-radar.py"),
            (assets::SKILL, "SKILL.md"),
            (assets::SKILL_REFERENCE, "reference.md"),
            (assets::CODEX_SNIPPET, "AGENTS.snippet.md"),
            (assets::CURSOR_RULE, "yonk.mdc"),
            (assets::OPENCODE_INSTRUCTIONS, "yonk.md"),
        ] {
            if name == "SKILL.md" {
                assert!(table_span(embedded).is_none());
            } else if name == "reference.md" {
                assert_eq!(
                    table_span(embedded).map(|(s, e)| s == e),
                    Some(true),
                    "{name}"
                );
            }
            // A stale build would install old text; `cargo test` rebuilds.
            assert_eq!(
                embedded,
                std::fs::read_to_string(asset_file(name)).unwrap(),
                "{name}"
            );
        }
    }

    #[test]
    fn command_table_lists_every_visible_subcommand_once() {
        use clap::CommandFactory;
        let table = command_table();
        let mut lines = table.lines();
        assert_eq!(lines.next(), Some("| Command | Use |"));
        assert_eq!(lines.next(), Some("|---|---|"));
        let rows: Vec<&str> = lines.collect();
        let names: Vec<String> = crate::Cli::command()
            .get_subcommands()
            .map(|s| s.get_name().to_owned())
            .collect();
        assert_eq!(rows.len(), names.len());
        for (row, name) in rows.iter().zip(&names) {
            assert!(row.starts_with(&format!("| `yonk {name}` | ")), "{row}");
            assert!(row.ends_with(" |"), "{row}");
            assert_eq!(row.matches(" | ").count(), 1, "unescaped pipe: {row}");
        }
        let claim = rows.iter().find(|r| r.contains("`yonk claim`")).unwrap();
        assert!(claim.contains("Flags: `--release`, `--ttl`"), "{claim}");
        // A flag the description already names is not repeated.
        let stats = rows.iter().find(|r| r.contains("`yonk stats`")).unwrap();
        assert_eq!(stats.matches("`--badge`").count(), 1, "{stats}");
        let orient = rows.iter().find(|r| r.contains("`yonk orient`")).unwrap();
        assert!(orient.contains("Flags: `--from-hook`."), "{orient}");
    }

    #[test]
    fn fill_table_table() {
        let b = COMMANDS_BEGIN;
        let e = COMMANDS_END;
        let cases: &[(String, Option<String>)] = &[
            (
                format!("a\n{b}\n{e}\nz\n"),
                Some(format!("a\n{b}\nT\n{e}\nz\n")),
            ),
            (
                format!("a\n{b}\nold\nrows\n{e}\n"),
                Some(format!("a\n{b}\nT\n{e}\n")),
            ),
            (
                format!("{b}\r\nold\r\n{e}\r\n"),
                Some(format!("{b}\r\nT\n{e}\r\n")),
            ),
            (format!("a\n{b}\nno end\n"), None),
            (format!("{e}\n{b}\n"), None),
            ("plain\n".to_owned(), None),
        ];
        for (text, want) in cases {
            assert_eq!(fill_table(text, "T\n").as_ref(), want.as_ref(), "{text:?}");
        }
        // Rows are compared as a set: a union merge may reorder them.
        let x = format!("p\n{b}\n| a |\n| b |\n{e}\n");
        let y = format!("p\n{b}\n| b |\n| a |\n{e}\n");
        assert_eq!(table_parts(&x), table_parts(&y));
        let dup = format!("p\n{b}\n| a |\n| a |\n{e}\n");
        assert_ne!(table_parts(&x), table_parts(&dup));
    }

    #[test]
    fn skill_is_lean() {
        let skill = assets::SKILL;
        assert!(skill.len() <= 3_000);
        let (front, _) = skill
            .strip_prefix("---\n")
            .unwrap()
            .split_once("\n---\n")
            .unwrap();
        let description = front
            .lines()
            .find_map(|line| line.strip_prefix("description: "))
            .unwrap();
        assert!((1..=250).contains(&description.chars().count()));
        assert!(skill.contains("](reference.md)"));
    }

    #[test]
    fn installed_skill_reference_carries_the_filled_table() {
        let out = render(assets::SKILL_REFERENCE);
        assert!(out.contains("| `yonk claim` | "));
        assert!(out.contains("| `yonk who` | "));

        let (_tmp, ctx) = sandbox();
        let args = InitArgs {
            harnesses: vec![Harness::ClaudeCode],
            ..agent()
        };
        init(&ctx, &args);
        let installed = read(&ctx, ".claude/skills/yonk/reference.md").unwrap();
        assert!(installed.contains(&command_table()), "{installed}");
    }

    /// Codex, Cursor and OpenCode load their instruction file in every
    /// session, next to the MCP `tools/list`; the file must leave room for
    /// that list under the 4,000-byte per-session cap (yonk-8y2d). It has no
    /// command table (that alone is about 8 KB) and names the commands an
    /// agent reaches for, then points at `yonk capabilities --json`.
    #[test]
    fn always_loaded_instructions_fit_the_per_session_cap() {
        assert_eq!(
            INSTRUCTIONS_BUDGET + 3_000,
            crate::bench::footprint::CAP_BYTES,
            "the instructions budget is the cap less the tools/list budget"
        );
        for h in [
            Harness::Codex,
            Harness::Cursor,
            Harness::Opencode,
            Harness::GeminiCli,
        ] {
            let (_tmp, ctx) = sandbox();
            let args = InitArgs {
                harnesses: vec![h],
                ..agent()
            };
            let r = init(&ctx, &args);
            let installed: Vec<String> = r["changes"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|c| c["what"] == "instructions")
                .map(|c| c["path"].as_str().unwrap().to_owned())
                .collect();
            assert_eq!(installed.len(), 1, "{h}: {r:#}");
            let text = read(&ctx, &installed[0]).unwrap();
            assert!(
                text.len() <= INSTRUCTIONS_BUDGET,
                "{h}: {} is {} bytes, over the {INSTRUCTIONS_BUDGET}-byte budget",
                installed[0],
                text.len()
            );
            assert!(table_span(&text).is_none(), "{h}: no command table");
            for needle in LEAN_NEEDLES {
                assert!(text.contains(needle), "{h}: {needle} missing");
            }
        }
    }

    /// What every always-loaded snippet names (yonk-dff.29.2): the commands
    /// an agent reaches for, and the way to everything else.
    const LEAN_NEEDLES: &[&str] = &[
        "`yonk orient`",
        "`yonk conflicts`",
        "`yonk resolve`",
        "`yonk show ",
        "`yonk edit ",
        "`yonk run ",
        "`yonk capabilities --json`",
    ];

    /// Every always-loaded snippet, installed or copy-paste, is at most
    /// [`LEAN_SNIPPET_MAX`] bytes, has no command table, says what the hooks
    /// do, and names the core commands.
    #[test]
    fn lean_snippets_fit_in_1200_bytes_and_name_the_core_commands() {
        let mut texts: Vec<(String, String)> = COPIED
            .iter()
            .filter(|(_, name)| !name.ends_with(".py"))
            .map(|(rel, _)| rel)
            .chain(COPY_PASTE)
            .map(|rel| {
                (
                    rel.to_string(),
                    std::fs::read_to_string(repo_file(rel)).unwrap(),
                )
            })
            .collect();
        texts.push(("assets: codex".into(), assets::CODEX_SNIPPET.into()));
        texts.push(("assets: cursor".into(), assets::CURSOR_RULE.into()));
        texts.push((
            "assets: opencode".into(),
            assets::OPENCODE_INSTRUCTIONS.into(),
        ));
        assert_eq!(texts.len(), 8);
        for (label, text) in &texts {
            assert!(
                text.len() <= LEAN_SNIPPET_MAX,
                "{label}: {} bytes > {LEAN_SNIPPET_MAX}",
                text.len()
            );
            for needle in LEAN_NEEDLES {
                assert!(text.contains(needle), "{label} lacks {needle}");
            }
            assert!(table_span(text).is_none(), "{label} has a command table");
            assert!(text.contains("hook"), "{label} does not say what hooks do");
        }
        // The AGENTS.md / GEMINI.md blocks are replaceable in place.
        for rel in COPY_PASTE
            .iter()
            .chain(["integrations/codex/AGENTS.snippet.md"].iter())
        {
            let text = std::fs::read_to_string(repo_file(rel)).unwrap();
            assert_eq!(snippet_span(&text), Some((0, text.len())), "{rel}");
        }
    }

    /// `merge=union` in `.gitattributes` is only for the files that carry a
    /// command table, where two branches that each add a row keep both. On
    /// any other file union silently concatenates the two versions, a false
    /// clean merge (bead yonk-ju8e), so the lean snippets must stay on
    /// git's normal text merge and conflict instead.
    #[test]
    fn union_merge_only_on_files_with_a_command_table() {
        let gitattributes = std::fs::read_to_string(repo_file(".gitattributes")).unwrap();
        // The paths on a `merge=union` line. No globs here, so compare
        // paths exactly.
        let union: Vec<&str> = gitattributes
            .lines()
            .filter_map(|line| {
                let t = line.trim();
                if t.is_empty() || t.starts_with('#') {
                    return None;
                }
                let mut tokens = t.split_whitespace();
                let path = tokens.next()?;
                tokens.any(|a| a == "merge=union").then_some(path)
            })
            .collect();
        for &path in &union {
            let text =
                std::fs::read_to_string(repo_file(path)).unwrap_or_else(|e| panic!("{path}: {e}"));
            assert!(
                table_span(&text).is_some(),
                "{path} is on merge=union but has no command table"
            );
        }
        // The lean snippets (the list the byte-cap test builds) have no
        // table: two edits must conflict, not concatenate.
        let lean: Vec<&str> = COPIED
            .iter()
            .filter(|(_, name)| !name.ends_with(".py"))
            .map(|(rel, _)| *rel)
            .chain(COPY_PASTE.iter().copied())
            .collect();
        for rel in &lean {
            assert!(
                !union.contains(rel),
                "{rel} has no command table and must not be on merge=union"
            );
        }
        // The files that carry a table keep the protection.
        for &(rel, _) in GENERATED {
            assert!(
                union.contains(&rel),
                "{rel} has a command table and belongs on merge=union"
            );
        }
        // Prose is safe from union: it lives in a template that git merges as
        // text, or the comment names the file as one that can't be split.
        for &(rel, template) in GENERATED {
            let Some(name) = template else {
                assert!(
                    gitattributes
                        .lines()
                        .filter(|l| l.starts_with('#'))
                        .flat_map(str::split_whitespace)
                        .any(|w| w.trim_end_matches([',', '.', ':']) == rel),
                    "{rel} holds prose: say in .gitattributes why it can't be split"
                );
                continue;
            };
            let path = format!("crates/yonk/assets/{name}");
            assert!(!union.contains(&path.as_str()), "{path} holds prose");
            let text = std::fs::read_to_string(asset_file(name)).unwrap();
            assert!(
                table_span(&text).is_some_and(|(s, e)| s == e),
                "{path}: its command table must stay empty"
            );
        }
    }

    #[test]
    fn assets_match_integrations() {
        let settings: Value = serde_json::from_str(include_str!(
            "../../../integrations/claude-code/hooks/settings.json"
        ))
        .unwrap();
        assert_eq!(settings["hooks"]["PreToolUse"][0], claude_hook_group());
        let autoclaim: Value = serde_json::from_str(include_str!(
            "../../../integrations/claude-code/hooks/autoclaim.json"
        ))
        .unwrap();
        assert_eq!(
            autoclaim["hooks"]["PostToolUse"],
            json!([autoclaim_hook_group()])
        );
        let dupes: Value = serde_json::from_str(include_str!(
            "../../../integrations/claude-code/hooks/dupes.json"
        ))
        .unwrap();
        assert_eq!(dupes["hooks"]["PreToolUse"], json!([dupes_hook_group()]));
        let codex: Value =
            serde_json::from_str(include_str!("../../../integrations/codex/hooks/hooks.json"))
                .unwrap();
        assert_eq!(codex["hooks"]["PreToolUse"], json!([codex_hook_group()]));
        let codex_dupes: Value =
            serde_json::from_str(include_str!("../../../integrations/codex/hooks/dupes.json"))
                .unwrap();
        assert_eq!(
            codex_dupes["hooks"]["PreToolUse"],
            json!([codex_dupes_hook_group()])
        );
        // Installed byte for byte, so the files match their integrations copies.
        let grok = include_str!("../../../integrations/grok-build/hooks/yonk.json");
        assert_eq!(grok, pretty(&grok_hook_config()).unwrap());
        let grok_dupes = include_str!("../../../integrations/grok-build/hooks/dupes.json");
        assert_eq!(grok_dupes, pretty(&grok_dupes_hook_config()).unwrap());
        let cursor: Value =
            serde_json::from_str(include_str!("../../../integrations/cursor/mcp.json")).unwrap();
        assert_eq!(cursor["mcpServers"]["yonk"], yonk_mcp_server());
        let oc: Value =
            serde_json::from_str(include_str!("../../../integrations/opencode/opencode.json"))
                .unwrap();
        assert_eq!(oc["instructions"], json!([OPENCODE_INSTRUCTIONS]));
        assert_eq!(oc["$schema"], OPENCODE_SCHEMA);
        assert_eq!(
            oc["mcp"]["yonk"],
            json!({ "type": "local", "command": ["yonk", "mcp"], "enabled": true })
        );
    }

    /// Bead yonk-l5ep: the orient session-start hook groups `--orient-hook`
    /// installs are the shipped `integrations/*/hooks/orient.json` configs.
    #[test]
    fn orient_hook_groups_match_integrations() {
        let claude: Value = serde_json::from_str(include_str!(
            "../../../integrations/claude-code/hooks/orient.json"
        ))
        .unwrap();
        assert_eq!(
            claude["hooks"]["SessionStart"],
            json!([orient_hook_group()])
        );
        let codex: Value = serde_json::from_str(include_str!(
            "../../../integrations/codex/hooks/orient.json"
        ))
        .unwrap();
        assert_eq!(
            codex["hooks"]["SessionStart"],
            json!([codex_orient_hook_group()])
        );
        // Whole files: copied into a project that has none, they must load.
        let cursor: Value = serde_json::from_str(include_str!(
            "../../../integrations/cursor/hooks/orient.json"
        ))
        .unwrap();
        assert_eq!(
            cursor,
            json!({ "version": 1, "hooks": { CURSOR_ORIENT_EVENT: [cursor_orient_entry()] } })
        );
        let gemini: Value = serde_json::from_str(include_str!(
            "../../../integrations/gemini-cli/hooks/orient.json"
        ))
        .unwrap();
        assert_eq!(
            gemini,
            json!({ "hooks": { "SessionStart": [gemini_orient_hook_group()] } })
        );
    }

    fn orient_args(harnesses: &[Harness]) -> InitArgs {
        InitArgs {
            orient_hook: true,
            harnesses: harnesses.to_vec(),
            ..InitArgs::default()
        }
    }

    fn undo_all() -> InitArgs {
        InitArgs {
            agent: true,
            undo: true,
            ..InitArgs::default()
        }
    }

    /// Without `--orient-hook`, `yonk init --agent` leaves `SessionStart`
    /// alone: the hook adds context to every session, so it is opt-in.
    #[test]
    fn orient_hook_is_opt_in() {
        let (_tmp, ctx) = sandbox();
        let r = init(
            &ctx,
            &InitArgs {
                harnesses: vec![Harness::ClaudeCode, Harness::Codex],
                ..InitArgs::default()
            },
        );
        assert_eq!(r["orient_hook"], false);
        assert!(!has_orient_hook(
            json_of(&ctx, CLAUDE_SETTINGS).as_object().unwrap()
        ));
        assert!(!has_orient_hook(
            json_of(&ctx, CODEX_HOOKS).as_object().unwrap()
        ));
        // A later run with the flag adds just the orient hook.
        let r = init(&ctx, &orient_args(&[Harness::ClaudeCode, Harness::Codex]));
        assert_eq!(r["orient_hook"], true);
        let changed: Vec<_> = actions(&r)
            .into_iter()
            .filter(|(_, _, a)| a != "unchanged")
            .collect();
        assert_eq!(
            changed,
            vec![
                (
                    "claude-code".into(),
                    CLAUDE_SETTINGS.into(),
                    "updated".into()
                ),
                ("codex".into(), CODEX_HOOKS.into(), "updated".into()),
            ]
        );
        assert_idempotent(&ctx, &orient_args(&[Harness::ClaudeCode, Harness::Codex]));
        // Rerunning without the flag keeps the hook the user opted into.
        assert_idempotent(
            &ctx,
            &InitArgs {
                harnesses: vec![Harness::ClaudeCode, Harness::Codex],
                ..InitArgs::default()
            },
        );
    }

    /// `--orient-hook` installs the `SessionStart` hook for Claude Code and
    /// Codex next to the user's own session-start hooks, and undo (with or
    /// without the flag) removes only Yonk's.
    #[test]
    fn orient_hook_installs_next_to_user_hooks_and_undo_removes_it() {
        let (_tmp, ctx) = sandbox();
        let theirs = json!({ "hooks": { "SessionStart": [
            { "matcher": "startup", "hooks": [{ "type": "command", "command": "cat NOTES.md" }] }
        ] } });
        write(&ctx, CLAUDE_SETTINGS, &theirs.to_string());
        write(&ctx, CODEX_HOOKS, &theirs.to_string());
        let args = orient_args(&[Harness::ClaudeCode, Harness::Codex]);
        let r = init(&ctx, &args);
        assert_eq!(r["orient_hook"], true);
        assert_eq!(
            json_of(&ctx, CLAUDE_SETTINGS)["hooks"]["SessionStart"],
            json!([theirs["hooks"]["SessionStart"][0], orient_hook_group()])
        );
        assert_eq!(
            json_of(&ctx, CODEX_HOOKS)["hooks"]["SessionStart"],
            json!([
                theirs["hooks"]["SessionStart"][0],
                codex_orient_hook_group()
            ])
        );
        // The undo command needs no flag: undo removes the hook either way.
        assert_eq!(
            r["undo"],
            "yonk init --agent --undo --harness claude-code --harness codex"
        );
        assert_idempotent(&ctx, &args);

        init(&ctx, &undo_all());
        assert_eq!(json_of(&ctx, CLAUDE_SETTINGS), theirs);
        assert_eq!(json_of(&ctx, CODEX_HOOKS), theirs);

        // Into fresh files; undo then deletes what init created.
        let (_tmp, ctx) = sandbox();
        init(&ctx, &args);
        assert_eq!(
            json_of(&ctx, CLAUDE_SETTINGS)["hooks"]["SessionStart"],
            json!([orient_hook_group()])
        );
        let r = init(
            &ctx,
            &InitArgs {
                undo: true,
                ..orient_args(&[Harness::ClaudeCode, Harness::Codex])
            },
        );
        assert!(r.get("orient_hook").is_none(), "{r:#}");
        assert_eq!(
            r["undo"],
            "yonk init --agent --orient-hook --harness claude-code --harness codex"
        );
        assert!(!ctx.cwd.join(CLAUDE_SETTINGS).exists());
        assert!(!ctx.cwd.join(CODEX_HOOKS).exists());
    }

    /// `--orient-hook` implies `--agent`; harnesses with no shipped
    /// session-start config report the step as skipped, with the reason.
    #[test]
    fn orient_hook_implies_agent_and_skips_other_harnesses() {
        let (_tmp, ctx) = sandbox();
        write(&ctx, "CLAUDE.md", "# notes\n");
        write(&ctx, ".cursor/rules/keep.mdc", "x\n");
        write(&ctx, "opencode.json", "{}\n");
        write(&ctx, ".grok/keep", "x\n");
        let r = init(&ctx, &orient_args(&[]));
        let names: Vec<_> = r["harnesses"]
            .as_array()
            .unwrap()
            .iter()
            .map(|h| h["name"].as_str().unwrap().to_owned())
            .collect();
        assert_eq!(names, ["claude-code", "cursor", "opencode", "grok-build"]);
        assert!(has_orient_hook(
            json_of(&ctx, CLAUDE_SETTINGS).as_object().unwrap()
        ));
        assert_eq!(
            json_of(&ctx, CURSOR_HOOKS)["hooks"]["sessionStart"],
            json!([cursor_orient_entry()])
        );
        for h in ["claude-code", "cursor"] {
            assert!(!skipped_whats(&r, h).contains(&"orient-hook".to_owned()));
        }
        for h in ["opencode", "grok-build"] {
            assert!(
                skipped_whats(&r, h).contains(&"orient-hook".to_owned()),
                "{h}: {r:#}"
            );
        }
        assert_eq!(r["undo"], "yonk init --agent --undo --harness claude-code --harness cursor --harness opencode --harness grok-build");
        // Without the flag, nothing is skipped for it.
        let r = init(&ctx, &agent());
        for h in ["cursor", "opencode", "grok-build"] {
            assert!(!skipped_whats(&r, h).contains(&"orient-hook".to_owned()));
        }
    }

    /// Cursor's `sessionStart` hook is opt-in, lands after the user's own,
    /// survives a rerun without the flag, and undo restores the file.
    #[test]
    fn cursor_orient_hook_installs_and_undo_removes_it() {
        let (_tmp, ctx) = sandbox();
        let theirs = json!({ "version": 1, "hooks": {
            "sessionStart": [{ "command": "./hello.sh" }],
            "stop": [{ "command": "./bye.sh" }]
        } });
        let original = pretty(&theirs).unwrap();
        write(&ctx, CURSOR_HOOKS, &original);
        let plain = InitArgs {
            harnesses: vec![Harness::Cursor],
            ..InitArgs::default()
        };
        let has_note = |r: &Value| {
            let notes = r["notes"].as_array().unwrap();
            notes.contains(&json!(CURSOR_ORIENT_NOTE))
        };
        let r = init(&ctx, &plain);
        assert!(!has_note(&r), "{r:#}");
        assert_eq!(
            json_of(&ctx, CURSOR_HOOKS)["hooks"]["sessionStart"],
            theirs["hooks"]["sessionStart"]
        );

        let args = orient_args(&[Harness::Cursor]);
        let r = init(&ctx, &args);
        assert!(has_note(&r), "{r:#}");
        assert_eq!(skipped_whats(&r, "cursor"), Vec::<String>::new(), "{r:#}");
        let want = json!([theirs["hooks"]["sessionStart"][0], cursor_orient_entry()]);
        assert_eq!(json_of(&ctx, CURSOR_HOOKS)["hooks"]["sessionStart"], want);
        assert_idempotent(&ctx, &args);
        assert_idempotent(&ctx, &plain);

        init(&ctx, &undo_all());
        assert_eq!(read(&ctx, CURSOR_HOOKS).unwrap(), original);
    }

    /// Into a fresh repository: no `sessionStart` without the flag, a dry run
    /// matches the real one, and undo deletes the file `init` created.
    #[test]
    fn cursor_orient_hook_fresh_file_and_dry_run() {
        let (_tmp, ctx) = sandbox();
        let args = orient_args(&[Harness::Cursor]);
        let before = snapshot(&ctx);
        let dry = init(
            &ctx,
            &InitArgs {
                dry_run: true,
                ..orient_args(&[Harness::Cursor])
            },
        );
        assert_eq!(snapshot(&ctx), before, "dry run wrote files");
        let real = init(&ctx, &args);
        assert_eq!(actions(&dry), actions(&real));
        assert_eq!(dry["notes"], real["notes"]);
        assert_eq!(
            json_of(&ctx, CURSOR_HOOKS)["hooks"]["sessionStart"],
            json!([cursor_orient_entry()])
        );
        init(&ctx, &undo_all());
        assert!(!ctx.cwd.join(CURSOR_HOOKS).exists());

        let (_tmp, ctx) = sandbox();
        init(
            &ctx,
            &InitArgs {
                harnesses: vec![Harness::Cursor],
                ..InitArgs::default()
            },
        );
        let hooks = json_of(&ctx, CURSOR_HOOKS);
        assert!(hooks["hooks"].get("sessionStart").is_none(), "{hooks:#}");
    }

    /// A hand-written `yonk orient` entry is not doubled; a malformed
    /// `sessionStart` or `hooks` leaves the file as it was and is reported.
    #[test]
    fn cursor_orient_hook_respects_what_is_there() {
        let args = orient_args(&[Harness::Cursor]);
        let (_tmp, ctx) = sandbox();
        let by_hand = json!([{ "command": "yonk orient --from-hook cursor" }]);
        let file = json!({ "version": 1, "hooks": { "sessionStart": by_hand } });
        write(&ctx, CURSOR_HOOKS, &file.to_string());
        init(&ctx, &args);
        assert_eq!(
            json_of(&ctx, CURSOR_HOOKS)["hooks"]["sessionStart"],
            by_hand
        );

        for bad in [
            json!({ "version": 1, "hooks": { "sessionStart": {} } }),
            json!({ "version": 1, "hooks": [] }),
        ] {
            let (_tmp, ctx) = sandbox();
            write(&ctx, CURSOR_HOOKS, &bad.to_string());
            let r = init(&ctx, &args);
            assert_eq!(read(&ctx, CURSOR_HOOKS).unwrap(), bad.to_string());
            assert_eq!(skipped_whats(&r, "cursor"), ["hook"], "{r:#}");
        }
    }

    #[test]
    fn orient_hook_help_names_its_harnesses() {
        let cli = <crate::Cli as clap::CommandFactory>::command();
        let init = cli.find_subcommand("init").unwrap();
        let arg = init
            .get_arguments()
            .find(|a| a.get_long() == Some("orient-hook"))
            .unwrap();
        let help = arg.get_help().unwrap().to_string();
        for name in ["Claude Code", "Codex", "Cursor", "Gemini CLI"] {
            assert!(help.contains(name), "{name}: {help}");
        }
    }

    /// The installed command is one this CLI accepts.
    #[test]
    fn cursor_orient_hook_command_parses() {
        let (command, _) = CURSOR_ORIENT_COMMAND.split_once("2>").unwrap();
        let cli = <crate::Cli as clap::Parser>::try_parse_from(command.split_whitespace()).unwrap();
        let crate::Cmd::Orient(args) = cli.command else {
            panic!("not `yonk orient`: {command}");
        };
        assert_eq!(args.from_hook, Some(crate::orient::Hook::Cursor));
    }

    /// The embedded snippet and MCP server are the shipped
    /// `integrations/gemini-cli/` files.
    #[test]
    fn gemini_files_match_integrations() {
        assert_eq!(
            GEMINI_SNIPPET,
            include_str!("../../../integrations/gemini-cli/GEMINI.snippet.md")
        );
        let settings: Value = serde_json::from_str(include_str!(
            "../../../integrations/gemini-cli/settings.json"
        ))
        .unwrap();
        assert_eq!(settings["mcpServers"]["yonk"], yonk_mcp_server());
        let hooks: Value = serde_json::from_str(include_str!(
            "../../../integrations/gemini-cli/hooks/settings.json"
        ))
        .unwrap();
        assert_eq!(
            hooks,
            json!({ "hooks": { "BeforeTool": [gemini_radar_hook_group()] } })
        );
        // The README shows the hook for a manual install.
        let readme = include_str!("../../../integrations/gemini-cli/README.md");
        let shown = readme
            .split("```json\n")
            .skip(1)
            .filter_map(|b| serde_json::from_str::<Value>(b.split("```").next()?).ok())
            .find(|v| v["hooks"].get("SessionStart").is_some())
            .expect("README.md shows the session-start hook");
        assert_eq!(
            shown,
            json!({ "hooks": { "SessionStart": [gemini_orient_hook_group()] } })
        );
    }

    /// Gemini CLI's `SessionStart` hook is opt-in, lands after the user's own,
    /// survives a rerun without the flag, and undo restores both files.
    #[test]
    fn gemini_orient_hook_installs_and_undo_removes_it() {
        let (_tmp, ctx) = sandbox();
        let theirs = json!({
            "theme": "dark",
            "hooks": {
                "SessionStart": [
                    { "matcher": "startup", "hooks": [{ "type": "command", "command": "date" }] }
                ],
                "BeforeTool": [{ "hooks": [{ "type": "command", "command": "lint" }] }]
            }
        });
        let original = pretty(&theirs).unwrap();
        write(&ctx, GEMINI_SETTINGS, &original);
        write(&ctx, GEMINI_INSTRUCTIONS, "# Mine\n");
        let plain = InitArgs {
            harnesses: vec![Harness::GeminiCli],
            ..InitArgs::default()
        };
        let has_note = |r: &Value| {
            let notes = r["notes"].as_array().unwrap();
            notes.contains(&json!(GEMINI_ORIENT_NOTE))
        };
        let r = init(&ctx, &plain);
        assert!(!has_note(&r), "{r:#}");
        let now = json_of(&ctx, GEMINI_SETTINGS);
        assert_eq!(
            now["hooks"]["SessionStart"],
            theirs["hooks"]["SessionStart"]
        );
        // The radar hook lands after the user's own `BeforeTool` hook.
        assert_eq!(
            now["hooks"]["BeforeTool"],
            json!([theirs["hooks"]["BeforeTool"][0], gemini_radar_hook_group()])
        );
        assert_eq!(read(&ctx, GEMINI_HOOK_SCRIPT).unwrap(), assets::HOOK_SCRIPT);

        let args = orient_args(&[Harness::GeminiCli]);
        let r = init(&ctx, &args);
        assert!(has_note(&r), "{r:#}");
        assert_eq!(skipped_whats(&r, "gemini-cli"), ["hook"], "{r:#}");
        let now = json_of(&ctx, GEMINI_SETTINGS);
        assert_eq!(
            now["hooks"]["SessionStart"],
            json!([
                theirs["hooks"]["SessionStart"][0],
                gemini_orient_hook_group()
            ])
        );
        assert_eq!(
            now["hooks"]["BeforeTool"],
            json!([theirs["hooks"]["BeforeTool"][0], gemini_radar_hook_group()])
        );
        assert_eq!(now["mcpServers"]["yonk"], yonk_mcp_server());
        assert_idempotent(&ctx, &args);
        assert_idempotent(&ctx, &plain);

        init(&ctx, &undo_all());
        assert_eq!(read(&ctx, GEMINI_SETTINGS).unwrap(), original);
        assert_eq!(read(&ctx, GEMINI_INSTRUCTIONS).unwrap(), "# Mine\n");
        assert!(read(&ctx, GEMINI_HOOK_SCRIPT).is_none());
    }

    /// Into a fresh repository: a dry run matches the real one, the group has
    /// no `matcher` (Gemini compares it as an exact string) and a timeout in
    /// milliseconds, and undo deletes the files `init` created.
    #[test]
    fn gemini_orient_hook_fresh_file_and_dry_run() {
        let (_tmp, ctx) = sandbox();
        let args = orient_args(&[Harness::GeminiCli]);
        let before = snapshot(&ctx);
        let dry = init(
            &ctx,
            &InitArgs {
                dry_run: true,
                ..orient_args(&[Harness::GeminiCli])
            },
        );
        assert_eq!(snapshot(&ctx), before, "dry run wrote files");
        let real = init(&ctx, &args);
        assert_eq!(actions(&dry), actions(&real));
        for key in ["skipped", "notes"] {
            assert_eq!(dry[key], real[key], "{key}");
        }
        let settings = json_of(&ctx, GEMINI_SETTINGS);
        let group = &settings["hooks"]["SessionStart"][0];
        assert!(group.get("matcher").is_none(), "{settings:#}");
        assert_eq!(group["hooks"][0]["timeout"], 10_000);
        init(&ctx, &undo_all());
        assert_eq!(snapshot(&ctx), before, "undo leaves no files");
        assert!(!ctx.cwd.join(".gemini").exists());

        init(
            &ctx,
            &InitArgs {
                harnesses: vec![Harness::GeminiCli],
                ..InitArgs::default()
            },
        );
        let settings = json_of(&ctx, GEMINI_SETTINGS);
        assert_eq!(
            settings["hooks"],
            json!({ "BeforeTool": [gemini_radar_hook_group()] })
        );
    }

    /// Hand-written Yonk entries are kept, not doubled; settings Yonk cannot
    /// edit stay as they were, byte for byte, and are reported.
    #[test]
    fn gemini_settings_respect_what_is_there() {
        let args = orient_args(&[Harness::GeminiCli]);
        let (_tmp, ctx) = sandbox();
        let by_hand = json!({
            "mcpServers": { "yonk": { "command": "/opt/yonk", "args": ["mcp"] } },
            "hooks": {
                "SessionStart": [
                    { "hooks": [{ "type": "command", "command": "yonk orient --from-hook gemini" }] }
                ],
                "BeforeTool": [
                    { "hooks": [{ "type": "command", "command": "python3 x/yonk-radar.py" }] }
                ]
            }
        })
        .to_string();
        write(&ctx, GEMINI_SETTINGS, &by_hand);
        init(&ctx, &args);
        assert_eq!(read(&ctx, GEMINI_SETTINGS).unwrap(), by_hand);

        for bad in [
            "{ // comment\n \"theme\": \"x\" }\n",
            "[1, 2]\n",
            "{\"mcpServers\": 3}\n",
            "{\"hooks\": []}\n",
            "{\"hooks\": {\"SessionStart\": {}}}\n",
            "{\"hooks\": {\"BeforeTool\": {}}}\n",
        ] {
            let (_tmp, ctx) = sandbox();
            write(&ctx, GEMINI_SETTINGS, bad);
            let r = init(&ctx, &args);
            assert_eq!(read(&ctx, GEMINI_SETTINGS).unwrap(), bad);
            assert_eq!(skipped_whats(&r, "gemini-cli"), ["mcp", "hook"], "{r:#}");
            init(&ctx, &undo_all());
            assert_eq!(read(&ctx, GEMINI_SETTINGS).unwrap(), bad);
        }
    }

    /// The installed command is one this CLI accepts.
    #[test]
    fn gemini_orient_hook_command_parses() {
        let (command, _) = GEMINI_ORIENT_COMMAND.split_once("2>").unwrap();
        let cli = <crate::Cli as clap::Parser>::try_parse_from(command.split_whitespace()).unwrap();
        let crate::Cmd::Orient(args) = cli.command else {
            panic!("not `yonk orient`: {command}");
        };
        assert_eq!(args.from_hook, Some(crate::orient::Hook::Gemini));
    }

    /// An orient hook already in the personal settings file counts; a dry
    /// run reports the same steps as the real run and writes nothing.
    #[test]
    fn orient_hook_respects_local_settings_and_dry_run() {
        let (_tmp, ctx) = sandbox();
        let local = json!({ "hooks": { "SessionStart": [orient_hook_group()] } });
        write(&ctx, CLAUDE_LOCAL_SETTINGS, &local.to_string());
        let args = orient_args(&[Harness::ClaudeCode]);
        init(&ctx, &args);
        assert!(!has_orient_hook(
            json_of(&ctx, CLAUDE_SETTINGS).as_object().unwrap()
        ));
        assert_idempotent(&ctx, &args);
        init(&ctx, &undo_all());
        assert!(!ctx.cwd.join(CLAUDE_LOCAL_SETTINGS).exists());

        let (_tmp, ctx) = sandbox();
        let before = snapshot(&ctx);
        let dry = init(
            &ctx,
            &InitArgs {
                dry_run: true,
                ..orient_args(&[Harness::ClaudeCode, Harness::Codex])
            },
        );
        assert_eq!(snapshot(&ctx), before, "dry run wrote files");
        let real = init(&ctx, &orient_args(&[Harness::ClaudeCode, Harness::Codex]));
        assert_eq!(actions(&dry), actions(&real));
        assert_eq!(dry["orient_hook"], true);
    }

    /// Orient hook edits: a hand-wired `yonk orient` hook is not added twice,
    /// other hooks are kept, a malformed `hooks.SessionStart` is reported.
    #[test]
    fn orient_hook_edits_table() {
        let add = |m: &mut Map<String, Value>| {
            add_hook(m, "SessionStart", ORIENT_MARK, orient_hook_group())
        };
        let obj = |v: Value| v.as_object().unwrap().clone();
        let mut m = obj(json!({ "hooks": { "SessionStart": [
            { "matcher": "startup", "hooks": [{ "type": "command", "command": "date" }] }
        ] } }));
        let orig = m.clone();
        assert_eq!(add(&mut m), Ok(true));
        assert_eq!(add(&mut m), Ok(false));
        // The other Yonk hooks are told apart from it.
        assert!(!has_claude_hook(&m) && !has_dupes_hook(&m) && !has_autoclaim_hook(&m));
        assert_eq!(remove_claude_hooks(&mut m), Ok(true));
        assert_eq!(m, orig);
        assert_eq!(remove_claude_hooks(&mut m), Ok(false));

        let mut by_hand = obj(json!({ "hooks": { "SessionStart": [
            { "hooks": [{ "type": "command", "command": "yonk orient --budget 500" }] }
        ] } }));
        assert_eq!(add(&mut by_hand), Ok(false));
        assert_eq!(remove_codex_hooks(&mut by_hand), Ok(true));
        assert!(by_hand.is_empty());

        let mut bad = obj(json!({ "hooks": { "SessionStart": {} } }));
        assert_eq!(
            add(&mut bad),
            Err("`hooks.SessionStart` is not an array".to_owned())
        );
    }

    #[test]
    fn orient_hook_flag_parses() {
        use clap::Parser;
        #[derive(Parser)]
        struct Cli {
            #[command(flatten)]
            init: InitArgs,
        }
        let cli = Cli::try_parse_from(["yonk", "--orient-hook"]).unwrap();
        assert!(cli.init.orient_hook && !cli.init.agent);
        let cli = Cli::try_parse_from(["yonk", "--orient-hook", "--harness", "codex"]).unwrap();
        assert_eq!(cli.init.harnesses, [Harness::Codex]);
    }

    fn sync_args(harnesses: &[Harness]) -> InitArgs {
        InitArgs {
            sync_claims: true,
            harnesses: harnesses.to_vec(),
            ..InitArgs::default()
        }
    }

    fn autoclaim_commands(ctx: &Ctx, rel: &str) -> Vec<String> {
        let settings = json_of(ctx, rel);
        let groups = settings["hooks"]["PostToolUse"].as_array().unwrap();
        groups
            .iter()
            .flat_map(|g| g["hooks"].as_array().unwrap())
            .filter(|h| is_hook(h, AUTOCLAIM_MARK))
            .map(|h| h["command"].as_str().unwrap().to_owned())
            .collect()
    }

    fn hook_settings(command: &str) -> Value {
        json!({ "hooks": { "PostToolUse": [
            { "matcher": "Edit", "hooks": [{ "type": "command", "command": command }] }
        ] } })
    }

    /// Bead yonk-hnspz: sharing claims pushes to the remote, so it is opt-in.
    /// The flag alone implies `--agent`.
    #[test]
    fn sync_claims_is_opt_in_and_implies_agent() {
        for (args, command) in [
            (agent(), AUTOCLAIM_COMMAND),
            (sync_args(&[]), AUTOCLAIM_SYNC_COMMAND),
        ] {
            let (_tmp, ctx) = sandbox();
            write(&ctx, "CLAUDE.md", "# notes\n");
            let r = init(&ctx, &args);
            assert_eq!(r["sync_claims"], args.sync_claims);
            assert_eq!(autoclaim_commands(&ctx, CLAUDE_SETTINGS), [command]);
            assert_eq!(r["undo"], "yonk init --agent --undo --harness claude-code");
            let notes = r["notes"].to_string();
            assert_eq!(notes.contains("YONK_AGENT_ID"), args.sync_claims);
            assert!(!skipped_whats(&r, "claude-code").contains(&"sync-claims".to_owned()));
            assert_idempotent(&ctx, &args);
        }
    }

    /// A later run with the flag changes the default hook in place, and a
    /// rerun without it keeps the hook the user opted into.
    #[test]
    fn sync_claims_upgrades_the_default_hook_in_place() {
        let (_tmp, ctx) = sandbox();
        write(&ctx, "CLAUDE.md", "# notes\n");
        init(&ctx, &agent());
        let mut want = json_of(&ctx, CLAUDE_SETTINGS);
        assert_eq!(
            want["hooks"]["PostToolUse"][0],
            autoclaim_hook_group(),
            "default install"
        );
        want["hooks"]["PostToolUse"][0] = autoclaim_sync_hook_group();
        init(&ctx, &sync_args(&[]));
        assert_eq!(json_of(&ctx, CLAUDE_SETTINGS), want);
        assert_idempotent(&ctx, &sync_args(&[]));
        assert_idempotent(&ctx, &agent());
    }

    /// (personal file's hook, shared file's hook, shared file's after,
    /// whether the step is reported as skipped)
    #[test]
    fn sync_claims_leaves_other_hooks_alone_and_says_so() {
        const MINE: &str = "YONK_AGENT=a yonk claim --auto --from-hook";
        const MINE_SYNCED: &str = "yonk claim --auto --from-hook --remote=team; true";
        type Case = (
            Option<&'static str>,
            Option<&'static str>,
            &'static [&'static str],
            bool,
        );
        let cases: &[Case] = &[
            (None, Some(MINE), &[MINE], true),
            (None, Some(MINE_SYNCED), &[MINE_SYNCED], false),
            (Some(AUTOCLAIM_COMMAND), None, &[], true),
            (Some(MINE), None, &[], true),
            (Some(MINE_SYNCED), None, &[], false),
            (
                Some(MINE_SYNCED),
                Some(AUTOCLAIM_COMMAND),
                &[AUTOCLAIM_COMMAND],
                false,
            ),
            (
                Some(MINE),
                Some(AUTOCLAIM_COMMAND),
                &[AUTOCLAIM_SYNC_COMMAND],
                false,
            ),
        ];
        for (local, shared, want, skipped) in cases {
            let (_tmp, ctx) = sandbox();
            let files = [(CLAUDE_LOCAL_SETTINGS, local), (CLAUDE_SETTINGS, shared)];
            for (rel, command) in files {
                if let Some(c) = command {
                    write(&ctx, rel, &hook_settings(c).to_string());
                }
            }
            let personal = read(&ctx, CLAUDE_LOCAL_SETTINGS);
            let args = sync_args(&[Harness::ClaudeCode]);
            let r = init(&ctx, &args);
            let case = format!("{local:?} {shared:?}: {r:#}");
            assert_eq!(read(&ctx, CLAUDE_LOCAL_SETTINGS), personal, "{case}");
            assert_eq!(autoclaim_commands(&ctx, CLAUDE_SETTINGS), *want, "{case}");
            let reported = skipped_whats(&r, "claude-code").contains(&"sync-claims".to_owned());
            assert_eq!(reported, *skipped, "{case}");
            let noted = r["notes"].to_string().contains("YONK_AGENT_ID");
            assert_eq!(noted, !*skipped, "{case}");
            assert_idempotent(&ctx, &args);
        }

        // Every hook in the personal file: no shared file, still reported.
        let (_tmp, ctx) = sandbox();
        let headsup = claude_headsup();
        let local = json!({ "hooks": {
            "PreToolUse": [claude_hook_group(), dupes_hook_group(), headsup["hooks"]["PreToolUse"][0]],
            "PostToolUse": [autoclaim_hook_group(), conflict_hook_group(), headsup["hooks"]["PostToolUse"][0]],
            "UserPromptSubmit": headsup["hooks"]["UserPromptSubmit"],
        } });
        write(&ctx, CLAUDE_LOCAL_SETTINGS, &local.to_string());
        let r = init(&ctx, &sync_args(&[Harness::ClaudeCode]));
        assert!(!ctx.cwd.join(CLAUDE_SETTINGS).exists());
        assert!(skipped_whats(&r, "claude-code").contains(&"sync-claims".to_owned()));
    }

    #[test]
    fn sync_claims_undo_dry_run_and_other_harnesses() {
        let (_tmp, ctx) = sandbox();
        let theirs = hook_settings("fmt");
        write(&ctx, CLAUDE_SETTINGS, &theirs.to_string());
        let args = sync_args(&Harness::ALL);
        let before = snapshot(&ctx);
        let dry = init(
            &ctx,
            &InitArgs {
                dry_run: true,
                ..sync_args(&Harness::ALL)
            },
        );
        assert_eq!(snapshot(&ctx), before, "dry run wrote files");
        let real = init(&ctx, &args);
        assert_eq!(actions(&dry), actions(&real));
        for key in ["skipped", "notes", "sync_claims"] {
            assert_eq!(dry[key], real[key], "{key}");
        }
        for h in Harness::ALL {
            let skipped = skipped_whats(&real, h.name()).contains(&"sync-claims".to_owned());
            assert_eq!(skipped, h != Harness::ClaudeCode, "{h}");
        }

        // Undo without the flag removes the hook too.
        init(&ctx, &undo_all());
        assert_eq!(json_of(&ctx, CLAUDE_SETTINGS), theirs);
        let r = init(
            &ctx,
            &InitArgs {
                undo: true,
                ..sync_args(&[Harness::ClaudeCode])
            },
        );
        assert!(r.get("sync_claims").is_none(), "{r:#}");
        assert_eq!(
            r["undo"],
            "yonk init --agent --sync-claims --harness claude-code"
        );
    }

    /// Settings of the wrong shape are skipped and left as they were.
    #[test]
    fn sync_claims_skips_malformed_hooks() {
        for bad in [
            json!({ "hooks": { "PostToolUse": {} } }),
            json!({ "hooks": { "PostToolUse": "x" } }),
            json!({ "hooks": [] }),
        ] {
            let (_tmp, ctx) = sandbox();
            write(&ctx, CLAUDE_SETTINGS, &bad.to_string());
            let r = init(&ctx, &sync_args(&[Harness::ClaudeCode]));
            assert_eq!(json_of(&ctx, CLAUDE_SETTINGS), bad);
            assert_eq!(skipped_whats(&r, "claude-code"), ["hook"], "{r:#}");
            assert!(!r["notes"].to_string().contains("YONK_AGENT_ID"));
        }
        // Odd entries inside a well-formed list are kept.
        let mut odd = json!({ "hooks": { "PostToolUse": [
            7, { "hooks": 1 }, { "hooks": [null, { "command": 3 }] }
        ] } })
        .as_object()
        .unwrap()
        .clone();
        let orig = odd.clone();
        assert_eq!(add_autoclaim_sync_hook(&mut odd), Ok(true));
        assert_eq!(remove_claude_hooks(&mut odd), Ok(true));
        assert_eq!(odd, orig);
    }

    #[test]
    fn shares_claims_table() {
        for (command, want) in [
            (AUTOCLAIM_COMMAND, false),
            (AUTOCLAIM_SYNC_COMMAND, true),
            ("yonk claim --auto --sync; true", true),
            ("yonk claim --auto --remote team", true),
            ("yonk claim --auto --remote=team", true),
            ("sh -c 'yonk claim --auto --sync'", true),
            ("yonk claim --auto --synced", false),
        ] {
            assert_eq!(shares_claims(command), want, "{command}");
        }
    }

    /// Undo restores what install found, on generated files.
    ///
    /// Left out of the generators, because nothing in the file records them:
    /// containers the user had empty (`{"hooks":{}}`: undo drops them), files
    /// with nothing but `version` or `$schema` (undo deletes them), a user's
    /// own entry that carries a Yonk mark under an event Yonk uses (undo
    /// removes it) and Markdown that ends in a lone `\r`.
    mod property {
        use super::*;
        use proptest::{
            prelude::*,
            sample::{select, subsequence, Index},
            test_runner::{Config, RngSeed, TestRunner},
        };
        use std::cell::Cell;

        /// At least 256 cases (a few seconds in a debug build); a larger
        /// `PROPTEST_CASES` raises it.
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

        type Object = Map<String, Value>;
        type Edit = fn(&mut Object) -> std::result::Result<bool, String>;

        /// One JSON file `init` edits in place.
        struct Kind {
            file: &'static str,
            /// The calls of the production closure, with `--orient-hook`.
            add: Edit,
            remove: Edit,
            /// The containers `add` needs, and whether each is an array.
            containers: &'static [(&'static [&'static str], bool)],
        }

        const GROUPED: &[(&[&str], bool)] = &[
            (&["hooks"], false),
            (&["hooks", "PreToolUse"], true),
            (&["hooks", "PostToolUse"], true),
            (&["hooks", "SessionStart"], true),
            (&["hooks", "UserPromptSubmit"], true),
        ];
        const FLAT: &[(&[&str], bool)] = &[
            (&["hooks"], false),
            (&["hooks", "preToolUse"], true),
            (&["hooks", "afterFileEdit"], true),
            (&["hooks", "sessionStart"], true),
        ];
        const SERVERS: &[(&[&str], bool)] = &[(&["mcpServers"], false)];
        const GEMINI: &[(&[&str], bool)] = &[
            (&["hooks"], false),
            (&["hooks", "SessionStart"], true),
            (&["mcpServers"], false),
        ];
        const OPENCODE: &[(&[&str], bool)] = &[(&["instructions"], true), (&["mcp"], false)];

        static KINDS: [Kind; 7] = [
            Kind {
                file: CLAUDE_SETTINGS,
                add: |m| {
                    let radar = add_claude_hook(m)?;
                    let autoclaim = add_autoclaim_hook(m)?;
                    let conflicts =
                        add_hook(m, "PostToolUse", CONFLICT_HOOK_MARK, conflict_hook_group())?;
                    let dupes = add_dupes_hook(m)?;
                    let orient = add_hook(m, "SessionStart", ORIENT_MARK, orient_hook_group())?;
                    let headsup = add_headsup(m, None, claude_headsup())?;
                    Ok(radar || autoclaim || conflicts || dupes || orient || headsup)
                },
                remove: remove_claude_hooks,
                containers: GROUPED,
            },
            Kind {
                file: CODEX_HOOKS,
                add: |m| {
                    let hooks = add_codex_hooks(m)?;
                    let headsup = add_headsup(m, None, codex_headsup())?;
                    let orient =
                        add_hook(m, "SessionStart", ORIENT_MARK, codex_orient_hook_group())?;
                    Ok(hooks || headsup || orient)
                },
                remove: remove_codex_hooks,
                containers: GROUPED,
            },
            Kind {
                file: CURSOR_HOOKS,
                add: |m| add_cursor_hooks(m, true),
                remove: remove_cursor_hook,
                containers: FLAT,
            },
            Kind {
                file: ".mcp.json",
                add: |m| add_entry(m, "mcpServers", "yonk", yonk_mcp_server()),
                remove: |m| Ok(remove_entry(m, "mcpServers", "yonk")),
                containers: SERVERS,
            },
            Kind {
                file: ".cursor/mcp.json",
                add: |m| add_entry(m, "mcpServers", "yonk", yonk_mcp_server()),
                remove: |m| Ok(remove_entry(m, "mcpServers", "yonk")),
                containers: SERVERS,
            },
            Kind {
                file: "opencode.json",
                add: |m| {
                    let a = add_instruction(m)?;
                    let b = add_entry(m, "mcp", "yonk", json!({ "type": "local" }))?;
                    Ok(a || b)
                },
                remove: |m| {
                    let a = remove_instruction(m);
                    let b = remove_entry(m, "mcp", "yonk");
                    Ok(a || b)
                },
                containers: OPENCODE,
            },
            Kind {
                file: GEMINI_SETTINGS,
                add: |m| add_gemini_settings(m, true),
                remove: remove_gemini_settings,
                containers: GEMINI,
            },
        ];

        /// One value of `strategy` for every kind.
        fn every<T: fmt::Debug>(
            strategy: fn(&'static Kind) -> BoxedStrategy<T>,
        ) -> Vec<BoxedStrategy<T>> {
            KINDS.iter().map(strategy).collect()
        }

        /// The text of `m`; unlike `==` on maps, it shows the key order.
        fn text(m: &Object) -> String {
            serde_json::to_string(m).unwrap()
        }

        // --- Markdown -------------------------------------------------------

        const LINES: [&str; 13] = [
            "# Title",
            "## Yonk",
            "Some prose, naïve and long.",
            "",
            "",
            "```bash",
            "```",
            "    indented",
            "Mentions <!-- yonk: begin --> inline",
            "<!-- yonk: begin",
            "  <!-- yonk: begin (old) -->",
            "<!-- yonk: end -->",
            "<!-- other: end -->",
        ];
        const OLD_BLOCK: &str = "<!-- yonk: begin (v0) -->\n## Yonk\nold\n<!-- yonk: end -->";

        fn cut_at(s: &str, at: &Index) -> String {
            let ends: Vec<usize> = s.char_indices().map(|(i, _)| i).chain([s.len()]).collect();
            s[..*at.get(&ends)].to_owned()
        }

        fn markdown() -> impl Strategy<Value = String> {
            let line = prop_oneof![
                12 => select(&LINES[..]).prop_map(str::to_owned),
                1 => Just(OLD_BLOCK.to_owned()),
                1 => prop::collection::vec(any::<char>(), 0..6).prop_map(String::from_iter),
            ];
            let whole = (prop::collection::vec(line, 0..10), any::<[bool; 2]>()).prop_map(
                |(lines, [crlf, ended])| {
                    let mut s = lines.join("\n");
                    if ended && !lines.is_empty() {
                        s.push('\n');
                    }
                    if crlf {
                        s = s.replace('\n', "\r\n");
                    }
                    s
                },
            );
            let garbage = prop::collection::vec(any::<char>(), 0..40).prop_map(String::from_iter);
            prop_oneof![
                6 => whole.clone(),
                2 => (whole, any::<Index>()).prop_map(|(s, at)| cut_at(&s, &at)),
                1 => garbage,
            ]
            .prop_map(|mut s: String| {
                // Known limit: the newline install adds after a lone `\r`
                // makes a CRLF, which undo keeps.
                while s.ends_with('\r') {
                    s.pop();
                }
                s
            })
        }

        fn has_stray_marker(t: &str) -> bool {
            snippet_span(t).is_none()
                && t.lines()
                    .map(str::trim_start)
                    .any(|l| l.starts_with(SNIPPET_BEGIN) || l.starts_with(SNIPPET_END))
        }

        // --- JSON -----------------------------------------------------------

        /// Commands close to Yonk's own that are the user's.
        const NEAR: [&str; 5] = [
            "yonk check",
            "yonk claim",
            "./yonk-radar.sh",
            "npm test",
            "echo \"é\"\n",
        ];
        /// Yonk's own commands.
        const OURS: [&str; 6] = [
            "python3 .claude/hooks/yonk-radar.py",
            "python3 .claude/hooks/yonk-headsup.py",
            CONFLICT_HOOK_MARK,
            "yonk claim --auto --from-hook",
            DUPES_MARK,
            ORIENT_COMMAND,
        ];

        fn hook(commands: &'static [&'static str]) -> BoxedStrategy<Value> {
            (select(commands), prop::option::of(1u8..60))
                .prop_map(|(command, timeout)| {
                    let mut hook = json!({ "type": "command", "command": command });
                    if let Some(t) = timeout {
                        hook["timeout"] = json!(t);
                    }
                    hook
                })
                .boxed()
        }

        /// An entry of an event list: a matcher group, or for Cursor (`flat`)
        /// the hook itself; now and then something Yonk does not know.
        fn entry(flat: bool, commands: &'static [&'static str]) -> BoxedStrategy<Value> {
            let known = if flat {
                hook(commands)
            } else {
                prop::collection::vec(hook(commands), 0..3)
                    .prop_map(|hooks| json!({ "matcher": "Bash", "hooks": hooks }))
                    .boxed()
            };
            let odd = select(vec![
                json!(7),
                json!(null),
                json!({ "matcher": "x" }),
                json!([]),
            ]);
            prop_oneof![6 => known, 1 => odd].boxed()
        }

        /// A `hooks` section, `None` when no event was picked. Yonk's own
        /// commands appear only under the stop event, which Yonk never edits.
        fn hooks_section(flat: bool) -> BoxedStrategy<Option<Value>> {
            let (events, stop): (&[&str], &str) = if flat {
                (
                    &[
                        "preToolUse",
                        "afterFileEdit",
                        "sessionStart",
                        "beforeReadFile",
                    ],
                    "stop",
                )
            } else {
                (
                    &[
                        "PreToolUse",
                        "PostToolUse",
                        "SessionStart",
                        "UserPromptSubmit",
                        "Notification",
                    ],
                    "Stop",
                )
            };
            let list = move |event: &'static str, commands| {
                prop::option::of(prop::collection::vec(entry(flat, commands), 1..4))
                    .prop_map(move |l| (event, l))
                    .boxed()
            };
            let mut lists: Vec<_> = events.iter().map(|e| list(e, &NEAR)).collect();
            lists.push(list(stop, &OURS));
            lists
                .prop_shuffle()
                .prop_map(|lists| {
                    let map: Object = lists
                        .into_iter()
                        .filter_map(|(e, l)| Some((e.to_owned(), Value::Array(l?))))
                        .collect();
                    (!map.is_empty()).then_some(Value::Object(map))
                })
                .boxed()
        }

        fn servers_section() -> BoxedStrategy<Option<Value>> {
            subsequence(vec!["zeta", "alpha", "yonk-dev", "Yonk"], 0..=4)
                .prop_shuffle()
                .prop_map(|names| {
                    let map: Object = names
                        .iter()
                        .map(|n| ((*n).to_owned(), json!({ "command": n, "args": [] })))
                        .collect();
                    (!map.is_empty()).then_some(Value::Object(map))
                })
                .boxed()
        }

        fn instructions_section() -> BoxedStrategy<Option<Value>> {
            let files = vec!["docs/x.md", ".opencode/yonk.md.bak", "yonk.md"];
            subsequence(files, 0..=3)
                .prop_map(|l| (!l.is_empty()).then(|| json!(l)))
                .boxed()
        }

        /// Settings `init` can edit: keys it does not know (always at least
        /// one) around the sections it does, each absent or not empty.
        fn settings(kind: &'static Kind) -> BoxedStrategy<Object> {
            let (sections, header) = match kind.containers[0].0[0] {
                "hooks" if kind.file == CURSOR_HOOKS => (
                    vec![("hooks", hooks_section(true))],
                    Some(("version", json!(1))),
                ),
                "hooks" if kind.file == GEMINI_SETTINGS => (
                    vec![
                        ("hooks", hooks_section(false)),
                        ("mcpServers", servers_section()),
                    ],
                    None,
                ),
                "hooks" => (vec![("hooks", hooks_section(false))], None),
                "mcpServers" => (vec![("mcpServers", servers_section())], None),
                _ => (
                    vec![
                        ("instructions", instructions_section()),
                        ("mcp", servers_section()),
                    ],
                    Some(("$schema", json!(OPENCODE_SCHEMA))),
                ),
            };
            let sections: Vec<_> = sections
                .into_iter()
                .map(|(key, s)| s.prop_map(move |v| v.map(|v| (key, v))).boxed())
                .collect();
            let unknown = vec![
                ("model", json!("opus")),
                ("env", json!({ "Z": "1", "A": "2" })),
                ("permissions", json!({ "allow": ["Bash(ls)"], "deny": [] })),
                ("note", json!("é \"q\"\n\u{1}")),
                ("nothing", json!(null)),
                ("n", json!(-7)),
            ];
            (
                any::<bool>(),
                subsequence(unknown, 1..=4).prop_shuffle(),
                any::<Index>(),
                sections.prop_shuffle(),
            )
                .prop_map(move |(with_header, mut keys, split, sections)| {
                    let after = keys.split_off(split.index(keys.len() + 1));
                    header
                        .clone()
                        .filter(|_| with_header)
                        .into_iter()
                        .chain(keys)
                        .chain(sections.into_iter().flatten())
                        .chain(after)
                        .map(|(k, v)| (k.to_owned(), v))
                        .collect()
                })
                .boxed()
        }

        /// [`settings`] with one container Yonk needs of the wrong type.
        fn broken(kind: &'static Kind) -> BoxedStrategy<Object> {
            (settings(kind), select(kind.containers), 0usize..4)
                .prop_map(|(mut m, (path, array), wrong)| {
                    let other = if array { json!({}) } else { json!([]) };
                    let wrong = [json!(null), json!(3), json!("text"), other][wrong].clone();
                    let (last, parents) = path.split_last().unwrap();
                    let mut at = &mut m;
                    for key in parents {
                        at = at
                            .entry(*key)
                            .or_insert_with(|| json!({}))
                            .as_object_mut()
                            .unwrap();
                    }
                    at.insert((*last).to_owned(), wrong);
                    m
                })
                .boxed()
        }

        /// Any object, with keys and commands Yonk looks for in any place.
        fn any_json() -> impl Strategy<Value = Object> {
            let key = select(vec![
                "hooks",
                "PreToolUse",
                "PostToolUse",
                "SessionStart",
                "preToolUse",
                "afterFileEdit",
                "command",
                "mcpServers",
                "mcp",
                "yonk",
                "instructions",
                "version",
            ]);
            let object = move |value: BoxedStrategy<Value>| {
                prop::collection::vec((key.clone(), value), 0..4)
                    .prop_map(|l| l.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
            };
            let leaf = prop_oneof![
                Just(json!(null)),
                any::<bool>().prop_map(Value::from),
                any::<i8>().prop_map(Value::from),
                select(&OURS[..]).prop_map(Value::from),
                Just(json!(OPENCODE_INSTRUCTIONS)),
                // What add leaves behind, so remove has something to find.
                select(vec![claude_hook_group(), cursor_hook_entry()]),
            ];
            // Half of the time the shape Yonk reads: a section of lists or values.
            let list = prop::collection::vec(leaf.clone(), 0..4).prop_map(Value::Array);
            let name = select(vec!["PreToolUse", "SessionStart", "preToolUse", "yonk"]);
            let entry = (name, prop_oneof![3 => list, 1 => leaf.clone()]);
            let section = prop::collection::vec(entry, 0..4)
                .prop_map(|l| l.into_iter().map(|(k, v)| (k.to_owned(), v)).collect());
            let nested = leaf.prop_recursive(4, 24, 4, {
                let object = object.clone();
                move |inner| {
                    prop_oneof![
                        prop::collection::vec(inner.clone(), 0..4).prop_map(Value::Array),
                        object(inner.boxed()).prop_map(Value::Object),
                    ]
                }
            });
            let top = select(vec![
                "hooks",
                "mcpServers",
                "mcp",
                "instructions",
                "version",
            ]);
            let value = prop_oneof![nested, section.prop_map(Value::Object)];
            prop::collection::vec((top, value), 0..5)
                .prop_map(|l| l.into_iter().map(|(k, v)| (k.to_owned(), v)).collect())
        }

        /// The bytes of a settings file: good, broken, cut short or noise.
        fn content(kind: &'static Kind) -> BoxedStrategy<Vec<u8>> {
            let pretty = |m: &Object| serde_json::to_string_pretty(m).unwrap() + "\n";
            prop_oneof![
                4 => settings(kind).prop_map(move |m| pretty(&m).into_bytes()),
                2 => broken(kind).prop_map(move |m| pretty(&m).into_bytes()),
                1 => (settings(kind), any::<Index>())
                    .prop_map(move |(m, at)| cut_at(&pretty(&m), &at).into_bytes()),
                // Loses only the final newline: still good JSON.
                1 => settings(kind).prop_map(move |m| pretty(&m).trim_end().into()),
                1 => prop::collection::vec(any::<u8>(), 0..40),
            ]
            .boxed()
        }

        /// The object in `bytes`, if `init` can edit it.
        fn editable(kind: &Kind, bytes: &[u8]) -> Option<Object> {
            let m: Object = serde_json::from_slice(bytes).ok()?;
            (kind.add)(&mut m.clone()).is_ok().then_some(m)
        }

        /// Installs or undoes every harness that edits a file in place.
        fn run_harnesses(root: &Path, undo: bool) {
            let mut run = Run {
                root,
                dry_run: false,
                undo,
                orient: true,
                sync_claims: false,
                harness: None,
                changes: Vec::new(),
                skipped: Vec::new(),
                notes: Vec::new(),
            };
            for step in [claude_code, codex, cursor, opencode, gemini_cli] {
                step(&mut run).unwrap();
            }
        }

        proptest! {
            #![proptest_config(config())]

            #[test]
            fn snippet_round_trip(t in markdown()) {
                let once = install_snippet(&t, assets::CODEX_SNIPPET);
                prop_assert_eq!(&install_snippet(&once, assets::CODEX_SNIPPET), &once);
                // A block that was there is replaced, so undo takes it out.
                let want = if snippet_span(&t).is_none() { t.clone() } else { remove_snippet(&t) };
                prop_assert_eq!(remove_snippet(&once), want);
            }

            #[test]
            fn settings_round_trip(all in every(settings)) {
                for (kind, original) in KINDS.iter().zip(all) {
                    let mut m = original.clone();
                    prop_assert_eq!((kind.add)(&mut m), Ok(true), "{}", kind.file);
                    let added = text(&m);
                    prop_assert_eq!((kind.add)(&mut m), Ok(false), "{}", kind.file);
                    prop_assert_eq!(text(&m), added, "{}", kind.file);
                    prop_assert_eq!((kind.remove)(&mut m), Ok(true), "{}", kind.file);
                    prop_assert_eq!(text(&m), text(&original), "{}", kind.file);
                    prop_assert_eq!((kind.remove)(&mut m), Ok(false), "{}", kind.file);
                    prop_assert_eq!(text(&m), text(&original), "{}", kind.file);
                }
            }

            /// What the user adds below Yonk's entries stays, in its place.
            #[test]
            fn later_entries_keep_their_order(all in every(settings)) {
                for (kind, original) in KINDS.iter().zip(all) {
                    let sections: Vec<&str> = kind
                        .containers
                        .iter()
                        .filter(|(path, array)| !array && original.contains_key(path[0]))
                        .map(|(path, _)| path[0])
                        .collect();
                    let append = |m: &mut Object| {
                        for key in ["later", "last"] {
                            for section in &sections {
                                m[*section][key] = json!([1]);
                            }
                            m.insert(key.to_owned(), json!(1));
                        }
                    };
                    let mut m = original.clone();
                    prop_assert_eq!((kind.add)(&mut m), Ok(true), "{}", kind.file);
                    append(&mut m);
                    prop_assert_eq!((kind.remove)(&mut m), Ok(true), "{}", kind.file);
                    let mut want = original;
                    append(&mut want);
                    prop_assert_eq!(text(&m), text(&want), "{}", kind.file);
                }
            }

            #[test]
            fn wrong_types_are_refused(all in every(broken)) {
                for (kind, original) in KINDS.iter().zip(all) {
                    let added = (kind.add)(&mut original.clone());
                    prop_assert!(added.is_err(), "{}: {added:?}", kind.file);
                    let mut m = original.clone();
                    prop_assert_eq!((kind.remove)(&mut m), Ok(false), "{}", kind.file);
                    prop_assert_eq!(text(&m), text(&original), "{}", kind.file);
                }
            }

            #[test]
            fn any_json_never_panics(original in any_json()) {
                for kind in &KINDS {
                    for edit in [kind.add, kind.remove] {
                        let mut m = original.clone();
                        if edit(&mut m) == Ok(false) {
                            prop_assert_eq!(text(&m), text(&original), "{}", kind.file);
                        }
                    }
                    let mut m = original.clone();
                    if (kind.add)(&mut m).is_ok() {
                        prop_assert_eq!((kind.add)(&mut m), Ok(false), "{}", kind.file);
                    }
                }
            }
        }

        /// The same through the real steps, on disk.
        #[test]
        fn files_round_trip() {
            let (_tmp, ctx) = sandbox();
            let root = ctx.cwd.as_path();
            let agents_md = markdown().prop_filter("has a block", |t| snippet_span(t).is_none());
            TestRunner::new(config())
                .run(&(every(content), agents_md), |(files, agents_md)| {
                    for dir in [".claude", ".codex", ".cursor", ".opencode", ".gemini"] {
                        let _ = std::fs::remove_dir_all(root.join(dir));
                    }
                    for (kind, bytes) in KINDS.iter().zip(&files) {
                        write_file(&root.join(kind.file), bytes, false).unwrap();
                    }
                    write(&ctx, "AGENTS.md", &agents_md);

                    run_harnesses(root, false);
                    for (kind, bytes) in KINDS.iter().zip(&files) {
                        let now = std::fs::read(root.join(kind.file)).unwrap();
                        let changes = editable(kind, bytes).is_some();
                        prop_assert_eq!(now != *bytes, changes, "{} after install", kind.file);
                    }
                    let installed = read(&ctx, "AGENTS.md").unwrap();
                    prop_assert!(installed.starts_with(&agents_md));
                    prop_assert!(installed.ends_with(assets::CODEX_SNIPPET));

                    run_harnesses(root, true);
                    for (kind, bytes) in KINDS.iter().zip(&files) {
                        let now = std::fs::read(root.join(kind.file)).unwrap();
                        match editable(kind, bytes) {
                            // Edited files are written with a final newline.
                            Some(m) if !bytes.ends_with(b"\n") => {
                                let back: Object = serde_json::from_slice(&now).unwrap();
                                prop_assert_eq!(text(&back), text(&m), "{}", kind.file);
                            }
                            _ => prop_assert_eq!(&now, bytes, "{} after undo", kind.file),
                        }
                    }
                    // Undo deletes a file that held only whitespace.
                    let want = (!agents_md.trim().is_empty()).then_some(agents_md);
                    prop_assert_eq!(read(&ctx, "AGENTS.md"), want);
                    Ok(())
                })
                .unwrap();
        }

        /// The properties above must not hold only because nothing is edited.
        #[test]
        fn generator_reaches_the_code() {
            let add = |c: &Cell<u32>, yes: bool| c.set(c.get() + u32::from(yes));
            let markdown_seen: [Cell<u32>; 5] = Default::default();
            let any_seen: [Cell<u32>; 3] = Default::default();
            let per_kind: [[Cell<u32>; 4]; KINDS.len()] = Default::default();
            let all = (
                markdown(),
                every(settings),
                every(broken),
                every(content),
                any_json(),
            );
            TestRunner::new(config())
                .run(&all, |(t, good, bad, files, any)| {
                    let block = snippet_span(&t).is_some();
                    let shapes = [
                        block,
                        !block,
                        has_stray_marker(&t),
                        t.contains("\r\n"),
                        !t.is_empty() && !t.ends_with('\n'),
                    ];
                    for (n, yes) in markdown_seen.iter().zip(shapes) {
                        add(n, yes);
                    }
                    for (i, kind) in KINDS.iter().enumerate() {
                        let [entries, refused, edited, left] = &per_kind[i];
                        // User entries in a container Yonk adds to; `hooks` itself
                        // may hold only events Yonk does not use.
                        let filled = |(path, _): &(&[&str], bool)| {
                            let first = good[i].get(path[0]);
                            path[1..].iter().fold(first, |v, k| v?.get(k)).is_some()
                        };
                        let (_, own) = kind
                            .containers
                            .split_at(usize::from(kind.containers[0].0 == ["hooks"]));
                        add(entries, own.iter().any(filled));
                        add(refused, (kind.add)(&mut bad[i].clone()).is_err());
                        let editable = editable(kind, &files[i]).is_some();
                        add(edited, editable);
                        add(left, !editable);
                    }
                    let tried = |edit: fn(&Kind) -> Edit| {
                        KINDS
                            .iter()
                            .map(|k| edit(k)(&mut any.clone()))
                            .collect::<Vec<_>>()
                    };
                    let (added, removed) = (tried(|k| k.add), tried(|k| k.remove));
                    add(&any_seen[0], added.contains(&Ok(true)));
                    add(&any_seen[1], added.iter().any(|r| r.is_err()));
                    add(&any_seen[2], removed.contains(&Ok(true)));
                    Ok(())
                })
                .unwrap();
            let markdown_names = [
                "block",
                "no block",
                "stray marker",
                "CRLF",
                "no final newline",
            ];
            let any_names = ["any: added", "any: refused", "any: removed"];
            let names = markdown_names.iter().chain(&any_names);
            for (name, n) in names.zip(markdown_seen.iter().chain(&any_seen)) {
                assert!(n.get() >= 20, "{name}: {}", n.get());
            }
            let columns = [
                "user entries",
                "refused",
                "files edited",
                "files left alone",
            ];
            for (kind, seen) in KINDS.iter().zip(&per_kind) {
                for (what, n) in columns.iter().zip(seen) {
                    assert!(n.get() >= 60, "{} {what}: {}", kind.file, n.get());
                }
            }
        }
    }
}
