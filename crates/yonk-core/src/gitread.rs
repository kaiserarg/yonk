//! Read-only git plumbing shared by `yonk check --pr` (`check_cmd`) and
//! `yonk preview`: rev-parse, `diff --raw` (tree to tree) and one
//! `cat-file --batch`. None of them writes to the worktree, the index, the
//! config or a ref. Bead yonk-jv1i. [`TreeFiles`] reads a commit's
//! unchanged files for `yonk check` (bead yonk-x9h4).

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::Path;
use std::process::{Command, Stdio};

use crate::checks::{is_in_dir, is_under_dir, submodule_hides};

type BoxError = Box<dyn std::error::Error + Send + Sync>;

/// Why reading from git failed. The message never repeats the source, so
/// print the [`source`](std::error::Error::source) chain for the full story.
#[derive(Debug, thiserror::Error)]
pub enum GitError {
    /// Git refused, or printed something unexpected.
    #[error("{0}")]
    Message(String),
    /// `message` says what was being done when `source` happened.
    #[error("{message}")]
    Context { message: String, source: BoxError },
    /// Reading from or waiting for a git process failed.
    #[error(transparent)]
    Io(#[from] std::io::Error),
}

/// A result whose error is a [`GitError`].
pub type Result<T, E = GitError> = std::result::Result<T, E>;

/// Say what was being done when an error (or a `None`) came up.
trait Context<T> {
    fn context(self, message: impl Into<String>) -> Result<T>;
    fn with_context(self, message: impl FnOnce() -> String) -> Result<T>;
}

impl<T> Context<T> for Option<T> {
    fn context(self, message: impl Into<String>) -> Result<T> {
        self.with_context(|| message.into())
    }
    fn with_context(self, message: impl FnOnce() -> String) -> Result<T> {
        self.ok_or_else(|| GitError::Message(message()))
    }
}

impl<T, E: Into<BoxError>> Context<T> for std::result::Result<T, E> {
    fn context(self, message: impl Into<String>) -> Result<T> {
        self.with_context(|| message.into())
    }
    fn with_context(self, message: impl FnOnce() -> String) -> Result<T> {
        self.map_err(|e| GitError::Context {
            message: message(),
            source: e.into(),
        })
    }
}

/// Return early with a [`GitError::Message`].
macro_rules! bail {
    ($($arg:tt)*) => {
        return Err(GitError::Message(format!($($arg)*)))
    };
}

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
/// symlinks, no submodules. A file that became a submodule reads as deleted,
/// and a submodule that became a file as added.
pub fn diff_raw(repo: &Path, from: &str, to: &str, renames: Renames) -> Result<Vec<RawEntry>> {
    parse_raw(&raw_diff(repo, from, to, renames, &[])?)
}

/// As [`diff_raw`], but a submodule is an entry like a file, with its commit
/// as the id: never read that id as a blob. Submodules that `.gitmodules` or
/// the config tells `git diff` to ignore are listed too, as `git merge`
/// merges them all the same.
pub fn diff_raw_with_submodules(
    repo: &Path,
    from: &str,
    to: &str,
    renames: Renames,
) -> Result<Vec<RawEntry>> {
    let all = ["--ignore-submodules=none"];
    parse(&raw_diff(repo, from, to, renames, &all)?, true)
}

/// [`diff_raw`] without renames, and the paths that are a submodule in either
/// commit and differ: added, changed, removed, or a file in the other one. The
/// last kind is in both lists.
pub fn diff_raw_and_submodules(
    repo: &Path,
    from: &str,
    to: &str,
) -> Result<(Vec<RawEntry>, Vec<String>)> {
    let all = ["--ignore-submodules=none"];
    let out = raw_diff(repo, from, to, Renames::Off, &all)?;
    // Without renames, each record is its data and one path.
    let mut fields = out.split_terminator('\0');
    let mut submodules = Vec::new();
    while let (Some(meta), Some(path)) = (fields.next(), fields.next()) {
        let mut modes = meta.trim_start_matches(':').split(' ').take(2);
        if modes.any(|mode| mode == "160000") {
            submodules.push(path.to_owned());
        }
    }
    Ok((parse_raw(&out)?, submodules))
}

/// The output of `git diff --raw -z <options>` between two commits: the whole
/// change, with paths from the top of the repo, wherever in it `repo` is.
fn raw_diff(
    repo: &Path,
    from: &str,
    to: &str,
    renames: Renames,
    options: &[&str],
) -> Result<String> {
    let renames: &[&str] = match renames {
        Renames::Off => &["--no-renames"],
        Renames::Detect => &["--find-renames", "-l7000"],
    };
    // Or in a subdirectory the setting hides what changed outside it. Git before
    // 2.28 has neither the setting nor `--no-relative`, which it would refuse.
    let mut args = vec!["-c", "diff.relative=false", "diff", "--raw", "-z"];
    args.extend_from_slice(renames);
    args.extend_from_slice(options);
    args.extend_from_slice(&[
        "--no-abbrev",
        "--no-ext-diff",
        "--no-textconv",
        from,
        to,
        "--",
    ]);
    git(repo, &args)
}

/// Parse `git diff --raw -z` output. A rename (`R<score>`) or copy carries
/// two paths, source first. Output cut inside a record is an error.
pub fn parse_raw(out: &str) -> Result<Vec<RawEntry>> {
    parse(out, false)
}

/// [`parse_raw`], with submodules as entries of their own if `submodules`.
fn parse(out: &str, submodules: bool) -> Result<Vec<RawEntry>> {
    if !out.is_empty() && !out.ends_with('\0') {
        bail!("truncated `git diff --raw` output");
    }
    let mut fields = out.split('\0');
    let mut entries = Vec::new();
    while let Some(meta) = fields.next() {
        if meta.is_empty() {
            continue;
        }
        let Some(path) = fields.next().filter(|p| !p.is_empty()) else {
            bail!("truncated `git diff --raw` line: {meta}");
        };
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
        // Skip a submodule, but not a file that became one or was one.
        let no_file = |mode: &str| mode == "160000" || mode == "000000";
        if !submodules
            && ((old_mode == "160000" && no_file(new_mode))
                || (new_mode == "160000" && no_file(old_mode)))
        {
            continue;
        }
        let blob = |mode: &str, id: &str| -> Option<String> {
            let file =
                mode.starts_with("100") || mode == "120000" || (submodules && mode == "160000");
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
/// UTF-8 maps to `None`. So does a name git can't read back from one line of
/// input (it holds a newline or a NUL, or ends in a carriage return): sent as
/// it is, it would name another object or shift every later reply.
///
/// Thousands of blobs are read by a few `git cat-file`s at once: unpacking
/// them takes git most of a second in a large repository.
pub fn cat_blobs<'a>(repo: &Path, ids: &[&'a str]) -> Result<HashMap<&'a str, Option<String>>> {
    const SHARE: usize = 1000;
    const READERS: usize = 4;
    if ids.len() > SHARE {
        let cores = std::thread::available_parallelism().map_or(1, usize::from);
        let readers = ids.len().div_ceil(SHARE).min(cores).min(READERS);
        let shares = ids.chunks(ids.len().div_ceil(readers));
        return std::thread::scope(|scope| {
            let readers: Vec<_> = shares
                .map(|ids| scope.spawn(move || cat_share(repo, ids)))
                .collect();
            let mut all = HashMap::with_capacity(ids.len());
            for reader in readers {
                let Ok(share) = reader.join() else {
                    bail!("a reader of git cat-file failed");
                };
                all.extend(share?);
            }
            Ok(all)
        });
    }
    cat_share(repo, ids)
}

/// The blobs of one `git cat-file --batch`, for [`cat_blobs`].
fn cat_share<'a>(repo: &Path, ids: &[&'a str]) -> Result<HashMap<&'a str, Option<String>>> {
    let text = |blob: Option<Vec<u8>>| String::from_utf8(blob?).ok();
    let blobs = cat_blob_bytes(repo, ids)?;
    Ok(blobs.into_iter().map(|(id, b)| (id, text(b))).collect())
}

