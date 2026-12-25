//! A workflow step whose `with:` no longer fits the local action it uses,
//! because the other side changed the action's inputs (bead yonk-1lp83.223).
//!
//! One side renames the input `ver` of `.github/actions/x/action.yml` to
//! `version`, the other adds a step with `uses: ./.github/actions/x` and
//! `with: {ver}` to a workflow. The merge is clean. GitHub runs the step, but
//! only warns about an unexpected input and doesn't enforce `required:`, so
//! the action finds its input `version` empty. Reported, in the workflow:
//!
//! - an input that one side renamed or removed, while the other side started
//!   to pass it: a [`FindingKind::BrokenReference`];
//! - an input that one side added with `required: true` and no `default`,
//!   while the other side added a step without it: a
//!   [`FindingKind::ArityMismatch`].
//!
//! Composite, JavaScript and Docker actions all count. Steps have no name to
//! match them by, so they are counted per job: the side that adds must have
//! more of them than base. Nothing is reported if a step of the same workflow
//! already didn't fit the action on either side, for an action of another
//! repository, or for `args` and `entrypoint`, which a Docker action takes
//! undeclared.
//!
//! Still missed: a step of a composite action that uses another local action;
//! a declared input that was made required; an action file that was moved or
//! switched between `action.yml` and `action.yaml`; a step in a job that a
//! side renamed; a workflow the merge didn't change; and every step of a job
//! that checks out with `repository:`, `ref:` or `path:`, where `./` may hold
//! other code. An `action.yaml` beside an `action.yml` is ignored, as GitHub
//! does.
//!
//! Only workflows directly in `.github/workflows/` count. A line scanner reads
//! the files; whatever it can't read with certainty (a flow map, a template,
//! an expression as `required:`) gives no finding. Before anything is
//! reported, every version of both files must also be YAML that the structural
//! reader (`structured/yaml.rs`) accepts. Names are compared without case. No
//! YAML is read unless a side changed an action and the other side a workflow
//! that names it, and the workflows only if an input was lost or added.

use super::{
    yaml_quoted, yaml_split_key, yaml_uncommented, FileVersions, Finding, FindingKind, MergeSide,
    RepoFiles, BASE, MAX_FILE_BYTES, MERGED,
};
use crate::structured::{yaml, Structured};
use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet, HashSet};

/// A line that is neither blank nor a comment: its column and its text from
/// there, without trailing space.
type Line<'a> = (usize, &'a str);

/// A key of a block map, the rest of its line, and the lines below it.
struct Entry<'l, 'a> {
    key: &'a str,
    value: &'a str,
    body: &'l [Line<'a>],
}

impl Entry<'_, '_> {
    /// The value on the key's own line, without a comment.
    fn inline(&self) -> &str {
        yaml_uncommented(self.value)
    }
}

/// An input that an action declares.
struct Decl<'a> {
    /// The name as written.
    name: &'a str,
    /// Whether it is `required: true` without a `default`.
    required: bool,
    body: Vec<Line<'a>>,
}

/// The inputs of an action by lowercase name.
type Decls<'a> = BTreeMap<String, Decl<'a>>;

/// The lowercase names that one step passes in its `with:`.
type Names = BTreeSet<String>;

/// The steps of one job that use the action.
struct Job<'a> {
    name: &'a str,
    /// Whether `./` may hold other code than this repository's.
    foreign: bool,
    calls: Vec<Names>,
}

/// What one side did to the inputs of an action.
enum Change<'c> {
    /// It renamed or removed this name.
    Lost(&'c str),
    /// It added this input as required.
    Required(&'c str),
}

/// Push a finding onto `out` for each input of a local action that one side
/// changed so that a step added by the other side no longer fits.
pub(super) fn run(files: &[FileVersions], repo: Option<&dyn RepoFiles>, out: &mut Vec<Finding>) {
    for f in files {
        let changed = f.ours != f.base || f.theirs != f.base;
        let Some(dir) = action_dir(f.path).filter(|_| changed) else {
            continue;
        };
        if versions(f).iter().all(|t| !t.is_empty()) && is_small(f) {
            // `None`: something in the file can't be read with certainty.
            let _ = check_action(f, dir, files, repo, out);
        }
    }
}

/// The directory of the action file `path`; `""` is the root.
fn action_dir(path: &str) -> Option<&str> {
    let (dir, name) = path.rsplit_once('/').unwrap_or(("", path));
    matches!(name, "action.yml" | "action.yaml").then_some(dir)
}

fn is_workflow(path: &str) -> bool {
    path.strip_prefix(".github/workflows/").is_some_and(|name| {
        !name.contains('/') && (name.ends_with(".yml") || name.ends_with(".yaml"))
    })
}

fn versions<'a>(f: &FileVersions<'a>) -> [&'a str; 4] {
    [f.base, f.ours, f.theirs, f.merged]
}

