//! A GitHub Actions job that waits for a job the other side removed or
//! renamed (bead yonk-cd8h8).
//!
//! One side deletes the job `build` from a workflow, the other adds
//! `needs: build` to a job. The two edits don't touch, so the merge is
//! clean, but GitHub rejects the workflow. When the removing side also
//! dropped `build` from the `needs:` of a job, while the other side added
//! `${{ needs.build.outputs.v }}` to that job, the workflow runs and the
//! expression is silently empty. Both are reported, as a
//! [`FindingKind::BrokenReference`] with the lost job as the symbol.
//!
//! The same goes for a step id (bead yonk-1lp83.96): one side renames or
//! removes the step `id: build`, the other adds
//! `${{ steps.build.outputs.v }}` (or `.outcome`, `.conclusion`) to the same
//! job. The workflow runs and the expression is silently empty. A use counts
//! only where it worked before the merge: in a later step, in the job's
//! `outputs:` or in its `environment.url`. It does not count if the removing
//! side still mentions the id, as that side was broken already. Steps that
//! can't be read with certainty (`- {id: build}`, `id: ${{ … }}`) give no
//! finding.
//!
//! The steps of a composite action are read the same way (bead
//! yonk-1lp83.388): in any `action.yml` or `action.yaml` whose `runs.using` is
//! `composite` in all four versions, its `runs:` counts as one job, `runs`. A
//! use counts only in a later step. Nothing is reported if the removing side
//! still mentions the id anywhere in the file, such as in the action's own
//! `outputs:`. An `action.yaml` is checked even beside an `action.yml`, which
//! GitHub prefers.
//!
//! And for a job output (bead yonk-1lp83.115): one side renames or removes
//! `ver` in the `outputs:` of the job `a`, the other adds
//! `${{ needs.a.outputs.ver }}` to a job that needs `a`. The expression is
//! silently empty. There is one finding per output and job that reads it,
//! with the output as the symbol. Nothing is reported if `a` calls a reusable
//! workflow (`uses:`), if its `outputs:` can't be read with certainty in all
//! four versions (an inline map, an expression as a name), if base didn't
//! declare the output or gave it no value, or if any job of the removing side
//! still mentions it, even in a comment.
//!
//! And for a key of a job's `strategy.matrix` (bead yonk-1lp83.190): one side
//! renames or removes `os`, the other adds `${{ matrix.os }}` to the same
//! job. The expression is silently empty. There is one finding per key, with
//! the key as the symbol. A use counts only where GitHub gives a job its
//! matrix, so not in the job's own `if:`. Nothing is reported if the matrix
//! can't be read with certainty in all four versions (an expression, an
//! inline map or list for the matrix, its `include:` or its `exclude:`), if an
//! `include` or `exclude` entry still names the key, or if the removing side
//! still mentions `matrix.os` in that job, even in a comment.
//!
//! Still missed: `steps['build']`, a bare `steps.build`, an expression split
//! over several plain lines, a job that was renamed in the same merge, and a
//! use of a step that was added in the top-level `outputs:` of a composite
//! action. So is a use after a `#` or `//`, or in a `/* … */`,
//! `<# … #>` or `<!-- … -->`: any input of an action may be a script (`command:`, `inlineScript:`), where that is a comment. Only in
//! `body:` is a `#` text, such as a Markdown heading. Of the job outputs,
//! `needs['a']`, `outputs['ver']`, `needs.*`, `toJSON(needs)` and the
//! `jobs.a.outputs.ver` of `on: workflow_call` are missed too. Of the matrix,
//! `matrix['os']`, `matrix[…]`, `toJSON(matrix)`, a key that only `include`
//! sets in base, and a `[…]` over several lines that closes at the column of
//! its key are missed.
//!
//! Only files directly in `.github/workflows/` and composite actions count,
//! and only when both sides changed them. A line scanner finds the jobs;
//! whatever it can't read with certainty (a templated job id,
//! `needs: ${{ … }}`, an inline map) gives no finding. Before anything is
//! reported, all four versions must also be YAML that the structural reader
//! (`structured/yaml.rs`) accepts. Job ids are compared without case, as
//! GitHub does.

use super::{
    is_yaml_block_header, yaml_quoted, yaml_split_key, yaml_uncommented, FileVersions, Finding,
    FindingKind, MergeSide, BASE, MAX_FILE_BYTES, MERGED, OURS, THEIRS,
};
use crate::structured::{yaml, Structured};
use std::borrow::Cow;
use std::collections::HashMap;
use std::ops::Range;

/// One job of a workflow: its id as written, and the lines below its key.
struct Job<'a> {
    id: &'a str,
    body: Vec<&'a str>,
    /// The line in the file, from 1, of each entry of `body`.
    at: Vec<usize>,
}

impl<'a> Job<'a> {
    fn push(&mut self, index: usize, line: &'a str) {
        self.body.push(line);
        self.at.push(index + 1);
    }
}

/// The jobs of a workflow by lowercase id.
type Jobs<'a> = HashMap<String, Job<'a>>;

/// Push a finding onto `out` for each job of a merged workflow that needs a
/// job one side removed, where the other side added that need, and for each
/// step id, job output and matrix key that was lost the same way. In a
/// composite action, only step ids are checked.
pub(super) fn removed_needs(files: &[FileVersions], out: &mut Vec<Finding>) {
    for f in files {
        if is_action(f.path) {
            if f.merged.contains("steps.")
                && both_changed(f)
                && lines_changed(f, "steps.")
                && lines_changed(f, "id:")
            {
                // `None`: not a composite action, or not read with certainty.
                let _ = check_action(f, out);
            }
            continue;
        }
        let reads = f.merged.contains("needs") || f.merged.contains("steps.");
        let matrix = f.merged.contains("matrix.");
        if !(reads || matrix) || !is_workflow(f.path) || !both_changed(f) {
            continue;
        }
        let matrix = matrix && matrix_use_changed(f);
        if reads || matrix {
            // `None`: something in the file can't be read with certainty.
            let _ = check_file(f, matrix, out);
        }
    }
}

/// Whether a side changed, added or removed a line with a `matrix.<key>`.
fn matrix_use_changed(f: &FileVersions) -> bool {
    f.base.contains("matrix") && lines_changed(f, "matrix.")
}

/// Whether a side changed, added or removed a line with `word`.
fn lines_changed(f: &FileVersions, word: &str) -> bool {
    let lines = |text| str::lines(text).filter(|l| l.contains(word));
    [f.ours, f.theirs]
        .into_iter()
        .any(|side| lines(side).ne(lines(f.base)))
}

