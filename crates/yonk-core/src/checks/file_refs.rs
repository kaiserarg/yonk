//! A Dockerfile `COPY` or `ADD`, or a workflow step, that one side added and
//! that names a file the other side moved or deleted (bead yonk-1lp83.50).
//!
//! One side moves `scripts/run.sh`, the other adds `COPY scripts/run.sh /`
//! to the Dockerfile. The two edits don't touch, so the merge is clean, but
//! the image no longer builds, and no unit test sees it. It is reported as a
//! [`FindingKind::BrokenReference`] on the file with the use, with the lost
//! path as the symbol.
//!
//! Uses are read from `Dockerfile` at the repository root (its build context
//! is taken to be the root) and from the files directly in
//! `.github/workflows/`: `uses: ./path`, and a `run:` that is only
//! `bash path`, `sh path` or `./path`, or `python path`, `python3 path` or
//! `node path` with or without plain arguments after it. Line scanners read
//! both; a use they can't read with certainty is [doubtful](Use::certain). A
//! doubtful use is never reported, but still shows that a version already had
//! the use.
//!
//! Still missed in a `run:`: an option before the path (`python -u path`),
//! `bash`, `sh` and `./path` with arguments, `node` with a path that doesn't
//! end in `.js`, `.mjs` or `.cjs` (Node may add the extension), other
//! programs (`python3.12`, `ruby`), a block of more than one line, and a
//! JavaScript file when the merge changed a TypeScript or JSX file of the
//! same name, as a build may create it.
//!
//! An empty text stands for a missing file here, so a file that was emptied,
//! not deleted, looks deleted. Our own version is looked up in the
//! repository before anything is reported; an emptied file of theirs can't
//! be told from a deleted one, as [`RepoFiles`] reads our tree.

use super::{
    is_yaml_block_header, yaml_quoted, yaml_split_key, yaml_uncommented, FileVersions, Finding,
    FindingKind, MergeSide, RepoFiles, BASE, MAX_FILE_BYTES,
};
use crate::structured::{yaml, Structured};
use std::borrow::Cow;
use std::collections::{HashMap, HashSet};

/// The names of an action's metadata file.
const ACTION_FILES: [&str; 2] = ["action.yml", "action.yaml"];

/// The extensions of the files `node` runs, and of those a build may compile
/// to one.
const NODE_EXTENSIONS: [&str; 3] = ["js", "mjs", "cjs"];
const COMPILED_EXTENSIONS: [&str; 5] = ["ts", "tsx", "mts", "cts", "jsx"];

/// What a use names.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Kind {
    File,
    /// The directory of an action, which holds one of [`ACTION_FILES`].
    Action,
}

/// One place that names a path of the repository.
struct Use<'a> {
    kind: Kind,
    path: &'a str,
    /// The line it is on, from 0.
    line: usize,
    /// That line, without what YAML or a line continuation puts around it.
    text: &'a str,
    /// Whether it surely reads the path from this repository.
    certain: bool,
}

/// A finding that only the repository's unchanged files can still refute.
struct Pending {
    finding: Finding,
    /// Paths that must not exist.
    absent: Vec<String>,
}

/// Push a finding onto `out` for each use one side added of a file the other
/// side moved or deleted.
pub(super) fn run(files: &[FileVersions], repo: Option<&dyn RepoFiles>, out: &mut Vec<Finding>) {
    let gone: HashMap<&str, (&FileVersions, MergeSide)> = files
        .iter()
        .filter_map(|f| Some((f.path, (f, remover(f)?))))
        .collect();
    if gone.is_empty() {
        return;
    }
    let users: Vec<&FileVersions> = files
        .iter()
        .filter(|f| f.path == "Dockerfile" || is_workflow(f.path))
        .filter(|f| versions(f).iter().all(|t| t.len() <= MAX_FILE_BYTES))
        .collect();
    let mut pending = Vec::new();
    for f in &users {
        if !f.merged.is_empty() && (f.ours != f.base || f.theirs != f.base) {
            check_file(f, &users, &gone, files, &mut pending);
        }
    }
    if let Some(repo) = repo.filter(|_| pending.iter().any(|p| !p.absent.is_empty())) {
        let wanted: Vec<String> = pending.iter().flat_map(|p| p.absent.clone()).collect();
        let mut read = repo.read(&wanted).into_iter();
        pending.retain(|p| {
            let found = read.by_ref().take(p.absent.len());
            found.filter(Option::is_some).count() == 0
        });
    }
    out.extend(pending.into_iter().map(|p| p.finding));
}

