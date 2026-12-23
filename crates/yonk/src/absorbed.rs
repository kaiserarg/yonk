//! The absorbed-tip walk: find the commit of a branch that a target already
//! holds as a squash merge. Shared git helper (bead yonk-b9fo), moved out of
//! `yonk restack` (bead yonk-6pc6) so `yonk sync-pr` and `yonk land`
//! (bead yonk-367i) can use the same walk.
//!
//! It only reads refs; `git merge-tree --write-tree` writes loose objects but
//! never touches the worktree, the index, the config or a ref.

use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, Result};

/// Most commits of one branch tested for an absorbed parent tip. Each test is
/// one `git merge-tree`; a parent tip deeper than this is not looked for.
pub const MAX_ABSORB_WALK: usize = 200;

/// The newest commit of `target..tip` that `target` absorbs: merging it into
/// `target` (git's own line merge, over their real merge base) changes
/// nothing, so every change it made is already in `target`. That is what a
/// squash merge of a parent branch leaves behind, so this commit is the
/// parent's tip (or `tip` itself when the whole branch was squash-merged).
///
/// `None` when no commit is absorbed, for example because `target` changed
/// the parent's lines after the squash: the caller then rebases as before,
/// which is never cleaner than the truth. Commits with no net change against
/// their merge base (a revert back to it) are skipped: they say nothing
/// about a parent. A commit `target` holds as the same patch is left to
/// the rebase (`None`).
///
/// That merge alone is not enough. When a later commit undoes part of what
/// was squashed, its net change is a part of the squash, so merging it changes
/// nothing either, yet its undo is not in `target` and dropping it would lose
/// the undo. So `target` must also hold the change from every older commit of
/// the branch up to this one ([`holds_every_step`]).
///
/// `repo` is any directory of the repository (`git -C <repo>`).
pub fn absorbed_tip(repo: &Path, target: &str, tip: &str) -> Result<Option<String>> {
    let tree = |rev: &str| {
        ok(
            repo,
            &["rev-parse", "--verify", "-q", &format!("{rev}^{{tree}}")],
        )
    };
    let target_tree = tree(target)?;
    let commits = ok(
        repo,
        &[
            "rev-list",
            "--topo-order",
            &format!("--max-count={MAX_ABSORB_WALK}"),
            &format!("{target}..{tip}"),
        ],
    )?;
    for p in commits.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let (code, out) = run(
            repo,
            &["merge-tree", "--write-tree", "--no-messages", target, p],
        )?;
        if code != 0 || out.lines().next().map(str::trim) != Some(&target_tree) {
            continue;
        }
        let (code, mb) = run(repo, &["merge-base", target, p])?;
        if code != 0 || tree(mb.trim())? == tree(p)? {
            continue;
        }
        if !holds_every_step(repo, target, &target_tree, p)? {
            continue;
        }
        // Already in `target` as the same patch (a cherry-pick, or a parent of
        // one commit squashed as is): the rebase skips it by patch-id and
        // keeps the branch's own commits, so leave it to the rebase.
        let (code, cherry) = run(repo, &["cherry", target, p, &format!("{p}~1")])?;
        if code == 0 && cherry.lines().any(|l| l.starts_with('-')) {
            return Ok(None);
        }
        return Ok(Some(p.to_string()));
    }
    Ok(None)
}

/// Whether `target` holds the change from each older commit `q` of
/// `target..p` to `p`: merging `p` into `target` over `q` changes nothing. It
/// is false when `p` undoes something `q` did and `target` still has it.
///
/// Every `q` is tested, without a cap: one left out could hide an undo. A
/// conflict, or a git without `merge-tree --merge-base` (older than 2.40),
/// counts as not held, never as an error: the caller then rebases as before.
fn holds_every_step(repo: &Path, target: &str, target_tree: &str, p: &str) -> Result<bool> {
    let older = ok(
        repo,
        &["rev-list", "--topo-order", &format!("{target}..{p}")],
    )?;
    for q in older.lines().map(str::trim).filter(|q| *q != p) {
        let base = format!("--merge-base={q}");
        let (code, out) = run(
            repo,
            &[
                "merge-tree",
                "--write-tree",
                "--no-messages",
                &base,
                target,
                p,
            ],
        )?;
        if code != 0 || out.lines().next().map(str::trim) != Some(target_tree) {
            return Ok(false);
        }
    }
    Ok(true)
}