/// [`cat_blobs`], with each blob as it is: `None` only if it is missing, not a
/// blob, or has a name git can't read back.
pub(crate) fn cat_blob_bytes<'a>(
    repo: &Path,
    ids: &[&'a str],
) -> Result<HashMap<&'a str, Option<Vec<u8>>>> {
    let mut map = HashMap::with_capacity(ids.len());
    let mut sent = Vec::with_capacity(ids.len());
    for &id in ids {
        if id.contains(['\n', '\0']) || id.ends_with('\r') {
            map.insert(id, None);
        } else {
            sent.push(id);
        }
    }
    if sent.is_empty() {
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
    let input: String = sent.iter().map(|id| format!("{id}\n")).collect();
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
    for id in sent {
        let nl = rest
            .iter()
            .position(|&b| b == b'\n')
            .context("truncated git cat-file output")?;
        let header = std::str::from_utf8(&rest[..nl]).unwrap_or("");
        rest = &rest[nl + 1..];
        // The name comes back as it was sent, spaces included.
        if let Some(" missing" | " ambiguous") = header.strip_prefix(id) {
            map.insert(id, None);
            continue;
        }
        let mut h = header.split(' ');
        let (Some(_), Some(kind), Some(size)) = (h.next(), h.next(), h.next()) else {
            map.insert(id, None); // e.g. "<id> submodule"
            continue;
        };
        let size: usize = size.parse().context("bad git cat-file size")?;
        if rest.len() < size + 1 {
            bail!("truncated git cat-file output");
        }
        let body = &rest[..size];
        rest = &rest[size + 1..];
        map.insert(id, (kind == "blob").then(|| body.to_vec()));
    }
    Ok(map)
}

/// The files of one commit's tree, as [`crate::checks::RepoFiles`]: what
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

/// The `git` arguments that list every path of `rev`'s tree, NUL-terminated.
pub(crate) fn list_tree_args(rev: &str) -> [&str; 7] {
    [
        "ls-tree",
        "-r",
        "-z",
        "--full-tree",
        "--name-only",
        rev,
        "--",
    ]
}

/// The paths in the output of [`list_tree_args`] whose file name is in `names`.
pub(crate) fn paths_named(tree: &str, names: &[String]) -> Vec<String> {
    tree.split_terminator('\0')
        .filter(|p| {
            let file = p.rsplit('/').next().unwrap_or(p);
            names.iter().any(|n| n == file)
        })
        .map(str::to_owned)
        .collect()
}

/// List tracked manifests without consulting the working tree.
pub fn package_manifests(repo: &Path, rev: &str) -> Result<Vec<String>> {
    let tree = git(repo, &list_tree_args(rev))?;
    Ok(tree
        .split_terminator('\0')
        .filter(|p| p.ends_with("/package.json") || *p == "package.json")
        .filter(|p| !p.split('/').any(|part| part == "node_modules"))
        .map(str::to_owned)
        .collect())
}

/// The files directly in `dir` (`""` is the root) of `rev`'s tree, without
/// those in `skip`: [`crate::checks::RepoFiles::files_in`] for the readers
/// of a git tree (`bench/checked.rs` keeps a copy: change both). `ls` runs git
/// with the given arguments and returns its output, or `None` if git failed or
/// printed something other than UTF-8.
///
/// `None` means the files are unknown: git failed, `dir` is not a plain path,
/// or it is a submodule or lies in one.
pub fn files_in(
    dir: &str,
    rev: &str,
    skip: &dyn Fn(&str) -> bool,
    ls: impl FnOnce(&[&str]) -> Option<String>,
) -> Option<Vec<String>> {
    list(dir, rev, false, skip, ls)
}

