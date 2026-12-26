//! A workflow step whose `with:` no longer fits the local action it uses, or
//! whose output is read under a name that is gone, because the other side
//! changed the action's inputs (bead yonk-1lp83.223) or outputs (bead
//! yonk-1lp83.380).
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
//!   [`FindingKind::ArityMismatch`];
//! - an output of a composite action that one side renamed or removed, while
//!   the other side started to read it as `steps.<id>.outputs.<name>`: a
//!   [`FindingKind::BrokenReference`]. GitHub reads a missing output as an
//!   empty string, so nothing else reports it.
//!
//! For inputs, composite, JavaScript and Docker actions all count. Steps have
//! no name to match them by, so they are counted per job: the side that adds
//! must have more of them than base. Nothing is reported if a step of the same workflow
//! already didn't fit the action on either side, for an action of another
//! repository, or for `args` and `entrypoint`, which a Docker action takes
//! undeclared.
//!
//! An output counts only if the action is composite before and after: other
//! actions may set one they don't declare. A read counts in an expression of a
//! later step of the job, of the job's `outputs:` or of its `environment:`
//! `url:`. Reads are counted per job and step `id`, and the side that adds
//! must have more of them than base. Nothing is reported if the side that
//! changed the action still reads the old name somewhere in the workflow, or
//! if the job has an `id` twice or a templated one.
//!
//! GitHub also expands an expression after what looks like a comment (`#`,
//! `//`, `/*`, `<#`, `<!--`) in a script or another text, and it may not be a
//! comment at all (`echo "Build # ${{ .. }}"`, a Markdown heading). Such a
//! read is never reported, but if base or the side that changed the action
//! has one of the old name, nothing is: the read may be an old one, reworded.
//!
//! Still missed for outputs: `toJSON(steps.q.outputs)` and `outputs.*`; an
//! expression over several lines (unless it is an `if:`), in a flow map or in
//! a plain or quoted value of several lines, which also silences the other
//! reads of its job; a read after what may be a comment of a script; a
//! JavaScript or Docker action; and a composite action that reads the output
//! of another one.
//!
//! Still missed for both: a step of a composite action that uses another local
//! action; a declared input that was made required; an action file that was moved or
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
//! that names it, and the workflows only if an input was lost or added or an
//! output lost. Expressions are read only if an output was lost.

use super::{
    is_yaml_block_header, yaml_quoted, yaml_split_key, yaml_uncommented, FileVersions, Finding,
    FindingKind, MergeSide, RepoFiles, BASE, MAX_FILE_BYTES, MERGED,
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

/// An input or output that an action declares.
struct Decl<'a> {
    /// The name as written.
    name: &'a str,
    /// Whether it is an input with `required: true` and without a `default`.
    required: bool,
    body: Vec<Line<'a>>,
}

/// The inputs or the outputs of an action by lowercase name.
type Decls<'a> = BTreeMap<String, Decl<'a>>;

/// What an action declares.
struct Contract<'a> {
    inputs: Decls<'a>,
    /// `None` if it may set others, or if they can't be read with certainty.
    outputs: Option<Decls<'a>>,
}

/// The lowercase names that one step passes in its `with:`.
type Names = BTreeSet<String>;

/// The steps of one job that use the action.
struct Job<'a> {
    name: &'a str,
    /// Whether `./` may hold other code than this repository's.
    foreign: bool,
    calls: Vec<Names>,
    /// The outputs of those steps that the job reads; `None` if that can't be
    /// told. Empty if nobody asked for them.
    reads: Option<Reads<'a>>,
}

/// The reads of step outputs by lowercase step `id` and output name.
#[derive(Default)]
struct Reads<'a> {
    sure: BTreeMap<(String, String), Read<'a>>,
    /// The output names read in or after what may be a comment.
    doubtful: BTreeSet<String>,
}

struct Read<'a> {
    /// The `id` of the step as written there.
    id: &'a str,
    count: usize,
}

