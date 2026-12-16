//! Read-only git plumbing shared by `yonk check --pr` (`check_cmd`) and
//! `yonk preview`: rev-parse, `diff --raw` (tree to tree) and one
//! `cat-file --batch`. None of them writes to the worktree, the index, the
//! config or a ref. Bead yonk-jv1i. [`TreeFiles`] reads a commit's
//! unchanged files for `yonk check` (bead yonk-x9h4).

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{bail, Context, Result};

/// Run `git -C <repo> <args>` and return its stdout.
pub fn git(repo: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .context("running git (is it installed?)")?;
    if !out.status.success() {
        bail!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    String::from_utf8(out.stdout).context("git printed non-UTF-8 output")
}

/// Resolve `rev` to a commit id.
pub fn commit(repo: &Path, rev: &str) -> Result<String> {
    if rev.starts_with('-') {
        bail!("invalid revision `{rev}`");
    }
    let spec = format!("{rev}^{{commit}}");
    let id = git(repo, &["rev-parse", "--verify", "--quiet", &spec])
        .with_context(|| format!("unknown revision `{rev}` (fetched? shallow clone?)"))?;
    Ok(id.trim().to_string())
}

pub struct RawEntry {
    /// The path on the `to` side.
    pub path: String,
    /// The `from` side's path, when the file was renamed.
    pub from: Option<String>,
    pub old: Option<String>,
    pub new: Option<String>,
}

/// Whether [`diff_raw`] pairs deleted and added files into renames.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Renames {
    /// `--no-renames`: a renamed file is a delete plus an add.
    Off,
    /// As `git merge` detects them: 50% similarity, rename limit 7000.
    Detect,
}

/// `git diff --raw` between two commits (tree to tree): regular files and
/// symlinks, no submodules.
pub fn diff_raw(repo: &Path, from: &str, to: &str, renames: Renames) -> Result<Vec<RawEntry>> {
    let renames: &[&str] = match renames {
        Renames::Off => &["--no-renames"],
        Renames::Detect => &["--find-renames", "-l7000"],
    };
    let mut args = vec!["diff", "--raw", "-z"];
    args.extend_from_slice(renames);
    args.extend_from_slice(&[
        "--no-abbrev",
        "--no-ext-diff",
        "--no-textconv",
        from,
        to,
        "--",
    ]);
    let out = git(repo, &args)?;
    parse_raw(&out)
}

/// Parse `git diff --raw -z` output. A rename (`R<score>`) or copy carries
/// two paths, source first.
pub fn parse_raw(out: &str) -> Result<Vec<RawEntry>> {
    let mut fields = out.split('\0');
    let mut entries = Vec::new();
    while let Some(meta) = fields.next() {
        if meta.is_empty() {
            continue;
        }
        let Some(path) = fields.next() else { break };
        // ":<old mode> <new mode> <old id> <new id> <status>"
        let parts: Vec<&str> = meta.trim_start_matches(':').split(' ').collect();
        let [old_mode, new_mode, old_id, new_id, status] = parts[..] else {
            bail!("unexpected `git diff --raw` line: {meta}");
        };
        let (from, path) = if status.starts_with(['R', 'C']) {
            let Some(to) = fields.next().filter(|to| !to.is_empty()) else {
                bail!("truncated `git diff --raw` rename: {meta}");
            };
            (status.starts_with('R').then(|| path.to_string()), to)
        } else {
            (None, path)
        };
        if old_mode == "160000" || new_mode == "160000" {
            continue;
        }
        let blob = |mode: &str, id: &str| -> Option<String> {
            let file = mode.starts_with("100") || mode == "120000";
            (file && id.bytes().any(|b| b != b'0')).then(|| id.to_string())
        };
        entries.push(RawEntry {
            path: path.to_string(),
            from,
            old: blob(old_mode, old_id),
            new: blob(new_mode, new_id),
        });
    }
    Ok(entries)
}

