//! A call of a reusable GitHub workflow that no longer fits it, because the
//! other side changed its inputs, secrets or outputs (beads yonk-1lp83.108
//! and yonk-1lp83.379).
//!
//! One side renames the input `ver` under `on.workflow_call` of `r.yml`, the
//! other adds a job with `uses: ./.github/workflows/r.yml` and `with: {ver}`
//! to another workflow. The merge is clean, but GitHub rejects the calling
//! workflow, so none of its jobs run. Reported, in the file with the call:
//!
//! - an input or secret that one side renamed or removed, while the other
//!   side started to pass it: a [`FindingKind::BrokenReference`];
//! - an input or secret that one side added as required, or made required,
//!   while the other side added a call without it: a
//!   [`FindingKind::ArityMismatch`];
//! - an output that one side renamed or removed, while the other side added
//!   `${{ needs.r.outputs.ver }}` to a job that needs the calling job `r`: a
//!   [`FindingKind::BrokenReference`], once per output and reading job. GitHub
//!   runs that workflow, with an empty string as the value.
//!
//! Nothing is reported if a call in the same file was already broken on
//! either side, for a workflow of another repository, for a secret under
//! `secrets: inherit`, or for a step's `uses:`. Nor is a lost output if the
//! side that lost it still mentions it in the calling file, even in a comment.
//!
//! Still missed: a required input that has a `default` (GitHub's
//! documentation doesn't say that it must be passed); an input of a new type;
//! a removed `workflow_call` trigger; a `uses:` written in any other way than
//! `./.github/workflows/<file>`; and a call in a file the merge didn't change.
//! Of the outputs: a read as `needs['r']`, `outputs['ver']` or
//! `toJSON(needs)`; one in an expression over several lines, or after what may
//! start a comment in a script (`#`, `//`, `/*`, `<#`, `<!--`); one in a job
//! that already read the output in base; and any output of a workflow whose
//! `outputs:` can't be read with certainty.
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

/// An input, secret or output that a reusable workflow declares.
struct Decl<'a> {
    /// The name as written.
    name: &'a str,
    /// Whether a call must pass it; never for an output.
    required: bool,
    body: Vec<Line<'a>>,
}

/// Declarations by lowercase name.
type Decls<'a> = BTreeMap<String, Decl<'a>>;

/// What a reusable workflow accepts and returns.
struct Contract<'a> {
    inputs: Decls<'a>,
    secrets: Decls<'a>,
    /// `None` if they can't be read with certainty.
    outputs: Option<Decls<'a>>,
}

impl Default for Contract<'_> {
    /// A trigger that declares nothing.
    fn default() -> Self {
        Self {
            inputs: Decls::new(),
            secrets: Decls::new(),
            outputs: Some(Decls::new()),
        }
    }
}