/// What one side did to the inputs and outputs of an action.
enum Change<'c> {
    /// It renamed or removed this name.
    Lost(&'c str),
    /// It added this input as required.
    Required(&'c str),
    /// It renamed or removed this output.
    LostOutput(&'c str),
}

/// Push a finding onto `out` for each input or output of a local action that
/// one side changed so that what the other side added no longer fits.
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
    // A side that left the file as it was has the contract of base.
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

/// What `own` changed in the contract `base` that can break a step. Lost
/// inputs come before required ones.
fn changes<'c>(base: &'c Contract, own: &'c Contract) -> Vec<Change<'c>> {
    let lost = (base.inputs.keys()).filter(|n| !own.inputs.contains_key(*n));
    let required = (own.inputs.iter()).filter(|(n, d)| d.required && !base.inputs.contains_key(*n));
    let outputs = base.outputs.as_ref().zip(own.outputs.as_ref());
    let lost_outputs = outputs
        .into_iter()
        .flat_map(|(base, own)| base.keys().filter(|n| !own.contains_key(*n)));
    lost.map(|n| Change::Lost(n))
        .chain(required.map(|(n, _)| Change::Required(n)))
        .chain(lost_outputs.map(|n| Change::LostOutput(n)))
        .collect()
}

/// The contract of one action, seen from the side that changed it.
struct Action<'c, 'a> {
    path: &'c str,
    dir: &'c str,
    side: MergeSide,
    base: &'c Contract<'a>,
    /// Of `side`.
    own: &'c Contract<'a>,
    /// Of the side that adds the step.
    other: &'c Contract<'a>,
    merged: &'c Contract<'a>,
}

impl Action<'_, '_> {
    /// The findings for the steps in `c`, or `None` if they can't be read
    /// or didn't fit before the merge.
    fn check_caller(&self, c: &FileVersions, changes: &[Change]) -> Option<Vec<Finding>> {
        let texts = versions(c);
        let want_reads = changes.iter().any(|c| matches!(c, Change::LostOutput(_)));
        let read = |version: usize| jobs(texts[version], self.dir, want_reads);
        let own = read(self.side.version())?;
        let adder = read(self.side.other().version())?;
        if !all_fit(&own, &self.own.inputs) || !all_fit(&adder, &self.other.inputs) {
            return None;
        }
        let (base, merged) = (read(BASE)?, read(MERGED)?);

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
                        if self.merged.inputs.contains_key(name) || !is_new(&|c| c.contains(name)) {
                            continue;
                        }
                        let Some(decl) = self.other.inputs.get(name) else {
                            continue;
                        };
                        lost_input = true;
                        let message = self.lost(decl.name, job.name);
                        (FindingKind::BrokenReference, decl.name, message)
                    }
                    // A renamed required input is one finding, not two.
                    Change::Required(name) => {
                        if lost_input
                            || !self.merged.inputs.get(name).is_some_and(|d| d.required)
                            || self.other.inputs.contains_key(name)
                            || !is_new(&|_| true)
                            || !is_new(&|c| !c.contains(name))
                        {
                            continue;
                        }
                        let Some(decl) = self.own.inputs.get(name) else {
                            continue;
                        };
                        let message = self.required(decl.name, job.name);
                        (FindingKind::ArityMismatch, decl.name, message)
                    }
                    Change::LostOutput(name) => {
                        let Some(decl) = self.lost_output(name) else {
                            continue;
                        };
                        let ids = stale_reads(name, job, added, &base, &own).unwrap_or_default();
                        found.extend(ids.into_iter().map(|id| {
                            let message = self.stale(decl.name, job.name, id);
                            self.finding(c, FindingKind::BrokenReference, decl.name, message)
                        }));
                        continue;
                    }
                };
                found.push(self.finding(c, kind, symbol, message));
            }
        }
        Some(found)
    }

    fn finding(
        &self,
        c: &FileVersions,
        kind: FindingKind,
        symbol: &str,
        message: String,
    ) -> Finding {
        Finding {
            path: Some(c.path.to_string()),
            kind,
            symbol: symbol.to_string(),
            side: Some(self.side),
            message,
        }
    }

    /// The declaration of the lowercase output `name` that the adding side
    /// still has, if the merge lost it.
    fn lost_output(&self, name: &str) -> Option<&Decl<'_>> {
        let is_lost = !self.merged.outputs.as_ref()?.contains_key(name);
        self.other.outputs.as_ref()?.get(name).filter(|_| is_lost)
    }

    fn stale(&self, name: &str, job: &str, id: &str) -> String {
        let path = self.path;
        let outputs = self.base.outputs.as_ref().zip(self.own.outputs.as_ref());
        let change = match outputs.and_then(|(base, own)| renamed_to(base, own)) {
            Some(new) => format!("renamed the output `{name}` of `{path}` to `{new}`"),
            None => format!("removed the output `{name}` of `{path}`"),
        };
        format!(
            "{} {change}, but {} made `{job}` read it as `steps.{id}.outputs.{name}`",
            self.side.name(),
            self.side.other().name(),
        )
    }

    fn lost(&self, name: &str, job: &str) -> String {
        let path = self.path;
        let change = match renamed_to(&self.base.inputs, &self.own.inputs) {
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

/// The ids of the steps in the merged `job` whose output `name` one side
/// started to read. `added` is the job on that side, `base` the jobs of base,
/// `own` those of the side that lost the output. `None` if a version can't be
/// read with certainty, if base may read the output in a comment, or if `own`
/// still reads it somewhere: that was broken before the merge, also if the
/// other side reworded the read or renamed the job or `id`.
fn stale_reads<'j>(
    name: &str,
    job: &'j Job,
    added: Option<&Job>,
    base: &[Job],
    own: &[Job],
) -> Option<Vec<&'j str>> {
    for j in own.iter().filter(|j| !j.foreign) {
        let reads = j.reads.as_ref()?;
        if reads.doubtful.contains(name) || reads.sure.keys().any(|(_, output)| output == name) {
            return None;
        }
    }
    let mut old_reads = base.iter().filter_map(|j| j.reads.as_ref());
    if old_reads.any(|r| r.doubtful.contains(name)) {
        return None;
    }
    let old = named(base, job.name);
    // A job that isn't there reads nothing; one in doubt ends the search.
    let count = |j: Option<&Job>, key| match j {
        None => Some(0),
        Some(j) => Some(j.reads.as_ref()?.sure.get(key).map_or(0, |r| r.count)),
    };
    let mut found = Vec::new();
    for (key, read) in &job.reads.as_ref()?.sure {
        if key.1 == name && count(added, key)? > count(old, key)? {
            found.push(read.id);
        }
    }
    Some(found)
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

/// The contract of the action `text`. `None` if it is not an action, or if its
/// inputs can't be read with certainty.
fn contract(text: &str) -> Option<Contract<'_>> {
    let lines = lines(text)?;
    let doc = entries(&lines)?;
    let runs = doc.iter().find(|e| e.key == "runs")?;
    if !runs.inline().is_empty() {
        return None;
    }
    let runs = entries(runs.body)?;
    if runs.is_empty() {
        return None;
    }
    Some(Contract {
        inputs: inputs(&doc)?,
        outputs: outputs(&doc, &runs),
    })
}