/// Whether `path` is the metadata file of an action, in any directory.
fn is_action(path: &str) -> bool {
    let name = path.rsplit('/').next();
    matches!(name, Some("action.yml" | "action.yaml")) && !is_workflow(path)
}

fn is_workflow(path: &str) -> bool {
    path.strip_prefix(".github/workflows/").is_some_and(|name| {
        !name.contains('/') && (name.ends_with(".yml") || name.ends_with(".yaml"))
    })
}

fn both_changed(f: &FileVersions) -> bool {
    [f.base, f.ours, f.theirs, f.merged]
        .iter()
        .all(|t| !t.is_empty() && t.len() <= MAX_FILE_BYTES)
        && f.ours != f.base
        && f.theirs != f.base
        && f.ours != f.theirs
}

/// Check one workflow, its matrix keys only if `matrix` says that a use of one
/// changed.
fn check_file(f: &FileVersions, matrix: bool, out: &mut Vec<Finding>) -> Option<()> {
    let texts = [f.base, f.ours, f.theirs, f.merged];
    let versions = [
        jobs(f.base)?,
        jobs(f.ours)?,
        jobs(f.theirs)?,
        jobs(f.merged)?,
    ];
    let mut found = Vec::new();
    lost_needs(f.path, &versions, &mut found);
    lost_steps(f.path, &versions, &mut found);
    lost_outputs(f.path, &versions, &mut found);
    if matrix {
        lost_matrix_keys(f.path, &versions, &mut found);
    }
    // The strict reader costs a parse, so it runs only for a file with
    // something to report.
    if !found.is_empty() && texts.into_iter().all(is_readable) {
        out.append(&mut found);
    }
    Some(())
}

/// Check the step ids of one composite action.
fn check_action(f: &FileVersions, out: &mut Vec<Finding>) -> Option<()> {
    let texts = [f.base, f.ours, f.theirs, f.merged];
    let versions = [
        composite(f.base)?,
        composite(f.ours)?,
        composite(f.theirs)?,
        composite(f.merged)?,
    ];
    let mut found = Vec::new();
    lost_steps(f.path, &versions, &mut found);
    // The action's own `outputs:` are outside `runs:`. A removing side that
    // still reads the step there was broken before the merge.
    found.retain(|finding| {
        let Some(side) = finding.side else {
            return false;
        };
        let whole = Job {
            id: "",
            body: texts[side.version()].lines().collect(),
            at: Vec::new(),
        };
        !mentions_step(&whole, &finding.symbol)
    });
    if !found.is_empty() && texts.into_iter().all(is_readable) {
        out.append(&mut found);
    }
    Some(())
}

/// The `needs` of a job that one side removed and the other started to use.
fn lost_needs(path: &str, sides: &[Jobs; 4], found: &mut Vec<Finding>) {
    // The jobs exactly one side removed, with that side.
    let mut removed: HashMap<&str, MergeSide> = HashMap::new();
    for id in sides[BASE].keys() {
        let side = match (sides[OURS].contains_key(id), sides[THEIRS].contains_key(id)) {
            (false, true) => MergeSide::Ours,
            (true, false) => MergeSide::Theirs,
            _ => continue,
        };
        removed.insert(id, side);
    }
    let merged = &sides[MERGED];
    removed.retain(|id, _| !merged.contains_key(*id));
    if removed.is_empty() {
        return;
    }

    for (key, job) in merged {
        let [base, ours, theirs] = [BASE, OURS, THEIRS].map(|v| sides[v].get(key));
        let versions = [base, ours, theirs, Some(job)];
        let [Some(b), Some(o), Some(t), Some(m)] =
            versions.map(|j| j.map_or(Some(Vec::new()), needs))
        else {
            continue;
        };
        let needs = [b, o, t, m];
        for side in [MergeSide::Ours, MergeSide::Theirs] {
            let (remover, adder) = (side.version(), side.other().version());
            for &id in &needs[adder] {
                let lower = id.to_ascii_lowercase();
                if removed.get(lower.as_str()) != Some(&side) || lists(&needs[remover], id) {
                    continue;
                }
                let added = if lists(&needs[MERGED], id) {
                    (!lists(&needs[BASE], id)).then(|| format!("needs: {id}"))
                } else {
                    added_expression(versions, remover, adder, &lower)
                };
                let (Some(added), Some(lost)) = (added, sides[BASE].get(&lower)) else {
                    continue;
                };
                let change = match renamed_to(lost, &sides[BASE], &sides[remover]) {
                    Some(new) => format!("renamed the job `{}` to `{new}`", lost.id),
                    None => format!("removed the job `{}`", lost.id),
                };
                found.push(Finding {
                    path: Some(path.to_string()),
                    kind: FindingKind::BrokenReference,
                    symbol: lost.id.to_string(),
                    side: Some(side),
                    message: format!(
                        "{} {change}, but {} added `{added}` to `{}`",
                        side.name(),
                        side.other().name(),
                        job.id
                    ),
                });
            }
        }
    }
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

fn lists(needs: &[&str], id: &str) -> bool {
    needs.iter().any(|n| n.eq_ignore_ascii_case(id))
}

fn indent(line: &str) -> usize {
    line.len() - line.trim_start_matches(' ').len()
}

/// Whether `line` is blank or a comment (outside a block scalar).
fn is_trivia(line: &str) -> bool {
    let line = line.trim_start();
    line.is_empty() || line.starts_with('#')
}

fn is_id_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '-')
}

/// Whether `text` is a job id GitHub accepts; a templated one is not.
fn is_id(text: &str) -> bool {
    text.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_') && text.chars().all(is_id_char)
}

/// The jobs of a workflow, or `None` if they can't be read with certainty.
fn jobs(text: &str) -> Option<Jobs<'_>> {
    if text.contains("{%") {
        return None; // a template: a job may be conditional
    }
    let mut lines = text.trim_start_matches('\u{feff}').lines().enumerate();
    let value = lines.find_map(|(_, l)| match yaml_split_key(l) {
        (Some("jobs"), value) => Some(value),
        _ => None,
    })?;
    if !yaml_uncommented(value).is_empty() {
        return None;
    }
    let mut jobs = Jobs::new();
    let mut level = None;
    let mut current: Option<Job> = None;
    for (index, line) in lines {
        let column = indent(line);
        if is_trivia(line) {
            // Deeper than the job's key it may be a line of a script.
            if let Some(job) = current.as_mut().filter(|_| Some(column) > level) {
                job.push(index, line);
            }
            continue;
        }
        if column == 0 {
            break;
        }
        let level = *level.get_or_insert(column);
        if column > level {
            current.as_mut()?.push(index, line);
            continue;
        }
        let (Some(id), value) = yaml_split_key(line.trim_start_matches(' ')) else {
            return None;
        };
        if column < level || !is_id(id) || !yaml_uncommented(value).is_empty() {
            return None;
        }
        let next = Job {
            id,
            body: Vec::new(),
            at: Vec::new(),
        };
        add_job(&mut jobs, current.replace(next))?;
    }
    add_job(&mut jobs, current)?;
    Some(jobs)
}

