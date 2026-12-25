//! A call of a reusable GitHub workflow that no longer fits it, because the
//! other side changed its inputs or secrets (bead yonk-1lp83.108).
//!
//! One side renames the input `ver` under `on.workflow_call` of `r.yml`, the
//! other adds a job with `uses: ./.github/workflows/r.yml` and `with: {ver}`
//! to another workflow. The merge is clean, but GitHub rejects the calling
//! workflow, so none of its jobs run. Reported, in the file with the call:
//!
//! - an input or secret that one side renamed or removed, while the other
//!   side started to pass it: a [`FindingKind::BrokenReference`];
//! - an input that one side added as required, or made required, while the
//!   other side added a call without it: a [`FindingKind::ArityMismatch`].
//!
//! Nothing is reported if a call in the same file was already broken on
//! either side, for a workflow of another repository, for a secret under
//! `secrets: inherit`, or for a step's `uses:`.
//!
//! Still missed: a new required *secret*; a required input that has a
//! `default` (GitHub's documentation doesn't say that it must be passed); a
//! lost entry of `outputs:`; an input of a new type; a removed
//! `workflow_call` trigger; a `uses:` written in any other way than
//! `./.github/workflows/<file>`; and a call in a file the merge didn't change.
//!
//! Only files directly in `.github/workflows/` count. A line scanner reads
//! them; whatever it can't read with certainty (a flow map, a template, an
//! expression as `required:`) gives no finding. Before anything is reported,
//! every version of both files must also be YAML that the structural reader
//! (`structured/yaml.rs`) accepts. Names are compared without case. The
//! calling files are read only if a side made such a change.

use super::{
    yaml_quoted, yaml_split_key, yaml_uncommented, FileVersions, Finding, FindingKind, MergeSide,
    BASE, MAX_FILE_BYTES, MERGED,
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

/// What a call passes to the workflow.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    Input,
    Secret,
}

impl Kind {
    fn noun(self) -> &'static str {
        match self {
            Self::Input => "input",
            Self::Secret => "secret",
        }
    }

    /// The key of the calling job that passes them.
    fn field(self) -> &'static str {
        match self {
            Self::Input => "with",
            Self::Secret => "secrets",
        }
    }
}

/// An input or secret that a reusable workflow declares.
struct Decl<'a> {
    /// The name as written.
    name: &'a str,
    /// Whether a call must pass it.
    required: bool,
    body: Vec<Line<'a>>,
}

/// Declarations by lowercase name.
type Decls<'a> = BTreeMap<String, Decl<'a>>;

/// What a reusable workflow accepts.
#[derive(Default)]
struct Contract<'a> {
    inputs: Decls<'a>,
    secrets: Decls<'a>,
}

impl<'a> Contract<'a> {
    fn get(&self, kind: Kind) -> &Decls<'a> {
        match kind {
            Kind::Input => &self.inputs,
            Kind::Secret => &self.secrets,
        }
    }

    fn requires_input(&self, name: &str) -> bool {
        self.inputs.get(name).is_some_and(|d| d.required)
    }
}

/// What a call passes in `with:` or `secrets:`.
enum Passed {
    /// `secrets: inherit`.
    Inherit,
    /// Lowercase names.
    Names(BTreeSet<String>),
}

impl Passed {
    /// Whether `name` is passed by name.
    fn names(&self, name: &str) -> bool {
        matches!(self, Self::Names(names) if names.contains(name))
    }

    fn fits(&self, declared: &Decls) -> bool {
        let Self::Names(names) = self else {
            return true;
        };
        names.iter().all(|n| declared.contains_key(n))
            && (declared.iter()).all(|(n, d)| !d.required || names.contains(n))
    }
}

/// A job that calls the reusable workflow.
struct Call<'a> {
    job: &'a str,
    with: Passed,
    secrets: Passed,
}

impl Call<'_> {
    fn get(&self, kind: Kind) -> &Passed {
        match kind {
            Kind::Input => &self.with,
            Kind::Secret => &self.secrets,
        }
    }

    fn fits(&self, contract: &Contract) -> bool {
        self.with.fits(&contract.inputs) && self.secrets.fits(&contract.secrets)
    }
}