/// Runs `git -C <repo> <args>`: its exit code and stdout.
fn run(repo: &Path, args: &[&str]) -> Result<(i32, String)> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .output()
        .context("running git (is it installed?)")?;
    Ok((
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
    ))
}

/// Runs git and returns its trimmed stdout; fails with its stderr.
fn ok(repo: &Path, args: &[&str]) -> Result<String> {
    let out = Command::new("git")
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::null())
        .output()
        .context("running git (is it installed?)")?;
    if !out.status.success() {
        anyhow::bail!(
            "`git {}` failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&out.stderr).trim()
        );
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    struct Repo(TempDir);

    impl Repo {
        fn new(tag: &str) -> Repo {
            let r = Repo(TempDir::new(tag));
            r.git(&["init", "-q", "-b", "main"]);
            r.git(&["config", "user.name", "t"]);
            r.git(&["config", "user.email", "t@example.com"]);
            r.git(&["config", "commit.gpgsign", "false"]);
            r
        }
        fn git(&self, args: &[&str]) -> String {
            ok(self.0.path(), args).expect("git")
        }
        fn commit(&self, file: &str, body: &str, msg: &str) -> String {
            std::fs::write(self.0.path().join(file), body).expect("write");
            self.git(&["add", file]);
            self.git(&["commit", "-q", "-m", msg]);
            self.git(&["rev-parse", "HEAD"])
        }
        fn tip(&self, tag: &str, target: &str, tip: &str) -> Option<String> {
            absorbed_tip(self.0.path(), target, tip).unwrap_or_else(|e| panic!("{tag}: {e:#}"))
        }
    }

    /// main: base; parent: p1, p2 (squash-merged into main); child: c1 on p2.
    fn stack(tag: &str) -> (Repo, String, String) {
        let r = Repo::new(tag);
        r.commit("a.txt", "one\n", "base");
        r.commit("m.txt", "main side\n", "main work");
        r.git(&["checkout", "-q", "-b", "parent", "HEAD~1"]);
        r.commit("p.txt", "p1\n", "p1");
        let p2 = r.commit("p.txt", "p1\np2\n", "p2");
        r.git(&["checkout", "-q", "-b", "child"]);
        let c1 = r.commit("c.txt", "child\n", "c1");
        (r, p2, c1)
    }

    fn squash_parent(r: &Repo) {
        r.git(&["checkout", "-q", "main"]);
        r.git(&["merge", "-q", "--squash", "parent"]);
        r.git(&["commit", "-q", "-m", "squash parent"]);
    }

    #[test]
    fn finds_the_parent_tip_of_a_squash_merged_parent() {
        let (r, p2, _) = stack("absorb-parent");
        squash_parent(&r);
        assert_eq!(r.tip("parent", "main", "child"), Some(p2));
    }

    #[test]
    fn a_branch_squash_merged_whole_is_its_own_tip() {
        let (r, p2, _) = stack("absorb-whole");
        squash_parent(&r);
        assert_eq!(r.tip("whole", "main", "parent"), Some(p2));
    }

    #[test]
    fn nothing_absorbed_without_a_squash() {
        let (r, _, _) = stack("absorb-none");
        assert_eq!(r.tip("none", "main", "child"), None);
    }

    #[test]
    fn nothing_absorbed_when_target_changed_the_parent_lines_after_the_squash() {
        let (r, _, _) = stack("absorb-changed");
        squash_parent(&r);
        r.commit("p.txt", "p1\nchanged\n", "edit parent lines");
        assert_eq!(r.tip("changed", "main", "child"), None);
    }

    #[test]
    fn a_cherry_picked_single_commit_parent_is_left_to_the_rebase() {
        let r = Repo::new("absorb-cherry");
        r.commit("a.txt", "one\n", "base");
        r.git(&["checkout", "-q", "-b", "child"]);
        let p = r.commit("p.txt", "p\n", "parent");
        r.commit("c.txt", "c\n", "child");
        r.git(&["checkout", "-q", "main"]);
        r.git(&["cherry-pick", p.as_str()]);
        assert_eq!(r.tip("cherry", "main", "child"), None);
    }

    /// Shrunk case of `mod property`: c3 puts back what c2 changed, so its net
    /// change is c1's, which the squash of c1 and c2 holds. The undo is not in
    /// main, so neither c3 nor an empty commit on top of it is absorbed.
    #[test]
    fn a_later_undo_of_squashed_work_is_not_absorbed() {
        let r = Repo::new("absorb-undo");
        r.commit("a.txt", "a\n", "base a");
        r.commit("b.txt", "b\n", "base b");
        r.git(&["checkout", "-q", "-b", "child"]);
        r.commit("a.txt", "a1\n", "c1");
        let c2 = r.commit("b.txt", "b2\n", "c2");
        r.git(&["checkout", "-q", "main"]);
        r.git(&["merge", "-q", "--squash", c2.as_str()]);
        r.git(&["commit", "-q", "-m", "squash c1 and c2"]);
        r.git(&["checkout", "-q", "child"]);
        r.commit("b.txt", "b\n", "c3 undoes c2");
        assert_eq!(r.tip("undo", "main", "child"), Some(c2.clone()));
        r.git(&["commit", "-q", "--allow-empty", "-m", "c4 is empty"]);
        assert_eq!(r.tip("undo, empty", "main", "child"), Some(c2));
    }

    #[test]
    fn an_unknown_target_is_an_error_not_a_panic() {
        let (r, _, _) = stack("absorb-unknown");
        assert!(absorbed_tip(r.0.path(), "no-such-ref", "child").is_err());
    }
}

