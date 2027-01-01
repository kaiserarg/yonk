//! `yonk queue recheck`: merge the queue's past landings again with this yonk
//! and list those that come out differently.
//!
//! A landing is a commit on the first parents of main that the queue made: a
//! merge commit with its subject, or a squash commit with the `Yonk-Queue:`
//! trailer. Each is merged again as the queue builds it, and the tree is
//! compared with the landed one. Only the merged text: the tests, the policy
//! and the `strict` check are not repeated. No ref, worktree or index changes;
//! Git writes the merged trees as loose objects.

use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use anyhow::{bail, Context as _, Result};
use clap::Args;
use serde_json::{json, Value};
use yonk_core::entity_diff::diff_file;
use yonk_core::queue::git::{landing, sh_quote, Git, GitBackend, Landing, VERSION_TRAILER};

use crate::json_out;

const NOT_REPEATED: &str =
    "Only the merged text is compared: the tests, the policy and the `strict` check are not run again.";

#[derive(Args, Debug)]
pub struct RecheckArgs {
    /// Only the landings after this commit, or since this date (YYYY-MM-DD, or
    /// such as `2 weeks ago`).
    #[arg(long, value_name = "DATE|COMMIT")]
    pub since: Option<String>,
    /// Only the landings whose `Yonk-Version` line holds this text. Landings
    /// without the line are left out, and counted.
    #[arg(long, value_name = "TEXT")]
    pub only_version: Option<String>,
    /// One line of JSON.
    #[arg(long)]
    pub json: bool,
}

/// A commit of main that the queue made.
struct Found {
    commit: String,
    parents: Vec<String>,
    landing: Landing,
    version: Option<String>,
}

#[derive(Debug, PartialEq, Eq)]
enum Status {
    Same,
    NowConflict,
    OtherText,
    Unknown(String),
}

impl Status {
    fn name(&self) -> &'static str {
        match self {
            Status::Same => "same",
            Status::NowConflict => "now_conflict",
            Status::OtherText => "other_text",
            Status::Unknown(_) => "cant_say",
        }
    }
}

/// A file that differs, and the command that shows how.
struct Differs {
    path: String,
    entities: Vec<String>,
    command: String,
}

struct Row {
    commit: String,
    pr: u64,
    method: &'static str,
    version: Option<String>,
    status: Status,
    files: Vec<Differs>,
    /// Files that Git's line merge merges cleanly to a text other than landed.
    line_merge: Vec<Differs>,
}

/// What the repository is like, read once.
struct Repo {
    git: Git,
    yonk: PathBuf,
    main: String,
    /// Commits whose parents a shallow clone doesn't have.
    cut: BTreeSet<String>,
}

impl Repo {
    fn backend(&self) -> GitBackend<'_> {
        GitBackend {
            git: &self.git,
            remote: None,
            main: self.main.clone(),
            test_cmd: String::new(),
            yonk: self.yonk.clone(),
            strict_check: None,
            slots: Default::default(),
        }
    }
}

pub fn run(git: &Git, remote: Option<&str>, main: &str, args: &RecheckArgs) -> Result<ExitCode> {
    let tip_ref = match remote {
        Some(remote) => format!("refs/remotes/{remote}/{main}"),
        None => format!("refs/heads/{main}"),
    };
    let tip = git
        .rev_parse(&tip_ref)?
        .with_context(|| format!("there is no {tip_ref}; name the branch with --main"))?;
    let shallow = git.run(&["rev-parse", "--is-shallow-repository"])?.trim() == "true";
    let cut = if shallow {
        let path = git.run(&[
            "rev-parse",
            "--path-format=absolute",
            "--git-path",
            "shallow",
        ])?;
        std::fs::read_to_string(path.trim_end_matches(['\r', '\n']))
            .context("reading where the shallow history ends")?
            .lines()
            .map(str::to_string)
            .collect()
    } else {
        BTreeSet::new()
    };
    let repo = Repo {
        git: Git {
            repo: git.repo.clone(),
        },
        yonk: std::env::current_exe().context("locating the yonk binary")?,
        main: main.to_string(),
        cut,
    };

    let (mut found, ends_cut) = landings(&repo, &tip, args.since.as_deref())?;
    let mut unversioned = 0;
    if let Some(text) = &args.only_version {
        found.retain(|f| match &f.version {
            Some(version) => version.contains(text.as_str()),
            None => {
                unversioned += 1;
                false
            }
        });
    }
    let rows = recheck_all(&repo, &found);
    let report = Report {
        rows,
        unversioned,
        ends_cut,
    };
    if args.json {
        json_out::print(&json_out::stamp("queue-recheck", report.to_json()));
    } else {
        print!("{}", report.to_text());
    }
    Ok(ExitCode::from(u8::from(report.differs())))
}

