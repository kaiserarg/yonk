//! `yonk bench`: count the cross-file conflict links the merge driver makes
//! (bead yonk-slg.61; the rule is yonk-slg.60's, in
//! `yonk_core::checks::crossfile_conflicts`).
//!
//! During a `git merge`, a file whose entity merge is clean but whose new
//! code uses an entity left in conflict in another file of the same merge
//! is linked to that conflict. The driver says so on stderr, one line per
//! link, in one of three forms ([`LinkKind`]):
//!
//! - `kept`: git's line merge conflicts the file too, so the driver keeps
//!   git's conflict instead of its clean entity merge. prometheus
//!   f6beddd492fd `cmd/prometheus/features_test.go` is one. The bench counts
//!   it as **caught** (`crossfile_caught`): Yonk would otherwise have removed
//!   that conflict and merged a false clean file, so it is neither a removed
//!   conflict nor an added one (git conflicts it as well).
//! - `late`: git merged the file before the conflicting one (it merges
//!   paths in reverse order), so the file stays clean and the later
//!   conflict names it. Still a removed conflict, but **flagged**
//!   (`crossfile_flagged`) as one to review.
//! - `as_git`: git's line merge is clean too; the driver only reports it
//!   (`crossfile_findings`).
//!
//! Read from the Yonk run's stderr ([`MergeView::stderr`]); nothing is
//! merged again.

use std::collections::{BTreeSet, HashMap};

use serde_json::{json, Value};

use super::replay::{MergeRecord, MergeView, Run};

/// How the driver handled one cross-file link (see the module docs).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum LinkKind {
    /// git's conflict kept: caught.
    Kept,
    /// Merged cleanly before the conflicting file; reported late: flagged.
    Late,
    /// Clean with git too; reported only.
    AsGit,
}

impl LinkKind {
    pub fn label(self) -> &'static str {
        match self {
            LinkKind::Kept => "kept",
            LinkKind::Late => "late",
            LinkKind::AsGit => "as_git",
        }
    }
}

/// One cross-file link: `file`'s new code uses `name`, which conflicts in
/// `other`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Link {
    pub file: String,
    pub name: String,
    pub other: String,
    pub kind: LinkKind,
}

const PREFIX: &str = "yonk merge: ";
const KEPT: &str = ": kept git's conflict: its new code uses `";
const LATE: &str = ": merged cleanly, but its new code uses `";
const AS_GIT: &str = ": merged cleanly, as git does, but its new code uses `";
const WHICH: &str = "`, which conflicts in ";
const REVIEW: &str = "; review it when you resolve ";

/// The cross-file links in a merge's stderr, sorted and deduplicated. Other
/// lines are ignored; a line that starts like a link but does not parse is
/// skipped, never an error.
pub fn parse_links(stderr: &str) -> Vec<Link> {
    let mut out: BTreeSet<Link> = BTreeSet::new();
    for line in stderr.lines() {
        let Some(rest) = line.trim_end().strip_prefix(PREFIX) else {
            continue;
        };
        if let Some(link) = parse_one(rest) {
            out.insert(link);
        }
    }
    out.into_iter().collect()
}

fn parse_one(rest: &str) -> Option<Link> {
    let (kind, marker) = [
        (LinkKind::Kept, KEPT),
        (LinkKind::AsGit, AS_GIT),
        (LinkKind::Late, LATE),
    ]
    .into_iter()
    .find(|(_, m)| rest.contains(m))?;
    let (file, tail) = rest.split_once(marker)?;
    let (name, tail) = tail.split_once(WHICH)?;
    let other = match kind {
        LinkKind::Kept => tail,
        LinkKind::Late | LinkKind::AsGit => tail.split_once(REVIEW).map_or(tail, |(o, _)| o),
    };
    if file.is_empty() || name.is_empty() || other.is_empty() {
        return None;
    }
    Some(Link {
        file: file.to_owned(),
        name: name.to_owned(),
        other: other.to_owned(),
        kind,
    })
}

/// Counts for one merge.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct MergeLinks {
    /// Every link the driver reported.
    pub links: Vec<Link>,
    /// Files whose conflict the link kept (both git and Yonk conflict),
    /// sorted.
    pub caught: Vec<String>,
    /// Files Yonk merged cleanly where git conflicts, linked to a conflict
    /// in a file merged later, sorted.
    pub flagged: Vec<String>,
    /// Files clean with both, linked to a conflict, sorted.
    pub findings: Vec<String>,
}

