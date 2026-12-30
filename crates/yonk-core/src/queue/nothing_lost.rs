//! Before a candidate is tested: prove from blob ids and modes that no file
//! lost a change. It shares no code with the merge, only what the merge was
//! given. A mismatch is a bug in Yonk or Git, never in a pull request.

use std::collections::{BTreeMap, BTreeSet};
use std::process::Stdio;

use super::error::{bail, Context, Result};
use super::git::Git;

/// One merge of the build: `head` of pull request `pr` merged into the commit
/// `into`.
pub(super) struct Merged<'a> {
    pub pr: u64,
    pub head: &'a str,
    pub into: String,
}

/// How many paths were compared, and how many are the merge's job alone:
/// changed by two sides, moved by a rename, or under several merge bases.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Count {
    pub checked: usize,
    pub left_out: usize,
}

type Path = Vec<u8>;

/// Mode and blob id; `None` if there is no such file.
type Version = Option<String>;

/// What one commit changes in another: every path with its version before and
/// after, and the renames (which are also listed as a delete and an add).
#[derive(Default)]
struct Diff {
    paths: BTreeMap<Path, (Version, Version)>,
    renames: Vec<(Path, Path)>,
}

fn output(git: &Git, args: &[&str]) -> Result<Vec<u8>> {
    let out = git
        .command(args)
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
    Ok(out.stdout)
}

fn diff(git: &Git, from: &str, to: &str, renames: bool) -> Result<Diff> {
    let raw = output(
        git,
        &[
            "diff-tree",
            "-r",
            "-z",
            "--no-commit-id",
            "--no-abbrev",
            // `.gitmodules` can hide a submodule's change.
            "--ignore-submodules=none",
            if renames { "-M" } else { "--no-renames" },
            // Past a limit, renames go unseen, but the merge may see them.
            "-l0",
            from,
            to,
        ],
    )?;
    let mut diff = Diff::default();
    let mut fields = raw.split(|&b| b == 0);
    while let Some(meta) = fields.next() {
        if meta.is_empty() {
            continue;
        }
        let meta = String::from_utf8_lossy(meta);
        // ":<old mode> <new mode> <old id> <new id> <status>"
        let parts: Vec<&str> = meta.trim_start_matches(':').split(' ').collect();
        let ([old_mode, new_mode, old_id, new_id, status], Some(path)) =
            (&parts[..], fields.next())
        else {
            bail!("unexpected `git diff-tree` line: {meta}");
        };
        let version = |mode: &str, id: &str| {
            (mode.bytes().any(|b| b != b'0')).then(|| format!("{mode} {id}"))
        };
        let (old, new) = (version(old_mode, old_id), version(new_mode, new_id));
        if status.starts_with('R') {
            let Some(to) = fields.next() else {
                bail!("unexpected `git diff-tree` line: {meta}");
            };
            diff.paths.entry(path.to_vec()).or_default().0 = old;
            diff.paths.entry(to.to_vec()).or_default().1 = new;
            diff.renames.push((path.to_vec(), to.to_vec()));
        } else {
            // A rename may have listed one end already.
            let entry = diff.paths.entry(path.to_vec()).or_default();
            entry.0 = entry.0.take().or(old);
            entry.1 = entry.1.take().or(new);
        }
    }
    Ok(diff)
}

/// The directory that a rename from `from` to `to` moves to another, both
/// without a trailing `/`: `a/x/f` to `b/x/f` moves `a` to `b`.
fn moved_dir(from: &[u8], to: &[u8]) -> Option<(Path, Path)> {
    let mut from: Vec<&[u8]> = from.split(|&b| b == b'/').collect();
    let mut to: Vec<&[u8]> = to.split(|&b| b == b'/').collect();
    from.pop();
    to.pop();
    while !from.is_empty() && from.last() == to.last() {
        from.pop();
        to.pop();
    }
    let (from, to) = (from.join(&b'/'), to.join(&b'/'));
    (from != to).then_some((from, to))
}

