//! `yonk edit`: write code by entity name instead of search-and-replace.
//!
//! ```text
//! yonk edit replace       <path>::<name> [--from FILE | --text TEXT]   (stdin by default)
//! yonk edit insert-after  <path>::<name> [--from FILE | --text TEXT]
//! yonk edit insert-before <path>::<name> [--from FILE | --text TEXT]
//! yonk edit delete        <path>::<name>
//! yonk edit rename        <path>::<name> <new_name> [--file-wide]
//! yonk edit patch         <path>::<name> --old OLD --new NEW
//! ```
//!
//! `patch` is a search-and-replace limited to one entity: `--old` only has
//! to be unique inside it, and tab/space or shared-indent drift in `--old`
//! still matches ([`edit::patch`]). No match or several is an error listing
//! the candidate lines, never a guess.
//!
//! The entity is found by `yonk show`'s lookup ([`crate::symbol`]), its
//! lines are spliced with [`yonk_core::edit`] (new text is re-indented to
//! where it lands), and the edited file is re-parsed before it is written:
//! an edit that leaves a syntax error is refused and the file is untouched.
//! In a git repository the entity is claimed for this agent first (like
//! `yonk claim`, intent replace/extend/remove), so `yonk radar` and `yonk
//! who` warn other agents; a clashing claim by another agent refuses the
//! edit unless `--force`. `--no-claim` skips the board.
//!
//! Exit codes: 0 edited (or `--dry-run`), 1 not found, ambiguous, or the
//! edit would break the file, 3 another agent holds the entity.

use std::io::Read;
use std::path::Path;
use std::process::ExitCode;

use anyhow::{anyhow, bail, Context, Result};
use clap::{Args, Subcommand};
use serde_json::json;
use yonk_core::claims::{self, Intent, Target};
use yonk_core::edit::{self, RenameScope, Splice};

use crate::symbol::{self, Resolved};

const EXIT_FAILED: u8 = 1;
const EXIT_CLAIMED: u8 = 3;
/// How long an edit's claim lasts.
const CLAIM_TTL_SECS: u64 = 2 * 60 * 60;

#[derive(Args, Debug)]
pub struct EditArgs {
    #[command(subcommand)]
    pub op: EditOp,
}

#[derive(Subcommand, Debug)]
pub enum EditOp {
    /// Replace an entity with new code (what `yonk show` prints, changed).
    Replace(TextArgs),
    /// Insert new code after an entity, at its indentation.
    InsertAfter(TextArgs),
    /// Insert new code before an entity (and its doc comment), at its indentation.
    InsertBefore(TextArgs),
    /// Delete an entity with its doc comment, decorators and one blank gap.
    Delete(CommonArgs),
    /// Rename an entity's identifier: in its own text, or `--file-wide` in the whole file (never in comments or strings).
    Rename(RenameArgs),
    /// Replace a snippet inside one entity: `--old` must be unique there; tab/space and indent drift are tolerated.
    Patch(PatchArgs),
}

#[derive(Args, Debug, Clone, Default)]
pub struct CommonArgs {
    /// `<path>::<name>` or `<path>::<Class>.<member>`.
    pub target: String,
    /// Print the edited entity (or file region) instead of writing the file.
    /// Set by the global `--dry-run` (`capabilities::apply_dry_run`).
    #[arg(skip)]
    pub dry_run: bool,
    /// Print the result as JSON.
    #[arg(long)]
    pub json: bool,
    /// Don't claim the entity on the claim board.
    #[arg(long)]
    pub no_claim: bool,
    /// Edit even if another agent holds a clashing claim on the entity.
    #[arg(long)]
    pub force: bool,
    /// Claim as this agent (default: $YONK_AGENT_ID, $YONK_AGENT, the worktree).
    #[arg(long)]
    pub agent: Option<String>,
}

#[derive(Args, Debug, Clone, Default)]
pub struct TextArgs {
    #[command(flatten)]
    pub common: CommonArgs,
    /// Read the new code from this file (default: stdin).
    #[arg(long, value_name = "FILE", conflicts_with = "text")]
    pub from: Option<String>,
    /// The new code, inline.
    #[arg(long)]
    pub text: Option<String>,
}