fn check_file(
    f: &FileVersions,
    users: &[&FileVersions],
    gone: &HashMap<&str, (&FileVersions, MergeSide)>,
    files: &[FileVersions],
    pending: &mut Vec<Pending>,
) {
    let Some(uses) = uses(f.path, f.merged) else {
        return;
    };
    let mut readable = None;
    let mut seen = HashSet::new();
    for u in uses.iter().filter(|u| u.certain) {
        let lost = match u.kind {
            Kind::File => gone.get(u.path),
            Kind::Action => ACTION_FILES
                .iter()
                .find_map(|name| gone.get(format!("{}/{name}", u.path).as_str())),
        };
        let Some(&(lost, side)) = lost else { continue };
        if !seen.insert((u.kind, u.path)) || !is_new(f, users, u, side) || is_left(files, u.path) {
            continue;
        }
        let new = moved_to(files, lost, side).and_then(|new| match u.kind {
            Kind::File => Some(new),
            Kind::Action => {
                let (dir, name) = new.rsplit_once('/')?;
                ACTION_FILES.contains(&name).then_some(dir)
            }
        });
        if new.is_none() && is_ignored(files, lost.path, side) {
            continue;
        }
        if is_workflow(f.path) && may_be_compiled(files, u.path) {
            continue;
        }
        // The strict readers cost more, so they run only for a file with
        // something to report.
        if !*readable.get_or_insert_with(|| versions(f).iter().all(|t| is_readable(f.path, t))) {
            return;
        }
        let change = match new {
            Some(new) => format!("moved `{}` to `{new}`", u.path),
            None => format!("deleted `{}`", u.path),
        };
        let mut absent = Vec::new();
        if side == MergeSide::Ours {
            absent.push(lost.path.to_string());
        }
        if u.kind == Kind::Action {
            absent.extend(
                (ACTION_FILES.iter().chain(&["Dockerfile"]))
                    .map(|name| format!("{}/{name}", u.path))
                    .filter(|p| !files.iter().any(|f| f.path == p)),
            );
        }
        pending.push(Pending {
            finding: Finding {
                path: Some(f.path.to_string()),
                kind: FindingKind::BrokenReference,
                symbol: u.path.to_string(),
                side: Some(side),
                message: format!(
                    "{} {change}, but {} added `{}` (line {})",
                    side.name(),
                    side.other().name(),
                    u.text,
                    u.line + 1
                ),
            },
            absent,
        });
    }
}

/// The side that deleted `f`, if exactly one did and the merge followed it.
fn remover(f: &FileVersions) -> Option<MergeSide> {
    if f.base.is_empty() || !f.merged.is_empty() {
        return None;
    }
    match (f.ours.is_empty(), f.theirs.is_empty()) {
        (true, false) => Some(MergeSide::Ours),
        (false, true) => Some(MergeSide::Theirs),
        _ => None,
    }
}

fn versions<'a>(f: &FileVersions<'a>) -> [&'a str; 4] {
    [f.base, f.ours, f.theirs, f.merged]
}

fn is_workflow(path: &str) -> bool {
    path.strip_prefix(".github/workflows/").is_some_and(|name| {
        !name.contains('/') && (name.ends_with(".yml") || name.ends_with(".yaml"))
    })
}

/// Whether the other side than `remover` added the use `u` to `f`, and the
/// remover's version has no such use left. The counts over all `users` keep
/// quiet about a use that only moved to another file, and those of the lines
/// with the path about one that was there in another form.
fn is_new(f: &FileVersions, users: &[&FileVersions], u: &Use, remover: MergeSide) -> bool {
    let (removed, added) = (remover.version(), remover.other().version());
    let grew = |count: &dyn Fn(&FileVersions, usize) -> usize| {
        let total = |v| users.iter().map(|f| count(f, v)).sum::<usize>();
        count(f, added) > count(f, BASE) && total(added) > total(BASE)
    };
    let lines = |f: &FileVersions, v: usize| mentions(versions(f)[v], u.path).count();
    let same = |f: &FileVersions, v: usize| {
        if lines(f, v) == 0 {
            return 0;
        }
        match uses(f.path, versions(f)[v]) {
            Some(uses) => (uses.iter())
                .filter(|o| (o.kind, o.path) == (u.kind, u.path))
                .count(),
            None => lines(f, v),
        }
    };
    grew(&lines) && grew(&same) && users.iter().all(|f| same(f, removed) == 0)
}