/// The outputs of a composite action with these keys, and these in its
/// `runs:`. `None` for another action, or if one has no value.
fn outputs<'a>(doc: &[Entry<'_, 'a>], runs: &[Entry]) -> Option<Decls<'a>> {
    let using = runs.iter().find(|e| e.key == "using")?;
    if !using.body.is_empty() || !scalar(using.value)?.eq_ignore_ascii_case("composite") {
        return None;
    }
    let mut found = Decls::new();
    let Some(outputs) = doc.iter().find(|e| e.key == "outputs") else {
        return Some(found);
    };
    for e in map(outputs)? {
        let fields = map(&e)?;
        let value = fields.iter().find(|f| f.key == "value")?;
        if !is_name(e.key) || !has_text(value) {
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

/// Whether the value of `field` is certainly a scalar that is not blank.
fn has_text(field: &Entry) -> bool {
    let value = field.inline();
    if is_yaml_block_header(value) {
        return !field.body.is_empty();
    }
    let is_blank = matches!(value, "" | "\"\"" | "''" | "~") || value.eq_ignore_ascii_case("null");
    field.body.is_empty() && !is_blank && !is_special(value)
}

/// The inputs of an action with these keys. `None` if they can't be read with
/// certainty.
fn inputs<'a>(doc: &[Entry<'_, 'a>]) -> Option<Decls<'a>> {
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

/// The jobs of the workflow `text` with a step that uses the action in `dir`,
/// and with `want_reads` the outputs of it that they read. An empty text is a
/// file that doesn't exist. `None` if they can't be read with certainty.
fn jobs<'a>(text: &'a str, dir: &str, want_reads: bool) -> Option<Vec<Job<'a>>> {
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
            reads: Some(Reads::default()),
        };
        let steps = items(list.body)?;
        let steps: Vec<_> = steps.iter().map(|s| entries(s)).collect::<Option<_>>()?;
        // The positions of the steps that use the action.
        let mut users = Vec::new();
        for (i, fields) in steps.iter().enumerate() {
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
                users.push(i);
            }
        }
        if !read.calls.is_empty() {
            if want_reads {
                read.reads = reads(&fields, &steps, &users);
            }
            found.push(read);
        }
    }
    Some(found)
}