impl MergeLinks {
    /// Classify `links` against the Yonk run's and git's conflicted files
    /// (both sorted). A file counts once per class, whatever number of links
    /// it has; a link whose file's state does not match its kind (the
    /// driver's view of git's line merge differs from git's own) counts in
    /// no class.
    pub fn classify(
        links: Vec<Link>,
        yonk_conflicted: &[String],
        git_conflicted: &[String],
    ) -> Self {
        let has = |list: &[String], f: &str| list.binary_search_by(|p| p.as_str().cmp(f)).is_ok();
        let mut caught = BTreeSet::new();
        let mut flagged = BTreeSet::new();
        let mut findings = BTreeSet::new();
        for l in &links {
            let (y, g) = (has(yonk_conflicted, &l.file), has(git_conflicted, &l.file));
            match (l.kind, y, g) {
                (LinkKind::Kept, true, true) => caught.insert(l.file.clone()),
                (LinkKind::Late, false, true) => flagged.insert(l.file.clone()),
                (LinkKind::AsGit, false, false) => findings.insert(l.file.clone()),
                _ => false,
            };
        }
        MergeLinks {
            links,
            caught: caught.into_iter().collect(),
            flagged: flagged.into_iter().collect(),
            findings: findings.into_iter().collect(),
        }
    }
}

/// Cross-file links per merge, collected through [`CrossFile::inspect`].
#[derive(Debug, Default)]
pub struct CrossFile {
    by_merge: HashMap<String, MergeLinks>,
}

impl CrossFile {
    /// Read the links of a Yonk run (the plain git run has none).
    pub fn inspect(&mut self, view: &MergeView<'_>) {
        if view.run != Run::Yonk {
            return;
        }
        let links = parse_links(view.stderr);
        // A retried merge replaces its earlier view.
        self.by_merge.remove(&view.merge.commit);
        if links.is_empty() {
            return;
        }
        let m = MergeLinks::classify(links, view.conflicted, view.git_conflicted);
        self.by_merge.insert(view.merge.commit.clone(), m);
    }

    /// The links of `commit`, if any.
    pub fn get(&self, commit: &str) -> Option<&MergeLinks> {
        self.by_merge.get(commit)
    }

    /// `(caught, flagged, findings)` summed over `records`.
    pub fn totals(&self, records: &[MergeRecord]) -> (usize, usize, usize) {
        records
            .iter()
            .filter_map(|r| self.get(&r.commit))
            .fold((0, 0, 0), |(c, f, n), m| {
                (
                    c + m.caught.len(),
                    f + m.flagged.len(),
                    n + m.findings.len(),
                )
            })
    }

    /// Add `crossfile_caught`, `crossfile_flagged` and `crossfile_findings`
    /// (ints) to `summary`, and to every merge the same three counts, the
    /// files of each (`crossfile_caught_files`, ...) and `crossfile_links`
    /// (array of `{file, name, other, kind}`, `kind` one of `kept`, `late`,
    /// `as_git`), matched by commit.
    pub fn add_to_json(&self, doc: &mut Value, records: &[MergeRecord]) {
        let (caught, flagged, findings) = self.totals(records);
        if let Some(summary) = doc.get_mut("summary").and_then(Value::as_object_mut) {
            summary.insert("crossfile_caught".into(), json!(caught));
            summary.insert("crossfile_flagged".into(), json!(flagged));
            summary.insert("crossfile_findings".into(), json!(findings));
        }
        let empty = MergeLinks::default();
        if let Some(merges) = doc.get_mut("merges").and_then(Value::as_array_mut) {
            for m in merges {
                let Some(obj) = m.as_object_mut() else {
                    continue;
                };
                let links = obj
                    .get("commit")
                    .and_then(Value::as_str)
                    .and_then(|c| self.get(c))
                    .unwrap_or(&empty);
                obj.insert("crossfile_caught".into(), json!(links.caught.len()));
                obj.insert("crossfile_caught_files".into(), json!(links.caught));
                obj.insert("crossfile_flagged".into(), json!(links.flagged.len()));
                obj.insert("crossfile_flagged_files".into(), json!(links.flagged));
                obj.insert("crossfile_findings".into(), json!(links.findings.len()));
                obj.insert(
                    "crossfile_links".into(),
                    Value::Array(
                        links
                            .links
                            .iter()
                            .map(|l| {
                                json!({
                                    "file": l.file,
                                    "name": l.name,
                                    "other": l.other,
                                    "kind": l.kind.label(),
                                })
                            })
                            .collect(),
                    ),
                );
            }
        }
    }

