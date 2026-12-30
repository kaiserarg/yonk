//! `yonk setup`: register the merge driver. Spec (seeded into Beads): `swarm/seed/060-yonk-setup.md`.
//!
//! Writes `merge.yonk.*` to git config and a marked block to `.gitattributes`
//! (or, with `--global`, to the user's git config and global attributes file).
//! In a repository it also installs git hooks that run `yonk check` on every
//! merge before it is committed (opt out with `--no-merge-check`; see
//! [`sync_merge_hooks`]).
//! Everything goes through the `git` CLI; no libgit2.

use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use anyhow::{bail, Context, Result};
use clap::Args;

/// Start and end markers of the block yonk owns in an attributes file.
pub(crate) const BLOCK_START: &str = "# >>> yonk";
pub(crate) const BLOCK_END: &str = "# <<< yonk";
/// Written before the block when yonk had to end the file's last line first, so
/// that [`remove_block`] can take that newline away again.
const NO_NEWLINE_NOTE: &str = "# (yonk: this file had no final newline)\n";
pub(crate) const DRIVER_NAME: &str = "Yonk semantic merge";
/// `%Y` is git's label for the other side, which alone names the commit of a
/// single cherry-pick. Git 2.44 or newer expands and quotes it; an older one
/// passes it on as it is, which `yonk merge` reads as no label.
pub(crate) const DRIVER_CMD: &str = "yonk merge --marker-size %L %O %A %B %P --theirs-label=%Y";
/// Git config marker naming the command that installed the driver
/// (`setup` or `init`), so `yonk init` can tell a driver it installed itself
/// from one `yonk setup` installed, even on a repeat run.
pub(crate) const INSTALLED_BY_KEY: &str = "merge.yonk.installedBy";

/// Jujutsu merge-tool config. jj has no `%A`-style
/// in-place file, so `--output` makes yonk read `$left` and write the result to
/// `$output`. No shell wrapper, so it works on Windows too. Exit code 1 means
/// "conflicts remain". `--marker-size $marker_length` writes markers as long
/// as jj expects (longer than 7 when the file has marker-like lines).
/// Keep in sync with `docs/jj.md`.
pub const JJ_SNIPPET: &str = r#"[merge-tools.yonk]
program = "yonk"
merge-args = ["merge", "--output", "$output", "--marker-size", "$marker_length", "--", "$base", "$left", "$right", "$path"]
merge-conflict-exit-codes = [1]
merge-tool-edits-conflict-markers = true"#;

#[derive(Args, Debug, Default)]
pub struct SetupArgs {
    /// Write the user's git config and global attributes file instead of this repo's.
    #[arg(long)]
    pub global: bool,
    /// Remove yonk's git config and `.gitattributes` block.
    #[arg(long)]
    pub uninstall: bool,
    /// Print the changes without writing anything.
    #[arg(long)]
    pub dry_run: bool,
    /// Write yonk's merge tool into jj's repo config (user config with --global) instead.
    #[arg(long)]
    pub jj: bool,
    /// Do not install the git hooks that run `yonk check` on every merge
    /// before it is committed (pre-merge-commit, pre-commit, post-merge,
    /// post-commit, post-rewrite).
    #[arg(long)]
    pub no_merge_check: bool,
}

pub fn run(args: SetupArgs) -> Result<ExitCode> {
    if !args.uninstall {
        if let Some(why) = crate::doctor::yonk_missing_later() {
            if !args.dry_run {
                bail!("{why}");
            }
            println!("the real run would refuse: {why}");
        }
    }
    if args.jj {
        let jj_args = crate::jj::JjArgs {
            global: args.global,
            uninstall: args.uninstall,
            dry_run: args.dry_run,
        };
        crate::jj::run(jj_args, &mut std::io::stdout().lock())?;
        return Ok(ExitCode::SUCCESS);
    }
    let ctx = Ctx {
        cwd: std::env::current_dir().context("reading the current directory")?,
        env: Vec::new(),
    };
    let stdout = std::io::stdout();
    execute(&args, &ctx, &mut stdout.lock())?;
    Ok(ExitCode::SUCCESS)
}

/// Where git runs and which environment overrides it gets. Tests pass a temp
/// repo and a temp `HOME`/`GIT_CONFIG_GLOBAL` here instead of mutating the
/// process environment.
struct Ctx {
    cwd: PathBuf,
    env: Vec<(OsString, OsString)>,
}

impl Ctx {
    fn var(&self, key: &str) -> Option<OsString> {
        self.env
            .iter()
            .rev()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
            .or_else(|| std::env::var_os(key))
            .filter(|v| !v.is_empty())
    }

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

fn execute(args: &SetupArgs, ctx: &Ctx, out: &mut dyn Write) -> Result<()> {
    let scope = if args.global { "--global" } else { "--local" };
    let attrs_path = if args.global {
        global_attributes_path(ctx)?
    } else {
        let (code, top) = ctx.git(&["rev-parse", "--show-toplevel"])?;
        if code != 0 || top.is_empty() {
            bail!("not inside a git repository (use --global to set up for all repos)");
        }
        PathBuf::from(top).join(".gitattributes")
    };
    let prefix = if args.dry_run { "would " } else { "" };

    // git config
    if args.uninstall {
        let (code, _) = ctx.git(&["config", scope, "--get-regexp", r"^merge\.yonk\."])?;
        if code == 0 {
            writeln!(
                out,
                "{prefix}remove git config section merge.yonk ({scope})"
            )?;
            if !args.dry_run {
                ctx.git_ok(&["config", scope, "--remove-section", "merge.yonk"])?;
            }
        }
    } else {
        for (key, value) in [
            ("merge.yonk.name", DRIVER_NAME),
            ("merge.yonk.driver", DRIVER_CMD),
            (INSTALLED_BY_KEY, "setup"),
        ] {
            writeln!(out, "{prefix}set git config {key} = {value:?} ({scope})")?;
            if !args.dry_run {
                ctx.git_ok(&["config", scope, key, value])?;
            }
        }
    }

    // attributes file
    let existing = match std::fs::read_to_string(&attrs_path) {
        Ok(s) => s,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", attrs_path.display())),
    };
    let updated = if args.uninstall {
        remove_block(&existing)
    } else {
        install_block(&existing)
    };
    if updated == existing {
        writeln!(out, "{} already up to date", attrs_path.display())?;
    } else {
        let verb = if args.uninstall {
            "remove the yonk block from"
        } else {
            "write the yonk block to"
        };
        writeln!(out, "{prefix}{verb} {}", attrs_path.display())?;
        if !args.uninstall && args.dry_run {
            let before = split_block(&existing).map_or(existing.as_str(), |(b, _)| b);
            write!(out, "{}", block(before))?;
        }
        if !args.dry_run {
            if let Some(dir) = attrs_path.parent() {
                std::fs::create_dir_all(dir)
                    .with_context(|| format!("creating {}", dir.display()))?;
            }
            std::fs::write(&attrs_path, &updated)
                .with_context(|| format!("writing {}", attrs_path.display()))?;
        }
    }

    if !args.uninstall {
        let before = split_block(&existing).map_or(existing.as_str(), |(b, _)| b);
        for line in crate::bench::attrs::MergeAttrs::parse(before)
            .kept_lines()
            .lines()
        {
            writeln!(
                out,
                "keeping this repo's own merge setting: {line} (Yonk only takes files left to git's line merge)"
            )?;
        }
    }

    merge_check_hooks(args, ctx, out, prefix)?;

    if !args.uninstall {
        writeln!(
            out,
            "\nUsing Jujutsu? Run `yonk setup --jj` or add this to your jj config (`jj config edit --user`), \
             then run `jj resolve --tool yonk` (see docs/jj.md):\n\n{JJ_SNIPPET}"
        )?;
    }
    Ok(())
}

/// Installs (or, with `--uninstall`, removes) the merge check hooks of this
/// repository. Hooks are per repository, so `--global` leaves them alone.
fn merge_check_hooks(args: &SetupArgs, ctx: &Ctx, out: &mut dyn Write, prefix: &str) -> Result<()> {
    if args.global {
        if !args.uninstall && !args.no_merge_check {
            writeln!(
                out,
                "merge check hooks are per repository: run `yonk setup` in each repository to install them"
            )?;
        }
        return Ok(());
    }
    if args.no_merge_check && !args.uninstall {
        return Ok(());
    }
    let git_path = ctx.git_ok(&["rev-parse", "--git-path", "hooks"])?;
    let dir = resolve_hooks_dir(&ctx.cwd, &git_path);
    for change in sync_merge_hooks(&dir, !args.uninstall, args.dry_run)? {
        let path = change.path.display();
        match change.action {
            HookAction::Created => writeln!(out, "{prefix}create git hook {path}")?,
            HookAction::Updated => writeln!(out, "{prefix}add yonk check to git hook {path}")?,
            HookAction::Removed => writeln!(out, "{prefix}remove yonk check from git hook {path}")?,
            HookAction::Unchanged => writeln!(out, "{path} already up to date")?,
            HookAction::Absent => {}
            HookAction::Skipped(reason) => writeln!(out, "skipped git hook {path}: {reason}")?,
        }
    }
    Ok(())
}

/// The global attributes file git reads: `core.attributesFile` from the user
/// config, else `$XDG_CONFIG_HOME/git/attributes`, else `~/.config/git/attributes`.
fn global_attributes_path(ctx: &Ctx) -> Result<PathBuf> {
    let home = ctx.var("HOME").map(PathBuf::from);
    let (code, configured) = ctx.git(&["config", "--global", "--get", "core.attributesFile"])?;
    if code == 0 && !configured.is_empty() {
        if let Some(rest) = configured.strip_prefix("~/") {
            let home = home.context("core.attributesFile starts with ~ but HOME is not set")?;
            return Ok(home.join(rest));
        }
        return Ok(PathBuf::from(configured));
    }
    if let Some(xdg) = ctx.var("XDG_CONFIG_HOME") {
        return Ok(Path::new(&xdg).join("git").join("attributes"));
    }
    let home = home.context("HOME is not set; cannot locate the global attributes file")?;
    Ok(home.join(".config").join("git").join("attributes"))
}

/// Yonk's block for an attributes file whose lines before the block are
/// `before`.
pub(crate) fn block(before: &str) -> String {
    let mut s = String::with_capacity(704);
    s.push_str(BLOCK_START);
    s.push('\n');
    // One line per extension of every registered language pack, then the
    // structured files, then the repo's own `merge=<driver>` lines (union or
    // a custom driver) and `-merge` / `merge=binary` lines, repeated so they
    // still win (beads yonk-m7lb, yonk-9m6a); shared
    // with the bench replay so the two cannot drift.
    s.push_str(&crate::bench::attrs::yonk_lines_for(before));
    s.push_str(BLOCK_END);
    s.push('\n');
    s
}

/// Splits `text` around yonk's block: (before, after). `None` when there is
/// no complete block. The block starts at the last start marker before its end,
/// so an unmatched start marker above never makes the lines between it and the
/// real block count as yonk's.
pub(crate) fn split_block(text: &str) -> Option<(&str, &str)> {
    let mut offset = 0;
    let mut start = None;
    for line in text.split_inclusive('\n') {
        let trimmed = line.trim_end();
        if trimmed == BLOCK_START {
            start = Some(offset);
        } else if trimmed == BLOCK_END {
            if let Some(s) = start {
                return Some((&text[..s], &text[offset + line.len()..]));
            }
        }
        offset += line.len();
    }
    None
}

/// Returns `text` with yonk's block present and current; replaces an existing
/// block in place, otherwise appends one. The block repeats the repo's own
/// driver lines above it (see [`crate::bench::attrs`]), so a re-run picks up
/// a changed line.
pub(crate) fn install_block(text: &str) -> String {
    if let Some((before, after)) = split_block(text) {
        return format!("{before}{}{after}", block(before));
    }
    let mut out = String::with_capacity(text.len() + 200);
    out.push_str(text);
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
        out.push_str(NO_NEWLINE_NOTE);
    }
    let block = block(&out);
    out.push_str(&block);
    out
}