/// The `runs:` of a composite action, as the one job `runs`. `None` if the
/// action is of another kind or can't be read with certainty.
fn composite(text: &str) -> Option<Jobs<'_>> {
    if text.contains("{%") {
        return None; // a template: a step may be conditional
    }
    let mut runs: Option<Job> = None;
    let mut inside = false;
    for (index, line) in text.trim_start_matches('\u{feff}').lines().enumerate() {
        if indent(line) > 0 {
            if let Some(job) = runs.as_mut().filter(|_| inside) {
                job.push(index, line);
            }
            continue;
        }
        if is_trivia(line) {
            continue;
        }
        let (key, value) = yaml_split_key(line);
        inside = key == Some("runs");
        if !inside {
            continue;
        }
        let job = Job {
            id: "runs",
            body: Vec::new(),
            at: Vec::new(),
        };
        if !yaml_uncommented(value).is_empty() || runs.replace(job).is_some() {
            return None;
        }
    }
    let job = runs?;
    let level = job_level(&job)?;
    let using = (job.body.iter())
        .filter(|l| !is_trivia(l) && indent(l) == level)
        .find_map(|l| match yaml_split_key(l.trim_start()) {
            (Some("using"), value) => Some(value),
            _ => None,
        })?;
    if plain_id(yaml_uncommented(using)) != Some("composite") {
        return None;
    }
    Some(Jobs::from([("runs".to_string(), job)]))
}

/// Add `job`; `None` if its id is taken.
fn add_job<'a>(jobs: &mut Jobs<'a>, job: Option<Job<'a>>) -> Option<()> {
    let Some(job) = job else { return Some(()) };
    match jobs.insert(job.id.to_ascii_lowercase(), job) {
        Some(_) => None,
        None => Some(()),
    }
}

/// The ids in the job's own `needs:`, empty without one. `None` if any of it
/// is not a plain id.
fn needs<'a>(job: &Job<'a>) -> Option<Vec<&'a str>> {
    let mut lines = job
        .body
        .iter()
        .copied()
        .filter(|l| !is_trivia(l))
        .peekable();
    let Some(level) = lines.peek().map(|l| indent(l)) else {
        return Some(Vec::new());
    };
    // Lines at the job's own level are never inside a block scalar.
    let Some(value) = lines.find_map(|l| {
        let own = l.get(level..).filter(|_| indent(l) == level)?;
        match yaml_split_key(own) {
            (Some("needs"), value) => Some(value),
            _ => None,
        }
    }) else {
        return Some(Vec::new());
    };
    let value = yaml_uncommented(value);
    let is_item = |l: &str| l.trim() == "-" || l.trim_start().starts_with("- ");
    let mut rest = lines
        .take_while(|l| indent(l) > level || (indent(l) == level && is_item(l)))
        .map(|l| yaml_uncommented(l).trim_start());

    if value.is_empty() {
        return rest.map(|l| plain_id(l.strip_prefix("- ")?)).collect();
    }
    let Some(mut piece) = value.strip_prefix('[') else {
        let id = plain_id(value)?;
        return rest.next().is_none().then(|| vec![id]);
    };
    let mut ids = Vec::new();
    loop {
        let (items, closed) = match piece.split_once(']') {
            Some((items, "")) => (items, true),
            Some(_) => return None,
            None => (piece, false),
        };
        for item in items.split(',').filter(|i| !i.trim().is_empty()) {
            ids.push(plain_id(item)?);
        }
        if closed {
            return rest.next().is_none().then_some(ids);
        }
        piece = rest.next()?;
    }
}

/// The job id that the scalar `text` is, quoted or not.
fn plain_id(text: &str) -> Option<&str> {
    let text = text.trim();
    let id = match yaml_quoted(text) {
        Some((id, "")) => id,
        Some(_) => return None,
        None => text,
    };
    is_id(id).then_some(id)
}

/// The lines of a job that aren't blank, without trailing space.
fn body_lines<'j>(job: &'j Job) -> impl Iterator<Item = &'j str> {
    job.body
        .iter()
        .map(|l| l.trim_end())
        .filter(|l| !l.is_empty())
}

/// The new id of the job `lost`: the one job that is new in `after` with the
/// same body, unless another removed job had that body too.
fn renamed_to<'a>(lost: &Job, before: &Jobs, after: &Jobs<'a>) -> Option<&'a str> {
    body_lines(lost).next()?; // an empty body says nothing
    let same = |job: &Job| body_lines(job).eq(body_lines(lost));
    let mut new = (after.iter())
        .filter(|(id, job)| !before.contains_key(*id) && same(job))
        .map(|(_, job)| job.id);
    let found = new.next()?;
    let lost_alike = (before.iter())
        .filter(|(id, job)| !after.contains_key(*id) && same(job))
        .count();
    (new.next().is_none() && lost_alike == 1).then_some(found)
}

/// The `needs.<id>…` that `adder` added to an expression of a job whose
/// `needs:` no longer lists `id`, because `remover` dropped it.
fn added_expression(
    versions: [Option<&Job>; 4],
    remover: usize,
    adder: usize,
    id: &str,
) -> Option<String> {
    // Without the job on the removing side, that side dropped no `needs:`.
    versions[remover]?;
    let raw = [format!("needs.{id}"), format!("needs['{id}']")];
    let mentioned = [versions[BASE], versions[remover]]
        .into_iter()
        .flatten()
        .flat_map(|job| &job.body)
        .any(|l| {
            let line = l.to_ascii_lowercase();
            raw.iter().any(|r| line.contains(r))
        });
    if mentioned {
        return None;
    }
    expression_use(versions[adder]?, id)?;
    expression_use(versions[MERGED]?, id)
}

/// The first `needs.<id>` (with the property read from it) in an expression
/// of `job`.
fn expression_use(job: &Job, id: &str) -> Option<String> {
    scalars(job).iter().find_map(|s| {
        let (_, found) = *uses_in(&s.text, s.whole, "needs.", id).first()?;
        Some(found.to_string())
    })
}

/// One value in a job, or one line of a value that spans plain lines.
struct Scalar<'a> {
    text: Cow<'a, str>,
    /// The column of its key.
    column: usize,
    /// Whether all of it is an expression, as the value of `if:` is.
    whole: bool,
    /// Whether it may be a script, where `#` or `//` starts a comment. The key
    /// doesn't tell: actions take scripts under names of their own.
    script: bool,
    /// The index in the job's body of each line of `text`.
    lines: Vec<usize>,
}