/// The numbers and texts of the lines of `text` that hold `path`, without
/// comments.
fn mentions<'t>(text: &'t str, path: &'t str) -> impl Iterator<Item = (usize, &'t str)> {
    text.lines()
        .enumerate()
        .filter(move |(_, l)| l.contains(path) && !l.trim_start().starts_with('#'))
}

/// Whether the merge has something at `path` after all: files below it, or a
/// link in place of a directory above it.
fn is_left(files: &[FileVersions], path: &str) -> bool {
    let below = |path: &str, dir: &str| {
        path.strip_prefix(dir)
            .is_some_and(|rest| rest.starts_with('/'))
    };
    files
        .iter()
        .any(|f| !f.merged.is_empty() && (below(f.path, path) || below(path, f.path)))
}

/// Whether `side` also changed a `.gitignore` that applies to `path`: it may
/// have stopped tracking a file that a build creates.
fn is_ignored(files: &[FileVersions], path: &str, side: MergeSide) -> bool {
    files.iter().any(|f| {
        f.path
            .strip_suffix(".gitignore")
            .is_some_and(|dir| (dir.is_empty() || dir.ends_with('/')) && path.starts_with(dir))
            && versions(f)[side.version()] != f.base
    })
}

/// The file name of `path` without its extension, and the extension.
fn stem_and_extension(path: &str) -> Option<(&str, &str)> {
    let name = path.rsplit_once('/').map_or(path, |(_, name)| name);
    name.rsplit_once('.')
}

/// Whether `path` is a JavaScript file that a build may create from one of
/// the merge's `files`: one with the same name, in any directory.
fn may_be_compiled(files: &[FileVersions], path: &str) -> bool {
    let Some((stem, _)) = stem_and_extension(path).filter(|(_, e)| NODE_EXTENSIONS.contains(e))
    else {
        return false;
    };
    files.iter().any(|f| {
        !f.merged.is_empty()
            && stem_and_extension(f.path)
                .is_some_and(|(s, e)| s == stem && COMPILED_EXTENSIONS.contains(&e))
    })
}

/// Where `side` moved `lost`: its new file with the same text, or else the
/// one that shares the most lines, at least half of the larger file (Git's
/// own threshold). Between equals the one with the same file name.
fn moved_to<'a>(
    files: &[FileVersions<'a>],
    lost: &FileVersions,
    side: MergeSide,
) -> Option<&'a str> {
    let old = lost.base;
    let mut lines: HashMap<&str, usize> = HashMap::new();
    if old.len() <= MAX_FILE_BYTES {
        for line in old.split_inclusive('\n') {
            *lines.entry(line).or_default() += 1;
        }
    }
    let score = |new: &str| {
        if new == old {
            return Some(usize::MAX);
        }
        let larger = new.len().max(old.len());
        if larger > MAX_FILE_BYTES {
            return None;
        }
        let mut left = lines.clone();
        let mut shared = 0;
        for line in new.split_inclusive('\n') {
            if let Some(n) = left.get_mut(line).filter(|n| **n > 0) {
                *n -= 1;
                shared += line.len();
            }
        }
        (shared * 2 >= larger).then(|| shared * 1000 / larger)
    };
    let name = |path: &str| path.rsplit('/').next().map(str::to_string);
    let mut scored: Vec<_> = files
        .iter()
        .filter(|f| f.base.is_empty() && !f.merged.is_empty())
        .filter_map(|f| {
            let new = Some(versions(f)[side.version()]).filter(|t| !t.is_empty())?;
            Some(((score(new)?, name(f.path) == name(lost.path)), f.path))
        })
        .collect();
    scored.sort_unstable();
    let (best, path) = scored.pop()?;
    let tied = scored.last().is_some_and(|(next, _)| *next == best);
    (!tied).then_some(path)
}

/// Whether a workflow is in the subset of YAML that the structural merge
/// reads: no anchors, duplicate keys, tabs or conflict markers. The scanner
/// of a Dockerfile is strict already.
fn is_readable(path: &str, text: &str) -> bool {
    if text.is_empty() || !is_workflow(path) {
        return uses(path, text).is_some();
    }
    let text = match text.ends_with('\n') {
        true => Cow::Borrowed(text),
        false => Cow::Owned(format!("{text}\n")),
    };
    uses(path, &text).is_some() && matches!(yaml::merge(&text, &text, &text), Structured::Clean(_))
}