/// Returns `text` without yonk's block; everything else is kept byte for byte.
/// A final newline that installing added goes too, unless lines were added
/// after the block since: they would be glued to the line before it.
pub(crate) fn remove_block(text: &str) -> String {
    let Some((before, after)) = split_block(text) else {
        return text.to_owned();
    };
    let before = match before.strip_suffix(NO_NEWLINE_NOTE) {
        Some(rest) if rest.is_empty() => rest,
        Some(rest) if rest.ends_with('\n') => match after {
            "" => &rest[..rest.len() - 1],
            _ => rest,
        },
        _ => before,
    };
    format!("{before}{after}")
}

// --- merge check hooks (bead yonk-slg.16) ----------------------------------
//
// The merge driver sees one file at a time, so a break that spans files (a
// field one side removed and the other side's new code still reads) merges
// cleanly. These git hooks run `yonk check` over the whole merge before it is
// committed:
// - `pre-merge-commit`: a merge git completed on its own (`git merge`).
// - `pre-commit`: a merge concluded by `git commit` after conflicts were
//   resolved (does nothing when no merge is in progress).
// - `post-merge`: reports (cannot block) a merge commit that arrived without
//   the check, e.g. a fast-forward to someone else's merge or `--no-verify`.
// - `post-rewrite` (bead yonk-o1mg): reports (cannot block) a commit that
//   `git rebase` or `git pull --rebase` replayed into a cross-file break;
//   git runs none of the hooks above for the commits a rebase makes.
// - `post-commit` (bead yonk-1h13): reports (cannot block) a commit that
//   `git cherry-pick` made into a cross-file break without conflicts; a pick
//   finished after conflicts is stopped by `pre-commit` instead.
//
// Each hook holds a marked block (`BLOCK_START`..`BLOCK_END`). An existing
// shell hook gets the block inserted after its shebang line, so it runs first
// and the user's script still runs after it; any other hook is moved aside to
// `<name>.pre-yonk` and chained from a small wrapper. Uninstall reverses both
// byte for byte. When `yonk` is not on `PATH` the block does nothing, and
// `yonk check --hook` fails open on its own errors: only a found break stops a
// commit (exit [`HOOK_EXIT_BREAK`]).

/// Exit code of `yonk check --hook` when it found a break. Distinct from
/// clap's usage error (2), so an older `yonk` without `--hook` never blocks.
pub(crate) const HOOK_EXIT_BREAK: u8 = 3;

/// The hooks yonk installs, with the command each runs.
pub(crate) const MERGE_HOOKS: &[(&str, &str)] = &[
    (
        "pre-merge-commit",
        "yonk check --hook pre-merge-commit || test $? -ne 3 || exit 1",
    ),
    (
        "pre-commit",
        "yonk check --hook pre-commit || test $? -ne 3 || exit 1",
    ),
    ("post-merge", "yonk check --hook post-merge || :"),
    // A cherry-pick without conflicts runs no pre-commit hook (bead
    // yonk-1h13): report it after the commit. Ordinary commits exit at once.
    ("post-commit", "yonk check --hook post-commit || :"),
    // git passes the rewritten commits on stdin: copy them to a file and
    // point the rest of the script's stdin at it, so a user's own
    // post-rewrite script after this block still reads them.
    (
        "post-rewrite",
        "if [ \"$1\" = rebase ] \\\n    \
         && yonk_rw=\"$(git rev-parse --git-path yonk/post-rewrite)\" \\\n    \
         && mkdir -p \"${yonk_rw%/*}\" && cat >\"$yonk_rw\" && exec <\"$yonk_rw\"; then\n    \
         yonk check --hook post-rewrite <\"$yonk_rw\" || :\n    \
         rm -f \"$yonk_rw\"\n  \
         fi",
    ),
];

/// Suffix of a non-shell hook that yonk moved aside and chains to.
const CHAINED_SUFFIX: &str = ".pre-yonk";

/// What happened (or would happen) to one hook file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum HookAction {
    Created,
    Updated,
    Unchanged,
    Removed,
    /// Uninstall found no yonk block.
    Absent,
    /// Left alone, with the reason.
    Skipped(String),
}

/// One hook file and what was done to it.
#[derive(Clone, Debug)]
pub(crate) struct HookChange {
    pub path: PathBuf,
    pub action: HookAction,
}

/// The hooks directory of the repository `git rev-parse --git-path hooks`
/// printed (relative to `cwd` when not absolute). Honours `core.hooksPath`.
pub(crate) fn resolve_hooks_dir(cwd: &Path, git_path: &str) -> PathBuf {
    let p = Path::new(git_path);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        cwd.join(p)
    }
}

fn hook_block(cmd: &str) -> String {
    format!(
        "{BLOCK_START}\n\
         # Yonk: check every merge for semantic breaks across files before it is\n\
         # committed (`yonk setup --uninstall` or `yonk init --undo` removes this).\n\
         if command -v yonk >/dev/null 2>&1; then\n  {cmd}\nfi\n\
         {BLOCK_END}\n"
    )
}

/// The tail of the wrapper that chains to a moved-aside hook.
fn chain_tail(name: &str) -> String {
    format!(
        "h=\"$(dirname \"$0\")/{name}{CHAINED_SUFFIX}\"\n\
         if [ -x \"$h\" ]; then exec \"$h\" \"$@\"; fi\n"
    )
}

/// Whether git would run `text` with a POSIX-like shell: a shell shebang, or
/// none at all (git falls back to `sh` on `ENOEXEC`).
fn is_shell_script(text: &str) -> bool {
    let Some(rest) = text.strip_prefix("#!") else {
        return true;
    };
    let line = rest.lines().next().unwrap_or("");
    line.split_whitespace().any(|word| {
        let base = word.rsplit('/').next().unwrap_or(word);
        matches!(base, "sh" | "bash" | "dash" | "zsh" | "ksh" | "ash")
    })
}

/// `text` with `block` inserted after its shebang line (or at the top).
fn insert_after_shebang(text: &str, block: &str) -> String {
    let mut out = String::with_capacity(text.len() + block.len() + 1);
    if text.starts_with("#!") {
        match text.find('\n') {
            Some(i) => {
                out.push_str(&text[..=i]);
                out.push_str(block);
                out.push_str(&text[i + 1..]);
            }
            None => {
                out.push_str(text);
                out.push('\n');
                out.push_str(NO_NEWLINE_NOTE);
                out.push_str(block);
            }
        }
    } else {
        out.push_str(block);
        out.push_str(text);
    }
    out
}

/// Installs (`install`) or removes yonk's merge check hooks in `dir`. With
/// `dry_run`, only reports.
pub(crate) fn sync_merge_hooks(
    dir: &Path,
    install: bool,
    dry_run: bool,
) -> Result<Vec<HookChange>> {
    let mut changes = Vec::with_capacity(MERGE_HOOKS.len());
    for &(name, cmd) in MERGE_HOOKS {
        let path = dir.join(name);
        let action = if install {
            install_hook(&path, name, cmd, dry_run)?
        } else {
            remove_hook(&path, name, dry_run)?
        };
        changes.push(HookChange { path, action });
    }
    Ok(changes)
}

