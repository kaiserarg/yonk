//! Merge-driver side of refactor replay: find the `Yonk-Refactor:`
//! operations each side of the merge in progress recorded since the merge
//! base, and hand them to [`yonk_core::refactor::replay`].
//!
//! Best effort and cheap: only `git merge` (which names the commit it merges
//! in a `GITHEAD_<oid>` variable) replays; a rebase, cherry-pick or forge
//! merge doesn't, and `yonk check` still flags what's left, which
//! `yonk check --fix` repairs ([`chain`], [`fix_text`]). The operations
//! are read with git (three short commands). Git only calls the driver for
//! files both sides changed, and plain merges of a file one side left alone
//! never get here, so that's a handful of files per merge; nothing is
//! written outside the merged file. When either side recorded operations,
//! the manifests of the base, ours and theirs (`tsconfig.json`,
//! `Cargo.toml`, `go.mod`; [`manifests_at`]) are read from their commits too,
//! so callers that import through a path alias, a crate name or a Go module
//! path are rewritten as `yonk refactor` would have.
//! `YONK_REPLAY=0` turns replay off.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use yonk_core::refactor::{self, replay, trailer, Manifests, Op, SourceFile};
use yonk_core::{provenance, stats};

/// Set to `0`, `false`, `off` or `no` to disable replay.
pub const ENV_DISABLE: &str = "YONK_REPLAY";

/// Recorded operations of both sides, oldest first.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct SideOps {
    pub ours: Vec<Op>,
    pub theirs: Vec<Op>,
}

/// The texts to merge for `logical` (repo-relative path), replaying what
/// the other side recorded; `None` to merge the originals.
pub fn prepare(logical: &Path, b: &str, o: &str, t: &str) -> Option<replay::Prepared> {
    let path = logical.to_str()?.replace('\\', "/");
    if b == o || b == t || !refactor::is_supported_path(&path) || disabled() {
        return None;
    }
    let (dir, revs) = merge_in_progress()?;
    let ops = collect_from(&dir, &revs)?;
    if ops.ours.is_empty() && ops.theirs.is_empty() {
        return None;
    }
    let manifests = replay::SideManifests {
        base: manifests_at(&dir, &revs.base),
        ours: manifests_at(&dir, &revs.ours),
        theirs: manifests_at(&dir, &revs.theirs),
    };
    let p = replay::prepare_in(&path, b, o, t, &ops.ours, &ops.theirs, &manifests)?;
    for s in &p.replayed {
        eprintln!("yonk merge: {path}: replayed recorded refactor ({s})");
    }
    Some(p)
}

fn disabled() -> bool {
    std::env::var(ENV_DISABLE)
        .map(|v| {
            matches!(
                v.trim().to_ascii_lowercase().as_str(),
                "0" | "false" | "off" | "no"
            )
        })
        .unwrap_or(false)
}

/// The commits of a merge: the merge base and both sides.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Revs {
    base: String,
    ours: String,
    theirs: String,
}

/// The repository directory and commits of the `git merge` in progress.
fn merge_in_progress() -> Option<(PathBuf, Revs)> {
    let theirs = merging_from_env()?;
    let cwd = std::env::current_dir().ok()?;
    let env = |k| std::env::var_os(k).map(PathBuf::from);
    let git_dir_env = env("GIT_DIR");
    let common = stats::find_git_common_dir(
        &cwd,
        env("GIT_COMMON_DIR").as_deref(),
        git_dir_env.as_deref(),
    )?;
    let ours = provenance::find_git_dir(&cwd, git_dir_env.as_deref())
        .and_then(|gd| provenance::read_head(&gd, &common))?;
    let base = git(&cwd, &["merge-base", &ours, &theirs])?
        .trim()
        .to_string();
    Some((cwd, Revs { base, ours, theirs }))
}

/// Ask git for both sides' recorded operations since their merge base.
fn collect_from(dir: &Path, revs: &Revs) -> Option<SideOps> {
    Some(SideOps {
        ours: ops_between(dir, &revs.base, &revs.ours)?,
        theirs: ops_between(dir, &revs.base, &revs.theirs)?,
    })
}