/// The files at any depth below `dir`, by the rules of [`files_in`]. A
/// submodule below `dir` makes them unknown too.
pub fn files_under(
    dir: &str,
    rev: &str,
    skip: &dyn Fn(&str) -> bool,
    ls: impl FnOnce(&[&str]) -> Option<String>,
) -> Option<Vec<String>> {
    list(dir, rev, true, skip, ls)
}

/// [`files_in`], or [`files_under`] with `deep`.
fn list(
    dir: &str,
    rev: &str,
    deep: bool,
    skip: &dyn Fn(&str) -> bool,
    ls: impl FnOnce(&[&str]) -> Option<String>,
) -> Option<Vec<String>> {
    // Git would normalize such a path, or reject it.
    if !dir.is_empty() && dir.split('/').any(|part| matches!(part, "" | "." | "..")) {
        return None;
    }
    // Without `--literal-pathspecs`, a leading `:` in `dir` is magic.
    let mut args = vec!["--literal-pathspecs", "ls-tree"];
    if deep {
        args.push("-r");
    }
    args.extend(["-z", "--full-tree", rev, "--"]);
    // The trailing slash lists what is in `dir`, not `dir` itself. The
    // directories above it are named to see a submodule among them: git lists
    // nothing for a path in one, as for a missing directory. With `-r`, it also
    // lists all that is in them.
    let children = format!("{dir}/");
    if !dir.is_empty() {
        args.extend(dir.match_indices('/').map(|(end, _)| &dir[..end]));
        args.push(&children);
    }
    let mut files = Vec::new();
    for entry in ls(&args)?.split_terminator('\0') {
        // "<mode> <type> <id>\t<path>"
        let (meta, path) = entry.split_once('\t')?;
        let kind = meta.split(' ').nth(1)?;
        let wanted = if deep {
            is_under_dir(path, dir)
        } else {
            is_in_dir(path, dir)
        };
        if kind == "commit" && submodule_hides(path, dir, deep) {
            return None;
        }
        if kind == "blob" && wanted && !skip(path) {
            files.push(path.to_owned());
        }
    }
    Some(files)
}