    /// The human report's section, preceded by a blank line, when any
    /// merge has a cross-file link; empty otherwise.
    pub fn render_text(&self, records: &[MergeRecord]) -> String {
        let (caught, flagged, findings) = self.totals(records);
        if caught + flagged + findings == 0 {
            return String::new();
        }
        let mut out = format!(
            "\nCross-file conflict links: {caught} caught (git's conflict kept: new code uses an entity that conflicts in another file), {flagged} removed conflicts flagged for review, {findings} clean files reported.\n"
        );
        for r in records {
            let Some(m) = self.get(&r.commit) else {
                continue;
            };
            let short = r.commit.get(..12).unwrap_or(&r.commit);
            for l in &m.links {
                out.push_str(&format!(
                    "  {short} {} ({}): uses `{}`, which conflicts in {}\n",
                    l.file,
                    l.kind.label(),
                    l.name,
                    l.other
                ));
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const STDERR: &str = "\
yonk merge: cmd/prometheus/features_test.go: kept git's conflict: its new code uses `flagConfig.setFeatureListOptions`, which conflicts in cmd/prometheus/main.go
Auto-merging cmd/prometheus/main.go
yonk merge: a_test.go: merged cleanly, but its new code uses `helper`, which conflicts in a.go; review it when you resolve a.go
yonk merge: b.go: merged cleanly, as git does, but its new code uses `T.f`, which conflicts in c.go; review it when you resolve c.go
yonk merge: cmd/prometheus/features_test.go: kept git's conflict: its new code uses `flagConfig.setFeatureListOptions`, which conflicts in cmd/prometheus/main.go
yonk merge: broken: kept git's conflict: its new code uses `x
yonk merge: some other note
";

    fn link(file: &str, name: &str, other: &str, kind: LinkKind) -> Link {
        Link {
            file: file.into(),
            name: name.into(),
            other: other.into(),
            kind,
        }
    }

    #[test]
    fn parses_each_driver_message_form() {
        assert_eq!(
            parse_links(STDERR),
            vec![
                link("a_test.go", "helper", "a.go", LinkKind::Late),
                link("b.go", "T.f", "c.go", LinkKind::AsGit),
                link(
                    "cmd/prometheus/features_test.go",
                    "flagConfig.setFeatureListOptions",
                    "cmd/prometheus/main.go",
                    LinkKind::Kept
                ),
            ]
        );
        assert!(parse_links("").is_empty());
        assert!(parse_links("CONFLICT (content): Merge conflict in a.go\n").is_empty());
    }

    #[test]
    fn classifies_against_conflicted_files() {
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        let yonk = s(&[
            "a.go",
            "c.go",
            "cmd/prometheus/features_test.go",
            "cmd/prometheus/main.go",
        ]);
        let git = s(&[
            "a.go",
            "a_test.go",
            "cmd/prometheus/features_test.go",
            "cmd/prometheus/main.go",
        ]);
        let m = MergeLinks::classify(parse_links(STDERR), &yonk, &git);
        assert_eq!(m.caught, ["cmd/prometheus/features_test.go"]);
        assert_eq!(m.flagged, ["a_test.go"]);
        assert_eq!(m.findings, ["b.go"]);
        assert_eq!(m.links.len(), 3);

        // A kept link on a file Yonk did not leave conflicted is not caught.
        let m = MergeLinks::classify(parse_links(STDERR), &[], &git);
        assert!(m.caught.is_empty());
    }

    #[test]
    fn json_counts_a_kept_link_as_caught_not_removed() {
        let rec = MergeRecord {
            commit: "f6beddd492fd04a7285c7ffd8b38aa818d8b5287".into(),
            clean_diffs: vec![],
            git_conflicted_files: vec!["main.go".into(), "main_test.go".into()],
            yonk_conflicted_files: vec!["main.go".into(), "main_test.go".into()],
            yonk_matches_human: None,
            validation_rejections: Vec::new(),
            removed_vs_human: vec![],
            caught_break_files: vec![],
            refused_clean_files: vec![],
        };
        let mut cf = CrossFile::default();
        let links = parse_links(
            "yonk merge: main_test.go: kept git's conflict: its new code uses `run`, which conflicts in main.go\n",
        );
        cf.by_merge.insert(
            rec.commit.clone(),
            MergeLinks::classify(links, &rec.yonk_conflicted_files, &rec.git_conflicted_files),
        );
        let records = [rec];
        let summary = super::super::replay::BenchSummary::from_records(&records, 0);
        let mut doc = super::super::report::json_document(&summary, &records);
        cf.add_to_json(&mut doc, &records);
        assert_eq!(doc["summary"]["crossfile_caught"], 1);
        assert_eq!(doc["summary"]["crossfile_flagged"], 0);
        assert_eq!(doc["summary"]["conflicts_removed"], 0);
        let m = &doc["merges"][0];
        assert_eq!(m["crossfile_caught_files"][0], "main_test.go");
        assert_eq!(m["crossfile_links"][0]["kind"], "kept");
        assert_eq!(m["crossfile_links"][0]["other"], "main.go");
        let text = cf.render_text(&records);
        assert!(text.contains("1 caught"), "{text}");
        assert!(text.contains("f6beddd492fd main_test.go (kept)"), "{text}");
        assert!(CrossFile::default().render_text(&records).is_empty());
    }
}