fn is_small(f: &FileVersions) -> bool {
    versions(f).iter().all(|t| t.len() <= MAX_FILE_BYTES)
}

/// Check the steps in the other files that use the action `f` in `dir`.
fn check_action(
    f: &FileVersions,
    dir: &str,
    files: &[FileVersions],
    repo: Option<&dyn RepoFiles>,
    out: &mut Vec<Finding>,
) -> Option<()> {
    let uses = format!("./{dir}");
    // The workflows that the other side changed and that name the action.
    let callers = |side: MergeSide| -> Vec<&FileVersions> {
        if versions(f)[side.version()] == f.base {
            return Vec::new();
        }
        let is_caller = |c: &&FileVersions| {
            let adder = versions(c)[side.other().version()];
            is_workflow(c.path)
                && !adder.is_empty()
                && adder != c.base
                && is_small(c)
                && c.merged.contains(&uses)
        };
        files.iter().filter(is_caller).collect()
    };
    let (of_ours, of_theirs) = (callers(MergeSide::Ours), callers(MergeSide::Theirs));
    if of_ours.is_empty() && of_theirs.is_empty() {
        return None;
    }

    let base = contract(f.base)?;
    // A side that left the file as it was has the inputs of base.
    let read = |text| match text == f.base {
        true => Some(None),
        false => contract(text).map(Some),
    };
    let (ours, theirs) = (read(f.ours)?, read(f.theirs)?);
    let ours = ours.as_ref().unwrap_or(&base);
    let theirs = theirs.as_ref().unwrap_or(&base);
    let sides = [
        (MergeSide::Ours, ours, theirs, of_ours),
        (MergeSide::Theirs, theirs, ours, of_theirs),
    ];
    let sides = sides.map(|(side, own, other, callers)| {
        let changes = changes(&base, own);
        (side, own, other, callers, changes)
    });
    let idle =
        |callers: &[&FileVersions], changes: &[Change]| callers.is_empty() || changes.is_empty();
    if sides.iter().all(|(.., c, changes)| idle(c, changes)) {
        return None;
    }

    let merged = contract(f.merged)?;
    // Whether GitHub reads `f` and the strict reader accepts it, once that
    // was asked.
    let mut usable = None;
    for (side, own, other, callers, changes) in &sides {
        if idle(callers, changes) {
            continue;
        }
        let action = Action {
            path: f.path,
            dir,
            side: *side,
            base: &base,
            own,
            other,
            merged: &merged,
        };
        for c in callers {
            let mut found = action.check_caller(c, changes).unwrap_or_default();
            // The strict reader costs a parse, so it runs only when there is
            // something to report.
            if !found.is_empty()
                && *usable.get_or_insert_with(|| {
                    !is_shadowed(f.path, files, repo) && versions(f).into_iter().all(is_readable)
                })
                && (versions(c).into_iter()).all(|t| t.is_empty() || is_readable(t))
            {
                out.append(&mut found);
            }
        }
    }
    Some(())
}

/// Whether `path` is an `action.yaml` beside an `action.yml`, which wins.
fn is_shadowed(path: &str, files: &[FileVersions], repo: Option<&dyn RepoFiles>) -> bool {
    let Some(stem) = path.strip_suffix(".yaml") else {
        return false;
    };
    let wins = format!("{stem}.yml");
    files.iter().any(|f| f.path == wins)
        || repo.is_some_and(|r| r.read(&[wins]).iter().any(Option::is_some))
}

