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
//! Only files directly in `.github/workflows/` count, and only when both
//! sides changed them. A line scanner finds the jobs; whatever it can't read
//! with certainty (a templated job id, `needs: ${{ … }}`, an inline map)
//! gives no finding. Before anything is reported, all four versions must
//! also be YAML that the structural reader (`structured/yaml.rs`) accepts.
//! Job ids are compared without case, as GitHub does.

use super::{
    is_yaml_block_header, yaml_quoted, yaml_split_key, yaml_uncommented, FileVersions, Finding,
    FindingKind, MergeSide, BASE, MAX_FILE_BYTES, MERGED, OURS, THEIRS,
};
use crate::structured::{yaml, Structured};
use std::borrow::Cow;
use std::collections::HashMap;

/// One job of a workflow: its id as written, and the lines below its key.
struct Job<'a> {
    id: &'a str,
    body: Vec<&'a str>,
}

/// The jobs of a workflow by lowercase id.
type Jobs<'a> = HashMap<String, Job<'a>>;

/// Push a finding onto `out` for each job of a merged workflow that needs a
/// job one side removed, where the other side added that need.
pub(super) fn removed_needs(files: &[FileVersions], out: &mut Vec<Finding>) {
    for f in files {
        if is_workflow(f.path) && both_changed(f) && f.merged.contains("needs") {
            // `None`: something in the file can't be read with certainty.
            let _ = check_file(f, out);
        }
    }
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

fn check_file(f: &FileVersions, out: &mut Vec<Finding>) -> Option<()> {
    let sides = [jobs(f.base)?, jobs(f.ours)?, jobs(f.theirs)?];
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
    if removed.is_empty() {
        return None;
    }
    let merged = jobs(f.merged)?;
    removed.retain(|id, _| !merged.contains_key(*id));
    if removed.is_empty() {
        return None;
    }

    let mut found = Vec::new();
    for (key, job) in &merged {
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
                    path: Some(f.path.to_string()),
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
    // The strict reader costs a parse, so it runs only for a file with
    // something to report.
    if !found.is_empty()
        && [f.base, f.ours, f.theirs, f.merged]
            .into_iter()
            .all(is_readable)
    {
        out.append(&mut found);
    }
    Some(())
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
    let mut lines = text.trim_start_matches('\u{feff}').lines();
    let value = lines.find_map(|l| match yaml_split_key(l) {
        (Some("jobs"), value) => Some(value),
        _ => None,
    })?;
    if !yaml_uncommented(value).is_empty() {
        return None;
    }
    let mut jobs = Jobs::new();
    let mut level = None;
    let mut current: Option<Job> = None;
    for line in lines {
        let column = indent(line);
        if is_trivia(line) {
            // Deeper than the job's key it may be a line of a script.
            if let Some(job) = current.as_mut().filter(|_| Some(column) > level) {
                job.body.push(line);
            }
            continue;
        }
        if column == 0 {
            break;
        }
        let level = *level.get_or_insert(column);
        if column > level {
            current.as_mut()?.body.push(line);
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
        };
        add_job(&mut jobs, current.replace(next))?;
    }
    add_job(&mut jobs, current)?;
    Some(jobs)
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
    // A block scalar: the column its lines are deeper than, whether it is
    // the value of an `if:` and of a `run:`, and its text.
    let mut block: Option<(usize, bool, bool, String)> = None;
    for line in &job.body {
        let mut column = indent(line);
        let mut rest = line.trim_start_matches(' ').trim_end();
        if let Some((owner, _, script, text)) = &mut block {
            if rest.is_empty() || column > *owner {
                // An empty value in a shell comment breaks nothing.
                if !(*script && rest.starts_with('#')) {
                    text.push_str(rest);
                    text.push('\n');
                }
                continue;
            }
        }
        if let Some(found) = block
            .take()
            .and_then(|(_, cond, _, t)| use_in(&t, cond, id))
        {
            return Some(found);
        }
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
        let condition = key == Some("if");
        if is_yaml_block_header(value) {
            block = Some((owner, condition, key == Some("run"), String::new()));
            continue;
        }
        let scalar = match yaml_quoted(value) {
            Some((text, _)) if value.starts_with('\'') => Cow::Owned(text.replace("''", "'")),
            Some((text, _)) => Cow::Borrowed(text),
            None => Cow::Borrowed(yaml_uncommented(value)),
        };
        if let Some(found) = use_in(&scalar, condition, id) {
            return Some(found);
        }
    }
    block.and_then(|(_, condition, _, text)| use_in(&text, condition, id))
}

/// The first `needs.<id>` in the expressions of `text`: inside `${{ }}`, or
/// anywhere if the whole text is one (`if:`). String literals don't count.
fn use_in(text: &str, whole: bool, id: &str) -> Option<String> {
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
                if let Some(found) = use_at(rest, id) {
                    return Some(found.to_string());
                }
            }
        }
        previous = c;
    }
    None
}

/// `needs.<id>`, or `needs.<id>.<property>`, at the start of `text`.
fn use_at<'a>(text: &'a str, id: &str) -> Option<&'a str> {
    let context = "needs.";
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