#[derive(Args, Debug, Clone, Default)]
pub struct RenameArgs {
    #[command(flatten)]
    pub common: CommonArgs,
    /// The new identifier.
    pub new_name: String,
    /// Rename every use in the file, not only inside the entity.
    #[arg(long)]
    pub file_wide: bool,
}

#[derive(Args, Debug, Clone, Default)]
pub struct PatchArgs {
    #[command(flatten)]
    pub common: CommonArgs,
    /// The text to replace: unique inside the entity, indentation may differ (whole lines match before part of a line).
    #[arg(long, allow_hyphen_values = true)]
    pub old: String,
    /// The replacement, in the same indentation as `--old` (empty deletes).
    #[arg(long, allow_hyphen_values = true)]
    pub new: String,
}

/// One edit, ready to run: what the CLI and the MCP tool both build.
#[derive(Debug, Clone)]
pub(crate) enum Op {
    Replace(String),
    InsertAfter(String),
    InsertBefore(String),
    Delete,
    Rename { new: String, file_wide: bool },
    Patch { old: String, new: String },
}

impl Op {
    fn label(&self) -> &'static str {
        match self {
            Op::Replace(_) => "replaced",
            Op::InsertAfter(_) => "inserted after",
            Op::InsertBefore(_) => "inserted before",
            Op::Delete => "deleted",
            Op::Rename { .. } => "renamed",
            Op::Patch { .. } => "patched",
        }
    }

    /// The subcommand, as in the `yonk/edit-<name>` JSON schema.
    fn schema_name(&self) -> &'static str {
        match self {
            Op::Replace(_) => "replace",
            Op::InsertAfter(_) => "insert-after",
            Op::InsertBefore(_) => "insert-before",
            Op::Delete => "delete",
            Op::Rename { .. } => "rename",
            Op::Patch { .. } => "patch",
        }
    }

    fn intent(&self) -> Intent {
        match self {
            Op::Replace(_) | Op::Rename { .. } | Op::Patch { .. } => Intent::Replace,
            Op::InsertAfter(_) | Op::InsertBefore(_) => Intent::Extend,
            Op::Delete => Intent::Remove,
        }
    }
}

/// What an edit did (or would do).
pub(crate) struct Outcome {
    pub code: u8,
    pub out: String,
}

pub fn run(args: EditArgs) -> Result<ExitCode> {
    let (common, op) = match args.op {
        EditOp::Replace(t) => {
            let text = read_text(&t)?;
            (t.common, Op::Replace(text))
        }
        EditOp::InsertAfter(t) => {
            let text = read_text(&t)?;
            (t.common, Op::InsertAfter(text))
        }
        EditOp::InsertBefore(t) => {
            let text = read_text(&t)?;
            (t.common, Op::InsertBefore(text))
        }
        EditOp::Delete(c) => (c, Op::Delete),
        EditOp::Rename(r) => (
            r.common,
            Op::Rename {
                new: r.new_name,
                file_wide: r.file_wide,
            },
        ),
        EditOp::Patch(p) => (
            p.common,
            Op::Patch {
                old: p.old,
                new: p.new,
            },
        ),
    };
    match edit(&common, &op) {
        Ok(o) if o.code == 0 => {
            print!("{}", o.out);
            Ok(ExitCode::SUCCESS)
        }
        Ok(o) => {
            eprint!("{}", o.out);
            Ok(ExitCode::from(o.code))
        }
        Err(err) => {
            eprintln!("yonk edit: {err:#}");
            Ok(ExitCode::from(EXIT_FAILED))
        }
    }
}

fn read_text(t: &TextArgs) -> Result<String> {
    if let Some(text) = &t.text {
        return Ok(text.clone());
    }
    if let Some(path) = &t.from {
        return std::fs::read_to_string(path).with_context(|| format!("reading {path}"));
    }
    let mut text = String::new();
    std::io::stdin()
        .read_to_string(&mut text)
        .context("reading the new code from stdin")?;
    Ok(text)
}