/// Generated histories against a model that knows which commits were squashed.
#[cfg(test)]
mod property {
    use super::*;
    use crate::test_support::TempDir;
    use proptest::{
        prelude::*,
        test_runner::{Config, RngSeed, TestRunner},
    };
    use std::cell::Cell;
    use std::collections::BTreeMap;
    use std::io::Write;

    /// `cases` unless `PROPTEST_CASES` is set, which may also lower it.
    fn config(cases: u32) -> Config {
        let env = Config::default();
        Config {
            cases: if std::env::var_os("PROPTEST_CASES").is_some() {
                env.cases
            } else {
                cases
            },
            rng_seed: match env.rng_seed {
                RngSeed::Random => RngSeed::Fixed(0x594f_4e4b),
                fixed => fixed,
            },
            failure_persistence: None,
            ..env
        }
    }

    /// The branch uses the first three; `m` is only in the target.
    const FILES: [&str; 4] = ["a", "b", "c", "m"];

    /// A file is three slots, each holding a token.
    type Tree = BTreeMap<&'static str, [String; 3]>;

    #[derive(Debug, Clone)]
    enum Op {
        /// Gives a slot a new token; creates a missing file.
        Set(usize, usize),
        /// Puts a file back as it is in the base commit.
        Restore(usize),
        /// Puts back the tree before the previous commit.
        Undo,
        Empty,
        Remove(usize),
    }

    #[derive(Debug, Clone)]
    struct Case {
        branch: Vec<Op>,
        /// How many branch commits the target squash-merged; 0 is none.
        squashed: usize,
        /// The target takes the squash back.
        reverted: bool,
        /// Target edits (file, slot) before and after the squash.
        before: Option<(usize, usize)>,
        after: Vec<(usize, usize)>,
        style: usize,
    }

    fn cases() -> impl Strategy<Value = Case> {
        let op = prop_oneof![
            4 => (0usize..3, 0usize..3).prop_map(|(f, s)| Op::Set(f, s)),
            2 => (0usize..3).prop_map(Op::Restore),
            1 => Just(Op::Undo),
            1 => Just(Op::Empty),
            1 => (0usize..3).prop_map(Op::Remove),
        ];
        let edit = (0usize..4, 0usize..3);
        prop::collection::vec(op, 1..=5)
            .prop_flat_map(move |branch| {
                let n = branch.len();
                (
                    Just(branch),
                    0..=n,
                    prop::bool::weighted(0.2),
                    prop::option::of(edit.clone()),
                    prop::collection::vec(edit.clone(), 0..=2),
                    0usize..4,
                )
            })
            .prop_map(|(branch, squashed, reverted, before, after, style)| Case {
                branch,
                squashed,
                reverted: reverted && squashed > 0,
                before,
                after,
                style,
            })
    }

