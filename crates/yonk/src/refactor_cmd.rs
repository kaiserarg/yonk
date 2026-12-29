//! `yonk refactor`: rename a top-level function, or change its signature,
//! and rewrite every caller in the repository in one call, all or nothing
//! (epic "yonk refactor"; the engine is `yonk_core::refactor`).
//!
//! ```text
//! yonk refactor rename <FILE>::<NAME> <NEW_NAME>
//! yonk refactor signature <FILE>::<NAME> [--add <INDEX> <PARAM> <ARG>] [--remove <INDEX>] [--move <FROM> <TO>]
//! yonk refactor --op-json '<Op as JSON>'
//! ```
//!
//! Signature changes apply in command-line order, interleaved across flags
//! ([`SigChanges`] reads clap's value indices). The files considered are the
//! git-tracked files in a supported language, read from the working tree
//! (over 1 MiB or not UTF-8: skipped). FILE is relative to the current
//! directory; `--op-json` takes the operation as recorded in a trailer, with
//! a repository-relative file.
//!
//! The result is recorded as a `Yonk-Refactor:` commit trailer
//! (`yonk_core::refactor::trailer`): `--commit` writes it, otherwise the
//! trailer is printed for the agent to put in its own commit message. At
//! merge time Yonk replays recorded refactors onto callers the other branch
//! added.
//!
//! Exit codes: 0 done, 1 refused (nothing written), 2 usage or git error.
//! The MCP tool `refactor` (`mcp_refactor`) shares [`execute`] and [`doc`].

use std::collections::HashSet;
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::process::{Command, ExitCode, Stdio};

use anyhow::{bail, Context, Result};
use clap::{value_parser, Arg, ArgAction, ArgMatches, Args, FromArgMatches, ValueEnum};
use serde_json::{json, Value};
use yonk_core::refactor::{self, trailer, Op, Plan, SigChange, SourceFile};

use crate::gitread;
use crate::json_out::{self, SCHEMA_VERSION};

/// Files larger than this are not read (generated code, bundles).
const MAX_FILE_BYTES: u64 = 1 << 20;

/// Lines of context around each change in `--dry-run` diffs.
const DIFF_CONTEXT: usize = 3;

const AFTER_HELP: &str = "\
Examples:
  yonk refactor rename src/lib.ts::foo bar
  yonk refactor signature pkg/run.go::Run --add 0 'ctx context.Context' 'context.TODO()' --remove 2
  yonk refactor --op-json '{\"op\":\"rename\",\"file\":\"src/lib.ts\",\"symbol\":\"foo\",\"to\":\"bar\"}'

Signature changes apply in command-line order, each to the parameter list the
previous one left; indexes count from 0. Every file is rewritten or none is.

The refactor is recorded as a `Yonk-Refactor: {...}` commit trailer. --commit
writes it; otherwise put the printed trailer line in your commit message. When
another branch is merged, Yonk replays the recorded refactor onto the callers
that branch added, so they don't break.

Exit codes: 0 done, 1 refused (the reason is printed; nothing written), 2 usage.";

#[derive(Args, Debug)]
#[command(after_long_help = AFTER_HELP)]
pub struct RefactorArgs {
    /// The operation: rename the function, or change its signature.
    #[arg(value_enum, required_unless_present = "op_json")]
    pub kind: Option<Kind>,
    /// The function, as `<FILE>::<NAME>`; FILE is relative to the current directory.
    #[arg(value_name = "FILE::NAME", required_unless_present = "op_json")]
    pub target: Option<String>,
    /// For `rename`: the new name.
    #[arg(value_name = "NEW_NAME")]
    pub new_name: Option<String>,
    #[command(flatten)]
    pub changes: SigChanges,
    /// The whole operation as JSON, as in a `Yonk-Refactor:` trailer (file
    /// repository-relative), instead of KIND and FILE::NAME.
    #[arg(
        long,
        value_name = "JSON",
        conflicts_with_all = ["kind", "target", "new_name", "add", "remove", "move"]
    )]
    pub op_json: Option<String>,
    /// Print a unified diff per file that would change; write nothing.
    /// Set by the global `--dry-run` (`capabilities::apply_dry_run`).
    #[arg(skip)]
    pub dry_run: bool,
    /// Print the result as one JSON document (`yonk/refactor`).
    #[arg(long)]
    pub json: bool,
    /// Stage the rewritten files and commit them with the trailer. Refused
    /// when other changes are already staged.
    #[arg(long)]
    pub commit: bool,
    /// With --commit: the commit subject (default `refactor: <summary>`).
    #[arg(short, long, value_name = "SUBJECT", requires = "commit")]
    pub message: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, ValueEnum)]
pub enum Kind {
    /// `rename <FILE>::<NAME> <NEW_NAME>`.
    Rename,
    /// `signature <FILE>::<NAME>` with --add/--remove/--move.
    Signature,
}

/// The `--add`, `--remove` and `--move` flags, in command-line order.
/// Hand-written clap glue: derive would group values by flag and lose the
/// interleaving, which changes what the indexes mean.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SigChanges(pub Vec<SigChange>);

impl Args for SigChanges {
    fn augment_args(cmd: clap::Command) -> clap::Command {
        cmd.arg(
            Arg::new("add")
                .long("add")
                .num_args(3)
                .value_names(["INDEX", "PARAM", "ARG"])
                .allow_hyphen_values(true)
                .action(ArgAction::Append)
                .help(
                    "signature: insert parameter PARAM (e.g. 'ctx: Ctx') at INDEX; every call passes ARG there",
                ),
        )
        .arg(
            Arg::new("remove")
                .long("remove")
                .value_name("INDEX")
                .value_parser(value_parser!(usize))
                .action(ArgAction::Append)
                .help("signature: remove the parameter at INDEX and its argument"),
        )
        .arg(
            Arg::new("move")
                .long("move")
                .num_args(2)
                .value_names(["FROM", "TO"])
                .value_parser(value_parser!(usize))
                .action(ArgAction::Append)
                .help("signature: move the parameter at FROM to TO, and the arguments with it"),
        )
    }

    fn augment_args_for_update(cmd: clap::Command) -> clap::Command {
        Self::augment_args(cmd)
    }
}