/// What `own` changed in the inputs `base` that can break a step. Lost names
/// come first.
fn changes<'c>(base: &'c Decls, own: &'c Decls) -> Vec<Change<'c>> {
    let lost = base.keys().filter(|n| !own.contains_key(*n));
    let required = (own.iter()).filter(|(n, d)| d.required && !base.contains_key(*n));
    lost.map(|n| Change::Lost(n))
        .chain(required.map(|(n, _)| Change::Required(n)))
        .collect()
}

/// The inputs of one action, seen from the side that changed them.
struct Action<'c, 'a> {
    path: &'c str,
    dir: &'c str,
    side: MergeSide,
    base: &'c Decls<'a>,
    /// Of `side`.
    own: &'c Decls<'a>,
    /// Of the side that adds the step.
    other: &'c Decls<'a>,
    merged: &'c Decls<'a>,
}

impl Action<'_, '_> {
    /// The findings for the steps in `c`, or `None` if they can't be read
    /// or didn't fit before the merge.
    fn check_caller(&self, c: &FileVersions, changes: &[Change]) -> Option<Vec<Finding>> {
        let texts = versions(c);
        let own = jobs(texts[self.side.version()], self.dir)?;
        let adder = jobs(texts[self.side.other().version()], self.dir)?;
        if !all_fit(&own, self.own) || !all_fit(&adder, self.other) {
            return None;
        }
        let base = jobs(texts[BASE], self.dir)?;
        let merged = jobs(texts[MERGED], self.dir)?;

        let mut found = Vec::new();
        for job in &merged {
            let added = named(&adder, job.name);
            let old = named(&base, job.name);
            let kept = named(&own, job.name);
            if job.foreign || [added, old, kept].into_iter().flatten().any(|j| j.foreign) {
                continue;
            }
            let calls = |job: Option<&Job>, is: &dyn Fn(&Names) -> bool| {
                job.map_or(0, |j| j.calls.iter().filter(|c| is(c)).count())
            };
            // Whether the merge has such a step and one side added one.
            let is_new = |is: &dyn Fn(&Names) -> bool| {
                calls(Some(job), is) > 0 && calls(added, is) > calls(old, is)
            };
            let mut lost_input = false;
            for change in changes {
                let (kind, symbol, message) = match *change {
                    Change::Lost(name) => {
                        if self.merged.contains_key(name) || !is_new(&|c| c.contains(name)) {
                            continue;
                        }
                        let Some(decl) = self.other.get(name) else {
                            continue;
                        };
                        lost_input = true;
                        let message = self.lost(decl.name, job.name);
                        (FindingKind::BrokenReference, decl.name, message)
                    }
                    // A renamed required input is one finding, not two.
                    Change::Required(name) => {
                        if lost_input
                            || !self.merged.get(name).is_some_and(|d| d.required)
                            || self.other.contains_key(name)
                            || !is_new(&|_| true)
                            || !is_new(&|c| !c.contains(name))
                        {
                            continue;
                        }
                        let Some(decl) = self.own.get(name) else {
                            continue;
                        };
                        let message = self.required(decl.name, job.name);
                        (FindingKind::ArityMismatch, decl.name, message)
                    }
                };
                found.push(Finding {
                    path: Some(c.path.to_string()),
                    kind,
                    symbol: symbol.to_string(),
                    side: Some(self.side),
                    message,
                });
            }
        }
        Some(found)
    }

    fn lost(&self, name: &str, job: &str) -> String {
        let path = self.path;
        let change = match renamed_to(self.base, self.own) {
            Some(new) => format!("renamed the input `{name}` of `{path}` to `{new}`"),
            None => format!("removed the input `{name}` of `{path}`"),
        };
        format!(
            "{} {change}, but {} added `{name}` to the `with:` of a step of `{job}`, which uses it",
            self.side.name(),
            self.side.other().name(),
        )
    }

    fn required(&self, name: &str, job: &str) -> String {
        format!(
            "{} added the required input `{name}` to `{}`, but {} added a step that uses it to `{job}` without `{name}`",
            self.side.name(),
            self.path,
            self.side.other().name(),
        )
    }
}

fn named<'j, 'a>(jobs: &'j [Job<'a>], name: &str) -> Option<&'j Job<'a>> {
    jobs.iter().find(|j| j.name == name)
}