/// Read blobs in one `git cat-file --batch`. A blob that is missing or not
/// UTF-8 maps to `None`.
pub fn cat_blobs<'a>(repo: &Path, ids: &[&'a str]) -> Result<HashMap<&'a str, Option<String>>> {
    let mut map = HashMap::with_capacity(ids.len());
    if ids.is_empty() {
        return Ok(map);
    }
    let mut child = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(["cat-file", "--batch"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("running git cat-file")?;
    let input: String = ids.iter().map(|id| format!("{id}\n")).collect();
    let mut stdin = child.stdin.take().context("git cat-file stdin")?;
    // Write from a thread so a full stdout pipe can't deadlock us.
    let writer = std::thread::spawn(move || stdin.write_all(input.as_bytes()));
    let mut raw = Vec::new();
    child
        .stdout
        .take()
        .context("git cat-file stdout")?
        .read_to_end(&mut raw)?;
    let status = child.wait()?;
    let _ = writer.join();
    if !status.success() {
        bail!("git cat-file failed");
    }
    let mut rest = &raw[..];
    for &id in ids {
        let nl = rest
            .iter()
            .position(|&b| b == b'\n')
            .context("truncated git cat-file output")?;
        let header = std::str::from_utf8(&rest[..nl]).unwrap_or("");
        rest = &rest[nl + 1..];
        let mut h = header.split(' ');
        let (Some(_), Some(kind), Some(size)) = (h.next(), h.next(), h.next()) else {
            map.insert(id, None); // "<id> missing"
            continue;
        };
        let size: usize = size.parse().context("bad git cat-file size")?;
        if rest.len() < size + 1 {
            bail!("truncated git cat-file output");
        }
        let body = &rest[..size];
        rest = &rest[size + 1..];
        let text = (kind == "blob")
            .then(|| std::str::from_utf8(body).ok().map(str::to_string))
            .flatten();
        map.insert(id, text);
    }
    Ok(map)
}

/// The files of one commit's tree, as [`yonk_core::checks::RepoFiles`]: what
/// `yonk check` reads for files the merge did not change (bead yonk-x9h4).
/// Every read is one `git cat-file --batch`; a path git can't name on one
/// line, a path `skip` holds, or any git error, reads as absent.
pub struct TreeFiles<'a> {
    pub repo: &'a Path,
    pub rev: &'a str,
    /// Paths that must not be read from `rev` (changed by the merge, but
    /// left out of the checked files): `None` for them.
    pub skip: &'a dyn Fn(&str) -> bool,
}

/// List tracked manifests without consulting the working tree.
pub fn package_manifests(repo: &Path, rev: &str) -> Result<Vec<String>> {
    let tree = git(
        repo,
        &[
            "ls-tree",
            "-r",
            "-z",
            "--full-tree",
            "--name-only",
            rev,
            "--",
        ],
    )?;
    Ok(tree
        .split_terminator('\0')
        .filter(|p| p.ends_with("/package.json") || *p == "package.json")
        .filter(|p| !p.split('/').any(|part| part == "node_modules"))
        .map(str::to_owned)
        .collect())
}