/// Add to `out` the paths that Git may move, or move content to, because
/// `side` renamed something while `other` changed it.
fn moved(side: &Diff, other: &Diff, out: &mut BTreeSet<Path>) {
    for (from, to) in &side.renames {
        out.insert(from.clone());
        out.insert(to.clone());
    }
    let added = |diff: &Diff| -> Vec<Path> {
        let added = diff.paths.iter().filter(|(_, (old, _))| old.is_none());
        added.map(|(path, _)| path.clone()).collect()
    };
    // A file that one side removed and the other changed: the merge may have
    // paired it with any file the first side added, not only the one that
    // `diff-tree` paired it with.
    let removed_but_changed = side
        .paths
        .iter()
        .any(|(path, (old, new))| old.is_some() && new.is_none() && other.paths.contains_key(path));
    if removed_but_changed {
        out.extend(added(side));
    }
    // A renamed directory takes along what the other side added to it.
    let dirs: BTreeSet<(Path, Path)> = side
        .renames
        .iter()
        .filter_map(|(from, to)| moved_dir(from, to))
        .collect();
    if dirs.is_empty() {
        return;
    }
    let other_added = added(other);
    for (from, to) in &dirs {
        for path in &other_added {
            let rest = match from.is_empty() {
                true => path.as_slice(),
                false => match path.strip_prefix(from.as_slice()) {
                    Some([b'/', rest @ ..]) => rest,
                    _ => continue,
                },
            };
            let mut there = to.clone();
            if !there.is_empty() {
                there.push(b'/');
            }
            there.extend_from_slice(rest);
            out.insert(path.clone());
            out.insert(there);
        }
    }
}

/// What one pull request changed, and what main changed since it branched off.
struct Side {
    pr: u64,
    theirs: Diff,
    main: BTreeSet<Path>,
}

/// Check `candidate`, built on `tip` by `merges`:
///
/// - a path that no pull request changed since its merge base has `tip`'s
///   version;
/// - a path that exactly one changed, and `tip` did not, has that pull
///   request's version.
pub(super) fn check(git: &Git, tip: &str, candidate: &str, merges: &[Merged]) -> Result<Count> {
    let result = diff(git, tip, candidate, false)?;
    let mut left_out = BTreeSet::new();
    let mut sides = Vec::new();
    for merge in merges {
        let bases = output(git, &["merge-base", "--all", &merge.into, merge.head])?;
        let bases = String::from_utf8_lossy(&bases);
        let bases: Vec<&str> = bases.lines().collect();
        for base in &bases {
            let ours = diff(git, base, &merge.into, true)?;
            let theirs = diff(git, base, merge.head, true)?;
            moved(&ours, &theirs, &mut left_out);
            moved(&theirs, &ours, &mut left_out);
            // With several, Git merges against a mix of them.
            if bases.len() > 1 {
                left_out.extend(theirs.paths.into_keys());
            } else {
                let main = diff(git, base, tip, false)?;
                sides.push(Side {
                    pr: merge.pr,
                    theirs,
                    main: main.paths.into_keys().collect(),
                });
            }
        }
    }

    let files = output(
        git,
        &["ls-tree", "-r", "-z", "--full-tree", "--name-only", tip],
    )?;
    let mut paths: BTreeSet<&[u8]> = files.split(|&b| b == 0).filter(|p| !p.is_empty()).collect();
    paths.extend(result.paths.keys().map(Vec::as_slice));
    for side in &sides {
        paths.extend(side.theirs.paths.keys().map(Vec::as_slice));
    }

    let mut count = Count {
        checked: 0,
        left_out: 0,
    };
    for path in paths {
        if left_out.contains(path) {
            count.left_out += 1;
            continue;
        }
        let mut changed = sides.iter().filter(|s| s.theirs.paths.contains_key(path));
        let found = result.paths.get(path);
        let (pr, wrong) = match (changed.next(), changed.next()) {
            (None, _) => (None, found.is_some()),
            (Some(one), None) if !one.main.contains(path) => {
                // Main has the merge base's version, and the pull request
                // another: the candidate must differ from main, in this way.
                let theirs = &one.theirs.paths[path].1;
                (Some(one.pr), found.map(|(_, new)| new) != Some(theirs))
            }
            _ => {
                count.left_out += 1;
                continue;
            }
        };
        if wrong {
            return Err(mismatch(git, tip, candidate, merges, path, pr));
        }
        count.checked += 1;
    }
    Ok(count)
}