/// The uses in the Dockerfile or workflow `path`, or `None` if it can't be
/// read with certainty.
fn uses<'a>(path: &str, text: &'a str) -> Option<Vec<Use<'a>>> {
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    if is_workflow(path) {
        workflow_uses(text)
    } else {
        dockerfile_uses(text)
    }
}

/// `text` as the path of a file in the repository, or `None` if a shell,
/// Docker or GitHub could read it as anything but a plain path. What is left
/// is only compared with the paths of real files, so `/a`, `a/` and `../a`
/// need no care.
fn plain_path(text: &str) -> Option<&str> {
    let path = text.strip_prefix("./").unwrap_or(text);
    let plain = |c: char| c.is_ascii_alphanumeric() || "._-/+".contains(c);
    (!path.is_empty() && path.chars().all(plain)).then_some(path)
}

/// The sources of each `COPY` and `ADD` from the build context.
fn dockerfile_uses(text: &str) -> Option<Vec<Use<'_>>> {
    let mut uses = Vec::new();
    // The lines of the instruction so far, without their `\`.
    let mut parts: Vec<(usize, &str)> = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let line = line.trim();
        if let Some(comment) = line.strip_prefix('#') {
            let directive = comment.trim_start().get(.."escape".len());
            if directive.is_some_and(|d| d.eq_ignore_ascii_case("escape")) {
                return None; // another continuation character
            }
            continue;
        }
        if line.contains("<<") {
            return None; // a heredoc, or a conflict marker
        }
        if line.is_empty() {
            continue; // Docker skips these inside an instruction too
        }
        let continued = line.strip_suffix('\\');
        parts.push((number, continued.unwrap_or(line).trim()));
        if continued.is_none() {
            instruction_uses(&parts, &mut uses);
            parts.clear();
        }
    }
    instruction_uses(&parts, &mut uses);
    Some(uses)
}

fn instruction_uses<'a>(parts: &[(usize, &'a str)], uses: &mut Vec<Use<'a>>) {
    let text = parts.iter().map(|p| p.1).collect::<Vec<_>>().join(" ");
    let Some((name, mut rest)) = text.split_once(char::is_whitespace) else {
        return;
    };
    if !["COPY", "ADD"].iter().any(|i| name.eq_ignore_ascii_case(i)) {
        return;
    }
    rest = rest.trim_start();
    while rest.starts_with("--") {
        let (flag, after) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
        if flag.starts_with("--from") {
            return; // another stage or image
        }
        rest = after.trim_start();
    }
    let args: Vec<String> = if rest.starts_with('[') {
        serde_json::from_str(rest).unwrap_or_default()
    } else {
        rest.split_whitespace().map(str::to_string).collect()
    };
    let Some((_, sources)) = args.split_last() else {
        return;
    };
    for source in sources {
        // The line that has the source as a word of its own.
        let found = parts.iter().find_map(|&(line, text)| {
            let word = text
                .split(|c: char| c.is_whitespace() || "[],\"".contains(c))
                .find(|w| w == source)?;
            Some((line, text, plain_path(word)?))
        });
        if let Some((line, text, path)) = found {
            uses.push(Use {
                kind: Kind::File,
                path,
                line,
                text,
                certain: true,
            });
        }
    }
}

/// A line of a workflow that is not blank, a comment or in a block scalar.
struct Entry<'a> {
    line: usize,
    /// The column of the `-`, if it starts a list item.
    dash: Option<usize>,
    /// The column of what follows the `-`.
    column: usize,
    /// The line from `column`.
    text: &'a str,
    key: Option<&'a str>,
    value: &'a str,
    /// The lines of the block scalar it starts that are not blank.
    block: Option<Vec<(usize, &'a str)>>,
    /// Whether its value goes on, on the next line.
    continued: bool,
}

impl<'a> Entry<'a> {
    /// The column its line starts at.
    fn start(&self) -> usize {
        self.dash.unwrap_or(self.column)
    }

    /// Whether it is a key with nothing but nested lines as its value.
    fn is_parent(&self) -> bool {
        self.block.is_none() && yaml_uncommented(self.value).is_empty()
    }