/// Run one edit and return its output instead of printing it (shared with
/// the MCP `yonk_edit` tool). Errors are reported as `Err`; refusals (claim
/// clash, broken parse) come back with a non-zero `code`.
pub(crate) fn edit(args: &CommonArgs, op: &Op) -> Result<Outcome> {
    let (path, name) = symbol::split_target(&args.target)
        .ok_or_else(|| anyhow!("expected <path>::<entity>, got `{}`", args.target))?;
    let src = std::fs::read_to_string(path).with_context(|| format!("reading {path}"))?;
    let found = symbol::resolve(path, &src, name).map_err(|e| anyhow!("{path}: {e}"))?;
    let splices = splices(&src, &found, op)?;
    let new_src = edit::apply(&src, &splices)?;
    if let Err(err) = edit::verify(found.lang, &new_src) {
        return Ok(Outcome {
            code: EXIT_FAILED,
            out: format!("yonk edit: {path}::{}: {err}\n", found.name),
        });
    }
    let after = after_name(&found, op);
    let landed = after
        .as_deref()
        .and_then(|n| symbol::resolve(path, &new_src, n).ok());
    let claimed = if args.dry_run || args.no_claim {
        Vec::new()
    } else {
        match claim(path, &found, after.as_deref(), op, args)? {
            Claimed::Ok(targets) => targets,
            Claimed::Clash(msg) => {
                return Ok(Outcome {
                    code: EXIT_CLAIMED,
                    out: msg,
                })
            }
        }
    };
    if !args.dry_run {
        write_atomic(Path::new(path), &new_src)?;
    }
    Ok(Outcome {
        code: 0,
        out: report(path, &found, op, &new_src, landed.as_ref(), &claimed, args),
    })
}

fn splices(src: &str, found: &Resolved, op: &Op) -> Result<Vec<Splice>> {
    let range = found.range.clone();
    Ok(match op {
        Op::Replace(text) => {
            if text.trim().is_empty() {
                bail!("no new code given (use `yonk edit delete` to remove an entity)");
            }
            vec![edit::replace(src, range, text)]
        }
        Op::InsertAfter(text) | Op::InsertBefore(text) if text.trim().is_empty() => {
            bail!("no new code given")
        }
        Op::InsertAfter(text) => vec![edit::insert_after(src, range, text)],
        Op::InsertBefore(text) => vec![edit::insert_before(src, range, text)],
        Op::Delete => vec![edit::delete(src, range)],
        Op::Rename { new, file_wide } => {
            let scope = if *file_wide {
                RenameScope::File
            } else {
                RenameScope::Entity
            };
            edit::rename(found.lang, src, range, &found.ident, new, scope)?
        }
        Op::Patch { old, new } => vec![edit::patch(src, range, old, new)?],
    })
}

/// The entity's full name after the edit: same for replace, the renamed
/// name for rename, none for delete and inserts.
fn after_name(found: &Resolved, op: &Op) -> Option<String> {
    match op {
        Op::Replace(_) | Op::Patch { .. } => Some(found.name.clone()),
        Op::Rename { new, .. } => {
            let prefix = &found.name[..found.name.len() - found.ident.len()];
            Some(format!("{prefix}{new}"))
        }
        _ => None,
    }
}

enum Claimed {
    Ok(Vec<Target>),
    Clash(String),
}

/// Claim the entity (and a rename's new name) for this agent. Outside a git
/// repository there is no board: nothing is claimed.
fn claim(
    path: &str,
    found: &Resolved,
    after: Option<&str>,
    op: &Op,
    args: &CommonArgs,
) -> Result<Claimed> {
    let file = Path::new(path);
    let dir = file
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let Ok(repo) = crate::autoclaim::Repo::open(dir) else {
        return Ok(Claimed::Ok(Vec::new()));
    };
    let rel = repo.relative(file)?;
    let mut targets = vec![Target {
        path: rel.clone(),
        symbol: Some(found.name.clone()),
    }];
    if let Some(after) = after.filter(|a| *a != found.name) {
        targets.push(Target {
            path: rel,
            symbol: Some(after.to_string()),
        });
    }
    let agent = crate::autoclaim::agent_id(args.agent.clone(), &repo.top);
    let branch = git_branch(&repo.top);
    let now = claims::now_secs();
    let report = repo.board().claim_with_intent(
        &agent,
        &branch,
        &targets,
        op.intent(),
        CLAIM_TTL_SECS,
        args.force,
        now,
    )?;
    if !report.written {
        let mut msg = format!(
            "yonk edit: {} is claimed by another agent; nothing was written (pick other work, or --force):\n",
            targets[0]
        );
        for c in &report.conflicts {
            msg.push_str(&format!("  {}\n", crate::claims_cmd::describe(c, now)));
        }
        return Ok(Claimed::Clash(msg));
    }
    Ok(Claimed::Ok(targets))
}