fn read_hook(path: &Path) -> Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(b) => Ok(Some(b)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("reading {}", path.display())),
    }
}

fn write_hook(path: &Path, text: &str, new: bool) -> Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
    }
    std::fs::write(path, text).with_context(|| format!("writing {}", path.display()))?;
    #[cfg(unix)]
    if new {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
            .with_context(|| format!("making {} executable", path.display()))?;
    }
    #[cfg(not(unix))]
    let _ = new;
    Ok(())
}

fn chained_path(path: &Path, name: &str) -> PathBuf {
    path.with_file_name(format!("{name}{CHAINED_SUFFIX}"))
}

fn install_hook(path: &Path, name: &str, cmd: &str, dry_run: bool) -> Result<HookAction> {
    let block = hook_block(cmd);
    let Some(bytes) = read_hook(path)? else {
        if !dry_run {
            write_hook(path, &format!("#!/bin/sh\n{block}"), true)?;
        }
        return Ok(HookAction::Created);
    };
    let text = String::from_utf8(bytes).ok();
    let want = match text.as_deref() {
        Some(t) if split_block(t).is_some() => install_block_with(t, &block),
        Some(t) if is_shell_script(t) => insert_after_shebang(t, &block),
        _ => {
            // Not a shell script: move it aside and chain to it.
            let chained = chained_path(path, name);
            if chained.exists() {
                return Ok(HookAction::Skipped(format!(
                    "{} is not a shell script and {} already exists",
                    path.display(),
                    chained.display()
                )));
            }
            if !dry_run {
                std::fs::rename(path, &chained).with_context(|| {
                    format!("moving {} to {}", path.display(), chained.display())
                })?;
                write_hook(
                    path,
                    &format!("#!/bin/sh\n{block}{}", chain_tail(name)),
                    true,
                )?;
            }
            return Ok(HookAction::Updated);
        }
    };
    if text.as_deref() == Some(want.as_str()) {
        return Ok(HookAction::Unchanged);
    }
    if !dry_run {
        write_hook(path, &want, false)?;
    }
    Ok(HookAction::Updated)
}

/// `text` with its yonk block replaced by `block`.
fn install_block_with(text: &str, block: &str) -> String {
    match split_block(text) {
        Some((before, after)) => format!("{before}{block}{after}"),
        None => text.to_owned(),
    }
}