/// The outputs of the steps at the positions `users` that a job with these
/// fields and steps reads where they are set. `None` if that can't be told.
fn reads<'a>(
    job: &[Entry<'_, 'a>],
    steps: &[Vec<Entry<'_, 'a>>],
    users: &[usize],
) -> Option<Reads<'a>> {
    let mut seen = HashSet::new();
    // The steps that use the action: lowercase `id`, as written, position.
    let mut ids: Vec<(String, &str, usize)> = Vec::new();
    for (i, step) in steps.iter().enumerate() {
        let Some(id) = step.iter().find(|e| e.key == "id") else {
            continue;
        };
        let name = scalar(id.value).filter(|n| is_name(n) && id.body.is_empty())?;
        let lower = name.to_ascii_lowercase();
        if !seen.insert(lower.clone()) {
            return None;
        }
        if users.contains(&i) {
            ids.push((lower, name, i));
        }
    }
    let mut found = Reads::default();
    let Some(first) = ids.iter().map(|(.., i)| *i).min() else {
        return Some(found);
    };

    // Count what `field` reads of the steps before the position `at`.
    let mut count = |field: &Entry, at: usize, condition: bool| -> Option<()> {
        for OutputRead { id, output, sure } in outputs_read(field, condition)? {
            let Some((lower, id, _)) = ids.iter().find(|(l, _, i)| *l == id && *i < at) else {
                continue;
            };
            if sure {
                let read = found.sure.entry((lower.clone(), output));
                read.or_insert(Read { id, count: 0 }).count += 1;
            } else {
                found.doubtful.insert(output);
            }
        }
        Some(())
    };
    for (i, step) in steps.iter().enumerate().skip(first + 1) {
        for field in step {
            match field.key {
                "if" => count(field, i, true)?,
                "with" | "env" => {
                    for value in values(field)? {
                        count(&value, i, false)?;
                    }
                }
                "name" | "run" | "working-directory" | "continue-on-error" | "timeout-minutes" => {
                    count(field, i, false)?;
                }
                _ => {}
            }
        }
    }
    for field in job {
        let is_read = |e: &Entry| match field.key {
            "outputs" => true,
            // Its `name:` can't read a step.
            "environment" => e.key == "url",
            _ => false,
        };
        if matches!(field.key, "outputs" | "environment") {
            for value in values(field)?.iter().filter(|e| is_read(e)) {
                count(value, steps.len(), false)?;
            }
        }
    }
    Some(found)
}