fn git_branch(top: &Path) -> String {
    std::process::Command::new("git")
        .args(["rev-parse", "--abbrev-ref", "HEAD"])
        .current_dir(top)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

/// Write `text` to `path` through a sibling temp file and a rename, so a
/// reader never sees half a file.
fn write_atomic(path: &Path, text: &str) -> Result<()> {
    let name = path
        .file_name()
        .ok_or_else(|| anyhow!("not a file: {}", path.display()))?;
    let tmp = path.with_file_name(format!(".{}.yonk-edit", name.to_string_lossy()));
    std::fs::write(&tmp, text).with_context(|| format!("writing {}", tmp.display()))?;
    if let Ok(meta) = std::fs::metadata(path) {
        let _ = std::fs::set_permissions(&tmp, meta.permissions());
    }
    std::fs::rename(&tmp, path).with_context(|| format!("writing {}", path.display()))
}

fn report(
    path: &str,
    found: &Resolved,
    op: &Op,
    new_src: &str,
    landed: Option<&Resolved>,
    claimed: &[Target],
    args: &CommonArgs,
) -> String {
    let verb = op.label();
    let after = landed.map(|l| (l.name.as_str(), l.start, l.end));
    if args.json {
        let mut v = json!({
            "path": path,
            "op": verb,
            "name": found.name,
            "kind": found.label,
            "before": { "start": found.start, "end": found.end },
            "written": !args.dry_run,
            "claimed": claimed.iter().map(ToString::to_string).collect::<Vec<_>>(),
        });
        if let Some((name, start, end)) = after {
            v["after"] = json!({ "name": name, "start": start, "end": end });
        }
        if args.dry_run {
            v["text"] = json!(new_src);
        }
        let v = crate::json_out::stamp(&format!("edit-{}", op.schema_name()), v);
        return format!("{v}\n");
    }
    let mut out = String::new();
    if args.dry_run {
        out.push_str(new_src);
        if !new_src.ends_with('\n') {
            out.push('\n');
        }
        out.push_str("# dry run: nothing written\n");
    }
    out.push_str(&format!(
        "{verb} {path}::{} ({} {}-{})",
        found.name, found.label, found.start, found.end
    ));
    if let Some((name, start, end)) = after {
        if name != found.name {
            out.push_str(&format!(" -> {name}"));
        }
        out.push_str(&format!(", now {start}-{end}"));
    } else if matches!(op, Op::Replace(_) | Op::Patch { .. }) {
        out.push_str(&format!(
            "; note: `{}` is no longer defined there",
            found.name
        ));
    }
    if !claimed.is_empty() {
        out.push_str(&format!(", claimed {}", op.intent()));
    }
    out.push('\n');
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh scratch directory, removed on drop.
    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Scratch {
            let dir = std::env::temp_dir().join(format!(
                "yonk-edit-{tag}-{}-{}",
                std::process::id(),
                claims::now_secs()
            ));
            std::fs::create_dir_all(&dir).unwrap();
            Scratch(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn run_on(file: &Path, name: &str, op: Op) -> Outcome {
        let args = CommonArgs {
            target: format!("{}::{name}", file.display()),
            no_claim: true,
            ..Default::default()
        };
        edit(&args, &op).unwrap()
    }

    /// One case per language and op: the file after the edit.
    #[test]
    fn edits_by_language() {
        struct Case {
            file: &'static str,
            src: &'static str,
            name: &'static str,
            op: Op,
            want: &'static str,
        }
        let cases = [
            Case {
                file: "a.ts",
                src: "export class Auth {\n  login(u: string) {\n    return u;\n  }\n\n  logout() {}\n}\n",
                name: "login",
                op: Op::Replace("login(u: string) {\n  return check(u);\n}\n".into()),
                want: "export class Auth {\n  login(u: string) {\n    return check(u);\n  }\n\n  logout() {}\n}\n",
            },
            Case {
                file: "a.py",
                src: "def a():\n    return 1\n\n\ndef b():\n    return 2\n",
                name: "a",
                op: Op::InsertAfter("def c():\n    return 3\n".into()),
                want: "def a():\n    return 1\n\n\ndef c():\n    return 3\n\n\ndef b():\n    return 2\n",
            },
            Case {
                file: "a.go",
                src: "package p\n\n// A does a.\nfunc A() int { return 1 }\n\nfunc B() int { return A() }\n",
                name: "A",
                op: Op::Delete,
                want: "package p\n\nfunc B() int { return A() }\n",
            },
            Case {
                file: "a.rs",
                src: "/// Adds.\nfn add(a: u8) -> u8 {\n    if a == 0 { 0 } else { add(a - 1) }\n}\n\nfn main() {\n    add(1);\n}\n",
                name: "add",
                op: Op::Rename {
                    new: "sum".into(),
                    file_wide: true,
                },
                want: "/// Adds.\nfn sum(a: u8) -> u8 {\n    if a == 0 { 0 } else { sum(a - 1) }\n}\n\nfn main() {\n    sum(1);\n}\n",
            },
            Case {
                file: "b.py",
                src: "class A:\n    def f(self):\n        return 1\n",
                name: "A.f",
                op: Op::InsertBefore("def g(self):\n    return 0".into()),
                want: "class A:\n    def g(self):\n        return 0\n\n    def f(self):\n        return 1\n",
            },
        ];
        let dir = Scratch::new("t1");
        for c in cases {
            let file = dir.path().join(c.file);
            std::fs::write(&file, c.src).unwrap();
            let o = run_on(&file, c.name, c.op);
            assert_eq!(o.code, 0, "{}: {}", c.file, o.out);
            assert_eq!(
                std::fs::read_to_string(&file).unwrap(),
                c.want,
                "{}",
                c.file
            );
        }
    }

    #[test]
    fn broken_edit_is_refused_and_file_untouched() {
        let dir = Scratch::new("t2");
        let file = dir.path().join("a.py");
        let src = "def f():\n    return 1\n";
        std::fs::write(&file, src).unwrap();
        let o = run_on(&file, "f", Op::Replace("def f(:\n    return 2\n".into()));
        assert_eq!(o.code, EXIT_FAILED);
        assert!(o.out.contains("syntax error"), "{}", o.out);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), src);
    }

    #[test]
    fn dry_run_writes_nothing() {
        let dir = Scratch::new("t3");
        let file = dir.path().join("a.go");
        let src = "package p\n\nfunc F() {}\n";
        std::fs::write(&file, src).unwrap();
        let args = CommonArgs {
            target: format!("{}::F", file.display()),
            dry_run: true,
            json: true,
            ..Default::default()
        };
        let o = edit(
            &args,
            &Op::Rename {
                new: "G".into(),
                file_wide: false,
            },
        )
        .unwrap();
        assert_eq!(o.code, 0);
        let v: serde_json::Value = serde_json::from_str(&o.out).unwrap();
        assert_eq!(v["after"]["name"], "G");
        assert_eq!(v["written"], false);
        assert_eq!(std::fs::read_to_string(&file).unwrap(), src);
    }

    #[test]
    fn missing_and_ambiguous_are_errors() {
        let dir = Scratch::new("t4");
        let file = dir.path().join("a.ts");
        std::fs::write(&file, "class A {\n  m() {}\n}\nclass B {\n  m() {}\n}\n").unwrap();
        let args = |name: &str| CommonArgs {
            target: format!("{}::{name}", file.display()),
            no_claim: true,
            ..Default::default()
        };
        let err = edit(&args("m"), &Op::Delete).err().unwrap().to_string();
        assert!(err.contains("ambiguous"), "{err}");
        let err = edit(&args("nope"), &Op::Delete).err().unwrap().to_string();
        assert!(err.contains("no entity"), "{err}");
        assert!(edit(&args("B.m"), &Op::Delete).is_ok());
    }

    /// A TypeScript interface or enum is reported by its keyword in text and
    /// JSON, like `outline` shows it; a class stays a `class`.
    #[test]
    fn ts_interfaces_and_enums_are_labelled() {
        let dir = Scratch::new("t5");
        let file = dir.path().join("a.ts");
        let src = "export interface Shape {\n  w: number;\n}\n\nenum Color {\n  Red = 1,\n}\n\nclass Box {\n  w = 1;\n}\n";
        for (name, label) in [("Shape", "interface"), ("Color", "enum"), ("Box", "class")] {
            std::fs::write(&file, src).unwrap();
            let args = |json: bool| CommonArgs {
                target: format!("{}::{name}", file.display()),
                no_claim: true,
                dry_run: true,
                json,
                ..Default::default()
            };
            let o = edit(&args(true), &Op::Delete).unwrap();
            assert_eq!(o.code, 0, "{}", o.out);
            let v: serde_json::Value = serde_json::from_str(&o.out).unwrap();
            assert_eq!(v["kind"], label, "{name}");
            let o = edit(&args(false), &Op::Delete).unwrap();
            assert!(o.out.contains(&format!("::{name} ({label} ")), "{}", o.out);
        }
    }

    /// `yonk edit patch`: one case per language, with indent drift, plus
    /// the refusals. A refused patch leaves the file untouched.
    #[test]
    fn patch_by_language() {
        struct Case {
            file: &'static str,
            src: &'static str,
            name: &'static str,
            old: &'static str,
            new: &'static str,
            want: std::result::Result<&'static str, &'static str>,
        }
        let go = "package p\n\nfunc A(x int) int {\n\tif x > 0 {\n\t\treturn x\n\t}\n\treturn 0\n}\n\nfunc B() int {\n\treturn 0\n}\n";
        let cases = [
            Case {
                file: "a.go",
                src: go,
                name: "A",
                // Tabs drifted to spaces, shared indent stripped.
                old: "}\nreturn 0",
                new: "}\nreturn -1",
                want: Ok("package p\n\nfunc A(x int) int {\n\tif x > 0 {\n\t\treturn x\n\t}\n\treturn -1\n}\n\nfunc B() int {\n\treturn 0\n}\n"),
            },
            Case {
                file: "a.py",
                src: "class C:\n    def f(self):\n        x = 1\n        return x\n",
                name: "C.f",
                old: "x = 1\nreturn x",
                new: "x = 1\nif x:\n    x += 1\nreturn x",
                want: Ok("class C:\n    def f(self):\n        x = 1\n        if x:\n            x += 1\n        return x\n"),
            },
            Case {
                file: "a.ts",
                src: "export function f(a: number) {\n  const b = a + 1;\n  return b;\n}\n",
                name: "f",
                old: "a + 1",
                new: "a + 2",
                want: Ok("export function f(a: number) {\n  const b = a + 2;\n  return b;\n}\n"),
            },
            Case {
                file: "b.go",
                src: go,
                name: "A",
                old: "return",
                new: "x",
                want: Err("2 places"),
            },
            Case {
                file: "c.go",
                src: go,
                name: "B",
                old: "panic(1)",
                new: "x",
                want: Err("matches nothing"),
            },
            Case {
                file: "b.py",
                src: "def f():\n    return 1\n",
                name: "f",
                old: "return 1",
                new: "return (",
                want: Err("syntax error"),
            },
        ];
        let dir = Scratch::new("patch");
        for c in cases {
            let file = dir.path().join(c.file);
            std::fs::write(&file, c.src).unwrap();
            let op = Op::Patch {
                old: c.old.into(),
                new: c.new.into(),
            };
            let args = CommonArgs {
                target: format!("{}::{}", file.display(), c.name),
                no_claim: true,
                ..Default::default()
            };
            let got = match edit(&args, &op) {
                Ok(o) if o.code == 0 => {
                    assert!(o.out.starts_with("patched "), "{}", o.out);
                    Ok(std::fs::read_to_string(&file).unwrap())
                }
                Ok(o) => Err(o.out),
                Err(e) => Err(format!("{e:#}")),
            };
            match (got, c.want) {
                (Ok(out), Ok(want)) => assert_eq!(out, want, "{}", c.file),
                (Err(msg), Err(want)) => {
                    assert!(msg.contains(want), "{}: {msg}", c.file);
                    assert_eq!(std::fs::read_to_string(&file).unwrap(), c.src, "{}", c.file);
                }
                (got, want) => panic!("{}: got {got:?}, want {want:?}", c.file),
            }
        }
    }
}