impl Scalar<'_> {
    /// The index in the job's body of the line at `offset` of the text.
    fn line_at(&self, offset: usize) -> Option<usize> {
        let before = self.text.get(..offset)?;
        self.lines.get(before.matches('\n').count()).copied()
    }

    /// Whether `offset` may be in a comment of a script or of Markdown.
    fn is_comment(&self, offset: usize) -> bool {
        if self.whole {
            return false; // an expression has no comments
        }
        let before = self.text.get(..offset).unwrap_or_default();
        // The start of a word, as `dist/*` opens no comment.
        let is_open = |(open, close): (&str, &str)| {
            before
                .match_indices(open)
                .filter(|(i, _)| *i == 0 || before[..*i].ends_with(char::is_whitespace))
                .last()
                .is_some_and(|(i, _)| !before[i + open.len()..].contains(close))
        };
        if [("/*", "*/"), ("<#", "#>"), ("<!--", "-->")]
            .into_iter()
            .any(is_open)
        {
            return true;
        }
        let line = before.rsplit('\n').next().unwrap_or_default();
        self.script
            && line
                .split_whitespace()
                .any(|word| word.starts_with('#') || word.starts_with("//"))
    }
}

/// The values in `job`, in order.
fn scalars<'a>(job: &Job<'a>) -> Vec<Scalar<'a>> {
    let mut found = Vec::new();
    // A block scalar: the column its lines are deeper than, whether it is
    // the value of a `run:`, and what was read of it.
    let mut block: Option<(usize, bool, String, Scalar)> = None;
    for (index, &line) in job.body.iter().enumerate() {
        let mut column = indent(line);
        let mut rest = line.trim_start_matches(' ').trim_end();
        if let Some((owner, run, text, scalar)) = &mut block {
            if rest.is_empty() || column > *owner {
                // An empty value in a shell comment breaks nothing.
                if !(*run && rest.starts_with('#')) {
                    text.push_str(rest);
                    text.push('\n');
                    scalar.lines.push(index);
                }
                continue;
            }
        }
        found.extend(block.take().map(end_block));
        if is_trivia(rest) {
            continue;
        }
        let mut owner = column;
        while let Some(item) = rest.strip_prefix("- ") {
            let item = item.trim_start();
            owner = column;
            column += rest.len() - item.len();
            rest = item;
        }
        let (key, value) = yaml_split_key(rest);
        if key.is_some() {
            owner = column;
        }
        let mut scalar = Scalar {
            text: Cow::Borrowed(""),
            column,
            whole: key == Some("if"),
            script: !matches!(key, Some("if" | "body")),
            lines: Vec::new(),
        };
        if is_yaml_block_header(value) {
            block = Some((owner, key == Some("run"), String::new(), scalar));
            continue;
        }
        scalar.text = match yaml_quoted(value) {
            Some((text, _)) if value.starts_with('\'') => Cow::Owned(text.replace("''", "'")),
            Some((text, _)) => Cow::Borrowed(text),
            None => Cow::Borrowed(yaml_uncommented(value)),
        };
        scalar.lines.push(index);
        found.push(scalar);
    }
    found.extend(block.map(end_block));
    found
}

fn end_block<'a>((_, _, text, scalar): (usize, bool, String, Scalar<'a>)) -> Scalar<'a> {
    Scalar {
        text: Cow::Owned(text),
        ..scalar
    }
}

/// Every `<context><id>` in the expressions of `text`, with its offset:
/// inside `${{ }}`, or anywhere if the whole text is one (`if:`). String
/// literals don't count. `context` is `needs.`, `steps.`
/// or `matrix.`.
fn uses_in<'t>(text: &'t str, whole: bool, context: &str, id: &str) -> Vec<(usize, &'t str)> {
    let mut found = Vec::new();
    let mut inside = whole;
    let mut quoted = false;
    let mut previous = ' ';
    for (i, c) in text.char_indices() {
        let rest = &text[i..];
        if !inside {
            inside = rest.starts_with("${{");
            quoted = false;
        } else if c == '\'' {
            quoted = !quoted; // `''` in a literal toggles twice
        } else if !quoted {
            if !whole && rest.starts_with("}}") {
                inside = false;
            } else if !is_id_char(previous) && previous != '.' {
                found.extend(use_at(rest, context, id).map(|u| (i, u)));
            }
        }
        previous = c;
    }
    found
}

/// `<context><id>`, or `<context><id>.<property>`, at the start of `text`.
fn use_at<'a>(text: &'a str, context: &str, id: &str) -> Option<&'a str> {
    let end = context.len() + id.len();
    let is = |range: std::ops::Range<usize>, want: &str| {
        text.get(range)
            .is_some_and(|t| t.eq_ignore_ascii_case(want))
    };
    if !is(0..context.len(), context) || !is(context.len()..end, id) {
        return None;
    }
    let after = text.get(end..)?;
    if after.starts_with(is_id_char) {
        return None; // `needs.build-linux` is another job
    }
    let property = after.strip_prefix('.').map_or(0, |p| {
        let name = p.find(|c| !is_id_char(c)).unwrap_or(p.len());
        if name == 0 {
            0
        } else {
            name + 1
        }
    });
    text.get(..end + property)
}

/// The `steps:` of a job.
#[derive(Default)]
struct Steps<'a> {
    /// The part of the job's body with the list.
    body: Range<usize>,
    list: Vec<Step<'a>>,
}

struct Step<'a> {
    /// Its part of the job's body.
    body: Range<usize>,
    /// The column of its keys.
    column: usize,
    /// Its `id:`, and where in the job's body that is.
    id: Option<(&'a str, usize)>,
}

impl<'a> Steps<'a> {
    /// The position in the list of the step with this id.
    fn position(&self, id: &str) -> Option<usize> {
        self.list
            .iter()
            .position(|s| s.id.is_some_and(|(own, _)| own.eq_ignore_ascii_case(id)))
    }
}