    /// Its value, if that is on one line, with the number and text of the
    /// line.
    fn scalar(&self) -> Option<(&'a str, usize, &'a str)> {
        if let Some(block) = &self.block {
            let [(line, text)] = block[..] else {
                return None;
            };
            return Some((text, line, text));
        }
        let value = match yaml_quoted(self.value) {
            Some((value, after)) if yaml_uncommented(after).is_empty() => value,
            Some(_) => return None,
            None => yaml_uncommented(self.value),
        };
        (!self.continued).then_some((value, self.line, self.text))
    }

    fn is(&self, key: &str) -> bool {
        self.key == Some(key)
    }
}

fn entries(text: &str) -> Vec<Entry<'_>> {
    let mut entries: Vec<Entry> = Vec::new();
    for (line, full) in text.lines().enumerate() {
        let mut text = full.trim_start_matches(' ').trim_end();
        let mut column = full.len() - full.trim_start_matches(' ').len();
        if text.is_empty() {
            continue;
        }
        if let Some(last) = entries.last_mut() {
            let owner = if last.key.is_some() {
                last.column
            } else {
                last.start()
            };
            match &mut last.block {
                Some(block) if column > owner => {
                    block.push((line, text));
                    continue;
                }
                Some(_) => {}
                None if text.starts_with('#') => {}
                None => last.continued = column > owner && !yaml_uncommented(last.value).is_empty(),
            }
        }
        if text.starts_with('#') {
            continue;
        }
        let mut dash = None;
        if let Some(item) = text.strip_prefix('-') {
            if item.is_empty() || item.starts_with(' ') {
                let item = item.trim_start_matches(' ');
                dash = Some(column);
                column += text.len() - item.len();
                text = item;
            }
        }
        let (key, value) = yaml_split_key(text);
        entries.push(Entry {
            line,
            dash,
            column,
            text,
            key,
            value,
            block: is_yaml_block_header(value).then(Vec::new),
            continued: false,
        });
    }
    entries
}

/// The `uses: ./path` and the script calls of each job.
fn workflow_uses(text: &str) -> Option<Vec<Use<'_>>> {
    if text.contains("{%") {
        return None; // a template: a step may be conditional
    }
    let entries = entries(text);
    let mut uses = Vec::new();
    let start = entries
        .iter()
        .position(|e| e.start() == 0 && e.is("jobs") && e.is_parent());
    let Some((head, jobs)) = start.and_then(|i| entries.split_at_checked(i + 1)) else {
        return Some(uses);
    };
    let end = jobs.iter().position(|e| e.start() == 0);
    let (jobs, tail) = jobs.split_at(end.unwrap_or(jobs.len()));
    let level = jobs.first().map_or(0, Entry::start);
    if jobs.iter().any(|e| e.start() < level) {
        return None;
    }
    let mut runs_elsewhere = head.iter().chain(tail).any(sets_run_defaults);
    let mut runs = Vec::new();
    let mut jobs = jobs.chunk_by(|_, next| next.start() > level).peekable();
    while let Some(job) = jobs.next() {
        let end = jobs.peek().and_then(|next| next.first()).map(|e| e.line);
        let (outside, steps) = split_job(job);
        runs_elsewhere |= outside.iter().any(|e| sets_run_defaults(e));
        let column = outside.get(1).map(|e| e.column);
        for e in outside.iter().skip(1) {
            if e.is("uses") && Some(e.column) == column && e.dash.is_none() {
                uses.extend(local_use(e, Kind::File));
            }
        }
        let (mut step_uses, mut step_runs) = (Vec::new(), Vec::new());
        let mut certain = true;
        for step in &steps {
            certain &= !checks_out_elsewhere(step);
            step_uses.extend(own(step, "uses").and_then(|e| local_use(e, Kind::Action)));
            step_runs.extend(script_call(step));
        }
        let own_lines: HashSet<(usize, &str)> = (step_uses.iter().chain(&step_runs))
            .map(|u| (u.line, u.path))
            .collect();
        let first = job.first().map_or(0, |e| e.line);
        for u in step_uses.iter_mut().chain(&mut step_runs) {
            // Another line with the path may create the file, or test for it.
            u.certain &= certain
                && mentions(text, u.path)
                    .skip_while(|(n, _)| *n < first)
                    .take_while(|(n, _)| !end.is_some_and(|end| *n >= end))
                    .all(|(n, line)| own_lines.contains(&(n, u.path)) || is_chmod(line));
        }
        uses.append(&mut step_uses);
        runs.append(&mut step_runs);
    }
    for u in &mut runs {
        u.certain &= !runs_elsewhere;
    }
    uses.append(&mut runs);
    uses.sort_by_key(|u| u.line);
    Some(uses)
}