    /// Sets one slot to `token`. A missing file gets its other slots from the
    /// token too, so both sides never create the same content.
    fn set(tree: &mut Tree, file: usize, slot: usize, token: &str) {
        tree.entry(FILES[file])
            .or_insert_with(|| [0, 1, 2].map(|s| format!("{token}.{s}")))[slot] = token.into();
    }

    /// The trees of a case. `branch[0]` is the base, `branch[j]` is commit j.
    struct Model {
        branch: Vec<Tree>,
        target: Vec<Tree>,
    }

    impl Case {
        /// Tokens are unique per commit and side, so the target holds a branch
        /// change only through the squash.
        fn model(&self) -> Model {
            let base: Tree = ["a", "b"]
                .into_iter()
                .map(|f| (f, [0, 1, 2].map(|s| format!("base-{f}{s}"))))
                .collect();
            let mut branch = vec![base.clone()];
            for (i, op) in self.branch.iter().enumerate() {
                let mut t = branch[i].clone();
                match *op {
                    Op::Set(f, s) => set(&mut t, f, s, &format!("b{i}")),
                    Op::Restore(f) => match base.get(FILES[f]) {
                        Some(slots) => drop(t.insert(FILES[f], slots.clone())),
                        None => drop(t.remove(FILES[f])),
                    },
                    Op::Undo => t = branch[i.saturating_sub(1)].clone(),
                    Op::Empty => {}
                    Op::Remove(f) => drop(t.remove(FILES[f])),
                }
                branch.push(t);
            }

            let mut target = Vec::new();
            let mut t = base.clone();
            if let Some((f, s)) = self.before {
                set(&mut t, f, s, "t0");
                target.push(t.clone());
            }
            if self.squashed > 0 {
                let unsquashed = t.clone();
                squash(&mut t, &base, &branch[self.squashed]);
                target.push(t.clone());
                if self.reverted {
                    t = unsquashed;
                    target.push(t.clone());
                }
            }
            for (i, &(f, s)) in self.after.iter().enumerate() {
                set(&mut t, f, s, &format!("t{}", i + 1));
                target.push(t.clone());
            }
            Model { branch, target }
        }

        /// How many branch commits the target still holds.
        fn held(&self) -> usize {
            if self.reverted {
                0
            } else {
                self.squashed
            }
        }
    }

    /// Everything `from` changed since `base` takes `from`'s value. Done here
    /// because `git merge --squash` can conflict.
    fn squash(target: &mut Tree, base: &Tree, from: &Tree) {
        for f in FILES {
            match (base.get(f), from.get(f)) {
                (b, n) if b == n => {}
                (_, None) => drop(target.remove(f)),
                (Some(b), Some(n)) => {
                    let slots = target.entry(f).or_insert_with(|| b.clone());
                    for s in (0..3).filter(|&s| b[s] != n[s]) {
                        slots[s] = n[s].clone();
                    }
                }
                (None, Some(n)) => drop(target.insert(f, n.clone())),
            }
        }
    }

    /// Whether `later` has the base's value where `prefix` had changed it.
    fn restores(base: &Tree, prefix: &Tree, later: &Tree) -> bool {
        let slot = |t: &Tree, f: &str, s: usize| t.get(f).map(|x| x[s].clone());
        FILES.iter().any(|f| {
            (0..3).any(|s| {
                let b = slot(base, f, s);
                slot(prefix, f, s) != b && slot(later, f, s) == b
            })
        })
    }

    /// Style 0: fixed lines between the slots, so edits to different slots
    /// merge. 1: none, so they conflict. 2: also no final newline. 3: garbage
    /// bytes that git treats as binary.
    fn render(file: &str, slots: &[String; 3], style: usize) -> Vec<u8> {
        let mut out = Vec::new();
        if style == 3 {
            out.extend_from_slice(b"\0\xff\xfe");
        }
        for (s, token) in slots.iter().enumerate() {
            if style == 0 && s > 0 {
                for n in 0..4 {
                    out.extend_from_slice(format!("context {file} {s} {n}\n").as_bytes());
                }
            }
            out.extend_from_slice(token.as_bytes());
            out.push(b'\n');
        }
        if style == 2 {
            out.pop();
        }
        out
    }