/// The landings on the first parents of `tip`, newest first, and whether the
/// walk ended where a shallow history is cut off.
fn landings(repo: &Repo, tip: &str, since: Option<&str>) -> Result<(Vec<Found>, bool)> {
    let mut args: Vec<String> = [
        "rev-list",
        "--first-parent",
        "--no-commit-header",
        "--encoding=UTF-8",
        "--format=%H%x00%P%x00%B%x00",
    ]
    .map(String::from)
    .to_vec();
    let mut range = Vec::new();
    if let Some(since) = since {
        let commit = match since.starts_with('-') {
            true => None,
            false => repo.git.rev_parse(&format!("{since}^{{commit}}"))?,
        };
        let b = since.as_bytes();
        let date = b.len() >= 10
            && b[..10].iter().enumerate().all(|(n, c)| match n {
                4 | 7 => *c == b'-',
                _ => c.is_ascii_digit(),
            });
        match commit {
            Some(commit) => range.push(format!("^{commit}")),
            // Git takes any text for a date, and would quietly list nothing.
            None if date || since.ends_with(" ago") => args.push(format!("--since={since}")),
            None => bail!(
                "--since {since:?} is no commit of this repository and no date \
                 (YYYY-MM-DD, or such as `2 weeks ago`)"
            ),
        }
    }
    args.push(tip.to_string());
    args.extend(range);
    args.push("--".into());
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = repo.git.run(&args)?;
    let mut fields = out.split('\0');
    let mut found = Vec::new();
    let mut last = String::new();
    while let (Some(id), Some(parents), Some(message)) =
        (fields.next(), fields.next(), fields.next())
    {
        let commit = id.trim_start().to_string();
        last.clone_from(&commit);
        let Some(landing) = landing(message) else {
            continue;
        };
        found.push(Found {
            commit,
            parents: parents.split_whitespace().map(str::to_string).collect(),
            landing,
            version: message
                .lines()
                .rev()
                .find_map(|l| l.strip_prefix(VERSION_TRAILER))
                .map(|v| v.trim().to_string()),
        });
    }
    Ok((found, repo.cut.contains(&last)))
}

/// Each landing merged again, several at a time, in the order of `found`.
fn recheck_all(repo: &Repo, found: &[Found]) -> Vec<Row> {
    let next = AtomicUsize::new(0);
    let rows: Mutex<Vec<(usize, Row)>> = Mutex::new(Vec::new());
    let threads = std::thread::available_parallelism()
        .map_or(1, usize::from)
        .min(8)
        .min(found.len());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| loop {
                let n = next.fetch_add(1, Ordering::Relaxed);
                let Some(found) = found.get(n) else { break };
                let row = recheck(repo, found);
                rows.lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .push((n, row));
            });
        }
    });
    let mut rows = rows.into_inner().unwrap_or_else(|e| e.into_inner());
    rows.sort_by_key(|(n, _)| *n);
    rows.into_iter().map(|(_, row)| row).collect()
}

fn recheck(repo: &Repo, found: &Found) -> Row {
    let (pr, method) = match &found.landing {
        Landing::Merge { pr } => (*pr, "merge"),
        Landing::Squash { pr, .. } => (*pr, "squash"),
    };
    let mut row = Row {
        commit: found.commit.clone(),
        pr,
        method,
        version: found.version.clone(),
        status: Status::Same,
        files: Vec::new(),
        line_merge: Vec::new(),
    };
    // Whatever stops it is "can't say", never "same".
    if let Err(e) = compare(repo, found, &mut row) {
        row.status = Status::Unknown(format!("{e:#}"));
        row.files.clear();
        row.line_merge.clear();
    }
    row
}