/// The error for `path`, which only `pr` changed, or none of `merges`.
fn mismatch(
    git: &Git,
    tip: &str,
    candidate: &str,
    merges: &[Merged],
    path: &[u8],
    pr: Option<u64>,
) -> super::Error {
    let path = String::from_utf8_lossy(path);
    // Only for the message.
    let version = |rev: &str| {
        let spec = format!(":(top,literal){path}");
        let args = ["ls-tree", "--full-tree", rev, "--", &spec];
        match output(git, &args) {
            Ok(out) if out.is_empty() => "none".to_string(),
            Ok(out) => {
                let line = String::from_utf8_lossy(&out);
                let mut words = line.split_whitespace();
                let (mode, id) = (words.next(), words.nth(1));
                format!("{} {}", mode.unwrap_or("?"), id.unwrap_or("?"))
            }
            Err(_) => "unknown".to_string(),
        }
    };
    let whose: Vec<&Merged> = merges
        .iter()
        .filter(|m| pr.map_or(true, |pr| m.pr == pr))
        .collect();
    let theirs: Vec<String> = whose
        .iter()
        .map(|m| format!("PR #{} has {}", m.pr, version(m.head)))
        .collect();
    let what = match pr {
        Some(pr) => format!("only PR #{pr} changed it"),
        None => "no pull request of the batch changed it".to_string(),
    };
    super::Error::Message(format!(
        "the merge lost or made up a change to `{path}` ({what}): main has {}, {}, \
         the merged result has {}. This is a bug in Yonk or Git, not in a pull request: \
         nothing was tested or landed. Please report it",
        version(tip),
        theirs.join(", "),
        version(candidate),
    ))
}

#[cfg(test)]
mod tests {
    use super::super::git::temp_path;
    use super::super::sim::Rng;
    use super::{check, moved_dir, Git, Merged};

    #[test]
    fn a_rename_moves_the_directory_above_the_names_it_keeps() {
        let dirs = |a: &str, b: &str| {
            moved_dir(a.as_bytes(), b.as_bytes()).map(|(a, b)| {
                let text = |p| String::from_utf8(p).unwrap();
                (text(a), text(b))
            })
        };
        assert_eq!(dirs("a/x/f", "b/x/f"), Some(("a".into(), "b".into())));
        assert_eq!(dirs("a/f", "a/b/f"), Some(("a".into(), "a/b".into())));
        assert_eq!(dirs("f", "src/f"), Some(("".into(), "src".into())));
        assert_eq!(dirs("a/f", "a/g"), None);
    }

    /// A repository to make random histories in, removed on drop.
    struct Repo(Git);