fn remove_hook(path: &Path, name: &str, dry_run: bool) -> Result<HookAction> {
    let Some(text) = read_hook(path)?.and_then(|b| String::from_utf8(b).ok()) else {
        return Ok(HookAction::Absent);
    };
    if split_block(&text).is_none() {
        return Ok(HookAction::Absent);
    }
    let rest = remove_block(&text);
    let chained = chained_path(path, name);
    if dry_run {
        return Ok(HookAction::Removed);
    }
    if rest == format!("#!/bin/sh\n{}", chain_tail(name)) && chained.exists() {
        std::fs::rename(&chained, path)
            .with_context(|| format!("moving {} back to {}", chained.display(), path.display()))?;
    } else if rest.trim() == "#!/bin/sh" || rest.trim().is_empty() {
        std::fs::remove_file(path).with_context(|| format!("removing {}", path.display()))?;
    } else {
        write_hook(path, &rest, false)?;
    }
    Ok(HookAction::Removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bench::replay::{name_lines, name_pattern};
    use std::sync::atomic::{AtomicU32, Ordering};

    /// A unique temp directory, removed on drop (no tempfile dependency).
    pub(super) struct TempDir(pub(super) PathBuf);

    impl TempDir {
        pub(super) fn new(tag: &str) -> TempDir {
            static N: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "yonk-setup-{tag}-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("create temp dir");
            TempDir(path)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A temp repo with an isolated HOME and global config, so tests never
    /// touch the developer's real config.
    fn sandbox() -> (TempDir, Ctx) {
        let root = TempDir::new("repo");
        let repo = root.0.join("repo");
        let home = root.0.join("home");
        std::fs::create_dir_all(&repo).unwrap();
        std::fs::create_dir_all(&home).unwrap();
        let ctx = Ctx {
            cwd: repo,
            env: vec![
                ("HOME".into(), home.clone().into()),
                ("XDG_CONFIG_HOME".into(), home.join(".config").into()),
                ("GIT_CONFIG_GLOBAL".into(), home.join(".gitconfig").into()),
                ("GIT_CONFIG_NOSYSTEM".into(), "1".into()),
            ],
        };
        ctx.git_ok(&["init", "-q"]).unwrap();
        // macOS and Windows init with core.ignorecase=true, which makes
        // .gitattributes match case-insensitively; the routing tests pin
        // git's case-sensitive matching, as on Linux.
        ctx.git_ok(&["config", "core.ignorecase", "false"]).unwrap();
        (root, ctx)
    }

    fn run_setup(ctx: &Ctx, args: SetupArgs) -> String {
        let mut out = Vec::new();
        execute(&args, ctx, &mut out).expect("setup succeeds");
        String::from_utf8(out).unwrap()
    }

    fn read(path: &Path) -> String {
        std::fs::read_to_string(path).unwrap_or_default()
    }

    #[test]
    fn rerunning_updates_the_command_an_earlier_version_wrote() {
        let (_tmp, ctx) = sandbox();
        run_setup(&ctx, SetupArgs::default());
        let old = "yonk merge --marker-size %L %O %A %B %P";
        ctx.git_ok(&["config", "--local", "merge.yonk.driver", old])
            .unwrap();
        run_setup(&ctx, SetupArgs::default());
        assert_eq!(
            ctx.git_ok(&["config", "--local", "merge.yonk.driver"])
                .unwrap(),
            "yonk merge --marker-size %L %O %A %B %P --theirs-label=%Y"
        );
    }

    #[test]
    fn install_writes_config_and_attributes() {
        let (_tmp, ctx) = sandbox();
        let out = run_setup(&ctx, SetupArgs::default());
        assert_eq!(
            ctx.git_ok(&["config", "--local", "merge.yonk.driver"])
                .unwrap(),
            DRIVER_CMD
        );
        assert_eq!(
            ctx.git_ok(&["config", "--local", "merge.yonk.name"])
                .unwrap(),
            DRIVER_NAME
        );
        assert_eq!(
            ctx.git_ok(&["config", "--local", INSTALLED_BY_KEY])
                .unwrap(),
            "setup",
            "marks the driver as yonk setup's, for `yonk init`"
        );
        let attrs = read(&ctx.cwd.join(".gitattributes"));
        assert_eq!(attrs, block(""));
        assert!(out.contains("[merge-tools.yonk]"), "prints the jj snippet");
        // git itself sees the attribute.
        let check = ctx
            .git_ok(&["check-attr", "merge", "--", "src/a.ts", "b.py", "c.rs"])
            .unwrap();
        assert!(check.contains("src/a.ts: merge: yonk"), "{check}");
        assert!(check.contains("b.py: merge: yonk"), "{check}");
        assert!(check.contains("c.rs: merge: yonk"), "{check}");
    }

    /// A repo line that only asks for git's line merge (`merge=text`, plain
    /// `merge`): the block goes after it, and in one `.gitattributes` the
    /// later line wins, so the lockfile reaches the driver. (`-merge` is
    /// kept instead, yonk-9m6a: see `block_keeps_the_repos_own_merge_drivers`.)
    #[test]
    fn block_overrides_an_earlier_line_merge_attribute() {
        let (_tmp, ctx) = sandbox();
        let path = ctx.cwd.join(".gitattributes");
        std::fs::write(
            &path,
            "package-lock.json -diff merge=text\npnpm-lock.yaml merge\n",
        )
        .unwrap();
        run_setup(&ctx, SetupArgs::default());
        let check = ctx
            .git_ok(&[
                "check-attr",
                "merge",
                "diff",
                "--",
                "package-lock.json",
                "web/pnpm-lock.yaml",
            ])
            .unwrap();
        assert!(check.contains("package-lock.json: merge: yonk"), "{check}");
        assert!(check.contains("web/pnpm-lock.yaml: merge: yonk"), "{check}");
        // Only `merge` changes: the repo's `-diff` stays.
        assert!(check.contains("package-lock.json: diff: unset"), "{check}");
    }

    /// yonk-c4k7: every extension of every registered pack, including the
    /// rarer ones (`.java`, `.mts`, `.cts`, `.pyi`, `.rs`), reaches the
    /// driver as git itself reads the installed attributes, at any depth and
    /// in any case git's own matching allows; files with no pack do not.
    #[test]
    fn setup_routes_every_pack_extension_in_git() {
        let (_tmp, ctx) = sandbox();
        run_setup(&ctx, SetupArgs::default());
        let mut paths: Vec<String> = [
            "src/Main.java",
            "lib/x.mts",
            "lib/x.cts",
            "stubs/m.pyi",
            "crates/a/src/lib.rs",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        for lang in yonk_core::Language::all() {
            for ext in lang.extensions() {
                paths.push(format!("deep/dir/f.{ext}"));
            }
        }
        for path in &paths {
            let out = ctx.git_ok(&["check-attr", "merge", "--", path]).unwrap();
            assert_eq!(out, format!("{path}: merge: yonk"), "{path}");
            assert!(crate::bench::replay::routed_to_yonk(path), "{path}");
        }
        // No pack, no structured driver: git merges these as usual.
        for path in [
            "notes.rst",
            "x.javax",
            "x.pyc",
            "x.class",
            "Main.kt",
            "logo.png",
            "Makefile",
        ] {
            let out = ctx.git_ok(&["check-attr", "merge", "--", path]).unwrap();
            assert_eq!(out, format!("{path}: merge: unspecified"), "{path}");
            assert!(!crate::bench::replay::routed_to_yonk(path), "{path}");
        }
    }

    /// yonk-fqdj: `yonk setup` routes `*.txt` and `*.in` files in a
    /// `requirements/` or `constraints/` directory (at any depth) to the
    /// driver, git agrees, and the bench replay routes the same paths.
    #[test]
    fn install_routes_requirements_dirs() {
        use yonk_core::structured::{line_set::Flavor, Format};
        let (_tmp, ctx) = sandbox();
        run_setup(&ctx, SetupArgs::default());
        let b = block("");
        for p in yonk_core::structured::ATTR_PATH_PATTERNS {
            let line = format!("{p} merge=yonk");
            assert_eq!(b.lines().filter(|l| *l == line).count(), 1, "{line}\n{b}");
        }
        let requirements = Some(Format::LineSet(Flavor::Requirements));
        // `None`: not routed. Another `*.txt` file is routed, but not merged
        // as requirements.
        for (path, want) in [
            ("requirements/dev.txt", Some(requirements)),
            ("requirements/docs.in", Some(requirements)),
            ("backend/requirements/prod.txt", Some(requirements)),
            ("constraints/py311.txt", Some(requirements)),
            ("a/b/constraints/pins.in", Some(requirements)),
            ("requirements/.txt", Some(None)),
            ("requirements/sub/dev.txt", Some(None)),
            ("my-requirements/dev.txt", Some(None)),
            ("Requirements/dev.txt", Some(None)),
            ("requirements/dev.TXT", None),
            ("requirements/dev.cfg", None),
            ("docs/pins.in", None),
            ("requirements.txt/a.txt", Some(None)),
        ] {
            let out = ctx.git_ok(&["check-attr", "merge", "--", path]).unwrap();
            let attr = if want.is_some() {
                "yonk"
            } else {
                "unspecified"
            };
            assert_eq!(out, format!("{path}: merge: {attr}"), "{path}");
            let routed = crate::bench::replay::routed_to_yonk(path);
            assert_eq!(routed, want.is_some(), "{path}");
            // What git sends to the driver, the driver merges as requirements
            // (`requirements/.txt` has no stem: the line merge, as before).
            if let Some(format) = want {
                let got = yonk_core::structured::format_for(Path::new(path));
                assert_eq!(got, format, "{path}");
            }
        }
    }

    /// yonk-a03h: `yonk setup` routes GitHub Actions workflows
    /// (`.github/workflows/*.yml`, `*.yaml`, at any depth) to the driver,
    /// git agrees, the bench replay routes the same paths, and the driver
    /// merges each routed workflow as `uses:` pins.
    #[test]
    fn install_routes_github_workflows() {
        use yonk_core::structured::Format;
        let (_tmp, ctx) = sandbox();
        run_setup(&ctx, SetupArgs::default());
        let b = block("");
        for line in [
            "**/.github/workflows/*.yml merge=yonk",
            "**/.github/workflows/*.yaml merge=yonk",
        ] {
            assert_eq!(b.lines().filter(|l| *l == line).count(), 1, "{line}\n{b}");
        }
        // `None`: not routed.
        for (path, want) in [
            (".github/workflows/ci.yml", Some(Format::GhaPins)),
            (".github/workflows/release.yaml", Some(Format::GhaPins)),
            ("sub/.github/workflows/ci.yml", Some(Format::GhaPins)),
            ("a/b/.github/workflows/ci.yaml", Some(Format::GhaPins)),
            // `action.yml` is routed by name, anywhere.
            (".github/actions/setup/action.yml", Some(Format::GhaPins)),
            (".github/workflows/sub/ci.yml", Some(Format::YamlSideBySide)),
            (".github/workflows/ci.yml.bak", None),
            (".github/workflows/README.md", Some(Format::Markdown)),
            (".github/ci.yml", Some(Format::YamlSideBySide)),
            ("workflows/ci.yml", Some(Format::YamlSideBySide)),
            ("x.github/workflows/ci.yml", Some(Format::YamlSideBySide)),
            (".github/dependabot.yml", Some(Format::YamlSideBySide)),
            (".github/workflows/ci.YML", None),
            ("ci.yml", Some(Format::YamlSideBySide)),
        ] {
            let out = ctx.git_ok(&["check-attr", "merge", "--", path]).unwrap();
            let attr = if want.is_some() {
                "yonk"
            } else {
                "unspecified"
            };
            assert_eq!(out, format!("{path}: merge: {attr}"), "{path}");
            let routed = crate::bench::replay::routed_to_yonk(path);
            assert_eq!(routed, want.is_some(), "{path}");
            let format = yonk_core::structured::format_for(Path::new(path));
            assert_eq!(format, want, "{path}");
        }
    }

    /// yonk-7v72: `yonk setup` routes Docker Compose files
    /// (`docker-compose.yml`, `compose.yaml` and their `.<variant>` forms, at
    /// any depth) to the driver, git agrees, the bench replay routes the same
    /// paths, and the driver merges each one as YAML config, not workflows.
    #[test]
    fn install_routes_compose_files() {
        use yonk_core::structured::Format;
        let (_tmp, ctx) = sandbox();
        run_setup(&ctx, SetupArgs::default());
        let b = block("");
        for line in [
            "docker-compose.yml merge=yonk",
            "docker-compose.*.yaml merge=yonk",
            "compose.yaml merge=yonk",
            "compose.*.yml merge=yonk",
        ] {
            assert_eq!(b.lines().filter(|l| *l == line).count(), 1, "{line}\n{b}");
        }
        // `None`: not routed.
        for (path, want) in [
            ("docker-compose.yml", Some(Format::YamlConfig)),
            ("docker-compose.yaml", Some(Format::YamlConfig)),
            ("compose.yml", Some(Format::YamlConfig)),
            ("deploy/compose.yaml", Some(Format::YamlConfig)),
            ("docker-compose.override.yml", Some(Format::YamlConfig)),
            ("a/b/compose.prod.yaml", Some(Format::YamlConfig)),
            ("composer.yml", Some(Format::YamlSideBySide)),
            ("docker-compose-dev.yml", Some(Format::YamlSideBySide)),
            ("my-compose.yml", Some(Format::YamlSideBySide)),
            ("compose.yml.bak", None),
            ("docker-compose.YML", None),
        ] {
            let out = ctx.git_ok(&["check-attr", "merge", "--", path]).unwrap();
            let attr = if want.is_some() {
                "yonk"
            } else {
                "unspecified"
            };
            assert_eq!(out, format!("{path}: merge: {attr}"), "{path}");
            let routed = crate::bench::replay::routed_to_yonk(path);
            assert_eq!(routed, want.is_some(), "{path}");
            let format = yonk_core::structured::format_for(Path::new(path));
            assert_eq!(format, want, "{path}");
        }
    }

    /// yonk-c4k7: an extension line (`*.<ext> merge=yonk`) is written only
    /// for an extension a registered language pack parses, or for a pattern a
    /// structured driver owns (`*.md`, `*.csproj`); never a language without
    /// a pack.
    #[test]
    fn block_routes_extensions_only_where_a_pack_exists() {
        let structured: Vec<&str> = yonk_core::structured::ATTR_PATTERNS
            .iter()
            .chain(yonk_core::structured::changelog::ATTR_PATTERNS)
            .copied()
            .collect();
        let b = block("");
        let mut seen = 0;
        for line in b.lines() {
            let Some(pattern) = line.strip_suffix(" merge=yonk") else {
                continue;
            };
            let Some(ext) = pattern.strip_prefix("*.") else {
                continue;
            };
            if structured.contains(&pattern) {
                continue;
            }
            let lang = yonk_core::Language::from_path(std::path::Path::new(&format!("f.{ext}")))
                .unwrap_or_else(|| panic!("{pattern} has no language pack\n{b}"));
            assert!(lang.extensions().contains(&ext), "{lang} {ext}");
            seen += 1;
        }
        let pack_exts: usize = yonk_core::Language::all()
            .map(|l| l.extensions().len())
            .sum();
        assert_eq!(seen, pack_exts, "one line per pack extension\n{b}");
        for want in ["java", "mts", "cts", "pyi"] {
            assert!(b.contains(&format!("\n*.{want} merge=yonk\n")), "{want}");
        }
        for absent in ["kt", "c", "cpp", "rb", "swift", "class"] {
            assert!(
                !b.contains(&format!("\n*.{absent} merge=yonk\n")),
                "{absent}"
            );
        }
    }

    /// The prose in docs/HOW_IT_WORKS.md names every routed extension, so it
    /// cannot fall behind the pack registry again.
    #[test]
    fn how_it_works_names_every_routed_extension() {
        let doc = include_str!("../../../docs/HOW_IT_WORKS.md");
        let start = doc.find("### 0. Git calls the driver").expect("step 0");
        let step0 = &doc[start..];
        let step0 = &step0[..step0[1..].find("\n### ").map_or(step0.len(), |i| i + 1)];
        // Only tests have the C# pack (feature `csharp`): what ships has not.
        let shipped = yonk_core::Language::all().filter(|l| l.name() != "csharp");
        for lang in shipped {
            for ext in lang.extensions() {
                assert!(step0.contains(&format!("`*.{ext}`")), "{lang} {ext}");
            }
        }
        assert!(!step0.contains("does not add them yet"), "stale note");
    }

    /// Bead yonk-m7lb: a repo's explicit `merge=union` (flask's
    /// `CHANGES.rst`) or custom driver stays the repo's: the block repeats
    /// it after Yonk's lines. So does `-merge` (yonk-9m6a: nest's lockfile
    /// keeps its conflict); `merge=text` is overridden, and a file the repo
    /// left alone goes to Yonk.
    #[test]
    fn block_keeps_the_repos_own_merge_drivers() {
        let (_tmp, ctx) = sandbox();
        let path = ctx.cwd.join(".gitattributes");
        std::fs::write(
            &path,
            "CHANGES.rst merge=union\n*.lock merge=lockmerge\npackage-lock.json -diff -merge\npackage.json merge=text\n",
        )
        .unwrap();
        let out = run_setup(&ctx, SetupArgs::default());
        assert!(
            out.contains("keeping this repo's own merge setting: CHANGES.rst merge=union"),
            "{out}"
        );
        assert!(
            out.contains("keeping this repo's own merge setting: package-lock.json -merge"),
            "{out}"
        );
        let paths = [
            ("CHANGES.rst", "union"),
            ("docs/CHANGES.rst", "union"),
            ("CHANGELOG.md", "yonk"),
            ("yarn.lock", "lockmerge"),
            ("package-lock.json", "unset"),
            ("web/package-lock.json", "unset"),
            ("package.json", "yonk"),
            ("src/a.ts", "yonk"),
        ];
        let check = |paths: &[(&str, &str)]| {
            for (p, want) in paths {
                let got = ctx.git_ok(&["check-attr", "merge", "--", p]).unwrap();
                assert_eq!(got, format!("{p}: merge: {want}"));
            }
        };
        check(&paths);
        // Re-running is a no-op; a changed repo line is picked up on re-run.
        let first = read(&path);
        run_setup(&ctx, SetupArgs::default());
        assert_eq!(read(&path), first);
        std::fs::write(&path, first.replace("CHANGES.rst merge=union\n", "")).unwrap();
        run_setup(&ctx, SetupArgs::default());
        assert!(
            !read(&path).contains("CHANGES.rst merge=union"),
            "{}",
            read(&path)
        );
        check(&[("CHANGES.rst", "yonk"), ("yarn.lock", "lockmerge")]);
        // Uninstall leaves the repo's own lines byte for byte.
        run_setup(
            &ctx,
            SetupArgs {
                uninstall: true,
                ..SetupArgs::default()
            },
        );
        assert_eq!(
            read(&path),
            "*.lock merge=lockmerge\npackage-lock.json -diff -merge\npackage.json merge=text\n"
        );
    }

    /// yonk-c4k7 on top of yonk-m7lb: the newly routed extensions still
    /// yield to a repo's own driver for them (`*.java merge=javamerge`).
    #[test]
    fn new_extensions_keep_the_repos_own_driver() {
        let (_tmp, ctx) = sandbox();
        std::fs::write(
            ctx.cwd.join(".gitattributes"),
            "*.java merge=javamerge\n*.pyi merge=union\n",
        )
        .unwrap();
        run_setup(&ctx, SetupArgs::default());
        for (p, want) in [
            ("src/Main.java", "javamerge"),
            ("stubs/m.pyi", "union"),
            ("lib/x.mts", "yonk"),
            ("lib/x.cts", "yonk"),
        ] {
            let got = ctx.git_ok(&["check-attr", "merge", "--", p]).unwrap();
            assert_eq!(got, format!("{p}: merge: {want}"));
        }
    }

    /// A driver line a later line overrides with an overlapping pattern is
    /// not repeated: the repo's last word for those files was git's line
    /// merge, which Yonk's lines override as before. A later `-merge` is
    /// itself kept, after the driver line, so both stay the repo's.
    #[test]
    fn overridden_driver_line_is_not_repeated() {
        let (_tmp, ctx) = sandbox();
        std::fs::write(
            ctx.cwd.join(".gitattributes"),
            "*.rst merge=union\nCHANGES.rst merge=text\n*.md merge=union\nCHANGELOG.md -merge\n",
        )
        .unwrap();
        run_setup(&ctx, SetupArgs::default());
        for (p, want) in [
            ("CHANGES.rst", "yonk"),
            ("index.rst", "union"),
            ("CHANGELOG.md", "unset"),
            ("README.md", "union"),
        ] {
            let got = ctx.git_ok(&["check-attr", "merge", "--", p]).unwrap();
            assert_eq!(got, format!("{p}: merge: {want}"));
        }
    }

    #[test]
    fn block_routes_every_registered_pack() {
        let b = block("");
        for want in [
            "*.ts merge=yonk",
            "*.tsx merge=yonk",
            "*.js merge=yonk",
            "*.py merge=yonk",
            "*.go merge=yonk",
            "*.rs merge=yonk",
        ] {
            assert_eq!(b.lines().filter(|l| *l == want).count(), 1, "{want}\n{b}");
        }
        for lang in yonk_core::Language::all() {
            for ext in lang.extensions() {
                assert!(
                    b.contains(&format!("\n*.{ext} merge=yonk\n")),
                    "{lang} {ext}"
                );
            }
        }
        for lang in yonk_core::Language::all() {
            for name in lang.filenames() {
                let want = format!("{} merge=yonk", name_pattern(name).expect("plain name"));
                assert_eq!(b.lines().filter(|l| *l == want).count(), 1, "{lang} {name}");
            }
        }
        // The core crate's test-only toy pack is not compiled into the CLI.
        assert!(!b.contains("*.toy"), "{b}");
        assert!(!b.contains("TOYBUILD"), "{b}");
        // No slash, so git matches at any depth; the only exceptions are
        // the directory patterns, which start with `**/` for the same reason.
        let path_line = |l: &str| {
            yonk_core::structured::ATTR_PATH_PATTERNS
                .iter()
                .any(|p| p.starts_with("**/") && l == format!("{p} merge=yonk"))
        };
        assert!(b.lines().all(|l| l == BLOCK_START
            || l == BLOCK_END
            || path_line(l)
            || (!l.contains('/') && l.ends_with(" merge=yonk"))));
        // Every line once.
        let lines: Vec<_> = b.lines().collect();
        let unique: std::collections::HashSet<_> = lines.iter().collect();
        assert_eq!(unique.len(), lines.len(), "{b}");
    }

    #[test]
    fn name_pattern_escapes_or_skips() {
        let cases: &[(&str, Option<&str>)] = &[
            ("BUILD", Some("BUILD")),
            ("Dockerfile", Some("Dockerfile")),
            ("BUILD.bazel", Some("BUILD.bazel")),
            ("a?[c]", Some("a\\?\\[c]")),
            // One `*` is the pack's own glob and stays one.
            ("Dockerfile.*", Some("Dockerfile.*")),
            ("*.Dockerfile", Some("*.Dockerfile")),
            ("a*b?", Some("a*b\\?")),
            // More than one `*` never matches a file in the pack either.
            ("a**", None),
            ("*a*", None),
            ("back\\slash", Some("back\\\\slash")),
            ("#hash", Some("\\#hash")),
            ("!bang", Some("\\!bang")),
            ("mid#!", Some("mid#!")),
            ("", None),
            ("a/BUILD", None),
            ("has space", None),
            ("tab\tname", None),
            ("quo\"te", None),
        ];
        for (name, want) in cases {
            assert_eq!(name_pattern(name).as_deref(), *want, "{name:?}");
        }
        let lines: Vec<_> = name_lines(["BUILD", "bad name", "WORKSPACE"].into_iter()).collect();
        assert_eq!(lines, ["BUILD merge=yonk", "WORKSPACE merge=yonk"]);
    }

    /// The file-name lines route exactly that name (or, for a one-`*` glob,
    /// the names it matches), at any depth, as git itself reads them: no
    /// other prefix, suffix or case variant, no directory. The bench
    /// replay's model of the same lines agrees with git on every path.
    #[test]
    fn file_name_lines_route_exact_names_in_git() {
        let (_tmp, ctx) = sandbox();
        let names = [
            "BUILD",
            "TOYBUILD.py",
            "we?rd[1]",
            "#hash",
            "!bang",
            "Dockerfile.*",
            "*.Dockerfile",
        ];
        let attrs: String = name_lines(names.into_iter()).map(|l| l + "\n").collect();
        std::fs::write(ctx.cwd.join(".gitattributes"), attrs).unwrap();
        let routed = [
            "BUILD",
            "a/b/BUILD",
            "TOYBUILD.py",
            "pkg/TOYBUILD.py",
            "we?rd[1]",
            "#hash",
            "x/!bang",
            "Dockerfile.dev",
            "ci/Dockerfile.a.b",
            "api.Dockerfile",
            "deploy/web.Dockerfile",
        ];
        let not_routed = [
            "BUILD.bak",
            "MYBUILD",
            "build",
            "BUILD/rules.py",
            "TOYBUILD",
            "weXrd1",
            "weXrd[1]",
            "werd[1]",
            "hash",
            "Dockerfile",
            "dockerfile.dev",
            "api.Dockerfile.bak",
        ];
        let modelled = |path: &str| {
            let file = path.rsplit('/').next().unwrap_or(path);
            names
                .iter()
                .any(|n| crate::bench::replay::pack_file_name_routed(n, file))
        };
        for path in routed {
            let out = ctx.git_ok(&["check-attr", "merge", "--", path]).unwrap();
            assert_eq!(out, format!("{path}: merge: yonk"), "{path}");
            assert!(modelled(path), "{path}");
        }
        for path in not_routed {
            let out = ctx.git_ok(&["check-attr", "merge", "--", path]).unwrap();
            assert_eq!(out, format!("{path}: merge: unspecified"), "{path}");
            assert!(!modelled(path), "{path}");
        }
    }

    #[test]
    fn rerun_is_idempotent() {
        let (_tmp, ctx) = sandbox();
        let path = ctx.cwd.join(".gitattributes");
        std::fs::write(&path, "*.png binary\n").unwrap();
        run_setup(&ctx, SetupArgs::default());
        let first = read(&path);
        let out = run_setup(&ctx, SetupArgs::default());
        assert_eq!(read(&path), first);
        assert!(out.contains("already up to date"), "{out}");
        assert_eq!(first.matches(BLOCK_START).count(), 1);
        assert_eq!(first.matches("*.go merge=yonk").count(), 1);
        assert_eq!(first.matches("*.rs merge=yonk").count(), 1);
        let drivers = ctx
            .git_ok(&["config", "--local", "--get-all", "merge.yonk.driver"])
            .unwrap();
        assert_eq!(drivers.lines().count(), 1);
    }

    #[test]
    fn uninstall_removes_block_and_keeps_other_attributes() {
        let (_tmp, ctx) = sandbox();
        let path = ctx.cwd.join(".gitattributes");
        std::fs::write(&path, "*.png binary\n").unwrap();
        run_setup(&ctx, SetupArgs::default());
        std::fs::write(&path, format!("{}*.md text eol=lf\n", read(&path))).unwrap();
        let out = run_setup(
            &ctx,
            SetupArgs {
                uninstall: true,
                ..SetupArgs::default()
            },
        );
        assert!(!out.contains("[merge-tools.yonk]"));
        assert_eq!(read(&path), "*.png binary\n*.md text eol=lf\n");
        let (code, _) = ctx
            .git(&["config", "--local", "--get", "merge.yonk.driver"])
            .unwrap();
        assert_ne!(code, 0, "driver config removed");
        // A second uninstall is a no-op, not an error.
        run_setup(
            &ctx,
            SetupArgs {
                uninstall: true,
                ..SetupArgs::default()
            },
        );
        assert_eq!(read(&path), "*.png binary\n*.md text eol=lf\n");
    }

    #[test]
    fn dry_run_writes_nothing() {
        let (_tmp, ctx) = sandbox();
        let out = run_setup(
            &ctx,
            SetupArgs {
                dry_run: true,
                ..SetupArgs::default()
            },
        );
        assert!(
            out.contains("would set git config merge.yonk.driver"),
            "{out}"
        );
        assert!(out.contains("*.py merge=yonk"), "{out}");
        assert!(!ctx.cwd.join(".gitattributes").exists());
        let (code, _) = ctx
            .git(&["config", "--local", "--get", "merge.yonk.driver"])
            .unwrap();
        assert_ne!(code, 0);
    }

    #[test]
    fn global_writes_user_config_and_global_attributes() {
        let (tmp, ctx) = sandbox();
        run_setup(
            &ctx,
            SetupArgs {
                global: true,
                ..SetupArgs::default()
            },
        );
        let gitconfig = read(&tmp.0.join("home/.gitconfig"));
        assert!(
            gitconfig.contains("driver = yonk merge --marker-size %L %O %A %B %P"),
            "{gitconfig}"
        );
        let attrs_path = tmp.0.join("home/.config/git/attributes");
        assert_eq!(read(&attrs_path), block(""));
        assert!(!ctx.cwd.join(".gitattributes").exists(), "repo untouched");
        let (code, _) = ctx
            .git(&["config", "--local", "--get", "merge.yonk.driver"])
            .unwrap();
        assert_ne!(code, 0, "local config untouched");
        let check = ctx.git_ok(&["check-attr", "merge", "--", "x.go"]).unwrap();
        assert!(check.contains("merge: yonk"), "{check}");

        run_setup(
            &ctx,
            SetupArgs {
                global: true,
                uninstall: true,
                ..SetupArgs::default()
            },
        );
        assert_eq!(read(&attrs_path), "");
        assert!(!read(&tmp.0.join("home/.gitconfig")).contains("yonk"));
    }

    #[test]
    fn global_respects_core_attributes_file() {
        let (tmp, ctx) = sandbox();
        ctx.git_ok(&[
            "config",
            "--global",
            "core.attributesFile",
            "~/custom-attrs",
        ])
        .unwrap();
        run_setup(
            &ctx,
            SetupArgs {
                global: true,
                ..SetupArgs::default()
            },
        );
        assert_eq!(read(&tmp.0.join("home/custom-attrs")), block(""));
    }

    #[test]
    fn outside_a_repo_is_an_error_not_a_panic() {
        let (tmp, mut ctx) = sandbox();
        let outside = tmp.0.join("home");
        ctx.cwd = outside.clone();
        ctx.env
            .push(("GIT_CEILING_DIRECTORIES".into(), tmp.0.clone().into()));
        let mut out = Vec::new();
        let err = execute(&SetupArgs::default(), &ctx, &mut out).unwrap_err();
        assert!(err.to_string().contains("not inside a git repository"));
    }

    #[test]
    fn block_edits_table() {
        let b = block("");
        let cases: &[(&str, String, String)] = &[
            ("empty", String::new(), b.clone()),
            (
                "no trailing newline",
                "*.png merge=text".into(),
                format!("*.png merge=text\n{NO_NEWLINE_NOTE}{b}"),
            ),
            (
                "stale block replaced in place",
                format!("a\n{BLOCK_START}\n*.ts merge=yonk\n{BLOCK_END}\nz\n"),
                format!("a\n{b}z\n"),
            ),
        ];
        for (name, input, want) in cases {
            assert_eq!(&install_block(input), want, "install: {name}");
            assert_eq!(install_block(want), *want, "install is idempotent: {name}");
        }
        assert_eq!(remove_block(&format!("a\n{b}z\n")), "a\nz\n");
        assert_eq!(
            remove_block("a\n# >>> yonk\nno end\n"),
            "a\n# >>> yonk\nno end\n"
        );
    }

    #[test]
    fn bench_replay_routes_the_same_files() {
        let b = block("");
        let inner: String = b
            .lines()
            .filter(|l| *l != BLOCK_START && *l != BLOCK_END)
            .map(|l| format!("{l}\n"))
            .collect();
        assert_eq!(inner, crate::bench::replay::yonk_attr_text());
        for path in [
            "src/lib.rs",
            "src/Main.java",
            "app.ts",
            "m.py",
            "go.sum",
            "go.work.sum",
            "CHANGELOG-1.x.md",
        ] {
            assert!(crate::bench::replay::routed_to_yonk(path), "{path}");
        }
        for line in [
            "*.rs merge=yonk",
            "*.java merge=yonk",
            "CHANGELOG* merge=yonk",
        ] {
            assert_eq!(b.lines().filter(|l| *l == line).count(), 1, "{line}\n{b}");
        }
    }

    #[test]
    fn block_routes_structured_files() {
        let b = block("");
        for want in [
            "package.json merge=yonk",
            "package-lock.json merge=yonk",
            "pnpm-lock.yaml merge=yonk",
            "go.sum merge=yonk",
            "go.work.sum merge=yonk",
            "CHANGELOG* merge=yonk",
            "History* merge=yonk",
            "NEWS* merge=yonk",
            "*.txt merge=yonk",
            "*.prisma merge=yonk",
            ".env.example merge=yonk",
            "*.yml merge=yonk",
            "*.yaml merge=yonk",
        ] {
            assert_eq!(b.lines().filter(|l| *l == want).count(), 1, "{want}\n{b}");
        }
        for name in yonk_core::structured::ATTR_PATTERNS {
            // `.env.example` has no format: it is merged by lines and checked.
            let format = yonk_core::structured::format_for(Path::new(name));
            assert_eq!(format.is_none(), *name == ".env.example", "{name}");
        }
        // Changelogs get only the globs: no line per name, which the globs
        // already cover.
        for name in [
            "CHANGELOG",
            "CHANGELOG.md",
            "CHANGELOG.rst",
            "CHANGELOG.txt",
            "CHANGES",
            "CHANGES.md",
            "CHANGES.rst",
            "CHANGES.txt",
            "HISTORY.md",
            "HISTORY.rst",
            "History.md",
            "History.rst",
            "NEWS",
            "NEWS.md",
            "NEWS.rst",
        ] {
            let line = format!("{name} merge=yonk");
            assert!(!b.lines().any(|l| l == line), "{line}\n{b}");
            assert!(crate::bench::replay::routed_to_yonk(name), "{name}");
            assert!(
                crate::bench::replay::routed_to_yonk(&format!("docs/{name}")),
                "docs/{name}"
            );
        }
        assert!(b.ends_with(&format!("{BLOCK_END}\n")), "{b}");
    }

    #[test]
    fn docs_jj_snippet_matches() {
        let doc = include_str!("../../../docs/jj.md");
        assert!(
            doc.contains(JJ_SNIPPET),
            "docs/jj.md must contain JJ_SNIPPET verbatim"
        );
    }

    // --- merge check hooks

    fn hooks_dir(ctx: &Ctx) -> PathBuf {
        ctx.cwd.join(".git/hooks")
    }

    #[test]
    fn setup_installs_merge_check_hooks_idempotently() {
        let (_tmp, ctx) = sandbox();
        let out = run_setup(&ctx, SetupArgs::default());
        for (name, cmd) in MERGE_HOOKS {
            let text = read(&hooks_dir(&ctx).join(name));
            assert!(
                text.starts_with("#!/bin/sh\n# >>> yonk\n"),
                "{name}: {text}"
            );
            assert!(text.contains(cmd), "{name}: {text}");
            assert!(out.contains("create git hook"), "{out}");
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = std::fs::metadata(hooks_dir(&ctx).join(name))
                    .unwrap()
                    .permissions()
                    .mode();
                assert_eq!(mode & 0o111, 0o111, "{name} is executable");
            }
        }
        let out = run_setup(&ctx, SetupArgs::default());
        assert!(!out.contains("git hook"), "rerun changes no hook: {out}");
        let before = read(&hooks_dir(&ctx).join("pre-commit"));
        assert_eq!(before.matches(BLOCK_START).count(), 1);
    }

    #[test]
    fn hook_edits_table() {
        // (name, existing hook, expected install result is a block insert)
        let block = hook_block("yonk check --hook pre-commit || test $? -ne 3 || exit 1");
        let cases: &[(&str, &str, String)] = &[
            (
                "sh",
                "#!/bin/sh\necho hi\n",
                format!("#!/bin/sh\n{block}echo hi\n"),
            ),
            (
                "env bash",
                "#!/usr/bin/env bash\nset -e\n",
                format!("#!/usr/bin/env bash\n{block}set -e\n"),
            ),
            (
                "no newline",
                "#!/bin/sh",
                format!("#!/bin/sh\n{NO_NEWLINE_NOTE}{block}"),
            ),
            ("no shebang", "echo hi\n", format!("{block}echo hi\n")),
        ];
        for (label, existing, want) in cases {
            let (_tmp, ctx) = sandbox();
            let dir = hooks_dir(&ctx);
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("pre-commit"), existing).unwrap();
            sync_merge_hooks(&dir, true, false).unwrap();
            assert_eq!(&read(&dir.join("pre-commit")), want, "{label}");
            sync_merge_hooks(&dir, false, false).unwrap();
            let back = if *label == "no newline" {
                "#!/bin/sh\n"
            } else {
                existing
            };
            // A hook that held only a shebang is gone after uninstall.
            if back.trim() == "#!/bin/sh" {
                assert!(!dir.join("pre-commit").exists(), "{label}");
            } else {
                assert_eq!(read(&dir.join("pre-commit")), *back, "{label}");
            }
        }
    }

    #[test]
    fn non_shell_hook_is_moved_aside_chained_and_restored() {
        let (_tmp, ctx) = sandbox();
        let dir = hooks_dir(&ctx);
        std::fs::create_dir_all(&dir).unwrap();
        let py = "#!/usr/bin/env python3\nprint('hi')\n";
        std::fs::write(dir.join("post-merge"), py).unwrap();
        let changes = sync_merge_hooks(&dir, true, false).unwrap();
        assert!(changes
            .iter()
            .any(|c| c.path.ends_with("post-merge") && c.action == HookAction::Updated));
        assert_eq!(read(&dir.join("post-merge.pre-yonk")), py);
        let wrapper = read(&dir.join("post-merge"));
        assert!(wrapper.contains("post-merge.pre-yonk"), "{wrapper}");
        // Idempotent: the wrapper now holds the block.
        let again = sync_merge_hooks(&dir, true, false).unwrap();
        assert!(
            again.iter().all(|c| c.action == HookAction::Unchanged),
            "{again:?}"
        );
        sync_merge_hooks(&dir, false, false).unwrap();
        assert_eq!(read(&dir.join("post-merge")), py);
        assert!(!dir.join("post-merge.pre-yonk").exists());
    }

    #[test]
    fn hook_dry_run_and_opt_out_write_nothing() {
        let (_tmp, ctx) = sandbox();
        let out = run_setup(
            &ctx,
            SetupArgs {
                dry_run: true,
                ..SetupArgs::default()
            },
        );
        assert!(out.contains("would create git hook"), "{out}");
        assert!(!hooks_dir(&ctx).join("pre-merge-commit").exists());
        run_setup(
            &ctx,
            SetupArgs {
                no_merge_check: true,
                ..SetupArgs::default()
            },
        );
        assert!(!hooks_dir(&ctx).join("pre-merge-commit").exists());
        // Uninstall of hooks never installed is a no-op.
        let out = run_setup(
            &ctx,
            SetupArgs {
                uninstall: true,
                ..SetupArgs::default()
            },
        );
        assert!(!out.contains("git hook"), "{out}");
    }

    #[test]
    fn hooks_follow_core_hooks_path() {
        let (_tmp, ctx) = sandbox();
        ctx.git_ok(&["config", "core.hooksPath", "githooks"])
            .unwrap();
        run_setup(&ctx, SetupArgs::default());
        assert!(ctx.cwd.join("githooks/pre-merge-commit").is_file());
        assert!(!hooks_dir(&ctx).join("pre-merge-commit").exists());
    }

    #[test]
    fn global_setup_leaves_hooks_alone() {
        let (_tmp, ctx) = sandbox();
        let out = run_setup(
            &ctx,
            SetupArgs {
                global: true,
                ..SetupArgs::default()
            },
        );
        assert!(out.contains("per repository"), "{out}");
        assert!(!hooks_dir(&ctx).join("pre-merge-commit").exists());
    }
}

/// Installing and removing the blocks gives people's files back byte for byte.
#[cfg(test)]
mod property_tests {
    use super::tests::TempDir;
    use super::*;
    use proptest::{
        prelude::*,
        sample::Index,
        test_runner::{Config, RngSeed, TestRunner},
    };
    use std::cell::Cell;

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

    /// What an existing complete block holds.
    #[derive(Clone, Debug)]
    enum Body {
        Attributes,
        Hook,
        Stale,
        Edited(Vec<String>),
    }

    /// A file someone owns. The lines around the block are theirs.
    #[derive(Clone, Debug, Default)]
    struct Model {
        before: Vec<String>,
        block: Option<Body>,
        after: Vec<String>,
        /// Whether one unmatched marker, and which (`true`: start), is among
        /// the user's lines. At most one: a lone start, user lines, then a
        /// lone end look exactly like a block the user edited.
        orphan: Option<bool>,
        crlf: bool,
        final_newline: bool,
    }

    struct Rendered {
        text: String,
        /// `text` without its complete block, rendered from the model.
        outside: String,
    }

    impl Model {
        fn render(&self) -> Rendered {
            let eol = if self.crlf { "\r\n" } else { "\n" };
            let join = |lines: &[String]| lines.iter().map(|l| format!("{l}{eol}")).collect();
            let (mut before, mut after): (String, String) = (join(&self.before), join(&self.after));
            let mut own = match &self.block {
                None => String::new(),
                Some(Body::Attributes) => block(&before),
                Some(Body::Hook) => hook(),
                Some(Body::Stale) => format!("{BLOCK_START}\n*.ts merge=yonk\n{BLOCK_END}\n"),
                Some(Body::Edited(lines)) => {
                    let body: String = lines.iter().map(|l| format!("{l}\n")).collect();
                    format!("{BLOCK_START}\n{body}{BLOCK_END}\n")
                }
            }
            .replace("\r\n", "\n")
            .replace('\n', eol);
            if !self.final_newline {
                let last = [&mut after, &mut own, &mut before]
                    .into_iter()
                    .find(|s| !s.is_empty());
                if let Some(s) = last {
                    s.truncate(s.len() - eol.len());
                }
            }
            Rendered {
                text: format!("{before}{own}{after}"),
                outside: format!("{before}{after}"),
            }
        }

        fn user_lines(&self) -> impl Iterator<Item = &str> {
            let lines = self.before.iter().chain(&self.after).map(String::as_str);
            lines.filter(|l| !l.is_empty())
        }
    }

    /// One user line; `n` makes it unique. `NO_NEWLINE_NOTE` is Yonk's own
    /// and never appears here.
    fn line(kind: u8, n: usize) -> String {
        match kind {
            0 => format!("# note {n}"),
            1 => format!("*.x{n} merge=union"),
            2 => format!("*.x{n} -merge"),
            3 => format!("*.x{n} merge=text"),
            4 => format!("echo {n}"),
            5 => String::new(),
            6 => format!("\té{n} \t"),
            // Text that looks like part of a block.
            7 => "# >>> yonk setup".into(),
            8 => "  # >>> yonk".into(),
            9 => "#<<< yonk".into(),
            10 => "*.ts merge=yonk".into(),
            _ => "if command -v yonk >/dev/null 2>&1; then".into(),
        }
    }

    fn model() -> impl Strategy<Value = Model> {
        let kinds = || prop::collection::vec(0u8..12, 0..5);
        let shebang = prop::option::of(prop::sample::select(vec![
            "#!/bin/sh",
            "#!/usr/bin/env bash",
            "#! /bin/sh -e",
            "#!/usr/bin/env python3",
        ]));
        let body = prop::option::of(prop_oneof![
            Just((0u8, vec![])),
            Just((1, vec![])),
            Just((2, vec![])),
            kinds().prop_map(|k| (3, k)),
        ]);
        let orphan =
            prop::option::of((any::<bool>(), any::<bool>(), any::<bool>(), any::<Index>()));
        let full = (
            shebang,
            kinds(),
            body,
            kinds(),
            orphan,
            any::<bool>(),
            any::<bool>(),
        )
            .prop_map(
                |(shebang, before, body, after, orphan, crlf, final_newline)| {
                    let mut n = 0;
                    let mut lines = |kinds: Vec<u8>| -> Vec<String> {
                        let next = |k| {
                            n += 1;
                            line(k, n)
                        };
                        kinds.into_iter().map(next).collect()
                    };
                    let mut m = Model {
                        before: lines(before),
                        block: body.map(|(kind, edited)| match kind {
                            0 => Body::Attributes,
                            1 => Body::Hook,
                            2 => Body::Stale,
                            _ => Body::Edited(lines(edited)),
                        }),
                        after: lines(after),
                        orphan: orphan.as_ref().map(|o| o.0),
                        crlf,
                        final_newline,
                    };
                    if let Some((start, spaces, first, at)) = orphan {
                        let marker = if start { BLOCK_START } else { BLOCK_END };
                        let side = if first { &mut m.before } else { &mut m.after };
                        let at = at.index(side.len() + 1);
                        side.insert(at, format!("{marker}{}", if spaces { "  " } else { "" }));
                    }
                    if let Some(s) = shebang {
                        m.before.insert(0, s.into());
                    }
                    m
                },
            );
        prop_oneof![1 => Just(Model::default()), 9 => full]
    }

    /// Marker soup, and model or installed text cut at any character.
    fn garbage() -> impl Strategy<Value = String> {
        let fragment = prop_oneof![
            prop::sample::select(vec![
                BLOCK_START,
                BLOCK_END,
                "# >>> yonk\n",
                "# <<< yonk\n",
                "\r",
                "\n",
                "\r\n",
                "#!",
                "#!/bin/sh",
                "\"",
                "\\",
                " ",
                "\0",
                "*.x1",
                " merge=union",
                " -merge\n",
                "[attr]",
            ])
            .prop_map(str::to_owned),
            any::<char>().prop_map(String::from),
        ];
        let cut = (model(), 0usize..3, any::<Index>()).prop_map(|(m, how, at)| {
            let mut text = m.render().text;
            if how > 0 {
                text = KINDS[how - 1].1(&text);
            }
            let mut end = at.index(text.len() + 1);
            while !text.is_char_boundary(end) {
                end -= 1;
            }
            text.truncate(end);
            text
        });
        prop_oneof![
            prop::collection::vec(fragment, 0..16).prop_map(|v| v.concat()),
            cut
        ]
    }

    fn hook() -> String {
        hook_block(MERGE_HOOKS[1].1)
    }

    /// The text edit `install_hook` makes to a shell hook.
    fn install_hook_text(text: &str) -> String {
        if split_block(text).is_some() {
            install_block_with(text, &hook())
        } else {
            insert_after_shebang(text, &hook())
        }
    }

    type Install = fn(&str) -> String;
    const KINDS: [(&str, Install); 2] =
        [("attributes", install_block), ("hook", install_hook_text)];

    /// Every user line is in `text`, in order and unchanged.
    fn keeps_lines<'a>(text: &str, mut lines: impl Iterator<Item = &'a str>) -> bool {
        let mut have = text.lines();
        lines.all(|l| have.any(|h| h == l))
    }

    proptest! {
        #![proptest_config(config())]

        #[test]
        fn round_trip(m in model()) {
            let r = m.render();
            prop_assert_eq!(remove_block(&r.text), r.outside.as_str());
            for (kind, install) in KINDS {
                prop_assert_eq!(remove_block(&install(&r.text)), r.outside.as_str(), "{}", kind);
            }
        }

        #[test]
        fn install_twice_is_once(m in model(), g in garbage()) {
            for text in [m.render().text, g] {
                for (kind, install) in KINDS {
                    let once = install(&text);
                    prop_assert!(split_block(&once).is_some(), "{kind}: {once:?}");
                    prop_assert_eq!(install(&once), once, "{}", kind);
                }
            }
        }

        #[test]
        fn user_lines_survive(m in model(), ops in prop::collection::vec(any::<bool>(), 1..7)) {
            let r = m.render();
            for (kind, install) in KINDS {
                let mut text = r.text.clone();
                for &op in &ops {
                    text = if op { install(&text) } else { remove_block(&text) };
                    prop_assert!(keeps_lines(&text, m.user_lines()), "{kind}: {text:?}");
                    // `merge=` lines are repeated in the block; these are not.
                    for l in m.user_lines().filter(|l| l.starts_with("# note") || l.starts_with("echo")) {
                        prop_assert_eq!(text.lines().filter(|h| h == &l).count(), 1, "{}: {:?}", kind, text);
                    }
                }
                prop_assert_eq!(remove_block(&text), r.outside.as_str(), "{}", kind);
            }
        }

        #[test]
        fn damaged_block_keeps_user_lines(
            m in model().prop_filter("one unmatched marker is enough", |m| m.orphan.is_none()),
            lose_start in any::<bool>(),
            newline in any::<bool>(),
        ) {
            let marker = if lose_start { BLOCK_START } else { BLOCK_END };
            for (kind, install) in KINDS {
                let mut text: String = install(&m.render().text)
                    .split_inclusive('\n')
                    .filter(|l| l.trim_end() != marker)
                    .collect();
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str(if newline { "echo last\n" } else { "echo last" });
                prop_assert_eq!(remove_block(&text), text.as_str(), "{}", kind);
                let back = remove_block(&install(&text));
                prop_assert!(keeps_lines(&back, m.user_lines().chain(["echo last"])), "{kind}: {back:?}");
                prop_assert_eq!(back, text, "{}", kind);
            }
        }

        #[test]
        fn never_panics(g in garbage()) {
            is_shell_script(&g);
            insert_after_shebang(&g, &hook());
            install_block_with(&g, &hook());
            let removed = remove_block(&g);
            let whole = split_block(&g).is_some();
            prop_assert!(whole || removed == g);
            for (kind, install) in KINDS {
                let back = remove_block(&install(&g));
                // The note is Yonk's: a cut can leave one for removal to take.
                if !whole && !g.contains(NO_NEWLINE_NOTE) {
                    prop_assert_eq!(&back, &g, "{}", kind);
                }
            }
        }

        #[test]
        fn hook_files_round_trip(
            m in model().prop_map(|m| Model { block: None, ..m }),
            hook in prop::sample::select(MERGE_HOOKS),
            binary in prop::bool::weighted(0.1),
        ) {
            let (name, cmd) = hook;
            let dir = TempDir::new("prop-hook");
            let path = dir.0.join(name);
            let mut bytes = m.render().text.into_bytes();
            if binary {
                bytes.push(0xff);
            }
            std::fs::write(&path, &bytes).unwrap();
            prop_assert_eq!(install_hook(&path, name, cmd, false).unwrap(), HookAction::Updated);
            let python = bytes.starts_with(b"#!/usr/bin/env python3");
            prop_assert_eq!(chained_path(&path, name).exists(), python || binary);
            prop_assert_eq!(install_hook(&path, name, cmd, false).unwrap(), HookAction::Unchanged);
            prop_assert_eq!(remove_hook(&path, name, false).unwrap(), HookAction::Removed);
            prop_assert!(!chained_path(&path, name).exists());
            // A hook that does nothing is deleted.
            if matches!(bytes.trim_ascii(), b"" | b"#!/bin/sh") {
                prop_assert!(!path.exists());
            } else {
                prop_assert_eq!(std::fs::read(&path).unwrap(), bytes);
            }
        }
    }

    /// The properties above must not hold only because nothing is there to edit.
    #[test]
    fn generator_reaches_the_code() {
        let counts: [Cell<u32>; 9] = Default::default();
        TestRunner::new(config())
            .run(&model(), |m| {
                let text = m.render().text;
                let installed = install_block(&text);
                let kept = |l: &str| {
                    l.ends_with("merge=union") && installed.lines().filter(|h| *h == l).count() == 2
                };
                let seen = [
                    split_block(&text).is_some(),
                    matches!(&m.block, Some(Body::Edited(b)) if !b.is_empty()),
                    m.orphan == Some(true),
                    m.orphan == Some(false),
                    !text.is_empty() && !text.ends_with('\n'),
                    text.contains("\r\n"),
                    text.starts_with("#!"),
                    m.user_lines().any(kept),
                    text.is_empty(),
                ];
                for (c, yes) in counts.iter().zip(seen) {
                    c.set(c.get() + u32::from(yes));
                }
                Ok(())
            })
            .unwrap();
        let names = [
            "complete block",
            "edited block",
            "orphan start",
            "orphan end",
            "no final newline",
            "CRLF",
            "shebang",
            "merge= line repeated in the block",
            "empty",
        ];
        for (name, n) in names.iter().zip(&counts) {
            assert!(n.get() >= 10, "{name}: {}", n.get());
        }
    }

    /// Shrunk cases of bugs the properties found.
    #[test]
    fn regression_table() {
        for text in [
            "# >>> yonk\nuser\n",
            "*.png merge=text",
            "*.png merge=union\r",
            "#!/bin/sh",
            "a\r",
        ] {
            for (kind, install) in KINDS {
                let once = install(text);
                assert_eq!(install(&once), once, "{kind}: {text:?}");
                assert_eq!(remove_block(&once), text, "{kind}: {text:?}");
            }
        }
        // A line added after the block must not be glued to the one before.
        let grown = format!("{}z\n", install_block("a"));
        assert_eq!(remove_block(&grown), "a\nz\n");
    }
}