/// The two commits that the queue merged for this landing.
fn sides(repo: &Repo, found: &Found) -> Result<(String, String)> {
    if repo.cut.contains(&found.commit) {
        bail!("shallow clone: its parents are not here (`git fetch --unshallow`)");
    }
    match (&found.landing, found.parents.as_slice()) {
        (Landing::Merge { .. }, [ours, theirs]) => Ok((ours.clone(), theirs.clone())),
        (Landing::Merge { .. }, _) => bail!("the merge commit doesn't have two parents"),
        (Landing::Squash { pr, head }, [parent]) => {
            if repo.git.rev_parse(head)?.is_none() {
                let why = match repo.cut.is_empty() {
                    true => "",
                    false => " (a shallow clone)",
                };
                bail!(
                    "squash landing whose head is gone: {head} of #{pr} is not in this \
                     repository{why}; `git fetch origin refs/pull/{pr}/head` may bring it"
                );
            }
            let backend = repo.backend();
            let squashed = match backend.squashed_heads(parent, head)? {
                Ok(heads) => heads,
                Err(other) => bail!(
                    "the head of #{other}, squashed into main before, is gone: this merge \
                     can't be built without it"
                ),
            };
            Ok((backend.with_heads(parent, &squashed)?, head.clone()))
        }
        (Landing::Squash { .. }, _) => bail!("the squash commit doesn't have one parent"),
    }
}

fn compare(repo: &Repo, found: &Found, row: &mut Row) -> Result<()> {
    let (ours, theirs) = sides(repo, found)?;
    let bases = repo
        .git
        .run(&["merge-base", "--all", &ours, &theirs])
        .map_err(|_| match repo.cut.is_empty() {
            true => anyhow::anyhow!("the two sides have no common history"),
            false => anyhow::anyhow!("shallow clone: the merge base is not here"),
        })?;
    let mut bases = bases.lines();
    let (Some(base), None) = (bases.next(), bases.next()) else {
        bail!("several merge bases: the merge driver is not told which commits it merges");
    };
    if !repo.cut.is_empty() {
        // The base is only sure if all history down to it is here.
        let not_base = format!("^{base}");
        let between = repo
            .git
            .run(&["rev-list", &ours, &theirs, &not_base, "--"])?;
        if between.lines().any(|c| repo.cut.contains(c)) {
            bail!("shallow clone: history between the merge base and the two sides is missing");
        }
    }

    let backend = repo.backend();
    let (tree, conflicts) = backend.replay(&ours, &theirs)?;
    let landed = format!("{}^{{tree}}", found.commit);
    if conflicts.is_empty() {
        let paths = differing(repo, &tree, &landed)?;
        if !paths.is_empty() {
            row.status = Status::OtherText;
        }
        for path in paths {
            let entities = changed(repo, &path, &tree, &found.commit);
            row.files.push(shows(&tree, &found.commit, path, entities));
        }
    } else {
        row.status = Status::NowConflict;
        for path in conflicts {
            // The entities that both sides changed.
            let ours: BTreeSet<String> = changed(repo, &path, base, &ours).into_iter().collect();
            let both = changed(repo, &path, base, &theirs)
                .into_iter()
                .filter(|e| ours.contains(e))
                .collect();
            row.files.push(shows(&tree, &found.commit, path, both));
        }
    }

    let (lines, clashes) = backend.replay_lines(&ours, &theirs)?;
    for path in differing(repo, &lines, &landed)? {
        if !clashes.contains(&path) {
            let entities = changed(repo, &path, &lines, &found.commit);
            row.line_merge
                .push(shows(&lines, &found.commit, path, entities));
        }
    }
    Ok(())
}

/// The paths whose content or mode differs between two trees.
fn differing(repo: &Repo, a: &str, b: &str) -> Result<Vec<String>> {
    let out = repo.git.run(&[
        "diff-tree",
        "-r",
        "-z",
        "--name-only",
        "--no-renames",
        a,
        b,
        "--",
    ])?;
    Ok(out
        .split('\0')
        .filter(|p| !p.is_empty())
        .map(str::to_string)
        .collect())
}

/// The entities of `path` that differ between two commits or trees. Only for
/// the message: what can't be read has none.
fn changed(repo: &Repo, path: &str, a: &str, b: &str) -> Vec<String> {
    let blob = |at: &str| {
        repo.git
            .run(&["cat-file", "blob", &format!("{at}:{path}")])
            .ok()
    };
    let (a, b) = (blob(a), blob(b));
    let diff = diff_file(
        path,
        a.as_deref().map(str::as_bytes),
        b.as_deref().map(str::as_bytes),
    );
    diff.entities.into_iter().map(|e| e.name).collect()
}