impl<'a> Contract<'a> {
    fn get(&self, kind: Kind) -> &Decls<'a> {
        match kind {
            Kind::Input => &self.inputs,
            Kind::Secret => &self.secrets,
        }
    }

    fn requires(&self, kind: Kind, name: &str) -> bool {
        self.get(kind).get(name).is_some_and(|d| d.required)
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

    /// Whether `name` is certainly not passed; `inherit` may pass it.
    fn lacks(&self, name: &str) -> bool {
        matches!(self, Self::Names(names) if !names.contains(name))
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
    /// It added this name as required, or made it required.
    Required(Kind, &'c str),
    /// It renamed or removed this output.
    LostOutput(&'c str),
}

/// Push a finding onto `out` for each input, secret or output of a reusable
/// workflow that one side changed so that a use added by the other side breaks.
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
    for kind in [Kind::Input, Kind::Secret] {
        let required =
            (own.get(kind).iter()).filter(|(n, d)| d.required && !base.requires(kind, n));
        found.extend(required.map(|(n, _)| Change::Required(kind, n)));
    }
    if let (Some(before), Some(after)) = (&base.outputs, &own.outputs) {
        let lost = before.keys().filter(|n| !after.contains_key(*n));
        found.extend(lost.map(|n| Change::LostOutput(n)));
    }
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
            // The kinds with a lost name that is reported for this call.
            let mut lost = Vec::new();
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
                        lost.push(kind);
                        let message = self.lost(kind, decl.name, call.job);
                        (FindingKind::BrokenReference, decl.name, message)
                    }
                    // Lost names come first: a renamed required input is
                    // one finding, not two.
                    Change::Required(kind, name) => {
                        if lost.contains(&kind)
                            || !self.merged.requires(kind, name)
                            || self.other.requires(kind, name)
                            || !call.get(kind).lacks(name)
                            || !added.get(kind).lacks(name)
                            || old.iter().any(Option::is_some)
                        {
                            continue;
                        }
                        let Some(decl) = self.own.get(kind).get(name) else {
                            continue;
                        };
                        let new = !self.base.get(kind).contains_key(name);
                        let message = self.required(kind, decl.name, new, call.job);
                        (FindingKind::ArityMismatch, decl.name, message)
                    }
                    Change::LostOutput(_) => continue,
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
        let outputs = changes.iter().filter_map(|change| match *change {
            Change::LostOutput(name) => Some(name),
            _ => None,
        });
        let outputs: Vec<&str> = outputs.collect();
        if !outputs.is_empty() {
            let lost = self.lost_outputs(c, &outputs, &adder, &merged);
            found.extend(lost.unwrap_or_default());
        }
        Some(found)
    }

    /// The findings for reads of the outputs `lost` that the other side added
    /// to `c`, whose calls there and in the merge are `adder` and `merged`.
    fn lost_outputs(
        &self,
        c: &FileVersions,
        lost: &[&str],
        adder: &[Call],
        merged: &[Call],
    ) -> Option<Vec<Finding>> {
        let (before, after) = (self.other.outputs.as_ref()?, self.merged.outputs.as_ref()?);
        let texts = versions(c);
        let base_lines = lines(texts[BASE])?;
        let adder_lines = lines(texts[self.side.other().version()])?;
        let merged_lines = lines(texts[MERGED])?;
        let base_jobs = match base_lines.is_empty() {
            true => Vec::new(), // a new file
            false => jobs(&base_lines)?,
        };
        let (adder_jobs, merged_jobs) = (jobs(&adder_lines)?, jobs(&merged_lines)?);
        let own = texts[self.side.version()].to_ascii_lowercase();

        let mut found = Vec::new();
        for call in merged {
            if !adder.iter().any(|a| a.job == call.job) {
                continue;
            }
            let id = call.job.to_ascii_lowercase();
            for name in lost.iter().filter(|n| !after.contains_key(**n)) {
                let Some(decl) = before.get(*name) else {
                    continue;
                };
                // The side that lost the output was broken already.
                if mentions(&own, &id, name) {
                    continue;
                }
                let read = format!("needs.{id}.outputs.{name}");
                let reads = |job: &Entry| needs(job, &id) && has_read(job, &read);
                for job in merged_jobs.iter().filter(|j| reads(j)) {
                    let same = |j: &&Entry| j.key.eq_ignore_ascii_case(job.key);
                    let old = base_jobs.iter().find(same).is_some_and(|j| {
                        let mut lines = j.body.iter().map(|(_, l)| *l).chain([j.value]);
                        lines.any(|l| mentions(&l.to_ascii_lowercase(), &id, name))
                    });
                    if old || !adder_jobs.iter().find(same).is_some_and(reads) {
                        continue;
                    }
                    found.push(Finding {
                        path: Some(c.path.to_string()),
                        kind: FindingKind::BrokenReference,
                        symbol: decl.name.to_string(),
                        side: Some(self.side),
                        message: self.lost_output(decl.name, call.job, job.key),
                    });
                }
            }
        }
        Some(found)
    }

    fn lost_output(&self, name: &str, call: &str, job: &str) -> String {
        let path = self.path;
        let (before, after) = (self.base.outputs.as_ref(), self.own.outputs.as_ref());
        let change = match before.zip(after).and_then(|(b, a)| renamed_to(b, a)) {
            Some(new) => format!("renamed the output `{name}` of `{path}` to `{new}`"),
            None => format!("removed the output `{name}` of `{path}`"),
        };
        format!(
            "{} {change}, but {} added `needs.{call}.outputs.{name}` to `{job}`, where `{call}` calls it",
            self.side.name(),
            self.side.other().name(),
        )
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

    fn required(&self, kind: Kind, name: &str, new: bool, job: &str) -> String {
        let (noun, path) = (kind.noun(), self.path);
        let change = if new {
            format!("added the required {noun} `{name}` to `{path}`")
        } else {
            format!("made the {noun} `{name}` of `{path}` required")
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

/// What the workflow `text` accepts and returns when it is called. `None` if
/// it can't be called, or if what it accepts can't be read with certainty.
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
        outputs: match fields.iter().find(|e| e.key == "outputs") {
            Some(e) => outputs(e),
            None => Some(Decls::new()),
        },
    })
}

/// The declarations below `outputs:`, each with a value.
fn outputs<'a>(section: &Entry<'_, 'a>) -> Option<Decls<'a>> {
    let mut found = Decls::new();
    for e in map(section)? {
        if !is_name(e.key) || !e.inline().is_empty() {
            return None;
        }
        let fields = entries(e.body)?;
        let value = fields.iter().find(|f| f.key == "value")?;
        if value.body.is_empty() && scalar(value.value) == Some("") {
            return None;
        }
        let decl = Decl {
            name: e.key,
            required: false,
            body: e.body.to_vec(),
        };
        if found.insert(e.key.to_ascii_lowercase(), decl).is_some() {
            return None;
        }
    }
    Some(found)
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
    for job in jobs(&lines)? {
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

/// The jobs of the workflow with these lines.
fn jobs<'l, 'a>(lines: &'l [Line<'a>]) -> Option<Vec<Entry<'l, 'a>>> {
    let doc = entries(lines)?;
    map(doc.iter().find(|e| e.key == "jobs")?)
}

/// Whether the `needs:` of `job` certainly lists the lowercase `id`.
fn needs(job: &Entry, id: &str) -> bool {
    let is_id = |text: &str| scalar(text.trim()).is_some_and(|t| t.eq_ignore_ascii_case(id));
    let Some(fields) = map(job) else {
        return false;
    };
    let Some(field) = fields.iter().find(|e| e.key == "needs") else {
        return false;
    };
    let value = field.inline();
    if value.is_empty() {
        let mut items = field.body.iter().map(|(_, l)| l.strip_prefix("- "));
        return items.clone().all(|i| i.is_some()) && items.any(|i| i.is_some_and(is_id));
    }
    if !field.body.is_empty() {
        return false;
    }
    match value.strip_prefix('[') {
        Some(list) => (list.strip_suffix(']')).is_some_and(|l| l.split(',').any(is_id)),
        None => is_id(value),
    }
}

/// Whether the lowercase `text` has the output `name` of the job `id` in it
/// anywhere, and not just as the start of a longer name.
fn mentions(text: &str, id: &str, name: &str) -> bool {
    let job = [
        format!("needs.{id}.outputs"),
        format!("needs['{id}'].outputs"),
    ];
    job.iter().any(|outputs| {
        text.match_indices(outputs.as_str()).any(|(i, m)| {
            let rest = text.get(i + m.len()..).unwrap_or_default();
            let dotted = rest.strip_prefix('.').and_then(|r| r.strip_prefix(name));
            dotted.is_some_and(|r| !r.starts_with(is_name_char))
                || (rest.strip_prefix("['"))
                    .and_then(|r| r.strip_prefix(name))
                    .is_some_and(|r| r.starts_with("']"))
        })
    })
}

/// Whether an expression in `job` certainly reads the lowercase `read`
/// (`needs.r.outputs.ver`).
fn has_read(job: &Entry, read: &str) -> bool {
    let Some(&(level, _)) = job.body.first() else {
        return false;
    };
    let mut in_steps = false;
    // The columns of the list `steps:` and of the keys of the current step.
    let (mut list, mut step) = (None, None);
    for &(column, text) in job.body {
        let mut own = text;
        let mut is_field = false;
        if column == level && !is_item(text) {
            in_steps = yaml_split_key(text).0 == Some("steps");
            (list, step) = (None, None);
            is_field = true;
        } else if in_steps {
            if is_item(text) && column == *list.get_or_insert(column) {
                own = text.get(1..).unwrap_or_default().trim_start();
                // After a bare `-`, the next line has the first key.
                step = (!own.is_empty()).then(|| column + text.len() - own.len());
                is_field = true;
            } else {
                is_field = column == *step.get_or_insert(column);
            }
        }
        if is_field {
            if let (Some("if"), value) = yaml_split_key(own) {
                // All of it is an expression, with or without `${{ }}`.
                if scalar(value).is_some_and(|v| reads(v, true, v.len(), read)) {
                    return true;
                }
            }
        }

        // What may be a comment in a script starts at a word.
        let starts = |marks: &[&str]| {
            let mut previous = ' ';
            text.char_indices().find_map(|(i, c)| {
                let first = previous.is_whitespace() && !c.is_whitespace();
                previous = c;
                let word = text.get(i..)?.trim_start_matches(['"', '\'']);
                (first && marks.iter().any(|m| word.starts_with(m))).then_some(i)
            })
        };
        let block = starts(&["/*", "<#", "<!--"]);
        let line = starts(&["#", "//"]);
        let end = block.into_iter().chain(line).min().unwrap_or(text.len());
        if !has_doubled_quotes(text) && reads(text, false, end, read) {
            return true;
        }
        if block.is_some() {
            return false; // where it ends is not certain
        }
    }
    false
}

/// Whether the YAML value on this line is quoted with `'` and may have a `''`
/// in it, which stands for the one `'` that an expression sees.
fn has_doubled_quotes(text: &str) -> bool {
    let mut own = text;
    while let Some(item) = own.strip_prefix("- ") {
        own = item.trim_start();
    }
    let (_, value) = yaml_split_key(own);
    value.starts_with(['\'', '[', '{']) && value.contains("''")
}

/// Whether an expression in `text` reads the lowercase `read` before the
/// offset `end`: in a `${{ }}` that also closes in `text`, or anywhere if the
/// `whole` text is one. A string literal doesn't count.
fn reads(text: &str, whole: bool, end: usize, read: &str) -> bool {
    let text = text.to_ascii_lowercase();
    let (mut inside, mut quoted, mut found) = (whole, false, false);
    let mut previous = ' ';
    for (i, c) in text.char_indices() {
        let rest = text.get(i..).unwrap_or_default();
        if !inside {
            inside = rest.starts_with("${{");
            quoted = false;
        } else if c == '\'' {
            quoted = !quoted; // `''` in a literal toggles twice
        } else if !quoted {
            if !whole && rest.starts_with("}}") {
                if found {
                    return true;
                }
                inside = false;
            } else if i < end && !is_name_char(previous) && previous != '.' {
                found |= (rest.strip_prefix(read))
                    .is_some_and(|r| !r.starts_with(|c| is_name_char(c) || c == '.' || c == '['));
            }
        }
        previous = c;
    }
    whole && found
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
        && text.chars().all(is_name_char)
}

fn is_name_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-')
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