/// The manifests of the repository at commit `rev`, read with git: every
/// manifest ([`refactor::is_manifest_path`]) with its text, and, when one
/// of them is a `tsconfig*.json`/`jsconfig*.json`, the paths of the supported
/// source files, so an alias resolves only to a file that exists. When git
/// fails, none: imports then resolve by file path alone, as before
/// manifests were read.
pub fn manifests_at(dir: &Path, rev: &str) -> Manifests {
    read_manifests(dir, rev).unwrap_or_default()
}

fn read_manifests(dir: &Path, rev: &str) -> Option<Manifests> {
    let list = git(dir, &["ls-tree", "-r", "-z", "--full-tree", rev])?;
    let mut manifests: Vec<(&str, &str)> = Vec::new(); // (path, blob oid)
    let mut sources: Vec<&str> = Vec::new();
    for entry in list.split('\0') {
        let Some((meta, path)) = entry.split_once('\t') else {
            continue;
        };
        let mut meta = meta.split(' ');
        let (Some(_mode), Some("blob"), Some(oid)) = (meta.next(), meta.next(), meta.next()) else {
            continue;
        };
        if refactor::is_manifest_path(path) {
            manifests.push((path, oid));
        } else if refactor::is_supported_path(path) {
            sources.push(path);
        }
    }
    if manifests.is_empty() {
        return Some(Manifests::default());
    }
    let texts = cat_blobs(dir, manifests.iter().map(|(_, oid)| *oid))?;
    if texts.len() != manifests.len() {
        return None;
    }
    // Every manifest that is not a `Cargo.toml` or `go.mod` is a
    // `tsconfig*.json`/`jsconfig*.json` (`tsconfig.base.json` included).
    let ts = manifests.iter().any(|(p, _)| {
        let name = p.rsplit('/').next().unwrap_or(p);
        name != "Cargo.toml" && name != "go.mod"
    });
    if !ts {
        sources.clear();
    }
    let files: Vec<SourceFile> = manifests
        .iter()
        .zip(&texts)
        .map(|((path, _), text)| SourceFile { path, text })
        .chain(sources.iter().map(|path| SourceFile { path, text: "" }))
        .collect();
    Some(Manifests::from_files(&files))
}

/// The contents of the blobs `oids`, in order, through one
/// `git cat-file --batch`. `None` if git fails or a blob is missing.
fn cat_blobs<'a>(dir: &Path, oids: impl Iterator<Item = &'a str>) -> Option<Vec<String>> {
    let mut input = String::new();
    for oid in oids {
        input.push_str(oid);
        input.push('\n');
    }
    let mut child = Command::new("git")
        .current_dir(dir)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let mut stdin = child.stdin.take()?;
    let mut stdout = child.stdout.take()?;
    // Write on another thread: git answers as it reads, and a full pipe
    // would otherwise block both sides.
    let (wrote, out) = std::thread::scope(|s| {
        let writer = s.spawn(move || stdin.write_all(input.as_bytes()).is_ok());
        let mut out = Vec::new();
        let read = stdout.read_to_end(&mut out).is_ok();
        (writer.join().unwrap_or(false), read.then_some(out))
    });
    let status = child.wait().ok()?;
    if !wrote || !status.success() {
        return None;
    }
    parse_batch(&out?)
}

/// Parse `git cat-file --batch` output: per object a header
/// `<oid> <type> <size>`, then `size` bytes and a newline.
fn parse_batch(mut out: &[u8]) -> Option<Vec<String>> {
    let mut texts = Vec::new();
    while !out.is_empty() {
        let nl = out.iter().position(|&b| b == b'\n')?;
        let header = std::str::from_utf8(&out[..nl]).ok()?;
        let size: usize = header.rsplit(' ').next()?.parse().ok()?;
        let body = out.get(nl + 1..nl + 1 + size)?;
        texts.push(String::from_utf8_lossy(body).into_owned());
        out = out.get(nl + 1 + size + 1..)?;
    }
    Some(texts)
}