/// The entries of the map `field`, or none if it is something else that
/// doesn't mention a step. `None` if it does.
fn values<'l, 'a>(field: &Entry<'l, 'a>) -> Option<Vec<Entry<'l, 'a>>> {
    map(field).or_else(|| (!mentions_steps(field)).then(Vec::new))
}

fn mentions_steps(field: &Entry) -> bool {
    let has = |text: &str| {
        let mut words = text.as_bytes().windows("steps".len());
        words.any(|w| w.eq_ignore_ascii_case(b"steps"))
    };
    has(field.value) || field.body.iter().any(|(_, line)| has(line))
}

/// One `steps.<id>.outputs.<name>` in an expression.
struct OutputRead {
    /// Lowercase, as is `output`.
    id: String,
    output: String,
    /// Whether it is certainly not in a comment.
    sure: bool,
}

/// Every read of a step output in the scalar `field`, which is a `condition`
/// if it is the `if:` of a step. `None` if it mentions steps but can't be read
/// with certainty.
fn outputs_read(field: &Entry, condition: bool) -> Option<Vec<OutputRead>> {
    let mut found = Vec::new();
    if !mentions_steps(field) {
        return Some(found);
    }
    let header = is_yaml_block_header(field.value);
    let text;
    let first;
    let lines = if header {
        field.body
    } else {
        if !field.body.is_empty() {
            return None;
        }
        text = line_text(field.value)?;
        first = [(0, &*text)];
        &first
    };
    // An `if:` with `${{ }}` around a part of it is text like any other.
    let whole = condition && !lines.iter().any(|(_, line)| line.contains("${{"));
    // The lines of a folded scalar are one, and so is a comment in them.
    let folded = header && field.value.starts_with('>');
    let mut comment = Comment::No;
    for (_, line) in lines {
        comment = match scan(line, whole, comment, &mut found)? {
            Comment::Line if !folded => Comment::No,
            comment => comment,
        };
    }
    Some(found)
}

/// The text of a scalar that is all on one line; `None` if it isn't, or for
/// an escape other than `\"`, an alias, a tag or a flow collection.
fn line_text(value: &str) -> Option<Cow<'_, str>> {
    let Some((content, after)) = yaml_quoted(value) else {
        let text = yaml_uncommented(value);
        return (!is_special(text)).then_some(Cow::Borrowed(text));
    };
    if value.len() < content.len() + 2 || !yaml_uncommented(after).is_empty() {
        return None;
    }
    if value.starts_with('\'') {
        return Some(Cow::Owned(content.replace("''", "'")));
    }
    let text = content.replace("\\\"", "\"");
    (!text.contains('\\')).then_some(Cow::Owned(text))
}

/// Whether the text at some place may be in a comment of a script.
#[derive(Clone, Copy, PartialEq)]
enum Comment {
    No,
    /// One that ends with the line.
    Line,
    /// One that may go on over several lines.
    Block,
}

/// Push onto `found` what the expressions in `line` read: inside `${{ }}`, or
/// anywhere if the `whole` text is one. String literals don't count. Takes the
/// state at the start of the line and returns the one at its end. `None` if an
/// expression or literal doesn't end on the line, or an expression has a `#`.
fn scan(
    line: &str,
    whole: bool,
    mut comment: Comment,
    found: &mut Vec<OutputRead>,
) -> Option<Comment> {
    let (mut inside, mut quoted) = (whole, false);
    // The character before, and in an expression the last one but spaces.
    let mut previous = ' ';
    for (i, c) in line.char_indices() {
        let rest = line.get(i..)?;
        if !inside {
            if rest.starts_with("${{") {
                inside = true;
            } else if comment == Comment::No && previous.is_whitespace() {
                if ["/*", "<#", "<!--"].iter().any(|m| rest.starts_with(m)) {
                    comment = Comment::Block;
                } else if c == '#' || rest.starts_with("//") {
                    comment = Comment::Line;
                }
            }
        } else if c == '\'' {
            quoted = !quoted; // `''` in a literal toggles twice
        } else if !quoted {
            if c == '#' {
                return None;
            } else if !whole && rest.starts_with("}}") {
                inside = false;
            } else if !is_name_char(previous) && previous != '.' {
                found.extend(output_at(rest).map(|(id, output)| OutputRead {
                    id,
                    output,
                    sure: comment == Comment::No,
                }));
            }
        }
        if !inside || !c.is_whitespace() {
            previous = c;
        }
    }
    (!quoted && inside == whole).then_some(comment)
}