/// The steps of `job`, empty without any. `None` if they can't be read with
/// certainty.
fn steps<'a>(job: &Job<'a>) -> Option<Steps<'a>> {
    let mut lines = (job.body.iter().copied().enumerate())
        .filter(|(_, l)| !is_trivia(l))
        .peekable();
    let Some(level) = lines.peek().map(|(_, l)| indent(l)) else {
        return Some(Steps::default());
    };
    // The value of a `steps:` at the job's own level.
    let own_steps = |line: &'a str| {
        let own = line.get(level..).filter(|_| indent(line) == level)?;
        match yaml_split_key(own) {
            (Some("steps"), value) => Some(value),
            _ => None,
        }
    };
    let Some(value) = lines.find_map(|(_, l)| own_steps(l)) else {
        return Some(Steps::default());
    };
    if !yaml_uncommented(value).is_empty() {
        return None;
    }
    let &(start, first) = lines.peek()?;
    let item_column = indent(first);
    if item_column < level {
        return None;
    }
    let mut end = job.body.len();
    let mut list: Vec<Step> = Vec::new();
    while let Some((index, line)) = lines.next() {
        let column = indent(line);
        let mut own = line.trim_start_matches(' ');
        if column == level && !own.starts_with('-') {
            end = index;
            // A second `steps:` makes the job unclear.
            if own_steps(line).is_some() || lines.any(|(_, l)| own_steps(l).is_some()) {
                return None;
            }
            break;
        }
        if column == item_column {
            let item = own.strip_prefix("- ")?;
            own = item.trim_start_matches(' ');
            if let Some(last) = list.last_mut() {
                last.body.end = index;
            }
            list.push(Step {
                body: index..index,
                column: line.len() - own.len(),
                id: None,
            });
        }
        let step = list.last_mut()?;
        if column != item_column && column > step.column {
            continue; // inside the value of a key
        }
        if column != item_column && column != step.column {
            return None;
        }
        let (Some(key), value) = yaml_split_key(own) else {
            return None;
        };
        if !is_id(key) {
            return None;
        }
        if key == "id" {
            let id = plain_id(yaml_uncommented(value))?;
            if step.id.replace((id, index)).is_some() {
                return None;
            }
        }
    }
    if let Some(last) = list.last_mut() {
        last.body.end = end;
    }
    let steps = Steps {
        body: start..end,
        list,
    };
    // GitHub refuses two steps with one id.
    let unique = (steps.list.iter().enumerate())
        .all(|(i, s)| s.id.map_or(true, |(id, _)| steps.position(id) == Some(i)));
    unique.then_some(steps)
}

/// The uses of a step id that one side removed and the other added.
fn lost_steps(path: &str, versions: &[Jobs; 4], found: &mut Vec<Finding>) {
    let mut merged: Vec<(&String, &Job)> = (versions[MERGED].iter())
        .filter(|(_, job)| job.body.iter().any(|l| l.contains("steps.")))
        .collect();
    merged.sort_by_key(|(_, job)| job.at.first().copied());
    for (key, job) in merged {
        let [Some(base), Some(ours), Some(theirs)] =
            [BASE, OURS, THEIRS].map(|v| versions[v].get(key))
        else {
            continue;
        };
        let jobs = [base, ours, theirs, job];
        let [Some(b), Some(o), Some(t), Some(m)] = jobs.map(steps) else {
            continue;
        };
        let steps = [b, o, t, m];
        found.extend(
            (steps[BASE].list.iter()).filter_map(|lost| lost_step(path, jobs, &steps, lost)),
        );
    }
}

/// The finding for the step `lost` of the base version, if one side removed
/// its id and the other added a use of it.
fn lost_step(path: &str, jobs: [&Job; 4], steps: &[Steps; 4], lost: &Step) -> Option<Finding> {
    let (id, _) = lost.id?;
    let has = |v: usize| steps[v].position(id).is_some();
    let side = match (has(OURS), has(THEIRS), has(MERGED)) {
        (false, true, false) => MergeSide::Ours,
        (true, false, false) => MergeSide::Theirs,
        _ => return None,
    };
    let (remover, adder) = (side.version(), side.other().version());
    if mentions_step(jobs[remover], id) {
        return None; // broken before the merge
    }

    let from = steps[adder].position(id)?;
    let works = |scalar: &Scalar, index| works_at(jobs[adder], &steps[adder], from, scalar, index);
    let merged = scalars(jobs[MERGED]);
    let used = added_use(
        &step_uses(&scalars(jobs[BASE]), jobs[BASE], id, |_, _| true),
        &step_uses(&scalars(jobs[adder]), jobs[adder], id, works),
        step_uses(&merged, jobs[MERGED], id, |_, _| true),
    )?;
    let line = jobs[MERGED].at.get(used.index)?;

    let job = jobs[MERGED].id;
    let change = match step_renamed_to(lost, jobs, steps, remover) {
        Some(to) => format!("renamed the step id `{id}` to `{to}` in `{job}`"),
        None => format!("removed the step id `{id}` from `{job}`"),
    };
    Some(Finding {
        path: Some(path.to_string()),
        kind: FindingKind::BrokenReference,
        symbol: id.to_string(),
        side: Some(side),
        message: format!(
            "{} {change}, but {} added `{}` (line {line})",
            side.name(),
            side.other().name(),
            used.text
        ),
    })
}

/// Whether any line of `job`, even a comment, has `steps.<id>` or
/// `steps['<id>']`.
fn mentions_step(job: &Job, id: &str) -> bool {
    let id = id.to_ascii_lowercase();
    mentions(job, &[format!("steps.{id}"), format!("steps['{id}']")])
}

/// Whether any line of `job`, even a comment, has one of the lowercase
/// `names`, and not just as the start of a longer id.
fn mentions(job: &Job, names: &[String]) -> bool {
    job.body.iter().any(|line| {
        let line = line.to_ascii_lowercase();
        names.iter().any(|name| {
            line.match_indices(name.as_str())
                .any(|(i, m)| m.ends_with(']') || !line[i + m.len()..].starts_with(is_id_char))
        })
    })
}

/// A `steps.<id>.<property>`, `needs.<id>.outputs.<name>` or `matrix.<key>` in
/// a job.
struct Use<'s, 'a> {
    text: &'s str,
    /// The index of its line in the job's body.
    index: usize,
    /// That line without indent and `- `.
    line: &'a str,
}

/// The uses of a result of the step `id` that aren't in a comment, where
/// `counts` accepts the value and the index of the line in the job's body.
fn step_uses<'s, 'a>(
    scalars: &'s [Scalar],
    job: &Job<'a>,
    id: &str,
    counts: impl Fn(&Scalar, usize) -> bool,
) -> Vec<Use<'s, 'a>> {
    let is_result = |text: &str| {
        let property = text.split('.').nth(2).unwrap_or_default();
        ["outputs", "outcome", "conclusion"]
            .iter()
            .any(|p| property.eq_ignore_ascii_case(p))
    };
    uses(scalars, job, ("steps.", id), is_result, counts)
}