/// Whether every step passes only declared inputs, and all required ones.
fn all_fit(jobs: &[Job], declared: &Decls) -> bool {
    let fits = |names: &Names| {
        names.iter().all(|n| declared.contains_key(n))
            && (declared.iter()).all(|(n, d)| !d.required || names.contains(n))
    };
    (jobs.iter().filter(|j| !j.foreign)).all(|j| j.calls.iter().all(fits))
}

/// The new name of the one declaration that `after` lost, if it gained
/// exactly one, declared the same way.
fn renamed_to<'a>(before: &Decls, after: &Decls<'a>) -> Option<&'a str> {
    let mut lost = before.iter().filter(|(n, _)| !after.contains_key(*n));
    let mut gained = after.iter().filter(|(n, _)| !before.contains_key(*n));
    let ((_, old), (_, new)) = (lost.next()?, gained.next()?);
    let only = lost.next().is_none() && gained.next().is_none();
    (only && old.body == new.body).then_some(new.name)
}

/// The inputs of the action `text`. `None` if it is not an action, or if they
/// can't be read with certainty.
fn contract(text: &str) -> Option<Decls<'_>> {
    let lines = lines(text)?;
    let doc = entries(&lines)?;
    let runs = doc.iter().find(|e| e.key == "runs")?;
    if !runs.inline().is_empty() || entries(runs.body)?.is_empty() {
        return None;
    }
    let mut found = Decls::new();
    let Some(inputs) = doc.iter().find(|e| e.key == "inputs") else {
        return Some(found);
    };
    for e in map(inputs)? {
        if !is_name(e.key) {
            return None;
        }
        let fields = map(&e)?;
        let required = match fields.iter().find(|f| f.key == "required") {
            None => false,
            Some(f) if !f.body.is_empty() => return None,
            Some(f) => match scalar(f.value)? {
                "true" => true,
                "false" => false,
                _ => return None,
            },
        };
        let decl = Decl {
            name: e.key,
            required: required && !fields.iter().any(|f| f.key == "default"),
            body: e.body.to_vec(),
        };
        if found.insert(e.key.to_ascii_lowercase(), decl).is_some() {
            return None;
        }
    }
    found.retain(|name, _| !is_docker_input(name));
    Some(found)
}

/// Whether a Docker action takes the lowercase input `name` undeclared. Such
/// names are left out of declarations and steps alike.
fn is_docker_input(name: &str) -> bool {
    matches!(name, "args" | "entrypoint")
}

/// The jobs of the workflow `text` with a step that uses the action in `dir`.
/// An empty text is a file that doesn't exist. `None` if they can't be read
/// with certainty.
fn jobs<'a>(text: &'a str, dir: &str) -> Option<Vec<Job<'a>>> {
    let mut found = Vec::new();
    // Without the path in it, the rest of the file doesn't matter.
    if !text.contains(&format!("./{dir}")) {
        return Some(found);
    }
    let lines = lines(text)?;
    let doc = entries(&lines)?;
    for job in map(doc.iter().find(|e| e.key == "jobs")?)? {
        if !is_name(job.key) {
            return None;
        }
        let fields = map(&job)?;
        let Some(list) = fields.iter().find(|e| e.key == "steps") else {
            continue;
        };
        if !list.inline().is_empty() {
            return None;
        }
        let mut read = Job {
            name: job.key,
            foreign: false,
            calls: Vec::new(),
        };
        for step in items(list.body)? {
            let fields = entries(&step)?;
            let field = |key: &str| fields.iter().find(|e| e.key == key);
            let Some(uses) = field("uses") else {
                continue;
            };
            if !uses.body.is_empty() {
                return None;
            }
            let (uses, with) = (scalar(uses.value)?, field("with"));
            if uses.contains("checkout") {
                read.foreign |= with.is_some_and(is_foreign_checkout);
            }
            let local = uses.strip_prefix("./");
            if local.is_some_and(|d| d.strip_suffix('/').unwrap_or(d) == dir) {
                read.calls.push(passed(with)?);
            }
        }
        if !read.calls.is_empty() {
            found.push(read);
        }
    }
    Some(found)
}

/// Whether the `with:` of a checkout may put other code, or none, in `./`.
fn is_foreign_checkout(with: &Entry) -> bool {
    let is_other = |e: &Entry| {
        let other = ["repository", "ref", "path"];
        other.iter().any(|k| e.key.eq_ignore_ascii_case(k))
    };
    map(with).map_or(true, |fields| fields.iter().any(is_other))
}