    /// Builds the case with one `git fast-import`: branch `feat`, and `main`
    /// checked out. Returns the branch's commit ids, `ids[0]` being the base.
    fn build(dir: &Path, model: &Model, style: usize) -> Vec<String> {
        let mut input = Vec::new();
        let mut mark = 0;
        let mut commit = |branch: &str, from: Option<usize>, tree: &Tree| {
            mark += 1;
            let msg = format!("commit {mark}");
            let time = 1_700_000_000 + mark;
            input.extend_from_slice(
                format!(
                    "commit refs/heads/{branch}\nmark :{mark}\ncommitter t <t@example.com> {time} +0000\ndata {}\n{msg}\n",
                    msg.len()
                )
                .as_bytes(),
            );
            if let Some(from) = from {
                input.extend_from_slice(format!("from :{from}\n").as_bytes());
            }
            input.extend_from_slice(b"deleteall\n");
            for (file, slots) in tree {
                let body = render(file, slots, style);
                input.extend_from_slice(
                    format!("M 100644 inline {file}\ndata {}\n", body.len()).as_bytes(),
                );
                input.extend_from_slice(&body);
                input.push(b'\n');
            }
            input.push(b'\n');
            mark
        };
        let base = commit("main", None, &model.branch[0]);
        let mut tip = base;
        for tree in &model.branch[1..] {
            tip = commit("feat", Some(tip), tree);
        }
        let mut tip = base;
        for tree in &model.target {
            tip = commit("main", Some(tip), tree);
        }

        ok(dir, &["init", "-q", "-b", "main"]).expect("git init");
        let marks = dir.join(".git/marks");
        let mut child = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["fast-import", "--quiet"])
            .arg(format!("--export-marks={}", marks.display()))
            .stdin(Stdio::piped())
            .spawn()
            .expect("git fast-import");
        let mut stdin = child.stdin.take().expect("stdin");
        stdin.write_all(&input).expect("write to fast-import");
        drop(stdin);
        assert!(child.wait().expect("fast-import").success());
        ok(dir, &["reset", "-q", "--hard", "main"]).expect("git reset");