/// The uses of `<context><id>` that aren't in a comment, where `accepts` takes
/// the text of the use, and `counts` the value it is in and the index of the
/// line in the job's body.
fn uses<'s, 'a>(
    scalars: &'s [Scalar],
    job: &Job<'a>,
    (context, id): (&str, &str),
    accepts: impl Fn(&str) -> bool,
    counts: impl Fn(&Scalar, usize) -> bool,
) -> Vec<Use<'s, 'a>> {
    let mut found = Vec::new();
    for scalar in scalars {
        for (offset, text) in uses_in(&scalar.text, scalar.whole, context, id) {
            if !accepts(text) || scalar.is_comment(offset) {
                continue;
            }
            let Some(index) = scalar.line_at(offset).filter(|&i| counts(scalar, i)) else {
                continue;
            };
            let Some(line) = job.body.get(index).map(|l| without_dash(l)) else {
                continue;
            };
            found.push(Use { text, index, line });
        }
    }
    found
}

/// The first use in `merged` on a line that `adder` has more often than
/// `base`.
fn added_use<'s, 'a>(base: &[Use], adder: &[Use], merged: Vec<Use<'s, 'a>>) -> Option<Use<'s, 'a>> {
    // How often each line of base has a use, counted down by the adder's.
    let mut old: HashMap<&str, usize> = HashMap::new();
    for used in base {
        *old.entry(used.line).or_default() += 1;
    }
    let mut new = Vec::new();
    for used in adder {
        match old.get_mut(used.line) {
            Some(left) if *left > 0 => *left -= 1,
            _ => new.push(used.line),
        }
    }
    merged.into_iter().find(|used| new.contains(&used.line))
}

fn without_dash(line: &str) -> &str {
    let line = line.trim();
    line.strip_prefix("- ").map_or(line, str::trim_start)
}

/// The column of the job's own keys.
fn job_level(job: &Job) -> Option<usize> {
    job.body.iter().find(|l| !is_trivia(l)).map(|l| indent(l))
}

/// Whether the result of the step at position `from` can be read in `scalar`,
/// at the line `index` of the body of `job`.
fn works_at(job: &Job, steps: &Steps, from: usize, scalar: &Scalar, index: usize) -> bool {
    if steps.body.contains(&index) {
        // An `if:` deeper than the step's keys is an input, not a condition.
        return (steps.list.iter().skip(from + 1))
            .any(|s| s.body.contains(&index) && (!scalar.whole || scalar.column == s.column));
    }
    let Some(level) = job_level(job) else {
        return false;
    };
    let key = |line: &&str| yaml_split_key(line.trim_start()).0.map(str::to_string);
    let above = job.body.get(..=index).unwrap_or_default();
    let owner = (above.iter().rev())
        .find(|l| !is_trivia(l) && indent(l) == level)
        .and_then(key);
    match owner.as_deref() {
        Some("outputs") => !scalar.whole,
        // Its `name:` can't read a step.
        Some("environment") => above.last().and_then(key).as_deref() == Some("url"),
        _ => false,
    }
}

/// The lines of a step without its `id:`, blank lines and comments.
fn step_lines<'a>(job: &Job<'a>, step: &Step) -> Vec<&'a str> {
    let id = step.id.map(|(_, index)| index);
    let lines = job.body.iter().enumerate();
    lines
        .take(step.body.end)
        .skip(step.body.start)
        .filter(|(i, l)| Some(*i) != id && !is_trivia(l))
        .map(|(i, l)| match i == step.body.start {
            true => without_dash(l),
            false => l.trim(),
        })
        .collect()
}

/// The new id of the step `lost`: the one id that is new in `remover`'s job on
/// a step that is otherwise the same, unless another lost step was too.
fn step_renamed_to<'a>(
    lost: &Step,
    jobs: [&Job<'a>; 4],
    steps: &[Steps<'a>; 4],
    remover: usize,
) -> Option<&'a str> {
    let want = step_lines(jobs[BASE], lost);
    if want.is_empty() {
        return None;
    }
    // The ids of steps like `lost` that `v` has and `other` has not.
    let only_in = |v: usize, other: usize| -> Vec<&'a str> {
        (steps[v].list.iter())
            .filter_map(|s| Some((s, s.id?.0)))
            .filter(|(s, id)| steps[other].position(id).is_none() && step_lines(jobs[v], s) == want)
            .map(|(_, id)| id)
            .collect()
    };
    match (
        only_in(remover, BASE).as_slice(),
        only_in(BASE, remover).len(),
    ) {
        ([new], 1) => Some(new),
        _ => None,
    }
}

/// One entry of a block map, such as a job's `outputs:`.
struct Output<'a> {
    name: &'a str,
    /// Its value as written: the rest of its line, then the lines below it.
    value: Vec<&'a str>,
}

impl Output<'_> {
    /// Whether nothing could ever be read from it.
    fn is_blank(&self) -> bool {
        let value = self.value.first().map_or("", |v| yaml_uncommented(v));
        self.value.len() < 2 && matches!(value, "" | "''" | "\"\"" | "~" | "null")
    }
}

/// The output `name`, compared without case as GitHub does.
fn output<'o, 'a>(outputs: &'o [Output<'a>], name: &str) -> Option<&'o Output<'a>> {
    outputs.iter().find(|o| o.name.eq_ignore_ascii_case(name))
}

/// The entries of the job's `outputs:`, empty without one. `None` if they
/// can't be read with certainty, or are in another file (`uses:`).
fn outputs<'a>(job: &Job<'a>) -> Option<Vec<Output<'a>>> {
    let Some(level) = job_level(job) else {
        return Some(Vec::new());
    };
    let mut found: Vec<Output> = Vec::new();
    let mut seen = false;
    let mut inside = false;
    let mut item_column = None;
    for &line in job.body.iter().filter(|l| !is_trivia(l)) {
        let column = indent(line);
        let own = line.trim();
        if column < level {
            return None;
        }
        if column == level {
            if own.starts_with('-') && !inside {
                continue; // a list may be at the column of its key
            }
            let (Some(key), value) = yaml_split_key(own) else {
                return None;
            };
            let key = key.trim_end();
            inside = key == "outputs";
            if key == "uses" || (inside && (seen || !yaml_uncommented(value).is_empty())) {
                return None;
            }
            seen |= inside;
            continue;
        }
        if !inside {
            continue;
        }
        let item_column = *item_column.get_or_insert(column);
        if column > item_column {
            found.last_mut()?.value.push(own);
            continue;
        }
        let (Some(name), value) = yaml_split_key(own) else {
            return None;
        };
        let name = name.trim_end();
        if column < item_column || !is_id(name) || output(&found, name).is_some() {
            return None;
        }
        found.push(Output {
            name,
            value: vec![value],
        });
    }
    (!seen || !found.is_empty()).then_some(found)
}