/// The entries of a job that are not in its steps, and each step's.
fn split_job<'j, 'a>(job: &'j [Entry<'a>]) -> (Vec<&'j Entry<'a>>, Vec<&'j [Entry<'a>]>) {
    let column = job.get(1).map_or(0, |e| e.column);
    let steps = job
        .iter()
        .skip(1)
        .position(|e| e.dash.is_none() && e.column == column && e.is("steps") && e.is_parent());
    let Some((before, rest)) = steps.and_then(|i| job.split_at_checked(i + 2)) else {
        return (job.iter().collect(), Vec::new());
    };
    let end = rest
        .iter()
        .position(|e| e.start() < column || (e.dash.is_none() && e.column == column));
    let (steps, after) = rest.split_at(end.unwrap_or(rest.len()));
    let outside = before.iter().chain(after).collect();
    let Some(dash) = steps.first().and_then(|e| e.dash) else {
        return (outside, Vec::new());
    };
    let steps = steps.chunk_by(|_, next| next.dash != Some(dash)).collect();
    (outside, steps)
}

/// The entry of the step's own key `key`, not one nested in `with:`.
fn own<'s, 'a>(step: &'s [Entry<'a>], key: &str) -> Option<&'s Entry<'a>> {
    let column = step.iter().find(|e| e.key.is_some())?.column;
    step.iter().find(|e| e.column == column && e.is(key))
}

/// Whether an entry outside the steps may change where or how a `run:` runs.
fn sets_run_defaults(e: &Entry) -> bool {
    e.text.contains("working-directory") || (e.is("shell") && !is_posix_shell(e))
}

fn is_posix_shell(e: &Entry) -> bool {
    e.scalar().is_some_and(|(v, ..)| matches!(v, "bash" | "sh"))
}

/// Whether the step checks out another repository or commit, or into another
/// directory.
fn checks_out_elsewhere(step: &[Entry]) -> bool {
    own(step, "uses").is_some_and(|e| e.value.contains("checkout"))
        && (own(step, "with").is_some_and(|e| !e.is_parent())
            || step
                .iter()
                .any(|e| matches!(e.key, Some("repository" | "path" | "ref"))))
}

/// Whether the line only makes a file executable.
fn is_chmod(line: &str) -> bool {
    let line = line.trim();
    let line = line.strip_prefix("- ").unwrap_or(line).trim_start();
    let line = line.strip_prefix("run:").unwrap_or(line).trim_start();
    line.starts_with("chmod ") && !line.contains(['&', ';', '|', '>'])
}

/// The `uses: ./path` in `e`.
fn local_use<'a>(e: &Entry<'a>, kind: Kind) -> Option<Use<'a>> {
    let (value, line, text) = e.scalar()?;
    Some(Use {
        kind,
        path: plain_path(value.strip_prefix("./")?)?,
        line,
        text,
        certain: true,
    })
}

/// Whether a shell passes `word` on as it is.
fn is_plain_argument(word: &str) -> bool {
    word.chars()
        .all(|c| c.is_ascii_alphanumeric() || "._-/+=,".contains(c))
}

/// The script that is all the step runs.
fn script_call<'a>(step: &[Entry<'a>]) -> Option<Use<'a>> {
    let (value, line, text) = own(step, "run")?.scalar()?;
    let mut words = value.split_ascii_whitespace();
    let (program, script) = (words.next()?, words.next());
    let script = match (program, script) {
        ("bash" | "sh", Some(script)) if words.next().is_none() => script,
        ("python" | "python3", Some(script))
            if !script.starts_with('-') && words.all(is_plain_argument) =>
        {
            script
        }
        // Node looks for `path.js` too, so a path without it is unclear.
        ("node", Some(script))
            if !script.starts_with('-')
                && stem_and_extension(script)
                    .is_some_and(|(_, e)| NODE_EXTENSIONS.contains(&e))
                && words.all(is_plain_argument) =>
        {
            script
        }
        (script, None) if script.starts_with("./") => script,
        _ => return None,
    };
    Some(Use {
        kind: Kind::File,
        path: plain_path(script)?,
        line,
        text,
        certain: own(step, "working-directory").is_none()
            && !own(step, "shell").is_some_and(|e| !is_posix_shell(e)),
    })
}