impl crate::checks::RepoFiles for TreeFiles<'_> {
    fn package_manifests(&self) -> Vec<String> {
        package_manifests(self.repo, self.rev)
            .unwrap_or_default()
            .into_iter()
            .filter(|p| !(self.skip)(p))
            .collect()
    }

    fn files_named(&self, names: &[String]) -> Option<Vec<String>> {
        let tree = git(self.repo, &list_tree_args(self.rev)).ok()?;
        Some(paths_named(&tree, names))
    }

    fn files_in(&self, dir: &str) -> Option<Vec<String>> {
        files_in(dir, self.rev, self.skip, |args| git(self.repo, args).ok())
    }

    fn files_under(&self, dir: &str) -> Option<Vec<String>> {
        files_under(dir, self.rev, self.skip, |args| git(self.repo, args).ok())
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

    #[test]
    fn keeps_submodules_when_asked() {
        let z = "0".repeat(40);
        let (a, b) = ("a".repeat(40), "b".repeat(40));
        let (old, new) = (Some(a.as_str()), Some(b.as_str()));
        for (meta, paths, from, want) in [
            (format!("000000 160000 {z} {b} A"), "s", None, (None, new)),
            (format!("160000 000000 {a} {z} D"), "s", None, (old, None)),
            (format!("160000 160000 {a} {b} M"), "s", None, (old, new)),
            (
                format!("160000 160000 {a} {a} R100"),
                "r\0s",
                Some("r"),
                (old, old),
            ),
            (format!("100644 160000 {a} {b} T"), "s", None, (old, new)),
            (format!("160000 120000 {a} {b} T"), "s", None, (old, new)),
        ] {
            let raw = format!(":{meta}\0{paths}\0");
            let entries = parse(&raw, true).unwrap();
            let [e] = &entries[..] else {
                panic!("{meta}: {} entries", entries.len());
            };
            assert_eq!((e.path.as_str(), e.from.as_deref()), ("s", from), "{meta}");
            assert_eq!((e.old.as_deref(), e.new.as_deref()), want, "{meta}");
        }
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

    /// A repository with these files in its one commit.
    fn repo_with(name: &str, files: &[(&str, &str)]) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!("yonk-gitread-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (path, text) in files {
            let path = dir.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let user = ["-c", "user.name=T", "-c", "user.email=t@example.com"];
        let commit = [&user[..], &["commit", "-q", "-m", "files"]].concat();
        for args in [&["init", "-q"][..], &["add", "-A"], &commit] {
            git(&dir, args).unwrap();
        }
        dir
    }

    #[test]
    fn thousands_of_blobs_are_read_by_several_gits() {
        let names: Vec<String> = (0..30).map(|n| format!("f{}", n * 100)).collect();
        let files: Vec<(&str, &str)> = names.iter().map(|n| (n.as_str(), n.as_str())).collect();
        let dir = repo_with("shares", &files);
        let asked: Vec<String> = (0..2950).map(|n| format!("HEAD:f{n}")).collect();
        let ids: Vec<&str> = asked.iter().map(String::as_str).collect();
        let blobs = cat_blobs(&dir, &ids).unwrap();
        assert_eq!(blobs.len(), ids.len());
        for (n, id) in ids.iter().enumerate() {
            let want = (n % 100 == 0).then(|| format!("f{n}"));
            assert_eq!(blobs[id], want, "{id}");
        }
        std::fs::remove_dir_all(&dir).unwrap();
        // One that fails is an error, not missing files.
        assert!(cat_blobs(&dir, &ids).is_err());
    }

    #[test]
    fn files_are_listed_by_name() {
        use crate::checks::RepoFiles;
        let files = ["K.java", "a/b/K.java", "a/XK.java", "a/K.kt", "s/K.java"];
        let dir = repo_with("named", &files.map(|p| (p, "class K {}\n")));
        let tree = |rev| TreeFiles {
            repo: &dir,
            rev,
            skip: &|p| p == "s/K.java",
        };
        let names = ["K.java".to_string()];
        let listed = tree("HEAD").files_named(&names).unwrap();
        // The skipped file is there, but reads as unknown.
        assert_eq!(listed, ["K.java", "a/b/K.java", "s/K.java"]);
        let read = tree("HEAD").read(&listed);
        let known: Vec<bool> = read.iter().map(Option::is_some).collect();
        assert_eq!(known, [true, true, false]);
        assert_eq!(tree("HEAD").files_named(&["L.java".into()]), Some(vec![]));
        assert_eq!(tree("no-such-rev").files_named(&names), None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    type Listed = Option<Vec<String>>;

    fn some(paths: &[&str]) -> Listed {
        Some(paths.iter().map(|p| p.to_string()).collect())
    }

    #[test]
    fn a_listing_git_cannot_give_is_unknown() {
        let list = |out: Option<&str>| {
            let ls = |_: &[&str]| out.map(str::to_owned);
            let skip = |_: &str| false;
            (
                files_in("d", "HEAD", &skip, ls),
                files_under("d", "HEAD", &skip, ls),
            )
        };
        assert_eq!(list(None), (None, None));
        assert_eq!(list(Some("")), (some(&[]), some(&[])));
        let ok = "100644 blob 1\td/f\0";
        assert_eq!(list(Some(ok)), (some(&["d/f"]), some(&["d/f"])));
        assert_eq!(list(Some("160000 commit 1\td\0")), (None, None));
        let inside = format!("160000 commit 1\td/sub\0{ok}");
        assert_eq!(list(Some(&inside)), (some(&["d/f"]), None));
        for bad in ["d/g\0", "100644\td/g\0"] {
            assert_eq!(list(Some(&format!("{ok}{bad}"))), (None, None), "{bad:?}");
        }
    }

    /// Bead yonk-g4j6f: one side moves `p.K` to `q.K`, the other imports it from
    /// `p`. That is fine when an unchanged file still declares `p.K`.
    #[test]
    fn a_moved_java_class_is_looked_up_in_the_tree() {
        use crate::checks::{check_merge_in, FileVersions};
        const OLD: &str = "package p;\n\npublic class K {\n}\n";
        const NEW: &str = "package q;\n\npublic class K {\n}\n";
        const USER: &str = "package r;\n\nimport p.K;\n\npublic class B {\n    K k;\n}\n";
        for (name, twin) in [("alone", None), ("twin", Some("b/p/K.java"))] {
            // The tree of the side that did not move the class still has it.
            let files: Vec<_> = [Some("p/K.java"), twin].into_iter().flatten().collect();
            let files: Vec<_> = files.into_iter().map(|p| (p, OLD)).collect();
            let dir = repo_with(name, &files);
            let tree = TreeFiles {
                repo: &dir,
                rev: "HEAD",
                skip: &|_| false,
            };
            for mover_is_ours in [false, true] {
                let version = |path, base, moved, used, merged| {
                    let (ours, theirs) = if mover_is_ours {
                        (moved, used)
                    } else {
                        (used, moved)
                    };
                    FileVersions {
                        path,
                        base,
                        ours,
                        theirs,
                        merged,
                    }
                };
                let found = check_merge_in(
                    &[
                        version("p/K.java", OLD, "", OLD, ""),
                        version("q/K.java", "", NEW, "", NEW),
                        version("r/B.java", "", "", USER, USER),
                    ],
                    &tree,
                );
                let want = usize::from(twin.is_none());
                assert_eq!(found.len(), want, "{name}, {mover_is_ours}: {found:#?}");
            }
            let _ = std::fs::remove_dir_all(&dir);
        }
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

    #[test]
    fn a_diff_from_a_subdirectory_is_whole_whatever_diff_relative_says() {
        let dir = repo_with("relative", &[("lib/a.txt", "one\n"), ("sub/b.txt", "b\n")]);
        std::fs::write(dir.join("lib/a.txt"), "two\n").unwrap();
        let user = ["-c", "user.name=T", "-c", "user.email=t@example.com"];
        git(&dir, &[&user[..], &["commit", "-qam", "edit"]].concat()).unwrap();
        for relative in ["false", "true"] {
            git(&dir, &["config", "diff.relative", relative]).unwrap();
            for from in ["", "lib", "sub"] {
                let at = dir.join(from);
                let (files, _) = diff_raw_and_submodules(&at, "HEAD^", "HEAD").unwrap();
                for renames in [Renames::Off, Renames::Detect] {
                    let one = diff_raw(&at, "HEAD^", "HEAD", renames).unwrap();
                    let all = diff_raw_with_submodules(&at, "HEAD^", "HEAD", renames).unwrap();
                    for found in [&one, &all, &files] {
                        let paths: Vec<&str> = found.iter().map(|e| e.path.as_str()).collect();
                        assert_eq!(paths, ["lib/a.txt"], "{relative}, {from:?}, {renames:?}");
                    }
                }
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The message and those of its sources, as the CLI prints them.
    fn chain(e: &dyn std::error::Error) -> String {
        match e.source() {
            Some(source) => format!("{e}: {}", chain(source)),
            None => e.to_string(),
        }
    }

    #[test]
    fn error_texts() {
        use std::error::Error as _;
        let dir = repo_with("errors", &[("a.txt", "a\n")]);
        let unknown = commit(&dir, "no-such-rev").unwrap_err();
        assert_eq!(
            chain(&unknown),
            "unknown revision `no-such-rev` (fetched? shallow clone?): \
             git rev-parse --verify --quiet no-such-rev^{commit} failed: "
        );
        let option = commit(&dir, "--all").unwrap_err();
        assert_eq!(option.to_string(), "invalid revision `--all`");
        assert!(option.source().is_none());
        let _ = std::fs::remove_dir_all(&dir);

        let plain = std::env::temp_dir().join(format!("yonk-gitread-plain-{}", std::process::id()));
        std::fs::create_dir_all(&plain).unwrap();
        let text = chain(&git(&plain, &["rev-parse", "--git-dir"]).unwrap_err());
        // The rest of git's message depends on the mount points.
        let want = "git rev-parse --git-dir failed: fatal: not a git repository";
        assert!(text.starts_with(want), "{text}");
        let _ = std::fs::remove_dir_all(&plain);
    }

    #[test]
    fn a_wrapped_error_stays_in_the_chain() {
        use std::error::Error as _;
        let e = Err::<(), _>(std::io::Error::other("disk full"))
            .context("x")
            .unwrap_err();
        assert_eq!(e.to_string(), "x");
        let source = e.source().unwrap();
        assert!(source.downcast_ref::<std::io::Error>().is_some());
    }
}

#[cfg(test)]
mod property_tests {
    use super::*;
    use proptest::{
        prelude::*,
        sample::Index,
        test_runner::{Config, RngSeed, TestRunner},
    };
    use std::cell::RefCell;
    use std::collections::BTreeMap;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicUsize, Ordering};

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

    const FILE: &str = "100644";
    const EXEC: &str = "100755";
    const LINK: &str = "120000";
    const SUB: &str = "160000";
    const NONE: &str = "000000";

    /// `(path, from, old, new)` of a [`RawEntry`].
    type Entry = (String, Option<String>, Option<String>, Option<String>);

    fn entries(parsed: Vec<RawEntry>) -> Vec<Entry> {
        let tuple = |e: RawEntry| (e.path, e.from, e.old, e.new);
        parsed.into_iter().map(tuple).collect()
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Kind {
        Add,
        Delete,
        Modify,
        /// `M` with a score, as `--break-rewrites` prints it.
        Rewrite,
        ModeOnly,
        FileToLink,
        LinkToFile,
        FileToSub,
        SubToFile,
        Rename,
        Copy,
        Unmerged,
        Unknown,
        SubAdd,
        SubDelete,
        SubModify,
        SubRename,
    }

    const KINDS: [Kind; 17] = [
        Kind::Add,
        Kind::Delete,
        Kind::Modify,
        Kind::Rewrite,
        Kind::ModeOnly,
        Kind::FileToLink,
        Kind::LinkToFile,
        Kind::FileToSub,
        Kind::SubToFile,
        Kind::Rename,
        Kind::Copy,
        Kind::Unmerged,
        Kind::Unknown,
        Kind::SubAdd,
        Kind::SubDelete,
        Kind::SubModify,
        Kind::SubRename,
    ];

    #[derive(Clone, Debug)]
    struct Change {
        kind: Kind,
        status: String,
        old_mode: &'static str,
        new_mode: &'static str,
        old_id: String,
        new_id: String,
        /// The first of two paths (renames and copies).
        from: Option<String>,
        path: String,
    }

    impl Change {
        fn new(
            kind: Kind,
            mode: &'static str,
            score: u8,
            ids: [String; 2],
            paths: [String; 2],
        ) -> Self {
            let (old_mode, new_mode) = match kind {
                Kind::Add => (NONE, mode),
                Kind::Delete => (mode, NONE),
                Kind::ModeOnly => (FILE, EXEC),
                Kind::FileToLink => (FILE, LINK),
                Kind::LinkToFile => (LINK, FILE),
                Kind::FileToSub => (mode, SUB),
                Kind::SubToFile => (SUB, mode),
                Kind::Unmerged => (NONE, NONE),
                Kind::SubAdd => (NONE, SUB),
                Kind::SubDelete => (SUB, NONE),
                Kind::SubModify | Kind::SubRename => (SUB, SUB),
                Kind::Modify | Kind::Rewrite | Kind::Rename | Kind::Copy | Kind::Unknown => {
                    (mode, mode)
                }
            };
            let status = match kind {
                Kind::Add | Kind::SubAdd => "A".into(),
                Kind::Delete | Kind::SubDelete => "D".into(),
                Kind::Modify | Kind::ModeOnly | Kind::SubModify => "M".into(),
                Kind::Rewrite => format!("M{score:03}"),
                Kind::FileToLink | Kind::LinkToFile | Kind::FileToSub | Kind::SubToFile => {
                    "T".into()
                }
                Kind::Rename | Kind::SubRename => format!("R{score:03}"),
                Kind::Copy => format!("C{score:03}"),
                Kind::Unmerged => "U".into(),
                Kind::Unknown => "X".into(),
            };
            let [old_id, new_id] = ids;
            let zeros = "0".repeat(old_id.len());
            let new_id = if kind == Kind::ModeOnly {
                old_id.clone()
            } else {
                new_id
            };
            let [from, path] = paths;
            let two = matches!(kind, Kind::Rename | Kind::Copy | Kind::SubRename);
            Change {
                kind,
                status,
                old_mode,
                new_mode,
                old_id: if old_mode == NONE {
                    zeros.clone()
                } else {
                    old_id
                },
                new_id: if new_mode == NONE { zeros } else { new_id },
                from: two.then_some(from),
                path,
            }
        }

        fn meta(&self) -> String {
            format!(
                ":{} {} {} {} {}\0",
                self.old_mode, self.new_mode, self.old_id, self.new_id, self.status
            )
        }

        fn render(&self) -> String {
            let mut s = self.meta();
            for path in self.from.iter().chain([&self.path]) {
                s.push_str(path);
                s.push('\0');
            }
            s
        }

        /// What `parse_raw` must read, or `None` for a submodule.
        fn expected(&self) -> Option<Entry> {
            let (old, new) = (Some(self.old_id.clone()), Some(self.new_id.clone()));
            let path = self.path.clone();
            Some(match self.kind {
                Kind::SubAdd | Kind::SubDelete | Kind::SubModify | Kind::SubRename => return None,
                Kind::Add | Kind::SubToFile => (path, None, None, new),
                Kind::Delete | Kind::FileToSub => (path, None, old, None),
                Kind::Unmerged => (path, None, None, None),
                Kind::Rename => (path, self.from.clone(), old, new),
                Kind::Modify
                | Kind::Rewrite
                | Kind::ModeOnly
                | Kind::FileToLink
                | Kind::LinkToFile
                | Kind::Copy
                | Kind::Unknown => (path, None, old, new),
            })
        }
    }

    fn render(changes: &[Change]) -> String {
        changes.iter().map(Change::render).collect()
    }

    /// Text that looks like the start of a record.
    const META_LIKE: &str = ":100644 100644 a b M";

    /// A name that is hard to read back, without a slash.
    fn name() -> impl Strategy<Value = String> {
        let piece = prop::sample::select(vec![
            "a", "main.ts", "R100", "0", " ", "\t", "\n", "\r", "\"", "\\", "é", "日本", ":",
            "\x1e", META_LIKE,
        ]);
        prop::collection::vec(piece, 1..5).prop_map(|p| p.concat())
    }

    fn path() -> impl Strategy<Value = String> {
        (prop::option::of(name()), name()).prop_map(|(dir, name)| match dir {
            Some(dir) => format!("{dir}/{name}"),
            None => name,
        })
    }

    /// 64 hex digits, never all zeros, even when cut to the first 40.
    fn id() -> impl Strategy<Value = String> {
        let bytes = prop_oneof![
            4 => any::<[u8; 32]>(),
            1 => Just([0; 32]),
        ];
        bytes.prop_map(|mut b| {
            b[19] |= 1;
            b.iter().map(|b| format!("{b:02x}")).collect()
        })
    }

    fn changes(len: std::ops::Range<usize>) -> impl Strategy<Value = Vec<Change>> {
        let change = (
            prop::sample::select(KINDS.to_vec()),
            prop::sample::select(vec![FILE, EXEC, LINK]),
            0u8..=100,
            [id(), id()],
            [path(), path()],
        );
        (any::<bool>(), prop::collection::vec(change, len)).prop_map(|(sha256, list)| {
            let build = |(kind, mode, score, ids, paths): (_, _, _, [String; 2], _)| {
                let ids = ids.map(|mut id| {
                    id.truncate(if sha256 { 64 } else { 40 });
                    id
                });
                Change::new(kind, mode, score, ids, paths)
            };
            list.into_iter().map(build).collect()
        })
    }

    /// Arbitrary text, and rendered lists with characters deleted, inserted
    /// and replaced.
    fn garbage() -> impl Strategy<Value = String> {
        let ch = prop_oneof![
            4 => prop::sample::select(vec!['\0', ':', ' ', 'R', '0']),
            1 => any::<char>(),
        ];
        let edits = prop::collection::vec((0u8..3, any::<Index>(), ch.clone()), 1..8);
        let damaged = (changes(1..5), edits).prop_map(|(list, edits)| {
            let mut text: Vec<char> = render(&list).chars().collect();
            for (op, at, ch) in edits {
                let at = at.index(text.len().max(1));
                match op {
                    0 if !text.is_empty() => drop(text.remove(at)),
                    1 if !text.is_empty() => text[at] = ch,
                    _ => text.insert(at, ch),
                }
            }
            text.into_iter().collect()
        });
        prop_oneof![
            1 => prop::collection::vec(ch, 0..60).prop_map(|c| c.into_iter().collect()),
            1 => any::<String>(),
            3 => damaged,
        ]
    }

    proptest! {
        #![proptest_config(config())]

        #[test]
        fn round_trip(list in changes(0..9)) {
            let expected: Vec<Entry> = list.iter().filter_map(Change::expected).collect();
            prop_assert_eq!(entries(parse_raw(&render(&list)).unwrap()), expected);
        }

        /// A cut exactly between two records leaves valid output, which the
        /// parser can't tell from a shorter diff: that cut is not tried.
        #[test]
        fn cut_is_an_error(list in changes(1..9), at in any::<Index>()) {
            let mut before = String::new();
            for change in &list {
                let record = change.render();
                let meta = change.meta().len();
                let mut inside = 1 + at.index(record.len() - 1);
                while !record.is_char_boundary(inside) {
                    inside -= 1;
                }
                let mut cuts = vec![inside, meta - 1, meta, record.len() - 1];
                if let Some(from) = &change.from {
                    cuts.extend([meta + from.len(), meta + from.len() + 1]);
                }
                for cut in cuts {
                    let text = format!("{before}{}", &record[..cut]);
                    prop_assert!(parse_raw(&text).is_err(), "cut at {cut}: {text:?}");
                }
                before.push_str(&record);
            }
        }

        #[test]
        fn never_panics(text in garbage()) {
            for e in parse_raw(&text).unwrap_or_default() {
                prop_assert!(!e.path.is_empty() && !e.path.contains('\0'));
            }
        }
    }

    #[test]
    fn generator_reaches_the_code() {
        let seen = RefCell::new(BTreeMap::<String, usize>::new());
        TestRunner::new(config())
            .run(&changes(0..9), |list| {
                let mut seen = seen.borrow_mut();
                let mut hit = |what: &str| *seen.entry(what.to_string()).or_default() += 1;
                for c in &list {
                    hit(&c.status[..1]);
                    match c.kind {
                        Kind::FileToSub => hit("file to submodule"),
                        Kind::SubToFile => hit("submodule to file"),
                        Kind::ModeOnly => hit("mode only"),
                        _ if c.expected().is_none() => hit("submodule"),
                        _ => {}
                    }
                    if c.new_id.len() == 64 {
                        hit("sha256");
                    }
                    for (what, text) in [
                        ("space", " "),
                        ("tab", "\t"),
                        ("newline", "\n"),
                        ("quote", "\""),
                        ("non-ascii", "日本"),
                        ("meta-like", META_LIKE),
                    ] {
                        if c.path.contains(text) {
                            hit(what);
                        }
                    }
                }
                Ok(())
            })
            .unwrap();
        let seen = seen.into_inner();
        for what in [
            "A",
            "D",
            "M",
            "T",
            "R",
            "C",
            "U",
            "X",
            "submodule",
            "file to submodule",
            "submodule to file",
            "mode only",
            "sha256",
            "space",
            "tab",
            "newline",
            "quote",
            "non-ascii",
            "meta-like",
        ] {
            let n = seen.get(what).copied().unwrap_or(0);
            assert!(n >= 10, "only {n} of {what}: {seen:?}");
        }
    }

    /// A bare repo in a temp dir, removed on drop.
    struct Repo(PathBuf);

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    impl Repo {
        fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let n = NEXT.fetch_add(1, Ordering::Relaxed);
            let name = format!("yonk-gitread-prop-{}-{n}", std::process::id());
            let repo = Repo(std::env::temp_dir().join(name));
            let _ = std::fs::remove_dir_all(&repo.0);
            std::fs::create_dir_all(&repo.0).unwrap();
            repo.run(&["init", "-q", "--bare"], "");
            repo
        }

        /// Run git with `input` on stdin and an index file of its own.
        fn run(&self, args: &[&str], input: &str) -> String {
            let mut child = Command::new("git")
                .arg("-C")
                .arg(&self.0)
                .args(args)
                .env_remove("GIT_DIR")
                .env_remove("GIT_WORK_TREE")
                .env("GIT_INDEX_FILE", self.0.join("test-index"))
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .unwrap();
            let mut stdin = child.stdin.take().unwrap();
            stdin.write_all(input.as_bytes()).unwrap();
            drop(stdin);
            let out = child.wait_with_output().unwrap();
            assert!(out.status.success(), "git {args:?}");
            String::from_utf8(out.stdout).unwrap()
        }

        /// Write each text as a blob; their ids, in order.
        fn blobs(&self, texts: &[Vec<u8>]) -> Vec<String> {
            let names: Vec<String> = (0..texts.len()).map(|i| format!("blob-{i}")).collect();
            for (name, text) in names.iter().zip(texts) {
                std::fs::write(self.0.join(name), text).unwrap();
            }
            let mut args = vec!["hash-object", "-w", "--no-filters", "--"];
            args.extend(names.iter().map(String::as_str));
            let ids: Vec<String> = self.run(&args, "").lines().map(str::to_owned).collect();
            assert_eq!(ids.len(), texts.len());
            ids
        }

        /// Write a tree of `(mode, id, path)`; its id.
        fn tree(&self, files: &[(&str, &str, &str)]) -> String {
            let _ = std::fs::remove_file(self.0.join("test-index"));
            let line = |(mode, id, path): &(&str, &str, &str)| format!("{mode} {id}\t{path}\0");
            let input: String = files.iter().map(line).collect();
            self.run(&["update-index", "-z", "--index-info"], &input);
            self.run(&["write-tree"], "").trim().to_string()
        }
    }

    #[test]
    fn cat_blobs_returns_each_text() {
        let repo = Repo::new();
        let header = format!("{} blob 3\nabc\n", "a".repeat(40));
        let texts: Vec<Vec<u8>> = vec![
            b"".to_vec(),
            b"one\ntwo\n".to_vec(),
            b"no final newline".to_vec(),
            b"a\r\nb\r\n".to_vec(),
            b"a\0b\n".to_vec(), // UTF-8, so it is text here
            header.into_bytes(),
            "é 日本\n".into(),
            vec![0xff, 0xfe, b'\n', 0],
            "0123456789abcde\n".repeat(12_800).into_bytes(), // 200 KB
        ];
        let ids = repo.blobs(&texts);
        let tree = repo.tree(&[(FILE, &ids[1], "a b"), (FILE, &ids[2], "f")]);
        let mut names: Vec<(String, Option<String>)> = ids
            .iter()
            .zip(&texts)
            .map(|(id, text)| (id.clone(), String::from_utf8(text.clone()).ok()))
            .collect();
        names.push((format!("{tree}:a b"), names[1].1.clone()));
        names.push((format!("{tree}:f"), names[2].1.clone()));
        let absent = [
            "0123456789012345678901234567890123456789".to_string(),
            tree.clone(),
            String::new(),
            " ".into(),
            "\r".into(),
            format!("{tree}:no such"),
            format!("{tree}:no such file at all"),
            format!("{tree}:f\n{}", ids[1]),
            format!("{tree}:x\ny"),
            format!("{tree}:f\0"),
            format!("{tree}:f\r"),
        ];
        names.extend(absent.map(|name| (name, None)));

        let asked = RefCell::new(vec![0usize; names.len()]);
        let repeats = RefCell::new(0usize);
        let picks = prop::collection::vec(0..names.len(), 0..16);
        TestRunner::new(config())
            .run(&picks, |picks| {
                let ask: Vec<&str> = picks.iter().map(|&i| names[i].0.as_str()).collect();
                let got = cat_blobs(&repo.0, &ask).unwrap();
                let mut unique = picks.clone();
                unique.sort_unstable();
                unique.dedup();
                prop_assert_eq!(got.len(), unique.len());
                for &i in &unique {
                    let (name, text) = &names[i];
                    prop_assert!(
                        got.get(name.as_str()) == Some(text),
                        "wrong text for {name:?}"
                    );
                    asked.borrow_mut()[i] += 1;
                }
                *repeats.borrow_mut() += usize::from(unique.len() < picks.len());
                Ok(())
            })
            .unwrap();
        let (asked, repeats) = (asked.into_inner(), repeats.into_inner());
        assert!(asked.iter().all(|&n| n >= 10), "{asked:?}");
        assert!(repeats >= 10, "only {repeats} lists with repeats");
    }

    /// The most changes in one real diff.
    const MAX_REAL: usize = 10;

    #[test]
    fn real_repo_round_trip() {
        const REAL: [Kind; 13] = [
            Kind::Add,
            Kind::Delete,
            Kind::Modify,
            Kind::ModeOnly,
            Kind::FileToLink,
            Kind::LinkToFile,
            Kind::FileToSub,
            Kind::SubToFile,
            Kind::Rename,
            Kind::Rename, // twice: exact and edited
            Kind::SubAdd,
            Kind::SubDelete,
            Kind::SubModify,
        ];
        let repo = Repo::new();
        // Per change: two unrelated blobs, and two that are about 90% alike.
        // No line is shared between changes, so only the renames we make pair.
        let texts: Vec<Vec<u8>> = (0..MAX_REAL)
            .flat_map(|i| {
                let long: String = (0..10).map(|n| format!("file {i} line {n}\n")).collect();
                [
                    format!("old {i}\n"),
                    format!("new {i}\n"),
                    long.clone(),
                    format!("{long}more {i}\n"),
                ]
            })
            .map(String::into_bytes)
            .collect();
        let blobs = repo.blobs(&texts);
        let change = (
            prop::sample::select(REAL.to_vec()),
            any::<bool>(),
            [name(), name()],
        );
        let list = prop::collection::vec(change, 1..=MAX_REAL);
        let seen = RefCell::new(BTreeMap::<char, usize>::new());
        // Six git processes a case.
        TestRunner::new(Config {
            cases: 16,
            ..config()
        })
        .run(&list, |list| {
            let changes: Vec<Change> = list
                .into_iter()
                .enumerate()
                .map(|(i, (kind, edited, [from, path]))| {
                    let b = &blobs[i * 4..][..4];
                    let mut ids = match (kind, edited) {
                        (Kind::Rename, true) => [b[2].clone(), b[3].clone()],
                        (Kind::Rename, false) => [b[0].clone(), b[0].clone()],
                        _ => [b[0].clone(), b[1].clone()],
                    };
                    // A submodule's commit need not exist here.
                    let sub = |n: usize| format!("{:040x}", 0xabc0 + i * 2 + n);
                    if matches!(kind, Kind::SubToFile | Kind::SubDelete | Kind::SubModify) {
                        ids[0] = sub(0);
                    }
                    if matches!(kind, Kind::FileToSub | Kind::SubAdd | Kind::SubModify) {
                        ids[1] = sub(1);
                    }
                    let paths = [format!("q{i}-{from}"), format!("p{i}-{path}")];
                    Change::new(kind, FILE, 100, ids, paths)
                })
                .collect();
            let (mut old, mut new) = (Vec::new(), Vec::new());
            let (mut off, mut detect) = (Vec::new(), Vec::new());
            for c in &changes {
                *seen
                    .borrow_mut()
                    .entry(c.status.as_bytes()[0].into())
                    .or_default() += 1;
                let from = c.from.as_ref().unwrap_or(&c.path);
                if c.old_mode != NONE {
                    old.push((c.old_mode, c.old_id.as_str(), from.as_str()));
                }
                if c.new_mode != NONE {
                    new.push((c.new_mode, c.new_id.as_str(), c.path.as_str()));
                }
                detect.extend(c.expected());
                if c.kind == Kind::Rename {
                    off.push((from.clone(), None, Some(c.old_id.clone()), None));
                    off.push((c.path.clone(), None, None, Some(c.new_id.clone())));
                } else {
                    off.extend(c.expected());
                }
            }
            let (old, new) = (repo.tree(&old), repo.tree(&new));
            for (renames, mut expected) in [(Renames::Off, off), (Renames::Detect, detect)] {
                let mut got = entries(diff_raw(&repo.0, &old, &new, renames).unwrap());
                got.sort();
                expected.sort();
                prop_assert_eq!(got, expected, "{:?}", renames);
            }
            Ok(())
        })
        .unwrap();
        let seen = seen.into_inner();
        for status in ['A', 'D', 'M', 'T', 'R'] {
            assert!(
                seen.get(&status).is_some_and(|&n| n >= 3),
                "{status}: {seen:?}"
            );
        }
    }

    /// One fixed case per bug these properties found. All of them run, so a
    /// failure lists every bug that is back.
    #[test]
    fn regression_table() {
        let (a, b, z) = ("a".repeat(40), "b".repeat(40), "0".repeat(40));
        let read = |text: &str| parse_raw(text).map(entries).map_err(|e| e.to_string());
        let mut bad = Vec::new();

        // Cut output read as a shorter list, an empty path or a shorter path.
        let meta = format!(":100644 100644 {a} {b} M");
        for cut in ["", "\0", "\0src/ma"] {
            let got = read(&format!("{meta}{cut}"));
            if got.is_ok() {
                bad.push(format!("cut {cut:?}: {got:?}"));
            }
        }

        // A file replaced by a submodule, or the reverse, was left out.
        for (modes, old, new) in [
            ("100644 160000", Some(a.clone()), None),
            ("160000 100644", None, Some(b.clone())),
        ] {
            let got = read(&format!(":{modes} {a} {b} T\0lib\0"));
            if got != Ok(vec![("lib".into(), None, old, new)]) {
                bad.push(format!("swap {modes}: {got:?}"));
            }
        }
        // A submodule alone is still skipped.
        assert_eq!(
            read(&format!(":000000 160000 {z} {b} A\0lib\0")),
            Ok(vec![])
        );

        let repo = Repo::new();
        let id = repo.blobs(&[b"good\n".to_vec()]).remove(0);
        let tree = repo.tree(&[(FILE, &id, "f")]);
        // A missing name with a space failed the whole batch; a newline in a
        // name shifted later replies; git drops a final carriage return and
        // stops at a NUL, so those names read another file.
        for name in ["no such", "x\ny", "f\r", "f\0"] {
            let name = format!("{tree}:{name}");
            let got = cat_blobs(&repo.0, &[&name, &id]).map_err(|e| e.to_string());
            let good = got.as_ref().is_ok_and(|m| {
                m[name.as_str()].is_none() && m[id.as_str()].as_deref() == Some("good\n")
            });
            if !good {
                bad.push(format!("cat_blobs {name:?}: {got:?}"));
            }
        }
        assert!(bad.is_empty(), "{}", bad.join("\n"));
    }
}