        let marks = std::fs::read_to_string(marks).expect("marks");
        let ids: BTreeMap<usize, String> = marks
            .lines()
            .filter_map(|l| l.strip_prefix(':')?.split_once(' '))
            .map(|(m, id)| (m.parse().expect("mark"), id.to_string()))
            .collect();
        (1..=model.branch.len()).map(|m| ids[&m].clone()).collect()
    }

    /// Refs, HEAD, index, config and worktree files. The files are read
    /// directly because `git status` may rewrite the index.
    fn snapshot(dir: &Path) -> BTreeMap<String, Vec<u8>> {
        let mut out = BTreeMap::new();
        let refs = ok(dir, &["for-each-ref"]).expect("for-each-ref");
        out.insert("refs".into(), refs.into_bytes());
        for f in [".git/HEAD", ".git/index", ".git/config"] {
            out.insert(f.into(), std::fs::read(dir.join(f)).expect(f));
        }
        for entry in std::fs::read_dir(dir).expect("read_dir") {
            let entry = entry.expect("entry");
            let name = entry.file_name().to_string_lossy().into_owned();
            if name != ".git" {
                out.insert(
                    format!("worktree/{name}"),
                    std::fs::read(entry.path()).expect("worktree file"),
                );
            }
        }
        out
    }

    fn bump(n: &Cell<u32>, when: bool) {
        n.set(n.get() + u32::from(when));
    }

    /// Only commits of the squashed prefix are absorbed, and the walk changes
    /// nothing. Every case needs a real repository and dozens of git runs, so
    /// this is 128 cases, not 256; `PROPTEST_CASES` overrides it.
    #[test]
    fn only_squashed_commits_are_absorbed() {
        let [found, none_held, later_work, reverted, undone] = [const { Cell::new(0u32) }; 5];
        let config = config(128);
        let cases_run = config.cases;
        TestRunner::new(config)
            .run(&cases(), |case| {
                let model = case.model();
                let held = case.held();
                let tmp = TempDir::new("absorb-prop");
                let dir = tmp.path();
                let ids = build(dir, &model, case.style);
                std::fs::write(dir.join("a"), "dirty\n").expect("dirty a file");
                std::fs::write(dir.join("untracked"), "new\n").expect("add a file");

                let before = snapshot(dir);
                let got = absorbed_tip(dir, "main", "feat");
                prop_assert!(before == snapshot(dir), "the walk changed the repository");
                let got = match got {
                    Ok(got) => got,
                    Err(e) => return Err(TestCaseError::fail(format!("{e:#}"))),
                };

                let (base, prefix) = (&model.branch[0], &model.branch[held]);
                let later = &model.branch[held + 1..];
                let at = match &got {
                    None => None,
                    Some(p) => {
                        let at = ids.iter().position(|id| id == p);
                        prop_assert!(at.is_some(), "{p} is not a commit of the branch");
                        at
                    }
                };
                if let Some(j) = at {
                    prop_assert!(held > 0, "commit {j} absorbed, but nothing is squashed");
                    prop_assert!(j > 0, "the base is not a commit of the branch");
                    // A later commit with the very tree of the last squashed
                    // one (empty, or an edit and its undo) may be named:
                    // dropping up to it loses nothing.
                    prop_assert!(
                        j <= held || model.branch[j] == *prefix,
                        "commit {j} absorbed, but only {held} are squashed"
                    );
                }

                bump(&found, at.is_some_and(|j| j <= held));
                bump(&none_held, held == 0);
                bump(&later_work, held > 0 && later.iter().any(|t| t != prefix));
                bump(&reverted, case.reverted);
                bump(
                    &undone,
                    held > 0 && later.iter().any(|t| restores(base, prefix, t)),
                );
                Ok(())
            })
            .unwrap_or_else(|e| panic!("{e}"));

        // The generator must reach each shape, or the property says nothing.
        let reach = [
            ("absorbed in the prefix", found.get(), 10),
            ("nothing held", none_held.get(), 22),
            ("later work", later_work.get(), 18),
            ("squash reverted", reverted.get(), 6),
            ("later undo of squashed work", undone.get(), 4),
        ];
        println!("{cases_run} cases: {reach:?}");
        if cases_run >= 128 {
            for (what, n, min) in reach {
                assert!(n >= min, "{what}: {n} cases, want at least {min}");
            }
        }
    }

    /// Any text as a revision is an answer or an error, never a panic, and an
    /// answer is a commit of `target..tip`. One repository serves all cases.
    #[test]
    fn garbage_revisions_never_panic() {
        let case = Case {
            branch: vec![Op::Set(0, 0), Op::Set(1, 0), Op::Set(2, 0)],
            squashed: 2,
            reverted: false,
            before: None,
            after: vec![(3, 0)],
            style: 0,
        };
        let tmp = TempDir::new("absorb-garbage");
        let dir = tmp.path();
        let ids = build(dir, &case.model(), case.style);
        let sha = (prop::sample::select(ids), 0usize..=40).prop_map(|(id, n)| id[..n].to_string());
        let fixed = prop::sample::select(vec![
            "",
            "--all",
            "-h",
            "--",
            "main..feat",
            "^feat",
            "feat^",
            "feat~9",
            "feat:a",
            "feat^{",
            "@{",
            "ma\0in",
            "\0",
            "main\n",
        ]);
        let rev = prop_oneof![
            4 => prop::sample::select(vec!["main", "feat", "HEAD"]).prop_map(String::from),
            2 => sha,
            2 => fixed.prop_map(String::from),
            1 => "\\PC{0,12}",
            1 => any::<String>(),
        ];
        let [some, answers, errors] = [const { Cell::new(0u32) }; 3];
        let config = config(256);
        let cases_run = config.cases;
        TestRunner::new(config)
            .run(&(rev.clone(), rev), |(target, tip)| {
                let got = absorbed_tip(dir, &target, &tip);
                bump(&answers, got.is_ok());
                bump(&errors, got.is_err());
                if let Ok(Some(p)) = got {
                    bump(&some, true);
                    let range = ok(dir, &["rev-list", &format!("{target}..{tip}")]);
                    let range = range.map_err(|e| TestCaseError::fail(format!("{e:#}")))?;
                    prop_assert!(range.lines().any(|id| id == p), "{p} not in the range");
                }
                Ok(())
            })
            .unwrap_or_else(|e| panic!("{e}"));
        println!("{cases_run} cases: {some:?} absorbed, {answers:?} answers, {errors:?} errors");
        if cases_run >= 128 {
            assert!(some.get() >= 5, "{some:?} absorbed");
            assert!(answers.get() >= 30, "{answers:?} answers");
            assert!(errors.get() >= 30, "{errors:?} errors");
        }
    }
}