/// Operations recorded by the commits in `from..to`, oldest first
/// (`yonk check --fix`). `None` if git fails.
pub fn recorded(dir: &Path, from: &str, to: &str) -> Option<Vec<Op>> {
    ops_between(dir, from, to)
}

/// The operations of `ops` (one side's, oldest first) that a finding about
/// `symbol` needs: the first one on `symbol`, then each later one on the name
/// the previous left (a rename then a signature change of the new name).
pub fn chain<'a>(ops: &'a [Op], symbol: &str) -> Vec<&'a Op> {
    let mut name = symbol.to_string();
    let mut file: Option<&str> = None;
    let mut out = Vec::new();
    for op in ops {
        if op.symbol() == name && file.map_or(true, |f| f == op.file()) {
            file = Some(op.file());
            name = op.result_name().to_string();
            out.push(op);
        }
    }
    out
}

/// Rewrite `current` (the merged file at `path`) with `ops`, which one side
/// recorded; `recorder` is that side's version of the file. `Ok(None)` when
/// nothing changes; `Err` with the reason when the fix is refused, and then
/// nothing may be written.
///
/// Exact or nothing: each operation must leave the recording side's
/// version alone (its uses are already rewritten there). If it would
/// rewrite that version too, the merged file may hold uses in both the old
/// and the new form (a signature change applied twice adds an argument
/// twice), which can't be told apart, so the fix is refused.
pub fn fix_text(
    path: &str,
    current: &str,
    recorder: &str,
    ops: &[&Op],
) -> Result<Option<(String, Vec<String>)>, String> {
    let mut text: Option<String> = None;
    let mut done = Vec::new();
    for op in ops {
        match refactor::apply_to_file(op, path, recorder) {
            Ok(None) => {}
            Ok(Some(_)) => {
                return Err(format!(
                    "{}: the side that recorded it still has uses it would rewrite here, so old and new uses can't be told apart; fix by hand",
                    op.summary()
                ))
            }
            Err(e) => return Err(format!("{}: {e}", op.summary())),
        }
        let from = text.as_deref().unwrap_or(current);
        match refactor::apply_to_file(op, path, from) {
            Ok(Some(t)) => {
                text = Some(t);
                done.push(op.summary());
            }
            Ok(None) => {}
            Err(e) => return Err(format!("{}: {e}", op.summary())),
        }
    }
    Ok(text.filter(|t| t != current).map(|t| (t, done)))
}
/// Operations recorded by the commits in `from..to`, oldest first.
fn ops_between(dir: &Path, from: &str, to: &str) -> Option<Vec<Op>> {
    let out = git(
        dir,
        &[
            "log",
            "--reverse",
            "--no-merges",
            "--format=%(trailers:key=Yonk-Refactor,valueonly)",
            &format!("{from}..{to}"),
        ],
    )?;
    Ok::<_, ()>(out.lines().filter_map(trailer::parse_line).collect()).ok()
}

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let out = Command::new("git")
        .current_dir(dir)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status
        .success()
        .then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The commit `git merge` is merging, from the `GITHEAD_<oid>` variable;
/// `None` unless there is exactly one.
fn merging_from_env() -> Option<String> {
    let mut oids = std::env::vars_os().filter_map(|(k, _)| {
        let k = k.into_string().ok()?;
        let oid = k.strip_prefix("GITHEAD_")?;
        (oid.len() >= 40 && oid.bytes().all(|b| b.is_ascii_hexdigit())).then(|| oid.to_owned())
    });
    let first = oids.next()?;
    oids.next().is_none().then_some(first)
}

#[cfg(test)]
mod tests {
    use super::*;
    use yonk_core::refactor::SigChange;

    fn rename(symbol: &str, to: &str) -> Op {
        Op::Rename {
            file: "src/lib.ts".into(),
            symbol: symbol.into(),
            to: to.into(),
            via: Vec::new(),
        }
    }