fn shows(tree: &str, commit: &str, path: String, entities: Vec<String>) -> Differs {
    Differs {
        command: format!("git diff {tree} {commit} -- {}", sh_quote(&path)),
        path,
        entities,
    }
}

struct Report {
    rows: Vec<Row>,
    unversioned: usize,
    ends_cut: bool,
}

/// `text` without control characters: paths and names come from the history.
fn clean(text: &str) -> String {
    text.chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect()
}

fn short(commit: &str) -> &str {
    commit.get(..10).unwrap_or(commit)
}

impl Report {
    fn differs(&self) -> bool {
        self.rows
            .iter()
            .any(|r| matches!(r.status, Status::NowConflict | Status::OtherText))
    }

    fn count(&self, name: &str) -> usize {
        self.rows.iter().filter(|r| r.status.name() == name).count()
    }

    fn to_text(&self) -> String {
        let mut out = String::new();
        let head = |row: &Row| {
            format!(
                "#{} {} ({}{})",
                row.pr,
                short(&row.commit),
                row.method,
                row.version
                    .as_ref()
                    .map_or(String::new(), |v| format!(", yonk {}", clean(v)))
            )
        };
        let files = |out: &mut String, files: &[Differs]| {
            for file in files {
                let entities = match file.entities.is_empty() {
                    true => String::new(),
                    false => format!(": {}", clean(&file.entities.join(", "))),
                };
                let _ = writeln!(out, "  {}{entities}", clean(&file.path));
                let _ = writeln!(out, "    {}", clean(&file.command));
            }
        };
        for (status, what) in [
            (Status::NowConflict, "now a conflict"),
            (Status::OtherText, "merges cleanly to another text now"),
        ] {
            for row in self.rows.iter().filter(|r| r.status == status) {
                let _ = writeln!(out, "DIFFERS {}: {what}", head(row));
                files(&mut out, &row.files);
            }
        }
        for row in self.rows.iter().filter(|r| !r.line_merge.is_empty()) {
            let _ = writeln!(
                out,
                "LINES {}: Git's line merge is clean and landed text is another one",
                head(row)
            );
            files(&mut out, &row.line_merge);
        }
        for row in &self.rows {
            if let Status::Unknown(why) = &row.status {
                let _ = writeln!(out, "CAN'T SAY {}: {}", head(row), clean(why));
            }
        }
        let _ = writeln!(
            out,
            "{} landings: {} same, {} now a conflict, {} another text, {} can't say",
            self.rows.len(),
            self.count("same"),
            self.count("now_conflict"),
            self.count("other_text"),
            self.count("cant_say"),
        );
        if self.unversioned > 0 {
            let _ = writeln!(
                out,
                "{} landings have no Yonk-Version line and were left out",
                self.unversioned
            );
        }
        if self.ends_cut {
            let _ = writeln!(
                out,
                "Shallow clone: older landings are not here and were not looked at."
            );
        }
        let _ = writeln!(out, "{NOT_REPEATED}");
        out
    }

    fn to_json(&self) -> Value {
        let files = |files: &[Differs]| -> Vec<Value> {
            files
                .iter()
                .map(|f| json!({"path": f.path, "entities": f.entities, "command": f.command}))
                .collect()
        };
        let landings: Vec<Value> = self
            .rows
            .iter()
            .map(|r| {
                let reason = match &r.status {
                    Status::Unknown(why) => Some(why.as_str()),
                    _ => None,
                };
                json!({
                    "commit": r.commit,
                    "pr": r.pr,
                    "method": r.method,
                    "version": r.version,
                    "status": r.status.name(),
                    "reason": reason,
                    "files": files(&r.files),
                    "line_merge": files(&r.line_merge),
                })
            })
            .collect();
        json!({
            "differs": self.differs(),
            "same": self.count("same"),
            "now_conflict": self.count("now_conflict"),
            "other_text": self.count("other_text"),
            "cant_say": self.count("cant_say"),
            "without_version": self.unversioned,
            "history_cut": self.ends_cut,
            "landings": landings,
        })
    }
}