/// The lowercase id and name of the `steps.<id>.outputs.<name>` that `text`
/// starts with.
fn output_at(text: &str) -> Option<(String, String)> {
    let (context, rest) = text.split_at_checked("steps".len())?;
    if !context.eq_ignore_ascii_case("steps") {
        return None;
    }
    let (id, rest) = member(rest)?;
    let (outputs, rest) = member(rest)?;
    let (name, rest) = member(rest)?;
    // An output is a string, so a member of it was always empty.
    let is_output =
        outputs.eq_ignore_ascii_case("outputs") && !rest.trim_start().starts_with(['.', '[']);
    is_output.then(|| (id.to_ascii_lowercase(), name.to_ascii_lowercase()))
}

/// The name in the `.name` or `['name']` that `text` starts with, and what
/// follows it.
fn member(text: &str) -> Option<(&str, &str)> {
    let text = text.trim_start();
    if let Some(text) = text.strip_prefix('.') {
        let text = text.trim_start();
        let end = text.find(|c| !is_name_char(c)).unwrap_or(text.len());
        return (end > 0).then(|| text.split_at(end));
    }
    let quoted = text.strip_prefix('[')?.trim_start().strip_prefix('\'')?;
    let (name, rest) = quoted.split_once('\'')?;
    Some((name, rest.trim_start().strip_prefix(']')?))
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

/// The lines of a file, or `None` for a template. A `#` line is a comment and
/// left out, except below the header of a block scalar: there it is text, in
/// which GitHub expands expressions.
fn lines(text: &str) -> Option<Vec<Line<'_>>> {
    if text.contains("{%") {
        return None;
    }
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let mut found: Vec<Line> = Vec::new();
    // The column of the last key, and that of the key whose block scalar the
    // line may be in.
    let (mut key_column, mut block) = (0, None);
    for line in text.lines() {
        let own = line.trim_start_matches(' ');
        let (column, own) = (line.len() - own.len(), own.trim_end());
        if own.is_empty() {
            continue;
        }
        if !block.is_some_and(|key| column > key) {
            if own.starts_with('#') {
                continue;
            }
            let mut node = own;
            while let Some(item) = node.strip_prefix("- ") {
                node = item.trim_start_matches(' ');
            }
            let (key, value) = yaml_split_key(node);
            if key.is_some() {
                key_column = column + own.len() - node.len();
            }
            block = is_block_scalar(value).then_some(key_column);
        }
        if !(found.is_empty() && (column, own) == (0, "---")) {
            found.push((column, own));
        }
    }
    Some(found)
}

/// Whether `value` is the header of a block scalar, maybe after a tag.
fn is_block_scalar(mut value: &str) -> bool {
    while value.starts_with('!') {
        let after_tag = value.split_once(' ').map_or("", |(_, rest)| rest);
        value = after_tag.trim_start();
    }
    is_yaml_block_header(value)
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
        return (!is_special(text)).then_some(text);
    };
    let closed = text.len() >= content.len() + 2;
    let plain = !content.contains(['\\', '\'']);
    (closed && plain && yaml_uncommented(after).is_empty()).then_some(content)
}

/// Whether the unquoted `text` is more than a plain scalar.
fn is_special(text: &str) -> bool {
    text.starts_with(|c| "&*!|>{}[]%@`".contains(c))
}