    impl Drop for Repo {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0.repo);
        }
    }

    impl Repo {
        fn new() -> Repo {
            let repo = temp_path("nothing-lost");
            std::fs::create_dir_all(&repo).unwrap();
            let git = Git { repo };
            git.run(&["init", "-q", "-b", "main"]).unwrap();
            git.run(&["config", "core.hooksPath", "/dev/null"]).unwrap();
            Repo(git)
        }

        fn run(&self, args: &[&str]) -> String {
            self.0.run(args).unwrap().trim().to_string()
        }

        fn path(&self, name: &str) -> std::path::PathBuf {
            self.0.repo.join(name)
        }

        fn write(&self, name: &str, text: &str) {
            let path = self.path(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }

        fn commit(&self) -> String {
            self.run(&["add", "-A"]);
            self.run(&["commit", "-q", "--allow-empty", "-m", "x"]);
            self.run(&["rev-parse", "HEAD"])
        }

        /// A commit on `from` with a few random changes. Few names, lines and
        /// directories, so that two calls often meet.
        fn change(&self, rng: &mut Rng, from: &str) -> String {
            self.run(&["checkout", "-q", "-f", "--detach", from]);
            for _ in 0..1 + rng.below(4) {
                let files: Vec<String> = self
                    .run(&["ls-files"])
                    .lines()
                    // An earlier change here may have moved it.
                    .filter(|f| self.path(f).is_file())
                    .map(str::to_string)
                    .collect();
                let pick = rng.below(files.len() as u64) as usize;
                let file = files.get(pick).cloned().unwrap_or_default();
                let fresh = format!("d{}/n{}", rng.below(3), rng.below(6));
                // A name in use as a directory, or under a file, can't be had.
                let free = !self.path(&fresh).exists();
                match rng.below(9) {
                    0 | 1 if !file.is_empty() => {
                        let text = std::fs::read_to_string(self.path(&file)).unwrap();
                        let mut lines: Vec<String> = text.lines().map(str::to_string).collect();
                        let at = rng.below(lines.len() as u64) as usize;
                        lines[at] = format!("changed {}", rng.below(1000));
                        self.write(&file, &(lines.join("\n") + "\n"));
                    }
                    2 if !file.is_empty() => std::fs::remove_file(self.path(&file)).unwrap(),
                    3 if !file.is_empty() && free => {
                        self.write(&fresh, "");
                        std::fs::rename(self.path(&file), self.path(&fresh)).unwrap();
                    }
                    4 if !file.is_empty() => {
                        let dir = file.rsplit_once('/').map_or("", |(dir, _)| dir);
                        let to = format!("m{}", rng.below(3));
                        if !dir.is_empty() && !self.path(&to).exists() {
                            std::fs::rename(self.path(dir), self.path(&to)).unwrap();
                        }
                    }
                    5 if !file.is_empty() => {
                        use std::os::unix::fs::PermissionsExt;
                        let mode = std::fs::Permissions::from_mode(0o755);
                        std::fs::set_permissions(self.path(&file), mode).unwrap();
                    }
                    6 if free => {
                        // Much like other files: a rename can pair with it.
                        let like = body(rng.below(3));
                        self.write(&fresh, &format!("{like}new {}\n", rng.below(3)));
                    }
                    _ if free => self.write(&fresh, &body(10 + rng.below(1000))),
                    _ => {}
                }
            }
            self.commit()
        }

        /// The merge of `head` into `into` as Git makes it, or `None` if it
        /// conflicts.
        fn merge(&self, into: &str, head: &str) -> Option<String> {
            let tree = self
                .0
                .run(&["merge-tree", "--write-tree", "--no-messages", into, head])
                .ok()?;
            let tree = tree.lines().next()?;
            Some(self.run(&["commit-tree", tree, "-p", into, "-p", head, "-m", "m"]))
        }
    }

    fn body(seed: u64) -> String {
        (0..8).map(|i| format!("file {seed} line {i}\n")).collect()
    }

    /// Whatever Git merges cleanly passes, also with renames, renamed
    /// directories, stacked heads and several merge bases; and most of what
    /// was merged is checked.
    #[cfg(unix)]
    #[test]
    fn no_clean_merge_of_git_is_reported() {
        let cases = std::env::var("NOTHING_LOST_CASES")
            .ok()
            .and_then(|n| n.parse().ok())
            .unwrap_or(16);
        let repo = Repo::new();
        let (mut merged, mut checked, mut left_out) = (0, 0, 0);
        for seed in 0..cases {
            let mut rng = Rng(seed * 0x9E37_79B9 + 1);
            let moves = if seed % 2 == 0 { "true" } else { "conflict" };
            repo.run(&["config", "merge.directoryRenames", moves]);
            repo.run(&["checkout", "-q", "-f", "--orphan", &format!("o{seed}")]);
            repo.run(&["rm", "-r", "-q", "-f", "--ignore-unmatch", "."]);
            for i in 0..3 + rng.below(6) {
                repo.write(&format!("d{}/f{i}", rng.below(3)), &body(i));
            }
            let root = repo.commit();
            let mut base = root.clone();
            // Two merges of the same two commits: several merge bases.
            let (x, y) = (repo.change(&mut rng, &root), repo.change(&mut rng, &root));
            let mut heads_from = [root.clone(), root.clone()];
            if seed % 5 == 0 {
                if let (Some(a), Some(b)) = (repo.merge(&x, &y), repo.merge(&y, &x)) {
                    base = a;
                    heads_from = [b.clone(), b];
                }
            }
            let tip = repo.change(&mut rng, &base);
            let one = repo.change(&mut rng, &heads_from[0]);
            // Half the time stacked on the first.
            let on = match rng.chance(50) {
                true => one.clone(),
                false => heads_from[1].clone(),
            };
            let heads = [one, repo.change(&mut rng, &on)];
            let mut cur = tip.clone();
            let mut merges = Vec::new();
            for (pr, head) in (1..).zip(&heads) {
                let Some(next) = repo.merge(&cur, head) else {
                    break;
                };
                let into = std::mem::replace(&mut cur, next);
                merges.push(Merged { pr, head, into });
                let count = check(&repo.0, &tip, &cur, &merges)
                    .unwrap_or_else(|e| panic!("seed {seed}: {e}"));
                merged += 1;
                checked += count.checked;
                left_out += count.left_out;
            }
        }
        assert!(merged > cases / 2, "{merged} merges of {cases} cases");
        assert!(checked > left_out, "{checked} checked, {left_out} not");
    }
}