    fn add_ctx(symbol: &str) -> Op {
        Op::Signature {
            file: "src/lib.ts".into(),
            symbol: symbol.into(),
            changes: vec![SigChange::Add {
                index: 0,
                param: "ctx: Ctx".into(),
                arg: "ctx".into(),
            }],
            via: Vec::new(),
        }
    }

    #[test]
    fn parse_batch_reads_each_blob() {
        let out = b"aaa blob 5\nhello\nbbb blob 0\n\nccc blob 3\na\nb\n";
        assert_eq!(
            parse_batch(out),
            Some(vec!["hello".to_string(), String::new(), "a\nb".to_string()])
        );
        assert_eq!(parse_batch(b""), Some(Vec::new()));
        // A missing object, or output cut short: nothing.
        assert_eq!(parse_batch(b"aaa missing\n"), None);
        assert_eq!(parse_batch(b"aaa blob 9\nshort\n"), None);
    }

    /// Outside a repository git fails: no manifests, never an error.
    #[test]
    fn manifests_at_falls_back_to_none() {
        let dir = std::env::temp_dir();
        let m = manifests_at(&dir, "0000000000000000000000000000000000000000");
        let op = rename("foo", "bar");
        // Behaves as no manifests: a relative import is still followed.
        let src = "import { foo } from './lib';\nfoo(1);\n";
        assert_eq!(
            refactor::apply_to_file_in(&op, "src/app.ts", src, &m).unwrap(),
            refactor::apply_to_file(&op, "src/app.ts", src).unwrap()
        );
    }

    #[test]
    fn chain_follows_the_name_through_renames() {
        let ops = [
            add_ctx("other"),
            rename("foo", "bar"),
            add_ctx("bar"),
            rename("baz", "qux"),
        ];
        let got: Vec<String> = chain(&ops, "foo").iter().map(|o| o.summary()).collect();
        assert_eq!(got, [ops[1].summary(), ops[2].summary()]);
        assert!(chain(&ops, "nope").is_empty());
    }

    /// (case, current, recording side's version, op, Ok(new text) or Err).
    type Case<'a> = (
        &'a str,
        &'a str,
        &'a str,
        &'a Op,
        Result<Option<&'a str>, ()>,
    );

    #[test]
    fn fix_text_is_exact_or_refuses() {
        const NEW_CALLER: &str = "import { foo } from './lib';\nfoo(1);\n";
        const ADAPTED: &str = "import { foo } from './lib';\nfoo(ctx, 1);\n";
        const SHADOW: &str =
            "import { foo } from './lib';\nfoo(1);\nfunction g(foo: number) {\n  return foo;\n}\n";
        let r = rename("foo", "bar");
        let s = add_ctx("foo");
        let cases: &[Case] = &[
            (
                "rename onto a new caller",
                NEW_CALLER,
                "",
                &r,
                Ok(Some("import { bar } from './lib';\nbar(1);\n")),
            ),
            (
                "signature onto a file the recorder never had",
                NEW_CALLER,
                "",
                &s,
                Ok(Some(ADAPTED)),
            ),
            // The recorder already adapted calls in this file: the merged
            // file may mix old and new calls, so refuse.
            (
                "signature where the recorder has calls",
                ADAPTED,
                ADAPTED,
                &s,
                Err(()),
            ),
            ("the op refuses (shadowed)", SHADOW, "", &r, Err(())),
            (
                "nothing to rewrite",
                "export const x = 1;\n",
                "",
                &r,
                Ok(None),
            ),
        ];
        for (name, current, recorder, op, want) in cases {
            let got = fix_text("src/app.ts", current, recorder, &[*op]);
            match (want, got) {
                (Ok(w), Ok(g)) => assert_eq!(g.map(|(t, _)| t).as_deref(), *w, "{name}"),
                (Err(()), Err(_)) => {}
                (_, g) => panic!("{name}: {g:?}"),
            }
        }
    }
}