impl FromArgMatches for SigChanges {
    fn from_arg_matches(m: &ArgMatches) -> std::result::Result<Self, clap::Error> {
        let bad = |msg: String| clap::Error::raw(clap::error::ErrorKind::ValueValidation, msg);
        let mut out: Vec<(usize, SigChange)> = Vec::new();
        if let (Some(at), Some(vals)) = (m.indices_of("add"), m.get_many::<String>("add")) {
            let at: Vec<usize> = at.collect();
            let vals: Vec<&String> = vals.collect();
            for (i, chunk) in vals.chunks(3).enumerate() {
                let [index, param, arg] = chunk else {
                    return Err(bad("--add takes <INDEX> <PARAM> <ARG>\n".into()));
                };
                let index = index.parse::<usize>().map_err(|_| {
                    bad(format!(
                        "--add: `{index}` is not a parameter index (0, 1, ...)\n"
                    ))
                })?;
                out.push((
                    at[i * 3],
                    SigChange::Add {
                        index,
                        param: param.to_string(),
                        arg: arg.to_string(),
                    },
                ));
            }
        }
        if let (Some(at), Some(vals)) = (m.indices_of("remove"), m.get_many::<usize>("remove")) {
            for (at, &index) in at.zip(vals) {
                out.push((at, SigChange::Remove { index, name: None }));
            }
        }
        if let (Some(at), Some(vals)) = (m.indices_of("move"), m.get_many::<usize>("move")) {
            let at: Vec<usize> = at.collect();
            let vals: Vec<usize> = vals.copied().collect();
            for (i, pair) in vals.chunks(2).enumerate() {
                let [from, to] = pair else {
                    return Err(bad("--move takes <FROM> <TO>\n".into()));
                };
                out.push((
                    at[i * 2],
                    SigChange::Move {
                        from: *from,
                        to: *to,
                    },
                ));
            }
        }
        out.sort_by_key(|(at, _)| *at);
        Ok(SigChanges(out.into_iter().map(|(_, c)| c).collect()))
    }

    fn update_from_arg_matches(&mut self, m: &ArgMatches) -> std::result::Result<(), clap::Error> {
        *self = Self::from_arg_matches(m)?;
        Ok(())
    }
}

/// What to do with a successful plan.
#[derive(Debug, Clone, Default)]
pub struct Options {
    pub dry_run: bool,
    pub commit: bool,
    /// The commit subject, overriding `refactor: <summary>`.
    pub message: Option<String>,
}

/// The result of [`execute`].
#[derive(Debug)]
pub enum Outcome {
    /// Planned, and written unless dry-run.
    Done {
        plan: Plan,
        /// One unified diff per changed file, with `--dry-run`.
        diffs: Option<Vec<String>>,
        /// The commit made with `--commit`.
        commit: Option<String>,
    },
    /// Refused: nothing written.
    Refused { op: Op, error: String },
}

impl Outcome {
    pub fn ok(&self) -> bool {
        matches!(self, Outcome::Done { .. })
    }
}

/// The repository root and the current directory's path inside it
/// (`git rev-parse --show-prefix`, `/`-terminated or empty).
pub fn locate(cwd: &Path) -> Result<(PathBuf, String)> {
    let root = gitread::git(cwd, &["rev-parse", "--show-toplevel"])
        .context("not inside a git repository")?;
    let prefix = gitread::git(cwd, &["rev-parse", "--show-prefix"])?;
    Ok((
        PathBuf::from(root.trim_end_matches(['\n', '\r'])),
        prefix.trim_end_matches(['\n', '\r']).to_string(),
    ))
}

/// `file` (relative to the directory `prefix` names inside the repository)
/// as a repository-relative, `/`-separated path. Lexical: `..` may not climb
/// out of the repository.
pub fn repo_relative(prefix: &str, file: &str) -> std::result::Result<String, String> {
    let file = file.replace('\\', "/");
    // Joined to a non-empty prefix, a leading `/` would no longer show.
    if file.starts_with('/') {
        return Err(format!("`{file}` must be a relative path"));
    }
    let mut parts: Vec<String> = Vec::new();
    let joined = format!("{prefix}{file}");
    for c in Path::new(&joined).components() {
        match c {
            Component::Normal(s) => parts.push(s.to_string_lossy().into_owned()),
            Component::CurDir => {}
            Component::ParentDir => {
                if parts.pop().is_none() {
                    return Err(format!("`{file}` is outside the repository"));
                }
            }
            Component::RootDir | Component::Prefix(_) => {
                return Err(format!("`{file}` must be a relative path"))
            }
        }
    }
    if parts.is_empty() {
        return Err(format!("`{file}` is not a file"));
    }
    Ok(parts.join("/"))
}

/// Resolve a FILE argument: relative to the current directory, or absolute
/// inside the repository.
fn resolve_file(root: &Path, prefix: &str, file: &str) -> std::result::Result<String, String> {
    let p = Path::new(file);
    if !p.is_absolute() {
        return repo_relative(prefix, file);
    }
    let canon = |p: &Path| p.canonicalize().unwrap_or_else(|_| p.to_path_buf());
    let root = canon(root);
    let abs = match (p.parent(), p.file_name()) {
        (Some(dir), Some(name)) => canon(dir).join(name),
        _ => p.to_path_buf(),
    };
    let rel = abs
        .strip_prefix(&root)
        .map_err(|_| format!("`{file}` is outside the repository"))?;
    repo_relative("", &rel.to_string_lossy())
}

/// Build the operation from the arguments. `Err` is a usage error.
/// `resolve` turns FILE into a repository-relative path.
pub fn build_op(
    args: &RefactorArgs,
    resolve: impl Fn(&str) -> std::result::Result<String, String>,
) -> std::result::Result<Op, String> {
    if let Some(text) = &args.op_json {
        return serde_json::from_str::<Op>(text).map_err(|e| format!("--op-json: {e}"));
    }
    let (Some(kind), Some(target)) = (args.kind, args.target.as_deref()) else {
        return Err("give `rename` or `signature` and <FILE>::<NAME>, or --op-json".into());
    };
    let Some((file, symbol)) = target.rsplit_once("::") else {
        return Err(format!("`{target}`: expected <FILE>::<NAME>"));
    };
    if file.is_empty() || symbol.is_empty() {
        return Err(format!("`{target}`: expected <FILE>::<NAME>"));
    }
    let file = resolve(file)?;
    let symbol = symbol.to_string();
    let changes = &args.changes.0;
    match kind {
        Kind::Rename => {
            if !changes.is_empty() {
                return Err("--add, --remove and --move are for `signature`".into());
            }
            let to = args
                .new_name
                .clone()
                .ok_or("rename needs the new name: rename <FILE>::<NAME> <NEW_NAME>")?;
            Ok(Op::Rename {
                file,
                symbol,
                to,
                via: Vec::new(),
            })
        }
        Kind::Signature => {
            if args.new_name.is_some() {
                return Err("signature takes no NEW_NAME; use --add, --remove or --move".into());
            }
            if changes.is_empty() {
                return Err("signature needs at least one --add, --remove or --move".into());
            }
            Ok(Op::Signature {
                file,
                symbol,
                changes: changes.clone(),
                via: Vec::new(),
            })
        }
    }
}