/// What one side did to a contract.
enum Change<'c> {
    /// It renamed or removed this name.
    Lost(Kind, &'c str),
    /// It added this input as required, or made it required.
    Required(&'c str),
}

/// Push a finding onto `out` for each input or secret of a reusable workflow
/// that one side changed so that a call added by the other side is rejected.
pub(super) fn run(files: &[FileVersions], out: &mut Vec<Finding>) {
    for f in files {
        let changed = f.ours != f.base || f.theirs != f.base;
        if changed
            && is_workflow(f.path)
            && versions(f).iter().all(|t| !t.is_empty())
            && is_small(f)
            && f.base.contains("workflow_call")
        {
            // `None`: something in the file can't be read with certainty.
            let _ = check_called(f, files, out);
        }
    }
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

/// Check the calls of the reusable workflow `f` in the other files.
fn check_called(f: &FileVersions, files: &[FileVersions], out: &mut Vec<Finding>) -> Option<()> {
    let base = contract(f.base)?;
    // A side that left the file as it was has the contract of base.
    let read = |text| match text == f.base {
        true => Some(None),
        false => contract(text).map(Some),
    };
    let (ours, theirs) = (read(f.ours)?, read(f.theirs)?);
    let ours = ours.as_ref().unwrap_or(&base);
    let theirs = theirs.as_ref().unwrap_or(&base);
    let sides = [
        (MergeSide::Ours, ours, theirs),
        (MergeSide::Theirs, theirs, ours),
    ];
    let sides = sides.map(|(side, own, other)| (side, own, other, changes(&base, own)));
    if sides.iter().all(|(.., changes)| changes.is_empty()) {
        return None;
    }

    let merged = contract(f.merged)?;
    let uses = format!("./{}", f.path);
    // Whether the strict reader accepts `f`, once that was asked.
    let mut readable = None;
    for (side, own, other, changes) in &sides {
        let pair = Pair {
            path: f.path,
            side: *side,
            base: &base,
            own,
            other,
            merged: &merged,
        };
        for c in files {
            let adder = versions(c)[side.other().version()];
            if changes.is_empty()
                || c.path == f.path
                || !is_workflow(c.path)
                || !is_small(c)
                || adder.is_empty()
                || adder == c.base
                || !c.merged.contains(&uses)
            {
                continue;
            }
            let mut found = pair.check_caller(c, &uses, changes).unwrap_or_default();
            // The strict reader costs a parse, so it runs only when there is
            // something to report.
            if !found.is_empty()
                && *readable.get_or_insert_with(|| versions(f).into_iter().all(is_readable))
                && (versions(c).into_iter()).all(|t| t.is_empty() || is_readable(t))
            {
                out.append(&mut found);
            }
        }
    }
    Some(())
}

/// What `own` changed in the contract `base` that can break a call.
fn changes<'c>(base: &'c Contract, own: &'c Contract) -> Vec<Change<'c>> {
    let mut found = Vec::new();
    for kind in [Kind::Input, Kind::Secret] {
        let lost = (base.get(kind).keys()).filter(|n| !own.get(kind).contains_key(*n));
        found.extend(lost.map(|n| Change::Lost(kind, n)));
    }
    let required = (own.inputs.iter()).filter(|(n, d)| d.required && !base.requires_input(n));
    found.extend(required.map(|(n, _)| Change::Required(n)));
    found
}

/// The contracts of one reusable workflow, seen from the side that changed it.
struct Pair<'c, 'a> {
    path: &'c str,
    side: MergeSide,
    base: &'c Contract<'a>,
    /// Of `side`.
    own: &'c Contract<'a>,
    /// Of the side that adds the call.
    other: &'c Contract<'a>,
    merged: &'c Contract<'a>,
}

impl Pair<'_, '_> {
    /// The findings for the calls in `c`, or `None` if they can't be read
    /// or were broken before the merge.
    fn check_caller(
        &self,
        c: &FileVersions,
        uses: &str,
        changes: &[Change],
    ) -> Option<Vec<Finding>> {
        let texts = versions(c);
        let own = calls(texts[self.side.version()], uses)?;
        let adder = calls(texts[self.side.other().version()], uses)?;
        if !own.iter().all(|c| c.fits(self.own)) || !adder.iter().all(|c| c.fits(self.other)) {
            return None;
        }
        let base = calls(texts[BASE], uses)?;
        let merged = calls(texts[MERGED], uses)?;

        let mut found = Vec::new();
        for call in &merged {
            let in_job = |c: &&Call| c.job == call.job;
            let Some(added) = adder.iter().find(in_job) else {
                continue;
            };
            let old = [base.iter().find(in_job), own.iter().find(in_job)];
            let mut lost_input = false;
            for change in changes {
                let (kind, symbol, message) = match *change {
                    Change::Lost(kind, name) => {
                        let passes = |c: &Call| c.get(kind).names(name);
                        if self.merged.get(kind).contains_key(name)
                            || !passes(call)
                            || !passes(added)
                            || old.into_iter().flatten().any(passes)
                        {
                            continue;
                        }
                        let Some(decl) = self.other.get(kind).get(name) else {
                            continue;
                        };
                        lost_input |= kind == Kind::Input;
                        let message = self.lost(kind, decl.name, call.job);
                        (FindingKind::BrokenReference, decl.name, message)
                    }
                    // Lost inputs come first: a renamed required input is
                    // one finding, not two.
                    Change::Required(name) => {
                        if lost_input
                            || !self.merged.requires_input(name)
                            || self.other.requires_input(name)
                            || call.with.names(name)
                            || added.with.names(name)
                            || old.iter().any(Option::is_some)
                        {
                            continue;
                        }
                        let Some(decl) = self.own.inputs.get(name) else {
                            continue;
                        };
                        let new = !self.base.inputs.contains_key(name);
                        let message = self.required(decl.name, new, call.job);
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

    fn lost(&self, kind: Kind, name: &str, job: &str) -> String {
        let (noun, path) = (kind.noun(), self.path);
        let change = match renamed_to(self.base.get(kind), self.own.get(kind)) {
            Some(new) => format!("renamed the {noun} `{name}` of `{path}` to `{new}`"),
            None => format!("removed the {noun} `{name}` of `{path}`"),
        };
        format!(
            "{} {change}, but {} added `{name}` to the `{}:` of `{job}`, which calls it",
            self.side.name(),
            self.side.other().name(),
            kind.field(),
        )
    }

    fn required(&self, name: &str, new: bool, job: &str) -> String {
        let path = self.path;
        let change = if new {
            format!("added the required input `{name}` to `{path}`")
        } else {
            format!("made the input `{name}` of `{path}` required")
        };
        format!(
            "{} {change}, but {} added a call of it to `{job}` without `{name}`",
            self.side.name(),
            self.side.other().name(),
        )
    }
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

/// What the workflow `text` accepts when it is called. `None` if it can't be
/// called, or if that can't be read with certainty.
fn contract(text: &str) -> Option<Contract<'_>> {
    let lines = lines(text)?;
    let doc = entries(&lines)?;
    let on = doc.iter().find(|e| e.key == "on")?;
    let trigger = "workflow_call";
    if !on.inline().is_empty() {
        let called = match on.inline().strip_prefix('[') {
            Some(list) => {
                let mut items = list.strip_suffix(']')?.split(',');
                items.any(|i| scalar(i.trim()) == Some(trigger))
            }
            None => scalar(on.value) == Some(trigger),
        };
        return (called && on.body.is_empty()).then(Contract::default);
    }
    if on.body.first().is_some_and(|(_, l)| is_item(l)) {
        let mut items = on.body.iter().filter_map(|(_, l)| l.strip_prefix("- "));
        let called = items.any(|i| scalar(i.trim_start()) == Some(trigger));
        return called.then(Contract::default);
    }
    let events = entries(on.body)?;
    let call = events.iter().find(|e| e.key == trigger)?;
    let fields = map(call)?;
    let section = |kind, key: &str| match fields.iter().find(|e| e.key == key) {
        Some(e) => decls(e, kind),
        None => Some(Decls::new()),
    };
    Some(Contract {
        inputs: section(Kind::Input, "inputs")?,
        secrets: section(Kind::Secret, "secrets")?,
    })
}

/// The declarations below `inputs:` or `secrets:`.
fn decls<'a>(section: &Entry<'_, 'a>, kind: Kind) -> Option<Decls<'a>> {
    let mut found = Decls::new();
    for e in map(section)? {
        if !is_name(e.key) || !e.inline().is_empty() {
            return None;
        }
        let fields = entries(e.body)?;
        let has = |key: &str| fields.iter().any(|f| f.key == key);
        if kind == Kind::Input && !has("type") {
            return None;
        }
        let required = match fields.iter().find(|f| f.key == "required") {
            None => false,
            Some(f) if !f.body.is_empty() => return None,
            Some(f) => match f.inline() {
                "true" => true,
                "false" => false,
                _ => return None,
            },
        };
        let decl = Decl {
            name: e.key,
            required: required && !(kind == Kind::Input && has("default")),
            body: e.body.to_vec(),
        };
        if found.insert(e.key.to_ascii_lowercase(), decl).is_some() {
            return None;
        }
    }
    Some(found)
}

/// The jobs of the workflow `text` whose own `uses:` is `uses`. An empty text
/// is a file that doesn't exist. `None` if they can't be read with certainty.
fn calls<'a>(text: &'a str, uses: &str) -> Option<Vec<Call<'a>>> {
    let mut found = Vec::new();
    // Without the path in it, the rest of the file doesn't matter.
    if !text.contains(uses) {
        return Some(found);
    }
    let lines = lines(text)?;
    let doc = entries(&lines)?;
    let jobs = doc.iter().find(|e| e.key == "jobs")?;
    for job in map(jobs)? {
        if !is_name(job.key) {
            return None;
        }
        let fields = map(&job)?;
        let field = |key: &str| fields.iter().find(|e| e.key == key);
        let Some(called) = field("uses") else {
            continue;
        };
        if !called.body.is_empty() || scalar(called.value)? != uses {
            continue;
        }
        let secrets = field(Kind::Secret.field());
        let inherit =
            secrets.is_some_and(|e| e.body.is_empty() && scalar(e.value) == Some("inherit"));
        found.push(Call {
            job: job.key,
            with: passed(field(Kind::Input.field()))?,
            secrets: match inherit {
                true => Passed::Inherit,
                false => passed(secrets)?,
            },
        });
    }
    Some(found)
}

/// The names in the map `with:` or `secrets:`.
fn passed(field: Option<&Entry>) -> Option<Passed> {
    let mut names = BTreeSet::new();
    if let Some(field) = field {
        for e in map(field)? {
            if !is_name(e.key) || !names.insert(e.key.to_ascii_lowercase()) {
                return None;
            }
        }
    }
    Some(Passed::Names(names))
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

/// The lines of a workflow, or `None` for a template. A `#` line of a block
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