impl yonk_core::checks::RepoFiles for TreeFiles<'_> {
    fn package_manifests(&self) -> Vec<String> {
        package_manifests(self.repo, self.rev)
            .unwrap_or_default()
            .into_iter()
            .filter(|p| !(self.skip)(p))
            .collect()
    }

    fn read(&self, paths: &[String]) -> Vec<Option<String>> {
        let specs: Vec<Option<String>> = paths
            .iter()
            .map(|p| {
                let plain = !p.is_empty() && !p.contains(char::is_whitespace) && !(self.skip)(p);
                plain.then(|| format!("{}:{p}", self.rev))
            })
            .collect();
        let ids: Vec<&str> = specs.iter().flatten().map(String::as_str).collect();
        let Ok(mut blobs) = cat_blobs(self.repo, &ids) else {
            return vec![None; paths.len()];
        };
        specs
            .iter()
            .map(|s| s.as_deref().and_then(|s| blobs.remove(s).flatten()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_renames_from_raw_diff() {
        let z = "0".repeat(40);
        let (a, b) = ("a".repeat(40), "b".repeat(40));
        let raw = format!(
            ":100644 100644 {a} {b} M\0m.ts\0:100644 100644 {a} {b} R087\0old.ts\0new.ts\0\
             :000000 100644 {z} {b} A\0added.ts\0:160000 160000 {a} {b} M\0sub\0"
        );
        let e = parse_raw(&raw).unwrap();
        assert_eq!(e.len(), 3);
        assert_eq!((e[0].path.as_str(), e[0].from.as_deref()), ("m.ts", None));
        assert_eq!(
            (e[1].path.as_str(), e[1].from.as_deref()),
            ("new.ts", Some("old.ts"))
        );
        assert_eq!(e[1].old.as_deref(), Some(a.as_str()));
        assert_eq!(
            (e[2].path.as_str(), e[2].old.as_deref()),
            ("added.ts", None)
        );
        assert!(parse_raw(&format!(":100644 100644 {a} {b} R100\0old.ts\0")).is_err());
    }

    /// A throwaway repo: base has `a.txt`; the second commit renames it to
    /// `b.txt`, and adds a binary file.
    fn repo() -> (std::path::PathBuf, String, String) {
        let dir = std::env::temp_dir().join(format!("yonk-gitread-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let run = |args: &[&str]| {
            let out = Command::new("git")
                .arg("-C")
                .arg(&dir)
                .args(args)
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .env_remove("GIT_INDEX_FILE")
                .env("GIT_AUTHOR_NAME", "T")
                .env("GIT_AUTHOR_EMAIL", "t@example.com")
                .env("GIT_COMMITTER_NAME", "T")
                .env("GIT_COMMITTER_EMAIL", "t@example.com")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        };
        run(&["init", "-q", "-b", "main"]);
        std::fs::write(dir.join("a.txt"), "one\ntwo\nthree\nfour\n").unwrap();
        run(&["add", "-A"]);
        run(&["commit", "-q", "-m", "base"]);
        let base = git(&dir, &["rev-parse", "HEAD"])
            .unwrap()
            .trim()
            .to_string();
        run(&["mv", "a.txt", "b.txt"]);
        std::fs::write(dir.join("bin.dat"), [0xff_u8, 0xfe, 0]).unwrap();
        run(&["add", "-A"]);
        run(&["commit", "-q", "-m", "rename"]);
        (dir, base, "HEAD".to_string())
    }

    #[test]
    fn diff_raw_with_and_without_renames_and_cat_blobs() {
        let (dir, base, head) = repo();
        let head = commit(&dir, &head).unwrap();
        assert!(commit(&dir, "--all").is_err());
        assert!(commit(&dir, "no-such-rev")
            .unwrap_err()
            .to_string()
            .contains("unknown revision"));

        let off = diff_raw(&dir, &base, &head, Renames::Off).unwrap();
        let paths: Vec<(&str, Option<&str>)> = off
            .iter()
            .map(|e| (e.path.as_str(), e.from.as_deref()))
            .collect();
        assert_eq!(paths, [("a.txt", None), ("b.txt", None), ("bin.dat", None)]);

        let on = diff_raw(&dir, &base, &head, Renames::Detect).unwrap();
        let rename = on.iter().find(|e| e.path == "b.txt").unwrap();
        assert_eq!(rename.from.as_deref(), Some("a.txt"));
        assert_eq!(rename.old, rename.new, "an exact rename keeps the blob");
        assert!(!on.iter().any(|e| e.path == "a.txt"));

        let bin = on.iter().find(|e| e.path == "bin.dat").unwrap();
        let ids = [
            rename.old.as_deref().unwrap(),
            bin.new.as_deref().unwrap(),
            "0123456789012345678901234567890123456789",
        ];
        let blobs = cat_blobs(&dir, &ids).unwrap();
        assert_eq!(blobs[ids[0]].as_deref(), Some("one\ntwo\nthree\nfour\n"));
        assert_eq!(blobs[ids[1]], None, "not UTF-8");
        assert_eq!(blobs[ids[2]], None, "missing");
        assert!(cat_blobs(&dir, &[]).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