/// The commit message `--commit` writes: the subject (`-m`, or
/// `refactor: <summary>`), a blank line, then the trailer, so git sees the
/// trailer as the message's last paragraph.
pub fn commit_message(op: &Op, subject: Option<&str>) -> String {
    let subject = subject
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map_or_else(|| format!("refactor: {}", op.summary()), str::to_string);
    format!("{subject}\n\n{}\n", trailer::format(op))
}

/// Plan `op` against the repository at `root` and carry it out per `opts`.
/// `Err` only for git or I/O failures; a refused refactor is
/// [`Outcome::Refused`].
pub fn execute(root: &Path, op: &Op, opts: &Options) -> Result<Outcome> {
    if opts.commit && has_staged_changes(root)? {
        return Ok(Outcome::Refused {
            op: op.clone(),
            error: "other changes are already staged; commit or unstage them first, \
                    or run without --commit"
                .into(),
        });
    }
    let texts = read_repo(root, op.file())?;
    let files: Vec<SourceFile> = texts
        .iter()
        .map(|(path, text)| SourceFile { path, text })
        .collect();
    let plan = match refactor::plan(&files, op) {
        Ok(plan) => plan,
        Err(e) => {
            return Ok(Outcome::Refused {
                op: op.clone(),
                error: e.to_string(),
            })
        }
    };
    if opts.dry_run {
        let old = |path: &str| {
            texts
                .iter()
                .find(|(p, _)| p == path)
                .map_or("", |(_, t)| t.as_str())
        };
        let diffs = plan
            .changes
            .iter()
            .map(|c| unified_diff(&c.path, old(&c.path), &c.new_text))
            .collect();
        return Ok(Outcome::Done {
            plan,
            diffs: Some(diffs),
            commit: None,
        });
    }
    for c in &plan.changes {
        std::fs::write(root.join(&c.path), &c.new_text)
            .with_context(|| format!("writing {}", c.path))?;
    }
    let commit = if opts.commit && !plan.changes.is_empty() {
        let mut add = vec!["add", "--"];
        add.extend(plan.changes.iter().map(|c| c.path.as_str()));
        gitread::git(root, &add)?;
        git_commit(root, &commit_message(&plan.op, opts.message.as_deref()))?;
        Some(
            gitread::git(root, &["rev-parse", "HEAD"])?
                .trim()
                .to_string(),
        )
    } else {
        None
    };
    Ok(Outcome::Done {
        plan,
        diffs: None,
        commit,
    })
}