/// The jobs of a version from top to bottom.
fn in_order<'j, 'a>(jobs: &'j Jobs<'a>) -> Vec<(&'j String, &'j Job<'a>)> {
    let mut list: Vec<_> = jobs.iter().collect();
    list.sort_by_key(|(_, job)| job.at.first().copied());
    list
}

/// The uses of a job output that one side removed and the other added.
fn lost_outputs(path: &str, versions: &[Jobs; 4], found: &mut Vec<Finding>) {
    for (key, base) in in_order(&versions[BASE]) {
        let [Some(ours), Some(theirs), Some(merged)] =
            [OURS, THEIRS, MERGED].map(|v| versions[v].get(key))
        else {
            continue;
        };
        if ours.body == base.body && theirs.body == base.body {
            continue;
        }
        let [Some(b), Some(o), Some(t), Some(m)] = [base, ours, theirs, merged].map(outputs) else {
            continue;
        };
        let declared = [b, o, t, m];
        for lost in &declared[BASE] {
            lost_output(path, versions, (key, base.id), &declared, lost, found);
        }
    }
}

/// A finding for each job that reads the output `lost` of the job `key`
/// (written `id`), if one side removed that output and the other added the use.
fn lost_output(
    path: &str,
    versions: &[Jobs; 4],
    (key, id): (&str, &str),
    declared: &[Vec<Output>; 4],
    lost: &Output,
    found: &mut Vec<Finding>,
) {
    let name = lost.name;
    let has = |v: usize| output(&declared[v], name).is_some();
    let side = match (has(OURS), has(THEIRS), has(MERGED)) {
        (false, true, false) => MergeSide::Ours,
        (true, false, false) => MergeSide::Theirs,
        _ => return,
    };
    let (remover, adder) = (side.version(), side.other().version());
    if lost.is_blank() || mentions_output(&versions[remover], key, name) {
        return; // broken before the merge
    }
    let change = match output_renamed_to(lost, &declared[BASE], &declared[remover]) {
        Some(to) => format!("renamed the output `{name}` of the job `{id}` to `{to}`"),
        None => format!("removed the output `{name}` of the job `{id}`"),
    };
    let read = format!("{key}.outputs.{name}");
    for (reader, merged) in in_order(&versions[MERGED]) {
        let Some(added) = versions[adder].get(reader) else {
            continue;
        };
        let waits = |job: &Job| needs(job).is_some_and(|n| lists(&n, key));
        if !waits(merged) || !waits(added) {
            continue;
        }
        let old = versions[BASE].get(reader);
        let old_values = old.map(scalars).unwrap_or_default();
        let old_uses = old.map_or(Vec::new(), |job| output_uses(&old_values, job, &read));
        let added_values = scalars(added);
        let added_uses = output_uses(&added_values, added, &read);
        let values = scalars(merged);
        let uses = output_uses(&values, merged, &read);
        let Some(used) = added_use(&old_uses, &added_uses, uses) else {
            continue;
        };
        let Some(line) = merged.at.get(used.index) else {
            continue;
        };
        found.push(Finding {
            path: Some(path.to_string()),
            kind: FindingKind::BrokenReference,
            symbol: name.to_string(),
            side: Some(side),
            message: format!(
                "{} {change}, but {} added `{}` to `{}` (line {line})",
                side.name(),
                side.other().name(),
                used.text,
                merged.id
            ),
        });
    }
}

/// Whether any job, even in a comment, reads the output `name` of `job`.
fn mentions_output(jobs: &Jobs, job: &str, name: &str) -> bool {
    let (job, name) = (job.to_ascii_lowercase(), name.to_ascii_lowercase());
    let names = [
        format!("needs.{job}.outputs.{name}"),
        format!("needs.{job}.outputs['{name}']"),
        format!("needs['{job}'].outputs.{name}"),
        format!("needs['{job}'].outputs['{name}']"),
    ];
    jobs.values().any(|job| mentions(job, &names))
}

/// The uses of `needs.<read>` in `job`, where `read` is `<id>.outputs.<name>`.
fn output_uses<'s, 'a>(scalars: &'s [Scalar], job: &Job<'a>, read: &str) -> Vec<Use<'s, 'a>> {
    // An output is a string, so `ver.x` was always empty.
    let is_output = |text: &str| text.len() == "needs.".len() + read.len();
    let counts = |scalar: &Scalar, index| !scalar.whole || is_condition(job, scalar, index);
    uses(scalars, job, ("needs.", read), is_output, counts)
}

/// Whether the `if:` with the value `scalar`, at the line `index` of the body
/// of `job`, is the condition of the job or of a step, not an input.
fn is_condition(job: &Job, scalar: &Scalar, index: usize) -> bool {
    job_level(job) == Some(scalar.column)
        || steps(job).is_some_and(|steps| {
            (steps.list.iter()).any(|s| s.body.contains(&index) && s.column == scalar.column)
        })
}

/// The new name of the output `lost`: the one output that is new in `after`
/// with the same value, unless another lost output had that value too.
fn output_renamed_to<'a>(
    lost: &Output,
    before: &[Output],
    after: &[Output<'a>],
) -> Option<&'a str> {
    let mut new = (after.iter())
        .filter(|o| o.value == lost.value && output(before, o.name).is_none())
        .map(|o| o.name);
    let found = new.next()?;
    let lost_alike = (before.iter())
        .filter(|o| o.value == lost.value && output(after, o.name).is_none())
        .count();
    (new.next().is_none() && lost_alike == 1).then_some(found)
}

/// The `strategy.matrix` of a job.
#[derive(Default)]
struct Matrix<'a> {
    /// Its own keys, without `include` and `exclude`.
    keys: Vec<Output<'a>>,
    /// The keys that the entries of `include` and `exclude` name.
    listed: Vec<&'a str>,
}

impl Matrix<'_> {
    fn has(&self, name: &str) -> bool {
        output(&self.keys, name).is_some() || lists(&self.listed, name)
    }
}

/// The entries of the block map in `lines`, which have no blank lines or
/// comments. The lines below a key stay as written. `None` if any line can't
/// be read with certainty.
fn entries<'a>(lines: &[&'a str]) -> Option<Vec<Output<'a>>> {
    let mut found: Vec<Output> = Vec::new();
    let Some(level) = lines.first().map(|l| indent(l)) else {
        return Some(found);
    };
    for &line in lines {
        let column = indent(line);
        let own = line.trim();
        // A list may be at the column of its key.
        if column > level || (column == level && (own == "-" || own.starts_with("- "))) {
            found.last_mut()?.value.push(line);
            continue;
        }
        let (Some(name), value) = yaml_split_key(own) else {
            return None;
        };
        let name = name.trim_end();
        if column < level || !is_id(name) || output(&found, name).is_some() {
            return None;
        }
        found.push(Output {
            name,
            value: vec![value],
        });
    }
    Some(found)
}