/// The items of the block list that `lines` are, each without its dash;
/// `None` if they are not one.
fn items<'a>(lines: &[Line<'a>]) -> Option<Vec<Vec<Line<'a>>>> {
    let mut found: Vec<Vec<Line>> = Vec::new();
    let level = lines.first().map_or(0, |(column, _)| *column);
    for &(column, text) in lines {
        if column > level {
            found.last_mut()?.push((column, text));
            continue;
        }
        if column < level || !is_item(text) {
            return None;
        }
        let own = text.strip_prefix('-')?.trim_start_matches(' ');
        // A dash alone: the item starts on the next line.
        let first = (!own.is_empty()).then(|| (column + text.len() - own.len(), own));
        found.push(first.into_iter().collect());
    }
    Some(found)
}

/// The names in the map `with:`.
fn passed(with: Option<&Entry>) -> Option<Names> {
    let mut names = Names::new();
    if let Some(with) = with {
        for e in map(with)? {
            if !is_name(e.key) || !names.insert(e.key.to_ascii_lowercase()) {
                return None;
            }
        }
    }
    names.retain(|name| !is_docker_input(name));
    Some(names)
}

/// The entries of the map that is the value of `entry`: a block map, `{}` or
/// nothing.
fn map<'l, 'a>(entry: &Entry<'l, 'a>) -> Option<Vec<Entry<'l, 'a>>> {
    match entry.inline() {
        "" => entries(entry.body),
        "{}" if entry.body.is_empty() => Some(Vec::new()),
        _ => None,
    }
}

/// Whether `text` is a name GitHub accepts; a templated one is not.
fn is_name(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && (text.chars()).all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
}

/// Whether `text` is in the subset of YAML that the structural merge reads:
/// no anchors, duplicate keys, tabs or conflict markers.
fn is_readable(text: &str) -> bool {
    let text = match text.ends_with('\n') {
        true => Cow::Borrowed(text),
        false => Cow::Owned(format!("{text}\n")),
    };
    matches!(yaml::merge(&text, &text, &text), Structured::Clean(_))
}

fn is_item(text: &str) -> bool {
    text == "-" || text.starts_with("- ")
}

/// The lines of a file, or `None` for a template. A `#` line of a block
/// scalar is dropped too; nothing here reads those.
fn lines(text: &str) -> Option<Vec<Line<'_>>> {
    if text.contains("{%") {
        return None;
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let lines = text.lines().map(|l| {
        let own = l.trim_start_matches(' ');
        (l.len() - own.len(), own.trim_end())
    });
    let mut lines = lines
        .filter(|(_, l)| !l.is_empty() && !l.starts_with('#'))
        .peekable();
    lines.next_if_eq(&(0, "---"));
    Some(lines.collect())
}

/// The entries of the block map that `lines` are; `None` if they are not
/// one, or repeat a key.
fn entries<'l, 'a>(lines: &'l [Line<'a>]) -> Option<Vec<Entry<'l, 'a>>> {
    let mut found = Vec::new();
    let Some(&(level, _)) = lines.first() else {
        return Some(found);
    };
    let mut seen = HashSet::new();
    let mut rest = lines;
    while let Some((&(column, text), after)) = rest.split_first() {
        let (Some(key), value) = yaml_split_key(text) else {
            return None;
        };
        if column != level || is_item(text) || !seen.insert(key) {
            return None;
        }
        // A list may start in the column of its key.
        let below = after
            .iter()
            .take_while(|(c, t)| *c > level || (*c == level && is_item(t)))
            .count();
        let (body, next) = after.split_at(below);
        found.push(Entry { key, value, body });
        rest = next;
    }
    Some(found)
}

/// The text of a scalar on one line, quoted or not; `None` for an escape,
/// an alias, a tag or a flow collection.
fn scalar(text: &str) -> Option<&str> {
    let Some((content, after)) = yaml_quoted(text) else {
        let text = yaml_uncommented(text);
        return (!text.starts_with(|c| "&*!|>{}[]%@`".contains(c))).then_some(text);
    };
    let closed = text.len() >= content.len() + 2;
    let plain = !content.contains(['\\', '\'']);
    (closed && plain && yaml_uncommented(after).is_empty()).then_some(content)
}