fn has_staged_changes(root: &Path) -> Result<bool> {
    let status = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["diff", "--cached", "--quiet"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .context("running git (is it installed?)")?;
    match status.code() {
        Some(0) => Ok(false),
        Some(1) => Ok(true),
        _ => bail!("git diff --cached failed"),
    }
}

fn git_commit(root: &Path, message: &str) -> Result<()> {
    let mut child = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["commit", "-q", "-F", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .context("running git commit")?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(message.as_bytes())?;
    }
    let out = child.wait_with_output()?;
    if !out.status.success() {
        bail!(
            "git commit failed (the files are rewritten and staged): {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(())
}

/// The tracked files in a supported language (plus the defining file, so
/// an unsupported one gets a clear refusal), as `(path, text)`.
fn read_repo(root: &Path, def_file: &str) -> Result<Vec<(String, String)>> {
    let out = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["ls-files", "-z"])
        .stdin(Stdio::null())
        .output()
        .context("running git ls-files")?;
    if !out.status.success() {
        bail!(
            "git ls-files failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    let mut paths: Vec<&str> = out
        .stdout
        .split(|&b| b == 0)
        .filter_map(|p| std::str::from_utf8(p).ok())
        .filter(|p| {
            !p.is_empty()
                && (refactor::is_supported_path(p)
                    || refactor::is_manifest_path(p)
                    || *p == def_file)
        })
        .collect();
    paths.dedup();
    if !paths.contains(&def_file) {
        paths.push(def_file);
    }
    let mut files = Vec::with_capacity(paths.len());
    for path in paths {
        if let Some(text) = read_text(root, path) {
            files.push((path.to_string(), text));
        }
    }
    add_linked_configs(root, &mut files);
    Ok(files)
}

/// How many configs [`add_linked_configs`] reads at most, so a pathological
/// repository cannot make `yonk refactor` read without end.
const MAX_LINKED_CONFIGS: usize = 256;

/// Add the configs that the tsconfig / jsconfig files in `files` reach
/// through `extends` and `references` but whose names
/// [`refactor::is_manifest_path`] does not match (`configs/base.json`, a
/// package's config under `node_modules`), transitively. Each entry takes
/// the first of its candidates that is already read or exists on disk, as
/// tsc does; one that names nothing is skipped.
fn add_linked_configs(root: &Path, files: &mut Vec<(String, String)>) {
    let mut have: HashSet<String> = files.iter().map(|(p, _)| p.clone()).collect();
    let mut queue: Vec<usize> = (0..files.len())
        .filter(|&i| files[i].0.ends_with(".json"))
        .collect();
    let mut added = 0;
    while let Some(i) = queue.pop() {
        let links = refactor::tsconfig_links(&files[i].0, &files[i].1);
        for cands in links {
            for c in cands {
                if have.contains(&c) {
                    break;
                }
                if added >= MAX_LINKED_CONFIGS {
                    return;
                }
                if let Some(text) = read_text(root, &c) {
                    have.insert(c.clone());
                    files.push((c, text));
                    queue.push(files.len() - 1);
                    added += 1;
                    break;
                }
            }
        }
    }
}

/// The UTF-8 text of the file at `path` under `root`, or `None` if it is
/// missing, not a regular file, too large or not UTF-8.
fn read_text(root: &Path, path: &str) -> Option<String> {
    let full = root.join(path);
    let meta = std::fs::metadata(&full).ok()?;
    if !meta.is_file() || meta.len() > MAX_FILE_BYTES {
        return None;
    }
    String::from_utf8(std::fs::read(&full).ok()?).ok()
}

/// The `yonk/refactor` JSON document for `outcome`.
pub fn doc(outcome: &Outcome, dry_run: bool) -> Value {
    let mut v = match outcome {
        Outcome::Done {
            plan,
            diffs,
            commit,
        } => {
            let files: Vec<Value> = plan
                .changes
                .iter()
                .enumerate()
                .map(|(i, c)| {
                    json!({
                        "path": c.path,
                        "edits": c.edits,
                        "diff": diffs.as_ref().and_then(|d| d.get(i)),
                    })
                })
                .collect();
            json!({
                "ok": true,
                "op": plan.op,
                "summary": plan.op.summary(),
                "trailer": trailer::format(&plan.op),
                "dry_run": dry_run,
                "commit": commit,
                "files": files,
                "error": null,
            })
        }
        Outcome::Refused { op, error } => json!({
            "ok": false,
            "op": op,
            "summary": op.summary(),
            "trailer": null,
            "dry_run": dry_run,
            "commit": null,
            "files": [],
            "error": error,
        }),
    };
    if let Value::Object(map) = &mut v {
        map.insert("schema".into(), json!("yonk/refactor"));
        map.insert("schema_version".into(), json!(SCHEMA_VERSION));
    }
    v.sort_all_objects();
    v
}

/// The human (and agent) text for `outcome`, on stdout; refusals go to
/// stderr in [`run`].
fn render(outcome: &Outcome) -> String {
    let Outcome::Done {
        plan,
        diffs,
        commit,
    } = outcome
    else {
        return String::new();
    };
    let mut out = String::new();
    if let Some(diffs) = diffs {
        for d in diffs {
            out.push_str(d);
        }
    }
    let edits: usize = plan.changes.iter().map(|c| c.edits).sum();
    let n = plan.changes.len();
    let files = if n == 1 { "file" } else { "files" };
    if diffs.is_some() {
        out.push_str(&format!(
            "dry run: {} would rewrite {n} {files} ({edits} edits); nothing written\n",
            plan.op.summary()
        ));
        return out;
    }
    for c in &plan.changes {
        out.push_str(&format!("rewrote {} ({} edits)\n", c.path, c.edits));
    }
    let trailer = trailer::format(&plan.op);
    match commit {
        Some(sha) => out.push_str(&format!(
            "committed {}: refactor: {}\n{trailer}\n",
            &sha[..sha.len().min(12)],
            plan.op.summary()
        )),
        None if n == 0 => out.push_str("nothing to rewrite\n"),
        None => out.push_str(&format!(
            "Put this trailer line in the commit message, so Yonk can replay the refactor \
             onto callers other branches add:\n{trailer}\n"
        )),
    }
    out
}

pub fn run(args: RefactorArgs) -> Result<ExitCode> {
    let cwd = std::env::current_dir().context("reading the current directory")?;
    let (root, prefix) = locate(&cwd)?;
    let op = match build_op(&args, |f| resolve_file(&root, &prefix, f)) {
        Ok(op) => op,
        Err(msg) => {
            eprintln!("yonk refactor: {msg}");
            return Ok(ExitCode::from(2));
        }
    };
    let opts = Options {
        dry_run: args.dry_run,
        commit: args.commit,
        message: args.message.clone(),
    };
    let outcome = execute(&root, &op, &opts)?;
    if args.json {
        json_out::print(&doc(&outcome, opts.dry_run));
    } else {
        print!("{}", render(&outcome));
    }
    match &outcome {
        Outcome::Done { .. } => Ok(ExitCode::SUCCESS),
        Outcome::Refused { error, .. } => {
            eprintln!("yonk refactor: {error}");
            Ok(ExitCode::from(1))
        }
    }
}

// ---------------------------------------------------------------------------
// A small unified diff for --dry-run (no diff crate in the dependency tree).

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tag {
    Same,
    Del,
    Ins,
}

/// Line ops turning `a` into `b`: common prefix and suffix, then an LCS of
/// the middle (or delete-all/insert-all when the middle is huge).
fn line_ops<'a>(a: &[&'a str], b: &[&'a str]) -> Vec<(Tag, &'a str)> {
    let pre = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    let suf = a[pre..]
        .iter()
        .rev()
        .zip(b[pre..].iter().rev())
        .take_while(|(x, y)| x == y)
        .count();
    let (am, bm) = (&a[pre..a.len() - suf], &b[pre..b.len() - suf]);
    let mut ops: Vec<(Tag, &str)> = a[..pre].iter().map(|l| (Tag::Same, *l)).collect();
    if am.len().saturating_mul(bm.len()) <= 4_000_000 {
        let (n, m) = (am.len(), bm.len());
        // lcs[i][j]: LCS length of am[i..] and bm[j..].
        let mut lcs = vec![0u32; (n + 1) * (m + 1)];
        for i in (0..n).rev() {
            for j in (0..m).rev() {
                lcs[i * (m + 1) + j] = if am[i] == bm[j] {
                    lcs[(i + 1) * (m + 1) + j + 1] + 1
                } else {
                    lcs[(i + 1) * (m + 1) + j].max(lcs[i * (m + 1) + j + 1])
                };
            }
        }
        let (mut i, mut j) = (0, 0);
        while i < n || j < m {
            if i < n && j < m && am[i] == bm[j] {
                ops.push((Tag::Same, am[i]));
                i += 1;
                j += 1;
            } else if i < n && (j == m || lcs[(i + 1) * (m + 1) + j] >= lcs[i * (m + 1) + j + 1]) {
                ops.push((Tag::Del, am[i]));
                i += 1;
            } else {
                ops.push((Tag::Ins, bm[j]));
                j += 1;
            }
        }
    } else {
        ops.extend(am.iter().map(|l| (Tag::Del, *l)));
        ops.extend(bm.iter().map(|l| (Tag::Ins, *l)));
    }
    ops.extend(a[a.len() - suf..].iter().map(|l| (Tag::Same, *l)));
    ops
}

/// `path` as a `---`/`+++` header names it: `a/path`, or C-quoted as git does
/// when a control character, `"` or `\` in it would garble the header.
/// An unquoted path with a space ends in a tab, also as git does: otherwise
/// `git apply` reads a final date (`d 2020-01-01`) as a timestamp.
fn header_path(side: char, path: &str) -> String {
    let special = |c: char| c.is_ascii_control() || c == '"' || c == '\\';
    if !path.contains(special) {
        let end = if path.contains(' ') { "\t" } else { "" };
        return format!("{side}/{path}{end}");
    }
    let mut out = format!("\"{side}/");
    for c in path.chars() {
        match c {
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '"' | '\\' => out.extend(['\\', c]),
            c if c.is_ascii_control() => out.push_str(&format!("\\{:03o}", u32::from(c))),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A unified diff of `old` -> `new` for `path` (`a/`, `b/` prefixes, as git).
pub fn unified_diff(path: &str, old: &str, new: &str) -> String {
    let a: Vec<&str> = old.split_inclusive('\n').collect();
    let b: Vec<&str> = new.split_inclusive('\n').collect();
    let ops = line_ops(&a, &b);
    let changed: Vec<usize> = (0..ops.len()).filter(|&i| ops[i].0 != Tag::Same).collect();
    let mut out = String::new();
    if changed.is_empty() {
        return out;
    }
    out.push_str(&format!(
        "--- {}\n+++ {}\n",
        header_path('a', path),
        header_path('b', path)
    ));
    // Group changes whose gap is small enough to share context.
    let mut groups: Vec<(usize, usize)> = Vec::new();
    for &i in &changed {
        match groups.last_mut() {
            Some((_, end)) if i <= *end + 2 * DIFF_CONTEXT + 1 => *end = i,
            _ => groups.push((i, i)),
        }
    }
    for (first, last) in groups {
        let start = first.saturating_sub(DIFF_CONTEXT);
        let end = (last + 1 + DIFF_CONTEXT).min(ops.len());
        let before = &ops[..start];
        let old_start = before.iter().filter(|o| o.0 != Tag::Ins).count();
        let new_start = before.iter().filter(|o| o.0 != Tag::Del).count();
        let hunk = &ops[start..end];
        let old_len = hunk.iter().filter(|o| o.0 != Tag::Ins).count();
        let new_len = hunk.iter().filter(|o| o.0 != Tag::Del).count();
        let at = |s: usize, l: usize| if l == 0 { s } else { s + 1 };
        out.push_str(&format!(
            "@@ -{},{old_len} +{},{new_len} @@\n",
            at(old_start, old_len),
            at(new_start, new_len)
        ));
        for (tag, line) in hunk {
            out.push(match tag {
                Tag::Same => ' ',
                Tag::Del => '-',
                Tag::Ins => '+',
            });
            out.push_str(line);
            if !line.ends_with('\n') {
                out.push_str("\n\\ No newline at end of file\n");
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;
    use yonk_core::refactor::FileChange;

    #[derive(Parser)]
    struct T {
        #[command(flatten)]
        args: RefactorArgs,
    }

    fn parse(argv: &[&str]) -> std::result::Result<RefactorArgs, clap::Error> {
        let mut full = vec!["refactor"];
        full.extend_from_slice(argv);
        T::try_parse_from(full).map(|t| t.args)
    }

    fn op(argv: &[&str]) -> std::result::Result<Op, String> {
        let args = parse(argv).map_err(|e| e.to_string())?;
        build_op(&args, |f| repo_relative("sub/", f))
    }

    #[test]
    fn rename_args_build_the_op() {
        assert_eq!(
            op(&["rename", "lib.ts::foo", "bar"]).unwrap(),
            Op::Rename {
                file: "sub/lib.ts".into(),
                symbol: "foo".into(),
                to: "bar".into(),
                via: Vec::new(),
            }
        );
        assert_eq!(
            op(&["rename", "../src/lib.ts::foo", "bar"]).unwrap().file(),
            "src/lib.ts"
        );
    }

    #[test]
    fn signature_changes_keep_command_line_order() {
        let got = op(&[
            "signature",
            "a.py::run",
            "--remove",
            "2",
            "--add",
            "0",
            "ctx: Ctx",
            "Ctx()",
            "--move",
            "1",
            "3",
            "--remove",
            "0",
            "--add",
            "1",
            "n: int = -1",
            "-1",
        ])
        .unwrap();
        let Op::Signature { file, changes, .. } = got else {
            panic!("not a signature op");
        };
        assert_eq!(file, "sub/a.py");
        assert_eq!(
            changes,
            vec![
                SigChange::Remove {
                    index: 2,
                    name: None
                },
                SigChange::Add {
                    index: 0,
                    param: "ctx: Ctx".into(),
                    arg: "Ctx()".into(),
                },
                SigChange::Move { from: 1, to: 3 },
                SigChange::Remove {
                    index: 0,
                    name: None
                },
                SigChange::Add {
                    index: 1,
                    param: "n: int = -1".into(),
                    arg: "-1".into(),
                },
            ]
        );
    }

    #[test]
    fn op_json_is_taken_verbatim() {
        let json = r#"{"op":"rename","file":"src/lib.ts","symbol":"foo","to":"bar"}"#;
        assert_eq!(
            op(&["--op-json", json]).unwrap(),
            Op::Rename {
                file: "src/lib.ts".into(),
                symbol: "foo".into(),
                to: "bar".into(),
                via: Vec::new(),
            }
        );
        assert!(op(&["--op-json", "{\"op\":\"nope\"}"])
            .unwrap_err()
            .contains("--op-json"));
    }

    #[test]
    fn usage_errors() {
        // clap-level
        for argv in [
            &["rename"][..],
            &[],
            &["--op-json", "{}", "rename", "a.ts::f", "g"],
            &["signature", "a.ts::f", "--add", "0", "x"],
            &["signature", "a.ts::f", "--remove", "x"],
            &["rename", "a.ts::f", "g", "--dry-run", "--commit"],
            &["rename", "a.ts::f", "g", "-m", "subject"],
            &["delete", "a.ts::f"],
        ] {
            assert!(parse(argv).is_err(), "{argv:?} should not parse");
        }
        // build_op-level
        for argv in [
            &["rename", "a.ts::f"][..],
            &["rename", "a.ts", "g"],
            &["rename", "::f", "g"],
            &["rename", "a.ts::f", "g", "--remove", "0"],
            &["signature", "a.ts::f"],
            &["signature", "a.ts::f", "g", "--remove", "0"],
            &["signature", "a.ts::f", "--add", "x", "p", "a"],
            &["rename", "../../a.ts::f", "g"],
        ] {
            assert!(op(argv).is_err(), "{argv:?} should be a usage error");
        }
    }

    #[test]
    fn repo_relative_paths() {
        assert_eq!(repo_relative("", "a.ts").unwrap(), "a.ts");
        assert_eq!(repo_relative("src/", "./x/../a.ts").unwrap(), "src/a.ts");
        assert_eq!(repo_relative("src/", "..\\b.go").unwrap(), "b.go");
        assert!(repo_relative("", "../a.ts").is_err());
        assert!(repo_relative("", ".").is_err());
    }

    #[test]
    fn commit_message_has_subject_and_trailer() {
        let op = Op::Rename {
            file: "src/lib.ts".into(),
            symbol: "foo".into(),
            to: "bar".into(),
            via: Vec::new(),
        };
        let msg = commit_message(&op, None);
        assert_eq!(
            msg,
            "refactor: rename src/lib.ts::foo -> bar\n\n\
             Yonk-Refactor: {\"op\":\"rename\",\"file\":\"src/lib.ts\",\"symbol\":\"foo\",\"to\":\"bar\"}\n"
        );
        assert_eq!(trailer::parse(&msg), vec![op.clone()]);
        let msg = commit_message(&op, Some("feat: shorter name"));
        assert!(msg.starts_with("feat: shorter name\n\nYonk-Refactor: "));
        assert_eq!(trailer::parse(&msg), vec![op.clone()]);
        assert!(commit_message(&op, Some("  ")).starts_with("refactor: rename"));
    }

    fn sample_plan() -> Plan {
        Plan {
            op: Op::Rename {
                file: "lib.ts".into(),
                symbol: "foo".into(),
                to: "bar".into(),
                via: Vec::new(),
            },
            changes: vec![
                FileChange {
                    path: "lib.ts".into(),
                    new_text: "export function bar() {}\n".into(),
                    edits: 1,
                },
                FileChange {
                    path: "app.ts".into(),
                    new_text: "import { bar } from './lib';\nbar();\n".into(),
                    edits: 2,
                },
            ],
        }
    }

    #[test]
    fn json_doc_shape() {
        let done = Outcome::Done {
            plan: sample_plan(),
            diffs: None,
            commit: Some("abc".into()),
        };
        let v = doc(&done, false);
        assert_eq!(v["schema"], "yonk/refactor");
        assert_eq!(v["schema_version"], SCHEMA_VERSION);
        assert_eq!(v["ok"], true);
        assert_eq!(v["op"]["op"], "rename");
        assert_eq!(v["op"]["to"], "bar");
        assert_eq!(v["summary"], "rename lib.ts::foo -> bar");
        assert!(v["trailer"]
            .as_str()
            .unwrap()
            .starts_with("Yonk-Refactor: {"));
        assert_eq!(v["commit"], "abc");
        assert_eq!(
            v["files"],
            json!([
                {"path": "lib.ts", "edits": 1, "diff": null},
                {"path": "app.ts", "edits": 2, "diff": null},
            ])
        );
        assert_eq!(v["error"], Value::Null);
        assert!(!v.to_string().contains('\n'));

        let refused = Outcome::Refused {
            op: sample_plan().op,
            error: "lib.ts: does not parse; fix it first".into(),
        };
        let r = doc(&refused, true);
        let keys = |v: &Value| v.as_object().unwrap().keys().cloned().collect::<Vec<_>>();
        assert_eq!(keys(&v), keys(&r), "one shape for both outcomes");
        assert_eq!(r["ok"], false);
        assert_eq!(r["trailer"], Value::Null);
        assert_eq!(r["dry_run"], true);
        assert_eq!(r["files"], json!([]));
        assert_eq!(r["error"], "lib.ts: does not parse; fix it first");
    }

    #[test]
    fn render_tells_the_agent_about_the_trailer() {
        let done = Outcome::Done {
            plan: sample_plan(),
            diffs: None,
            commit: None,
        };
        let text = render(&done);
        assert!(text.contains("rewrote app.ts (2 edits)"), "{text}");
        assert!(text.contains("commit message"), "{text}");
        assert!(text.ends_with(&format!("{}\n", trailer::format(&sample_plan().op))));
    }

    #[test]
    fn unified_diff_hunks() {
        assert_eq!(unified_diff("a", "x\n", "x\n"), "");
        let old = "1\n2\n3\n4\n5\n6\n7\n8\n9\n10\n11\n12\n";
        let new = "1\nTWO\n3\n4\n5\n6\n7\n8\n9\n10\n11\nTWELVE\n";
        assert_eq!(
            unified_diff("f.ts", old, new),
            "--- a/f.ts\n+++ b/f.ts\n\
             @@ -1,5 +1,5 @@\n 1\n-2\n+TWO\n 3\n 4\n 5\n\
             @@ -9,4 +9,4 @@\n 9\n 10\n 11\n-12\n+TWELVE\n"
        );
        assert_eq!(
            unified_diff("g", "a", "b"),
            "--- a/g\n+++ b/g\n@@ -1,1 +1,1 @@\n-a\n\\ No newline at end of file\n+b\n\\ No newline at end of file\n"
        );
        assert_eq!(
            unified_diff("h", "", "x\n"),
            "--- a/h\n+++ b/h\n@@ -0,0 +1,1 @@\n+x\n"
        );
        // A tab ends a name with a space, unless its quotes do.
        assert_eq!(
            unified_diff("d 2020-01-01", "x\n", "y\n"),
            "--- a/d 2020-01-01\t\n+++ b/d 2020-01-01\t\n@@ -1,1 +1,1 @@\n-x\n+y\n"
        );
        assert_eq!(
            unified_diff("a\tb c", "x\n", "y\n"),
            "--- \"a/a\\tb c\"\n+++ \"b/a\\tb c\"\n@@ -1,1 +1,1 @@\n-x\n+y\n"
        );
    }
}

/// Random texts and paths: the diff applies with real `git apply`, and
/// `repo_relative` stays inside the repository (bead yonk-jrbnw).
#[cfg(test)]
mod property_tests {
    use std::cell::Cell;

    use proptest::{
        prelude::*,
        sample::{select, Index},
        test_runner::{Config, RngSeed, TestRunner},
    };

    use super::*;
    use crate::test_support::TempDir;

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

    /// Named counters, so a test can prove its generator reached the code.
    struct Reach<const N: usize>([(&'static str, u32, Cell<u32>); N]);

    impl<const N: usize> Reach<N> {
        /// `(name, minimum)` for each counter.
        fn new(want: [(&'static str, u32); N]) -> Self {
            Reach(want.map(|(name, min)| (name, min, Cell::new(0))))
        }

        fn note(&self, name: &str, hit: bool) {
            let (_, _, n) = self.0.iter().find(|c| c.0 == name).expect(name);
            n.set(n.get() + u32::from(hit));
        }

        fn check(&self) {
            for (name, min, n) in &self.0 {
                println!("{name}: {} (minimum {min})", n.get());
            }
            for (name, min, n) in &self.0 {
                assert!(n.get() >= *min, "{name}: only {} of {min}", n.get());
            }
        }
    }

    /// Few lines, so they repeat; many look like diff syntax once prefixed.
    const LINES: [&str; 11] = [
        "a",
        "b",
        "",
        " x",
        "\t",
        "é",
        "-- a/x",
        "++ b/x",
        "@@ -1 +1 @@",
        "\\ No newline at end of file",
        "diff --git a/x b/x",
    ];

    /// A line and whether it ends in CRLF when its text mixes line ends.
    type Line = (&'static str, bool);

    fn lines(max: usize) -> impl Strategy<Value = Vec<Line>> {
        prop::collection::vec((select(&LINES[..]), any::<bool>()), 0..max)
    }

    #[derive(Clone, Copy, Debug)]
    enum Ends {
        Lf,
        Crlf,
        Mixed,
    }

    fn render(lines: &[Line], ends: Ends, final_newline: bool) -> String {
        let mut s = String::new();
        for (text, crlf) in lines {
            let crlf = match ends {
                Ends::Lf => false,
                Ends::Crlf => true,
                Ends::Mixed => *crlf,
            };
            s.push_str(text);
            s.push_str(if crlf { "\r\n" } else { "\n" });
        }
        if !final_newline && s.ends_with('\n') {
            s.pop();
            if s.ends_with('\r') {
                s.pop();
            }
        }
        s
    }

    type Pair = (String, String);

    /// A text and an edit of it. Each splice starts `gap` lines after the one
    /// before: hunks merge over 6 unchanged lines and split at 7.
    fn edited() -> impl Strategy<Value = Pair> {
        let gap = prop_oneof![3 => 0usize..10, 1 => 0usize..30];
        let splices = prop::collection::vec((gap, 0usize..4, lines(4)), 0..6);
        let ends = select(vec![Ends::Lf, Ends::Crlf, Ends::Mixed]);
        let newline = || prop::bool::weighted(0.7);
        (lines(31), splices, ends, newline(), newline(), 0u8..12).prop_map(
            |(old, splices, ends, old_newline, new_newline, shape)| {
                let mut new = Vec::new();
                let mut at = 0;
                for (gap, del, ins) in splices {
                    let keep = (at + gap).min(old.len());
                    new.extend_from_slice(&old[at..keep]);
                    new.extend(ins);
                    at = (keep + del).min(old.len());
                }
                new.extend_from_slice(&old[at..]);
                let old = render(&old, ends, old_newline);
                let new = render(&new, ends, new_newline);
                match shape {
                    0 => (String::new(), new),
                    1 => (old, String::new()),
                    2 => (old.clone(), old),
                    _ => (old, new),
                }
            },
        )
    }

    fn garbage() -> impl Strategy<Value = String> {
        let c = prop_oneof![
            1 => any::<char>(),
            2 => select(vec!['\n', '\r', '\0', ' ', '-', '+', '@', '\\', 'a']),
        ];
        prop::collection::vec(c, 0..40).prop_map(String::from_iter)
    }

    fn cut(s: &str, at: Index) -> String {
        let mut end = at.index(s.len() + 1);
        while !s.is_char_boundary(end) {
            end -= 1;
        }
        s[..end].to_string()
    }

    fn pair() -> impl Strategy<Value = Pair> {
        prop_oneof![
            8 => edited(),
            1 => (edited(), any::<Index>(), any::<Index>())
                .prop_map(|((old, new), i, j)| (cut(&old, i), cut(&new, j))),
            1 => (garbage(), garbage()),
        ]
    }

    /// `git` in `dir`, away from the caller's repository and settings: exit
    /// status and stderr.
    fn git(dir: &Path, args: &[&str], stdin: &str) -> (bool, String) {
        let mut child = Command::new("git")
            .args(["-c", "core.autocrlf=false", "-c", "gc.auto=0"])
            .args(["-c", "core.hooksPath=/dev/null"])
            .args(args)
            .current_dir(dir)
            .env_remove("GIT_DIR")
            .env_remove("GIT_WORK_TREE")
            .env_remove("GIT_COMMON_DIR")
            .env_remove("GIT_INDEX_FILE")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("LC_ALL", "C")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let mut pipe = child.stdin.take().unwrap();
        pipe.write_all(stdin.as_bytes()).unwrap();
        drop(pipe);
        let out = child.wait_with_output().unwrap();
        let err = String::from_utf8_lossy(&out.stderr).into_owned();
        (out.status.success(), err)
    }

    fn repo(tag: &str) -> TempDir {
        let dir = TempDir::new(tag);
        let (ok, err) = git(&dir, &["init", "-q"], "");
        assert!(ok, "git init: {err}");
        dir
    }

    /// Whether two changes share a hunk across 1 to 6 unchanged lines.
    fn has_near_changes(old: &str, new: &str) -> bool {
        let a: Vec<&str> = old.split_inclusive('\n').collect();
        let b: Vec<&str> = new.split_inclusive('\n').collect();
        let ops = line_ops(&a, &b);
        let changed: Vec<usize> = (0..ops.len()).filter(|&i| ops[i].0 != Tag::Same).collect();
        changed.windows(2).any(|w| (2..=7).contains(&(w[1] - w[0])))
    }

    #[test]
    fn diff_applies_with_git() {
        let dir = repo("refactor-diff-prop");
        // Minimums are about a third of what 256 cases reach.
        let reach = Reach::new([
            ("changed", 300),
            ("several hunks", 40),
            ("near changes", 80),
            ("equal", 45),
            ("empty old", 30),
            ("empty new", 25),
            ("old without final newline", 110),
            ("new without final newline", 115),
            ("CRLF", 170),
        ]);
        let batch = prop::collection::vec(pair(), 1..=8);
        let result = TestRunner::new(config()).run(&batch, |pairs| {
            let path = |i: usize| match i {
                1 => "f 1.ts".to_string(),
                2 => "é2.ts".to_string(),
                3 => "f3 2020-01-01".to_string(),
                _ => format!("f{i}.ts"),
            };
            let mut patch = String::new();
            for (i, (old, new)) in pairs.iter().enumerate() {
                std::fs::write(dir.join(path(i)), old).unwrap();
                let diff = unified_diff(&path(i), old, new);
                prop_assert_eq!(diff.is_empty(), old == new);

                let changed = old != new;
                let cut_short = |s: &str| !s.is_empty() && !s.ends_with('\n');
                // No generated line starts with `@@ -` and a comma'd range.
                let hunks = diff
                    .lines()
                    .filter(|l| l.starts_with("@@ -") && l.contains(','));
                reach.note("changed", changed);
                reach.note("several hunks", hunks.count() > 1);
                reach.note("near changes", has_near_changes(old, new));
                reach.note("equal", !changed);
                reach.note("empty old", changed && old.is_empty());
                reach.note("empty new", changed && new.is_empty());
                reach.note("old without final newline", changed && cut_short(old));
                reach.note("new without final newline", changed && cut_short(new));
                reach.note(
                    "CRLF",
                    changed && (old.contains("\r\n") || new.contains("\r\n")),
                );
                patch.push_str(&diff);
            }
            if !patch.is_empty() {
                // Whitespace warnings on stderr are fine. A hunk that git had
                // to move is not: its header names the wrong line.
                let (ok, err) = git(&dir, &["apply", "-v", "-"], &patch);
                prop_assert!(ok, "git apply: {err}\n{patch}");
                prop_assert!(!err.contains("(offset "), "{err}\n{patch}");
            }
            for (i, (_, new)) in pairs.iter().enumerate() {
                let got = std::fs::read(dir.join(path(i))).unwrap();
                prop_assert_eq!(&got[..], new.as_bytes(), "{}\n{}", path(i), patch);
            }
            Ok(())
        });
        result.unwrap_or_else(|e| panic!("{e}"));
        reach.check();
    }

    fn rebuilt(ops: &[(Tag, &str)], without: Tag) -> String {
        let kept = ops.iter().filter(|(tag, _)| *tag != without);
        kept.map(|(_, line)| *line).collect()
    }

    #[test]
    fn line_ops_rebuilds_both_texts() {
        let reach = Reach::new([("same", 60), ("del", 55), ("ins", 60)]);
        let result = TestRunner::new(config()).run(&pair(), |(old, new)| {
            let a: Vec<&str> = old.split_inclusive('\n').collect();
            let b: Vec<&str> = new.split_inclusive('\n').collect();
            let ops = line_ops(&a, &b);
            prop_assert_eq!(rebuilt(&ops, Tag::Ins), &old[..]);
            prop_assert_eq!(rebuilt(&ops, Tag::Del), &new[..]);
            for (name, tag) in [("same", Tag::Same), ("del", Tag::Del), ("ins", Tag::Ins)] {
                reach.note(name, ops.iter().any(|o| o.0 == tag));
            }
            Ok(())
        });
        result.unwrap_or_else(|e| panic!("{e}"));
        reach.check();
    }

    /// Too many changed lines for the LCS table: delete all, then insert all.
    #[test]
    fn line_ops_rebuilds_a_huge_change() {
        let text = |side: &str| -> String {
            let middle = (0..2001).map(|i| format!("{side}{i}\n"));
            ["top\n".to_string()]
                .into_iter()
                .chain(middle)
                .chain(["end\n".to_string()])
                .collect()
        };
        let (old, new) = (text("a"), text("b"));
        let a: Vec<&str> = old.split_inclusive('\n').collect();
        let b: Vec<&str> = new.split_inclusive('\n').collect();
        let ops = line_ops(&a, &b);
        assert_eq!(rebuilt(&ops, Tag::Ins), old);
        assert_eq!(rebuilt(&ops, Tag::Del), new);
        assert!(ops[1..2002].iter().all(|o| o.0 == Tag::Del));
        assert!(ops[2002..4003].iter().all(|o| o.0 == Tag::Ins));
    }

    /// What `repo_relative` should answer for `parts`, each but the last
    /// followed by a separator. `None` is an error.
    fn model(prefix: &str, parts: &[&str]) -> Option<String> {
        if parts.len() > 1 && parts[0].is_empty() {
            return None; // a leading separator
        }
        let mut path = prefix.to_string(); // empty or `/`-terminated
        for part in parts {
            match *part {
                "" | "." => {}
                ".." => {
                    let dir = path.strip_suffix('/')?;
                    path.truncate(dir.rfind('/').map_or(0, |i| i + 1));
                }
                name => path.extend([name, "/"]),
            }
        }
        path.strip_suffix('/').map(str::to_string)
    }

    fn is_inside(path: &str) -> bool {
        path.split('/').all(|c| !matches!(c, "" | "." | ".."))
    }

    #[test]
    fn repo_relative_stays_inside() {
        let reach = Reach::new([("ok", 60), ("climbed", 25), ("refused", 25)]);
        let part = select(vec!["..", "..", ".", "", "a", "a", "é", "x y"]);
        let parts = prop::collection::vec((part, any::<bool>()), 1..7);
        let prefix = select(vec!["", "src/", "a/b/"]);
        let inputs = (prefix, parts, garbage());
        let result = TestRunner::new(config()).run(&inputs, |(prefix, parts, garbage)| {
            let mut file = String::new();
            for (i, (part, backslash)) in parts.iter().enumerate() {
                if i > 0 {
                    file.push(if *backslash { '\\' } else { '/' });
                }
                file.push_str(part);
            }
            let names: Vec<&str> = parts.iter().map(|p| p.0).collect();
            let got = repo_relative(prefix, &file);
            prop_assert_eq!(got.clone().ok(), model(prefix, &names), "{:?}", file);
            reach.note("ok", got.is_ok());
            reach.note("climbed", got.is_ok() && names.contains(&".."));
            reach.note("refused", got.is_err());
            for file in [&garbage, &format!("{file}{garbage}")] {
                if let Ok(path) = repo_relative(prefix, file) {
                    prop_assert!(is_inside(&path), "{file:?} gave {path:?}");
                }
            }
            Ok(())
        });
        result.unwrap_or_else(|e| panic!("{e}"));
        reach.check();
    }

    /// With a prefix, `/etc/x` once became `sub/etc/x`.
    #[test]
    fn repo_relative_refuses_an_absolute_path_below_a_prefix() {
        for (prefix, file) in [("", "/etc/x"), ("sub/", "/etc/x"), ("sub/", "\\etc\\x")] {
            assert!(repo_relative(prefix, file).is_err(), "{prefix:?} {file:?}");
        }
    }

    /// `git apply` rejected the header of a path with a tab or a newline.
    #[cfg(unix)]
    #[test]
    fn diff_of_an_odd_path_applies_with_git() {
        let dir = repo("refactor-diff-path");
        for path in [
            "a\tb.ts",
            "a\nb.ts",
            "\"é\".ts",
            "a\\b.ts",
            "a\u{1}\u{7f}7.ts",
        ] {
            std::fs::write(dir.join(path), "x\n").unwrap();
            let patch = unified_diff(path, "x\n", "y\n");
            let (ok, err) = git(&dir, &["apply", "-"], &patch);
            assert!(ok, "{path:?}: {err}\n{patch}");
            assert_eq!(std::fs::read(dir.join(path)).unwrap(), b"y\n", "{path:?}");
        }
    }

    /// `git apply` took the date for a timestamp and patched `d` instead.
    #[cfg(unix)]
    #[test]
    fn diff_of_a_path_ending_in_a_date_applies_with_git() {
        let dir = repo("refactor-diff-date");
        let decoys = ["d", "s x/d"];
        for path in [
            "d 2020-01-01",
            "d 20-01-01",
            "d  2020-01-01",
            "d 2020-01-01 10:20:30 +0000",
            "d 1970-01-01 00:00:00 +0000",
            "d 2020-01-01 +00:00",
            "s x/d 2020-01-01",
            "d\t 2020-01-01",
        ] {
            for (old, new) in [("x\n", "y\n"), ("", "y\n"), ("x\n", "")] {
                for file in decoys.iter().chain([&path]) {
                    let file = dir.join(file);
                    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
                    std::fs::write(file, old).unwrap();
                }
                let patch = unified_diff(path, old, new);
                let (ok, err) = git(&dir, &["apply", "-"], &patch);
                assert!(ok, "{path:?}: {err}\n{patch}");
                let read = |file: &str| std::fs::read_to_string(dir.join(file)).unwrap();
                assert_eq!(read(path), new, "{path:?}\n{patch}");
                for decoy in decoys {
                    assert_eq!(read(decoy), old, "{path:?} patched {decoy:?}\n{patch}");
                }
            }
        }
    }
}