/// The lines below the key of `entry`, if its value is there and not beside
/// the key.
fn block<'o, 'a>(entry: &'o Output<'a>) -> Option<&'o [&'a str]> {
    let (first, below) = entry.value.split_first()?;
    (yaml_uncommented(first).is_empty() && !below.is_empty()).then_some(below)
}

/// The matrix of `job`, empty without one. `None` if it can't be read with
/// certainty.
fn matrix<'a>(job: &Job<'a>) -> Option<Matrix<'a>> {
    let lines: Vec<&str> = (job.body.iter().copied())
        .filter(|l| !is_trivia(l))
        .collect();
    let job = entries(&lines)?;
    let Some(strategy) = output(&job, "strategy") else {
        return Some(Matrix::default());
    };
    let strategy = entries(block(strategy)?)?;
    let Some(matrix) = output(&strategy, "matrix") else {
        return Some(Matrix::default());
    };
    let mut found = Matrix::default();
    for entry in entries(block(matrix)?)? {
        if lists(&["include", "exclude"], entry.name) {
            item_keys(block(&entry)?, &mut found.listed)?;
        } else {
            found.keys.push(entry);
        }
    }
    Some(found)
}

/// Push the keys of each map in the block list `lines` onto `keys`. `None` if
/// an item is anything but a block map that starts beside its dash.
fn item_keys<'a>(lines: &[&'a str], keys: &mut Vec<&'a str>) -> Option<()> {
    let level = indent(lines.first()?);
    let mut key_column = level;
    for &line in lines {
        let column = indent(line);
        let mut own = line.trim();
        if column == level {
            own = own.strip_prefix("- ")?.trim_start();
            key_column = line.trim_end().len() - own.len();
        } else if column > key_column {
            continue; // inside the value of a key
        } else if column != key_column {
            return None;
        }
        let name = yaml_split_key(own).0?.trim_end();
        if !is_id(name) {
            return None;
        }
        keys.push(name);
    }
    Some(())
}

/// The uses of a matrix key that one side removed and the other added.
fn lost_matrix_keys(path: &str, versions: &[Jobs; 4], found: &mut Vec<Finding>) {
    for (key, merged) in in_order(&versions[MERGED]) {
        if !merged.body.iter().any(|l| l.contains("matrix.")) {
            continue;
        }
        let [Some(base), Some(ours), Some(theirs)] =
            [BASE, OURS, THEIRS].map(|v| versions[v].get(key))
        else {
            continue;
        };
        if ours.body == base.body || theirs.body == base.body {
            continue;
        }
        let jobs = [base, ours, theirs, merged];
        let [Some(b), Some(o), Some(t), Some(m)] = jobs.map(matrix) else {
            continue;
        };
        let matrices = [b, o, t, m];
        found.extend(
            (matrices[BASE].keys.iter())
                .filter_map(|lost| lost_matrix_key(path, jobs, &matrices, lost)),
        );
    }
}

/// The finding for the matrix key `lost` of the base version, if one side
/// removed it and the other added a use of it.
fn lost_matrix_key(
    path: &str,
    jobs: [&Job; 4],
    matrices: &[Matrix; 4],
    lost: &Output,
) -> Option<Finding> {
    let name = lost.name;
    let has = |v: usize| matrices[v].has(name);
    let side = match (has(OURS), has(THEIRS), has(MERGED)) {
        (false, true, false) => MergeSide::Ours,
        (true, false, false) => MergeSide::Theirs,
        _ => return None,
    };
    let (remover, adder) = (side.version(), side.other().version());
    output(&matrices[adder].keys, name)?;
    let is_empty_list = matches!(lost.value.as_slice(), [v] if yaml_uncommented(v) == "[]");
    let lower = name.to_ascii_lowercase();
    let names = [format!("matrix.{lower}"), format!("matrix['{lower}']")];
    if lost.is_blank() || is_empty_list || mentions(jobs[remover], &names) {
        return None; // broken before the merge
    }

    let read = ("matrix.", name);
    let old_values = scalars(jobs[BASE]);
    let old = uses(&old_values, jobs[BASE], read, |_| true, |_, _| true);
    let works_in = |job| move |scalar: &Scalar, index| matrix_works(job, scalar, index);
    let added_values = scalars(jobs[adder]);
    let added = uses(
        &added_values,
        jobs[adder],
        read,
        |_| true,
        works_in(jobs[adder]),
    );
    let values = scalars(jobs[MERGED]);
    let merged = uses(
        &values,
        jobs[MERGED],
        read,
        |_| true,
        works_in(jobs[MERGED]),
    );
    let used = added_use(&old, &added, merged)?;
    let line = jobs[MERGED].at.get(used.index)?;

    let job = jobs[MERGED].id;
    let change = match output_renamed_to(lost, &matrices[BASE].keys, &matrices[remover].keys) {
        Some(to) => format!("renamed the matrix key `{name}` of `{job}` to `{to}`"),
        None => format!("removed the matrix key `{name}` from `{job}`"),
    };
    Some(Finding {
        path: Some(path.to_string()),
        kind: FindingKind::BrokenReference,
        symbol: name.to_string(),
        side: Some(side),
        message: format!(
            "{} {change}, but {} added `{}` (line {line})",
            side.name(),
            side.other().name(),
            used.text
        ),
    })
}

/// Whether the matrix can be read in `scalar`, at the line `index` of the body
/// of `job`: the "Context availability" table of GitHub's docs.
fn matrix_works(job: &Job, scalar: &Scalar, index: usize) -> bool {
    let Some(level) = job_level(job) else {
        return false;
    };
    let above = job.body.get(..=index).unwrap_or_default();
    let owner = (above.iter().rev())
        .find(|l| !is_trivia(l) && indent(l) == level && !l.trim_start().starts_with('-'))
        .and_then(|l| yaml_split_key(l.trim_start()).0);
    match owner.map(str::trim_end) {
        Some("steps") => {
            // The table has none of these keys of a step.
            let line = above.last().map_or("", |l| without_dash(l));
            let unlisted = ["id:", "uses:", "shell:"];
            !unlisted.iter().any(|key| line.starts_with(key))
                && (!scalar.whole || is_condition(job, scalar, index))
        }
        Some(
            "runs-on" | "name" | "env" | "container" | "services" | "concurrency" | "environment"
            | "outputs" | "defaults" | "timeout-minutes" | "continue-on-error" | "with" | "secrets",
        ) => !scalar.whole,
        _ => false,
    }
}
