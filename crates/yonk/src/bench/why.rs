//! `yonk bench --why`: give every file Yonk still leaves conflicted one
//! reason, so the next fixes target the biggest bucket.
//!
//! Classification reads the outcome of the replay's Yonk merge while its temp
//! worktree is still there (a [`MergeView`] of [`Run::Yonk`]): the index
//! stages and Yonk's result with conflict markers. No merge is run again;
//! the three versions of a file are only parsed, the way the merge driver
//! parses them. Reasons, checked in this order:
//!
//! 1. `overridden_attribute`: the repo's own `.gitattributes` set the
//!    file's `merge` attribute (`merge=union`, `-merge`, `merge=binary`, a
//!    custom driver whose line a later line overrides, ...), Yonk's
//!    attribute lines overrode it as `yonk setup` does, and plain git,
//!    merging under the repo's setting, left the file clean. The conflict
//!    comes from the override, not from a merge Yonk does worse (flask's
//!    `CHANGES.rst merge=union`, bead yonk-0s3p); the detail is the repo's
//!    setting. Needs git 2.42+ (the replay skips such merges on older git);
//! 2. `repo_attribute`: Yonk's attribute lines would route the file to
//!    Yonk, but the repo's own `merge` attribute still decides it in the
//!    Yonk run, as after `yonk setup`: a kept `merge=union`, custom driver,
//!    `-merge` or `merge=binary` line (beads yonk-m7lb, yonk-9m6a), or a
//!    deeper `.gitattributes`. Yonk
//!    never merged the file; the detail is the repo's setting;
//! 3. `delete_vs_change`: one side deleted (or renamed away) the file, so
//!    ours' or theirs' index stage is missing;
//! 4. `unsupported_file`: the replay does not route the file to Yonk (and
//!    the repo does not either, see `repo_attribute`), or
//!    Yonk has no language pack and no structured driver for it (the
//!    extension, or the file name when there is none, is recorded);
//! 5. `parse_error`: a version failed to parse, so Yonk fell back to a line
//!    merge;
//! 6. `same_entity_both_sides`: a conflict block lies inside a named entity
//!    (function, class, method, type, constant): both sides changed it and
//!    its line merge conflicts;
//! 7. `delete_vs_edit`: every conflict block in a named entity has one side
//!    empty: that side deleted the lines (a member, statement or the whole
//!    entity) the other side edited. A real conflict, a person's call, so it
//!    is kept apart from the `same_entity_both_sides` a finer merge could
//!    fix. Not when every block, merged again with the base shown, has an
//!    empty base: then both sides inserted at the same place and the merge
//!    style trimmed the lines they share, so the shorter side only looks
//!    deleted. That is `same_entity_both_sides`, detail `nested_insert`
//!    when one side's lines start or end the other's (a PR stacked on one
//!    already squash-merged, bead yonk-mkxc), else `both_inserted`;
//! 8. `toplevel_region`: every conflict block lies outside the named
//!    entities: imports, top-level statements, comments;
//! 9. `structured_clash`: a file with a structured merge (manifest,
//!    lockfile, changelog, Markdown, ...); the detail is
//!    `<format>:<key path>`, the first key both sides changed differently
//!    (`package_json:dependencies.typescript`, `uv_lock:package.cachetools`,
//!    `markdown:Usage`, `pnpm_lock:packages.c@3.0.0`, `requirements:numpy`,
//!    `pom_xml:org.slf4j:slf4j-api`, `csproj:newtonsoft.json`). The structured merge is run again on the three
//!    stages, read-only, and the key is the one it reports
//!    ([`Structured::clash_key`]); that also tells a structural clash from a
//!    fallback to the line merge (`<format>:line_merge`). `?` stands for a
//!    key the format does not name;
//! 10. `other`: anything else (not UTF-8, over the size limit, no conflict
//!     markers to locate (`no_markers`), markers whose ours and theirs
//!     renderings both fail to parse and that name no entity
//!     (`unparsable_rendering`), or the same in a file where no version has
//!     a named entity, so the merge was a line merge of the whole file
//!     (`no_entities`: a build bundle whose code all sits in anonymous
//!     `(function() { ... }).call(this);` wrappers, bead yonk-8u8f), an
//!     error reading the merge).
//!
//! Steps 6 to 8 place each conflict block by parsing the ours and theirs
//! renderings of Yonk's result. When one side deleted a container (a class,
//! a `describe(...)` suite) and the other changed a member in it, Yonk
//! writes one block for the whole container, empty on the deleting side and
//! holding the container (header, members, closer) on the keeping side
//! (bead yonk-89pk), so both renderings parse and the block is placed as
//! `delete_vs_edit` like any other. When neither rendering parses (before
//! yonk-89pk, the member's block landed outside its parent with no header:
//! bead yonk-5cgi; still possible for a shape that merge falls back on),
//! the blocks are placed by the entity each opening marker names
//! (`<<<<<<< ours (yonk: <entity>, <packet>)`); `import` blocks, and blocks
//! without an annotation in a file where others have one, count as top
//! level. A file with no annotated marker (a line merge) stays `other`.
//!
//! A file the merge driver kept conflicted for a cross-file link (its new
//! code uses an entity left in conflict in another file of the merge, so the
//! driver kept git's conflict instead of its clean entity merge; the
//! driver's `kept git's conflict` line on stderr, see [`super::crossfile`])
//! is reported as `crossfile_kept`, whatever the reason above: Yonk could
//! merge it, but chose not to. The detail is `<other file>::<entity>`, the
//! first link (by entity name) the driver reported for the file.
//!
//! A file in the merge's [caught breaks](MergeRecord::caught_break_files)
//! (plain git merged it cleanly, but its result has a broken reference, so
//! Yonk's conflict is wanted) is reported as `caught_break` instead,
//! whatever the reason above: it is not a leftover to fix.

use std::collections::{BTreeMap, HashMap};
use std::ops::Range;
use std::path::Path;

use serde_json::{json, Map, Value};
use yonk_core::structured::{self, json, Format, Structured};
use yonk_core::{line, EntityKind, Language, MergeOptions};

use super::crossfile::{self, LinkKind, MergeLinks};
use super::replay::{routed_to_yonk, MergeRecord, MergeView, Run};

/// Example `(merge, path)` pairs kept per reason in `--json`.
pub const MAX_EXAMPLES: usize = 20;
/// Extensions listed under `unsupported_file` in the text summary.
pub const TOP_EXTENSIONS: usize = 10;
/// Formats and keys listed under `structured_clash` in the text summary.
pub const TOP_CLASHES: usize = 10;

/// Why Yonk left a file conflicted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Reason {
    UnsupportedFile,
    RepoAttribute,
    OverriddenAttribute,
    ParseError,
    SameEntityBothSides,
    DeleteVsEdit,
    ToplevelRegion,
    DeleteVsChange,
    StructuredClash,
    CrossfileKept,
    CaughtBreak,
    Other,
}

impl Reason {
    /// Every reason, in report order.
    pub const ALL: [Reason; 12] = [
        Reason::UnsupportedFile,
        Reason::RepoAttribute,
        Reason::OverriddenAttribute,
        Reason::ParseError,
        Reason::SameEntityBothSides,
        Reason::DeleteVsEdit,
        Reason::ToplevelRegion,
        Reason::DeleteVsChange,
        Reason::StructuredClash,
        Reason::CrossfileKept,
        Reason::CaughtBreak,
        Reason::Other,
    ];

    /// Stable name, as in `--json`.
    pub fn key(self) -> &'static str {
        match self {
            Reason::UnsupportedFile => "unsupported_file",
            Reason::RepoAttribute => "repo_attribute",
            Reason::OverriddenAttribute => "overridden_attribute",
            Reason::ParseError => "parse_error",
            Reason::SameEntityBothSides => "same_entity_both_sides",
            Reason::DeleteVsEdit => "delete_vs_edit",
            Reason::ToplevelRegion => "toplevel_region",
            Reason::DeleteVsChange => "delete_vs_change",
            Reason::StructuredClash => "structured_clash",
            Reason::CrossfileKept => "crossfile_kept",
            Reason::CaughtBreak => "caught_break",
            Reason::Other => "other",
        }
    }
}

/// One conflicted file and its reason.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileWhy {
    pub path: String,
    pub reason: Reason,
    /// For `unsupported_file`, the extension (`.md`) or file name
    /// (`Makefile`); for `repo_attribute` and `overridden_attribute`, the
    /// repo's own setting (`merge=union`, `-merge`); for `structured_clash`,
    /// `<format>:<key path>`; for `same_entity_both_sides`, [`NESTED_INSERT`] or
    /// [`BOTH_INSERTED`] (see [`insert_only`]); for `crossfile_kept`, `<other file>::<entity>`;
    /// for `other`, a short cause. `None` otherwise.
    pub detail: Option<String>,
    /// For a `package.json` `structured_clash`, every key both sides
    /// changed differently that the bump rule does not settle
    /// ([`json::clashes`]), not just the first one `detail` names. Empty
    /// otherwise.
    pub keys: Vec<String>,
}

impl FileWhy {
    fn new(path: &str, reason: Reason, detail: Option<&str>) -> FileWhy {
        FileWhy {
            path: path.to_owned(),
            reason,
            detail: detail.map(str::to_owned),
            keys: Vec::new(),
        }
    }
}

/// The `package.json` dependency sections, as the bump rule reads them.
const DEPENDENCY_SECTIONS: [&str; 4] = [
    "dependencies",
    "devDependencies",
    "peerDependencies",
    "optionalDependencies",
];

/// The key a `package.json` clash counts under: a dependency's section
/// (`dependencies.*`), else the top-level key (`version`, `scripts`, ...).
pub fn package_json_key(key: &str) -> String {
    let top = key.split_once('.').map_or(key, |(t, _)| t);
    if DEPENDENCY_SECTIONS.contains(&top) && top.len() < key.len() {
        format!("{top}.*")
    } else {
        top.to_owned()
    }
}

/// What a `package.json` left conflicted clashes on, from its unsettled
/// keys ([`FileWhy::keys`]) and its `detail`: `version` (the package's own
/// `version` only), `dependencies` (dependency versions only),
/// `version+dependencies` (both, nothing else), `other` (any other key),
/// `line_merge` (a layout the key-wise merge leaves to the line merge) or
/// `unnamed` (no key found).
pub fn package_json_class(f: &FileWhy) -> &'static str {
    if f.detail.as_deref() == Some("package_json:line_merge") {
        return "line_merge";
    }
    if f.keys.is_empty() {
        return "unnamed";
    }
    let (mut version, mut deps) = (false, false);
    for k in &f.keys {
        match package_json_key(k).as_str() {
            "version" => version = true,
            k if k.ends_with(".*") => deps = true,
            _ => return "other",
        }
    }
    match (version, deps) {
        (true, false) => "version",
        (false, true) => "dependencies",
        _ => "version+dependencies",
    }
}

/// `--why` results, collected merge by merge through [`Why::inspect`].
#[derive(Debug, Default)]
pub struct Why {
    /// Merge commit -> its Yonk-conflicted files, classified.
    by_merge: HashMap<String, Vec<FileWhy>>,
}

/// [`Why`] totals over the merges of a run.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct WhyTotals {
    /// Conflicted files per reason.
    pub counts: BTreeMap<Reason, usize>,
    /// `unsupported_file` files per extension or file name.
    pub extensions: BTreeMap<String, usize>,
    /// `structured_clash` files per `<format>:<key path>`.
    pub clashes: BTreeMap<String, usize>,
    /// `package.json` `structured_clash` files per [`package_json_class`].
    pub package_json_classes: BTreeMap<String, usize>,
    /// `package.json` `structured_clash` files per [`package_json_key`]
    /// (a file counts once under each key it clashes on).
    pub package_json_keys: BTreeMap<String, usize>,
    /// Up to [`MAX_EXAMPLES`] `(merge, path)` pairs per reason, in replay
    /// order.
    pub examples: BTreeMap<Reason, Vec<(String, String)>>,
}

impl WhyTotals {
    /// `unsupported_file` extensions, most files first (ties by name).
    pub fn top_extensions(&self) -> Vec<(&str, usize)> {
        most_first(&self.extensions)
    }

    /// `structured_clash` format and key pairs, most files first (ties by
    /// name).
    pub fn top_clashes(&self) -> Vec<(&str, usize)> {
        most_first(&self.clashes)
    }

    /// `structured_clash` formats (the detail before its first `:`), most
    /// files first (ties by name).
    pub fn top_clash_formats(&self) -> Vec<(String, usize)> {
        let mut formats: BTreeMap<&str, usize> = BTreeMap::new();
        for (detail, n) in &self.clashes {
            let format = detail.split_once(':').map_or(detail.as_str(), |(f, _)| f);
            *formats.entry(format).or_default() += n;
        }
        most_first(&formats)
            .into_iter()
            .map(|(f, n)| (f.to_owned(), n))
            .collect()
    }

    pub fn files(&self) -> usize {
        self.counts.values().sum()
    }
}

/// Map entries, most first (ties by key).
fn most_first<K: AsRef<str>>(m: &BTreeMap<K, usize>) -> Vec<(&str, usize)> {
    let mut v: Vec<_> = m.iter().map(|(k, n)| (k.as_ref(), *n)).collect();
    v.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(b.0)));
    v
}

/// `"a 3, b 1"`: the first `limit` entries of a ranked list.
fn top_list<S: AsRef<str>>(v: &[(S, usize)], limit: usize) -> String {
    v.iter()
        .take(limit)
        .map(|(e, n)| format!("{} {n}", e.as_ref()))
        .collect::<Vec<_>>()
        .join(", ")
}

impl Why {
    /// Classify the files of a Yonk run; plain-git views are ignored.
    pub fn inspect(&mut self, view: &MergeView<'_>) {
        if view.run == Run::Yonk {
            let mut files = classify_merge(view);
            mark_crossfile_kept(
                &mut files,
                view.stderr,
                view.conflicted,
                view.git_conflicted,
            );
            self.by_merge.insert(view.merge.commit.clone(), files);
        }
    }

    /// The classified files of one merge (empty if it had none).
    pub fn files(&self, commit: &str) -> &[FileWhy] {
        self.by_merge.get(commit).map_or(&[], Vec::as_slice)
    }

    /// The files of `r`'s merge as reported: those in its caught breaks are
    /// `caught_break` (no detail), the rest as classified.
    fn reported<'a>(&'a self, r: &'a MergeRecord) -> impl Iterator<Item = FileWhy> + 'a {
        self.files(&r.commit).iter().map(|f| {
            if r.caught_break_files.contains(&f.path) {
                FileWhy::new(&f.path, Reason::CaughtBreak, None)
            } else {
                f.clone()
            }
        })
    }

    /// Totals over `records` (merges that failed to replay are left out).
    pub fn totals(&self, records: &[MergeRecord]) -> WhyTotals {
        let mut t = WhyTotals::default();
        for r in records {
            for f in self.reported(r) {
                *t.counts.entry(f.reason).or_default() += 1;
                if f.reason == Reason::UnsupportedFile {
                    let ext = f.detail.clone().unwrap_or_default();
                    *t.extensions.entry(ext).or_default() += 1;
                }
                if f.reason == Reason::StructuredClash {
                    let detail = f.detail.clone().unwrap_or_default();
                    let is_pkg = detail.starts_with("package_json:");
                    *t.clashes.entry(detail).or_default() += 1;
                    if is_pkg {
                        *t.package_json_classes
                            .entry(package_json_class(&f).to_owned())
                            .or_default() += 1;
                        let keys: std::collections::BTreeSet<String> =
                            f.keys.iter().map(|k| package_json_key(k)).collect();
                        for k in keys {
                            *t.package_json_keys.entry(k).or_default() += 1;
                        }
                    }
                }
                let ex = t.examples.entry(f.reason).or_default();
                if ex.len() < MAX_EXAMPLES {
                    ex.push((r.commit.clone(), f.path.clone()));
                }
            }
        }
        t
    }

    /// The text section: a table of files per reason, then the top
    /// [`TOP_EXTENSIONS`] extensions under `unsupported_file` and the top
    /// [`TOP_CLASHES`] formats and format:key pairs under
    /// `structured_clash`.
    pub fn render_text(&self, records: &[MergeRecord]) -> String {
        let t = self.totals(records);
        let mut out = format!("\nWhy Yonk still conflicts ({} files):\n", t.files());
        let width = Reason::ALL.iter().map(|r| r.key().len()).max().unwrap_or(0);
        let num = t.files().to_string().len().max("FILES".len());
        out.push_str(&format!("  {:<width$}  {:>num$}\n", "REASON", "FILES"));
        for r in Reason::ALL {
            let n = t.counts.get(&r).copied().unwrap_or(0);
            out.push_str(&format!("  {:<width$}  {n:>num$}\n", r.key()));
        }
        let top = t.top_extensions();
        if !top.is_empty() {
            let list = top_list(&top, TOP_EXTENSIONS);
            out.push_str(&format!("Top unsupported files: {list}\n"));
        }
        let formats = t.top_clash_formats();
        if !formats.is_empty() {
            let list = top_list(&formats, TOP_CLASHES);
            out.push_str(&format!("Top structured clash formats: {list}\n"));
            let list = top_list(&t.top_clashes(), TOP_CLASHES);
            out.push_str(&format!("Top structured clash keys: {list}\n"));
        }
        if !t.package_json_classes.is_empty() {
            let list = top_list(&most_first(&t.package_json_classes), usize::MAX);
            out.push_str(&format!("package.json clashes by kind: {list}\n"));
            let list = top_list(&most_first(&t.package_json_keys), TOP_CLASHES);
            out.push_str(&format!("package.json clash keys: {list}\n"));
        }
        out
    }

    /// Add `--why` to a `--json` document ([`super::report::json_document`]
    /// of the same `records`):
    ///
    /// - top-level `why` (object), for the repo replayed: `counts` (reason
    ///   -> files, every reason present), `unsupported_files` (extension or
    ///   file name -> files, all of them), `structured_clashes`
    ///   (`<format>:<key path>` -> files, all of them, most first),
    ///   `package_json` (`classes`: [`package_json_class`] -> files;
    ///   `keys`: [`package_json_key`] -> files; most first), and
    ///   `examples` (reason -> up to
    ///   [`MAX_EXAMPLES`] `{commit, path}` objects; every reason present);
    /// - in each `merges` entry, `why`: one `{path, reason, detail}` per file
    ///   Yonk left conflicted (`detail` is `null` unless the reason has one),
    ///   plus `keys` ([`FileWhy::keys`]) when there are any.
    pub fn add_to_json(&self, doc: &mut Value, records: &[MergeRecord]) {
        let t = self.totals(records);
        let mut counts = Map::new();
        let mut examples = Map::new();
        for r in Reason::ALL {
            counts.insert(
                r.key().into(),
                json!(t.counts.get(&r).copied().unwrap_or(0)),
            );
            let ex = t.examples.get(&r).map_or(&[][..], Vec::as_slice);
            examples.insert(
                r.key().into(),
                ex.iter()
                    .map(|(c, p)| json!({"commit": c, "path": p}))
                    .collect(),
            );
        }
        let mut exts = Map::new();
        for (e, n) in t.top_extensions() {
            exts.insert(e.into(), json!(n));
        }
        let mut clashes = Map::new();
        for (c, n) in t.top_clashes() {
            clashes.insert(c.into(), json!(n));
        }
        let ranked = |m: &BTreeMap<String, usize>| -> Map<String, Value> {
            most_first(m)
                .into_iter()
                .map(|(k, n)| (k.to_owned(), json!(n)))
                .collect()
        };
        let package_json = json!({
            "classes": ranked(&t.package_json_classes),
            "keys": ranked(&t.package_json_keys),
        });
        if let Some(obj) = doc.as_object_mut() {
            obj.insert(
                "why".into(),
                json!({
                    "files": t.files(),
                    "counts": counts,
                    "unsupported_files": exts,
                    "structured_clashes": clashes,
                    "package_json": package_json,
                    "examples": examples,
                }),
            );
        }
        if let Some(merges) = doc.get_mut("merges").and_then(Value::as_array_mut) {
            for (entry, r) in merges.iter_mut().zip(records) {
                let files: Vec<Value> = self
                    .reported(r)
                    .map(|f| {
                        let mut v =
                            json!({"path": f.path, "reason": f.reason.key(), "detail": f.detail});
                        if !f.keys.is_empty() {
                            v["keys"] = json!(f.keys);
                        }
                        v
                    })
                    .collect();
                if let Some(obj) = entry.as_object_mut() {
                    obj.insert("why".into(), Value::Array(files));
                }
            }
        }
    }
}

/// Re-label as `crossfile_kept` the `files` the merge driver kept
/// conflicted for a cross-file link, read from the Yonk run's `stderr`
/// ([`crossfile::parse_links`]). Only a `kept` link on a file both Yonk and
/// git left conflicted counts ([`MergeLinks::classify`], as the bench's
/// `crossfile_caught`); `yonk_conflicted` and `git_conflicted` are sorted.
pub fn mark_crossfile_kept(
    files: &mut [FileWhy],
    stderr: &str,
    yonk_conflicted: &[String],
    git_conflicted: &[String],
) {
    let links = crossfile::parse_links(stderr);
    if links.is_empty() {
        return;
    }
    let m = MergeLinks::classify(links, yonk_conflicted, git_conflicted);
    for f in files.iter_mut() {
        if m.caught.binary_search(&f.path).is_err() {
            continue;
        }
        // Links are sorted by file, then entity name: the first is stable.
        if let Some(l) = m
            .links
            .iter()
            .find(|l| l.kind == LinkKind::Kept && l.file == f.path)
        {
            let detail = format!("{}::{}", l.other, l.name);
            *f = FileWhy::new(&f.path, Reason::CrossfileKept, Some(&detail));
        }
    }
}

/// The index stages (base, ours, theirs) of one conflicted path: blob ids.
pub type Stages = [Option<String>; 3];

/// Classify every file a Yonk run left conflicted. Never fails: a file that
/// can't be read is `other`.
pub fn classify_merge(view: &MergeView<'_>) -> Vec<FileWhy> {
    if view.conflicted.is_empty() {
        return Vec::new();
    }
    let stages = match view.git_stdout(&["ls-files", "--unmerged", "-z"], "listing index stages") {
        Ok(out) => parse_stages(&out),
        Err(_) => {
            return view
                .conflicted
                .iter()
                .map(|p| FileWhy::new(p, Reason::Other, Some("unreadable_index")))
                .collect()
        }
    };
    view.conflicted
        .iter()
        .map(|path| {
            let none = Stages::default();
            classify_file(view, path, stages.get(path).unwrap_or(&none))
        })
        .collect()
}

/// `git ls-files --unmerged -z` (`<mode> <oid> <stage>\t<path>\0`): path ->
/// blob id per stage.
pub fn parse_stages(stdout: &[u8]) -> HashMap<String, Stages> {
    let mut map: HashMap<String, Stages> = HashMap::new();
    for entry in stdout.split(|&b| b == 0) {
        let Some(tab) = entry.iter().position(|&b| b == b'\t') else {
            continue;
        };
        let Ok(meta) = std::str::from_utf8(&entry[..tab]) else {
            continue;
        };
        let mut it = meta.split(' ');
        let (Some(_mode), Some(oid), Some(stage)) = (it.next(), it.next(), it.next()) else {
            continue;
        };
        let slot = match stage {
            "1" => 0,
            "2" => 1,
            "3" => 2,
            _ => continue,
        };
        let path = String::from_utf8_lossy(&entry[tab + 1..]).into_owned();
        map.entry(path).or_default()[slot] = Some(oid.to_owned());
    }
    map
}

/// The extension (`.md`, lower case) or, without one, the file name.
pub fn file_kind(path: &str) -> String {
    let p = Path::new(path);
    match p.extension().and_then(|e| e.to_str()) {
        Some(ext) => format!(".{}", ext.to_ascii_lowercase()),
        None => p
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(path)
            .to_owned(),
    }
}

fn classify_file(view: &MergeView<'_>, path: &str, stages: &Stages) -> FileWhy {
    let effective = merge_attr(view.run_attr_git(), path);
    let routed = match &effective {
        Some(value) => value == "yonk",
        None => routed_to_yonk(path),
    };
    if !routed && routed_to_yonk(path) {
        // Yonk's lines name the file, but the repo's own attribute decides
        // it: a kept driver, or a deeper `.gitattributes`.
        if let Some(setting) = effective.as_deref().and_then(repo_setting) {
            return FileWhy::new(path, Reason::RepoAttribute, Some(&setting));
        }
    }
    if routed && !view.git_conflicted.iter().any(|p| p == path) {
        let in_tree = view
            .in_tree_attr_git()
            .and_then(|cmd| merge_attr(cmd, path));
        if let Some(setting) = in_tree.as_deref().and_then(repo_setting) {
            return FileWhy::new(path, Reason::OverriddenAttribute, Some(&setting));
        }
    }
    let source = StageSource {
        routed,
        blob: &|oid| view.git_stdout(&["cat-file", "blob", oid], "reading a stage"),
        result: &|| std::fs::read(view.worktree.join(path)).ok(),
    };
    classify_stages(path, stages, &source)
}

/// `path`'s `merge` attribute as `git check-attr` resolves it with `cmd`
/// (`yonk`, `union`, `unset`, `set`, `unspecified`, ...); `None` if git
/// can't tell.
fn merge_attr(mut cmd: std::process::Command, path: &str) -> Option<String> {
    let out = cmd
        .args(["check-attr", "-z", "merge", "--", path])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    parse_check_attr(&out.stdout)
}

/// The value of the first `<path>\0<attr>\0<value>\0` record of
/// `git check-attr -z`.
pub fn parse_check_attr(stdout: &[u8]) -> Option<String> {
    let mut it = stdout.split(|&b| b == 0);
    let (_path, _attr, value) = (it.next()?, it.next()?, it.next()?);
    std::str::from_utf8(value).ok().map(str::to_owned)
}

/// A repo's own `merge` attribute value, as a `.gitattributes` setting
/// (`merge=union`, `-merge`, `merge`); `None` when the repo leaves it
/// unspecified or already names Yonk.
pub fn repo_setting(value: &str) -> Option<String> {
    match value {
        "unspecified" | "yonk" | "" => None,
        "unset" => Some("-merge".to_owned()),
        "set" => Some("merge".to_owned()),
        v => Some(format!("merge={v}")),
    }
}

/// Where [`classify_stages`] reads one conflicted file from: the bench's
/// replay worktree, or a live repository (`yonk why`).
pub struct StageSource<'a> {
    /// Whether the file is merged by Yonk at all (its `merge` attribute).
    pub routed: bool,
    /// A blob's bytes by id.
    pub blob: &'a dyn Fn(&str) -> anyhow::Result<Vec<u8>>,
    /// The merge result with its conflict markers (the worktree file).
    pub result: &'a dyn Fn() -> Option<Vec<u8>>,
}

/// Classify one conflicted file from its index stages. Never fails: a file
/// that can't be read is `other`.
pub fn classify_stages(path: &str, stages: &Stages, src: &StageSource<'_>) -> FileWhy {
    let other = |cause| FileWhy::new(path, Reason::Other, Some(cause));
    if stages[1].is_none() || stages[2].is_none() {
        return FileWhy::new(path, Reason::DeleteVsChange, None);
    }
    // A format whose module is still empty is as good as none.
    let format = structured::format_for(Path::new(path)).filter(|f| !f.line_only());
    let lang = Language::from_path(Path::new(path));
    if !src.routed || (lang.is_none() && format.is_none()) {
        return FileWhy::new(path, Reason::UnsupportedFile, Some(&file_kind(path)));
    }
    // Base is absent when both sides added the file.
    let mut texts = Vec::with_capacity(3);
    for oid in stages {
        let text = match oid {
            None => String::new(),
            Some(oid) => match (src.blob)(oid) {
                Ok(bytes) => match String::from_utf8(bytes) {
                    Ok(t) => t,
                    Err(_) => return other("not_utf8"),
                },
                Err(_) => return other("unreadable_stage"),
            },
        };
        texts.push(text);
    }
    let opts = MergeOptions::default();
    let max = opts.max_file_bytes;
    // Like the merge driver: a structured format first, then the language
    // pack when the structured merge does not handle the input.
    if let Some(format) = format {
        if texts.iter().all(|t| t.len() <= max.saturating_mul(8)) {
            let (b, o, t) = (&texts[0], &texts[1], &texts[2]);
            let outcome = structured::merge_with(format, b, o, t, opts.line.diff_algorithm);
            if let Some(detail) = clash_detail(format, path, &outcome, lang.is_some()) {
                let mut why = FileWhy::new(path, Reason::StructuredClash, Some(&detail));
                if format == Format::Json && outcome.is_conflict() {
                    why.keys = json::clashes(b, o, t)
                        .unwrap_or_default()
                        .into_iter()
                        .filter(|c| !c.settled)
                        .map(|c| c.key)
                        .collect();
                }
                return why;
            }
        } else if lang.is_none() {
            return other("too_large");
        }
    }
    let Some(lang) = lang else {
        // Unreachable: a file with neither is `unsupported_file` above.
        return other("structured");
    };
    if texts.iter().any(|t| t.len() > max) {
        return other("too_large");
    }
    // Whether any version has a named entity (bead yonk-8u8f): with none,
    // the entity merge has no unit to merge by, and its result is a line
    // merge of the whole file.
    let mut named_any = false;
    for t in &texts {
        match yonk_core::parse::parse_entities(lang, t) {
            Ok(entities) => named_any |= entities.iter().any(is_named),
            Err(_) => return FileWhy::new(path, Reason::ParseError, None),
        }
    }
    let Some(result) = (src.result)() else {
        return other("unreadable_result");
    };
    let Ok(result) = String::from_utf8(result) else {
        return other("not_utf8");
    };
    match conflict_placement(lang, &result) {
        Some(Placement::InEntity) => FileWhy::new(path, Reason::SameEntityBothSides, None),
        // A merge-style block with one side empty can also be two
        // insertions at the same place, the shorter trimmed against the
        // longer (stacked PRs, bead yonk-mkxc): nothing was deleted.
        Some(Placement::DeleteVsEdit) => match insert_only(path, &texts) {
            Some(detail) => FileWhy::new(path, Reason::SameEntityBothSides, Some(detail)),
            None => FileWhy::new(path, Reason::DeleteVsEdit, None),
        },
        Some(Placement::TopLevel) => FileWhy::new(path, Reason::ToplevelRegion, None),
        None if split_conflicts(&result).is_none() => other("no_markers"),
        // Markers, neither rendering parses, and no version has a named
        // entity: every unit was loose lines, so the merge was a line merge
        // of the whole file (Chart.js e9c18f603d13 `Chart.js`, a build
        // bundle whose code all sits in anonymous `(function() { ...
        // }).call(this);` wrappers).
        None if !named_any => other("no_entities"),
        // Markers, but neither rendering parses and none carries Yonk's
        // annotation (a line merge).
        None => other("unparsable_rendering"),
    }
}

/// `same_entity_both_sides` detail: every conflict block has an empty base
/// and one side's lines start or end the other side's. Both sides inserted
/// the same lines and one inserted more (a PR stacked on a squash-merged
/// one, whose merge base predates both: bead yonk-mkxc).
pub const NESTED_INSERT: &str = "nested_insert";
/// `same_entity_both_sides` detail: every conflict block has an empty base,
/// but neither side's lines hold the other's.
pub const BOTH_INSERTED: &str = "both_inserted";

/// Merge the three versions again, read-only, with the base shown (diff3
/// style, and the diff and merge level `yonk merge` uses as git's driver),
/// and tell whether every conflict block is two insertions at the same
/// place: an empty base section. `Some(NESTED_INSERT)` when, in every
/// block, one side's lines are a prefix or suffix of the other's (in the
/// merge style git and Yonk write, the shorter side then shows up empty,
/// which reads like a deletion), `Some(BOTH_INSERTED)` otherwise. `None`
/// when a block has base lines (a real delete-vs-edit), the merge fails or
/// comes out clean.
pub fn insert_only(path: &str, texts: &[String]) -> Option<&'static str> {
    let [b, o, t] = texts else {
        return None;
    };
    let mut opts = MergeOptions::default();
    opts.line.style = line::ConflictStyle::Diff3;
    opts.line.diff_algorithm = line::DiffAlgorithm::Histogram;
    opts.line.level = line::MergeLevel::Zealous;
    let outcome = yonk_core::merge_files(Path::new(path), b, o, t, &opts).ok()?;
    let blocks = conflict_sections(outcome.text())?;
    if blocks.iter().any(|(_, base, _)| !base.is_empty()) {
        return None;
    }
    let nested = blocks.iter().all(|(ours, _, theirs)| {
        let (short, long) = if ours.len() <= theirs.len() {
            (ours, theirs)
        } else {
            (theirs, ours)
        };
        long.starts_with(short.as_slice()) || long.ends_with(short.as_slice())
    });
    Some(if nested { NESTED_INSERT } else { BOTH_INSERTED })
}

/// Every conflict block of `text` as its (ours, base, theirs) lines, the
/// way [`split_conflicts`] reads markers. `None` when there is no block.
type Sections<'a> = Vec<(Vec<&'a str>, Vec<&'a str>, Vec<&'a str>)>;
fn conflict_sections(text: &str) -> Option<Sections<'_>> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut blocks = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let size = lines[i].chars().take_while(|&c| c == '<').count();
        let end = (size >= 7 && is_marker(lines[i], b'<', size))
            .then(|| (i + 1..lines.len()).find(|&j| is_marker(lines[j], b'>', size)))
            .flatten();
        let Some(end) = end else {
            i += 1;
            continue;
        };
        let (mut ours, mut base, mut theirs) = (Vec::new(), Vec::new(), Vec::new());
        let mut part = 0;
        for l in &lines[i + 1..end] {
            if part == 0 && is_marker(l, b'|', size) {
                part = 1;
            } else if part < 2 && is_marker(l, b'=', size) {
                part = 2;
            } else {
                [&mut ours, &mut base, &mut theirs][part].push(*l);
            }
        }
        blocks.push((ours, base, theirs));
        i = end + 1;
    }
    (!blocks.is_empty()).then_some(blocks)
}

/// Whether `line` is a conflict marker: `n` times `c`, then a space or the
/// line end. Bytes, not chars: a line may hold multi-byte text past the
/// marker size, and the marker characters are ASCII.
fn is_marker(line: &str, c: u8, n: usize) -> bool {
    let body = line.trim_end_matches(['\n', '\r']).as_bytes();
    body.len() >= n && body[..n].iter().all(|&x| x == c) && matches!(body.get(n), None | Some(b' '))
}

/// Whether an entity is named code (not loose lines or an import), the
/// entities [`conflict_placement`] places blocks in.
fn is_named(e: &yonk_core::Entity) -> bool {
    !matches!(e.kind, EntityKind::Interstitial | EntityKind::Import)
}

/// The `structured_clash` format name: `package_json`, `uv_lock`,
/// `changelog`, ...
pub fn format_name(format: Format, path: &str) -> &'static str {
    use structured::{line_set, toml_lock};
    let name = path.rsplit('/').next().unwrap_or(path);
    match format {
        Format::Json => "package_json",
        Format::NpmLock if name == "npm-shrinkwrap.json" => "npm_shrinkwrap_json",
        Format::NpmLock => "package_lock_json",
        Format::JsonConfig => "json_config",
        Format::Toml => "toml_config",
        Format::PnpmLock => "pnpm_lock",
        Format::GoSum => "go_sum",
        Format::GoMod => "go_mod",
        Format::Changelog => "changelog",
        Format::TomlLock(toml_lock::Flavor::Cargo) => "cargo_lock",
        Format::TomlLock(toml_lock::Flavor::Uv) => "uv_lock",
        Format::TomlLock(toml_lock::Flavor::Poetry) => "poetry_lock",
        Format::YarnLock => "yarn_lock",
        Format::BunLock => "bun_lock",
        Format::Markdown => "markdown",
        Format::LineSet(line_set::Flavor::Requirements) => "requirements",
        Format::LineSet(line_set::Flavor::Ignore) => "ignore",
        Format::XmlDeps if name.ends_with(".csproj") => "csproj",
        Format::XmlDeps if name.ends_with(".fsproj") => "fsproj",
        Format::XmlDeps if name.ends_with(".vbproj") => "vbproj",
        Format::XmlDeps if name.ends_with(".props") => "directory_packages_props",
        Format::XmlDeps => "pom_xml",
        Format::GhaPins => "gha_pins",
        Format::YamlConfig => "yaml_config",
        Format::PreCommit => "pre_commit_config",
        Format::HeadedList => "headed_list",
        Format::PrismaFields => "prisma_fields",
        Format::YamlSideBySide => "yaml_side_by_side",
    }
}

/// The `structured_clash` detail for a structured merge's outcome:
/// `<format>:<key>`, the key as the merge reported it (`?` when the format
/// can't name it, or the merge came out clean here), or
/// `<format>:line_merge` when the format does not handle the input and no
/// language pack takes over. `None` when the language pack takes over.
pub fn clash_detail(
    format: Format,
    path: &str,
    outcome: &Structured,
    has_language: bool,
) -> Option<String> {
    let key = match outcome {
        Structured::Conflict(key) => key.as_deref().unwrap_or("?"),
        Structured::Clean(_) => "?",
        Structured::Unsupported if has_language => return None,
        Structured::Unsupported => "line_merge",
    };
    Some(format!("{}:{key}", format_name(format, path)))
}

/// One side of a conflicted file: the text outside conflict blocks plus that
/// side of every block, and where each block's side landed in it.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Rendering {
    pub text: String,
    pub blocks: Vec<Range<usize>>,
    /// Per block, the opening marker's Yonk annotation ([`marker_label`]):
    /// `None` when the marker carries none (git's line merge),
    /// `Some(None)` for lines Yonk tied to no entity, `Some(Some(name))`
    /// for the conflicted entity's name.
    pub labels: Vec<Option<Option<String>>>,
}

/// The Yonk annotation of an opening marker line (`<<<<<<< ours (yonk:
/// add, .git/yonk/conflicts/a.py.json)`, see `annotate_markers` in core):
/// `Some(Some("add"))`, or `Some(None)` when it names only the packet.
/// `None` when the line carries no annotation. An entity name may itself
/// hold `, `, so the packet is split off at the last one.
pub fn marker_label(line: &str) -> Option<Option<String>> {
    let body = line.trim_end_matches(['\n', '\r']);
    let (_, rest) = body.split_once(" (yonk: ")?;
    let inner = rest.strip_suffix(')')?;
    match inner.rsplit_once(", ") {
        Some((name, packet)) if packet.ends_with(".json") && !name.is_empty() => {
            Some(Some(name.to_owned()))
        }
        _ if inner.ends_with(".json") => Some(None),
        _ => None,
    }
}

/// Split a file with conflict markers into its ours and theirs renderings.
/// A block opens with a line of N `<` (N >= 7) followed by a space or the
/// line end, and closes with N `>`; `|` (diff3 base) and `=` lines of the
/// same N separate its parts, so any marker size works. An unterminated
/// block is kept as plain text. `None` when the file has no block.
pub fn split_conflicts(text: &str) -> Option<(Rendering, Rendering)> {
    #[derive(PartialEq)]
    enum Part {
        Ours,
        Base,
        Theirs,
    }
    let mut ours = Rendering::default();
    let mut theirs = Rendering::default();
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let mut i = 0;
    while i < lines.len() {
        let line = lines[i];
        let size = line.chars().take_while(|&c| c == '<').count();
        if size >= 7 && is_marker(line, b'<', size) {
            // Find the block's end first; an unterminated one is plain text.
            let end = (i + 1..lines.len()).find(|&j| is_marker(lines[j], b'>', size));
            if let Some(end) = end {
                let (o0, t0) = (ours.text.len(), theirs.text.len());
                let mut part = Part::Ours;
                for l in &lines[i + 1..end] {
                    if is_marker(l, b'|', size) && part == Part::Ours {
                        part = Part::Base;
                    } else if is_marker(l, b'=', size) && part != Part::Theirs {
                        part = Part::Theirs;
                    } else {
                        match part {
                            Part::Ours => ours.text.push_str(l),
                            Part::Base => {}
                            Part::Theirs => theirs.text.push_str(l),
                        }
                    }
                }
                ours.blocks.push(o0..ours.text.len());
                theirs.blocks.push(t0..theirs.text.len());
                let label = marker_label(line);
                ours.labels.push(label.clone());
                theirs.labels.push(label);
                i = end + 1;
                continue;
            }
        }
        ours.text.push_str(line);
        theirs.text.push_str(line);
        i += 1;
    }
    (!ours.blocks.is_empty()).then_some((ours, theirs))
}

/// Whether a block (a byte range, maybe empty) touches a named entity's
/// span: overlaps it, or for an empty block, sits strictly inside it.
fn in_span(block: &Range<usize>, span: &Range<usize>) -> bool {
    if block.is_empty() {
        span.start < block.start && block.start < span.end
    } else {
        block.start < span.end && span.start < block.end
    }
}

/// Where the conflict blocks of a merge result lie.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement {
    /// Every block is outside the named entities.
    TopLevel,
    /// A block lies in a named entity, with lines on both sides.
    InEntity,
    /// Every block in a named entity has one side empty: deleted there,
    /// edited on the other side.
    DeleteVsEdit,
}

/// Where the conflict blocks of `result` (Yonk's output) lie: a block is in
/// a named entity when it overlaps one in the ours or the theirs rendering
/// (whichever parses). `None`: no block, or neither rendering parses.
pub fn conflict_placement(lang: Language, result: &str) -> Option<Placement> {
    let (ours, theirs) = split_conflicts(result)?;
    let mut parsed_any = false;
    let mut in_entity = vec![false; ours.blocks.len()];
    for side in [&ours, &theirs] {
        let Ok(entities) = yonk_core::parse::parse_entities(lang, &side.text) else {
            continue;
        };
        parsed_any = true;
        let named: Vec<_> = entities
            .iter()
            .filter(|e| !matches!(e.kind, EntityKind::Interstitial | EntityKind::Import))
            .collect();
        for (i, b) in side.blocks.iter().enumerate() {
            if named.iter().any(|e| in_span(b, &e.span)) {
                if let Some(flag) = in_entity.get_mut(i) {
                    *flag = true;
                }
            }
        }
    }
    if !parsed_any {
        // Neither rendering parses (a block landed outside the entity it
        // belongs to): place the blocks by the entity names Yonk wrote in
        // their markers, if every block has one.
        in_entity = label_entities(&ours)?;
    }
    let blank = |r: &Rendering, i: usize| {
        r.blocks
            .get(i)
            .and_then(|b| r.text.get(b.clone()))
            .map_or(true, |t| t.trim().is_empty())
    };
    let mut entity_blocks = (0..in_entity.len()).filter(|&i| in_entity[i]).peekable();
    if entity_blocks.peek().is_none() {
        return Some(Placement::TopLevel);
    }
    if entity_blocks.all(|i| blank(&ours, i) != blank(&theirs, i)) {
        Some(Placement::DeleteVsEdit)
    } else {
        Some(Placement::InEntity)
    }
}

/// Per block, whether its marker names an entity (not `import`); `None`
/// when no block's marker carries a Yonk annotation (a line merge). Once
/// one does, the file went through the entity merge, and a block without
/// one is loose lines Yonk tied to no entity (the merge driver annotates
/// only named conflicts): top level.
fn label_entities(r: &Rendering) -> Option<Vec<bool>> {
    if r.labels.iter().all(Option::is_none) {
        return None;
    }
    Some(
        r.labels
            .iter()
            .map(|l| matches!(l, Some(Some(n)) if n != "import"))
            .collect(),
    )
}

/// The first named entity a conflict block of `result` (Yonk's output) lies
/// in, judged on the ours rendering, else the theirs one, of whichever
/// parses: `Some(Some(name))`, `Some(None)` when every block is outside
/// them. When neither side parses, the first entity Yonk named in a marker.
/// `None` when there is no block, or neither side parses and a marker
/// carries no Yonk annotation.
pub fn conflicted_entity(lang: Language, result: &str) -> Option<Option<String>> {
    let (ours, theirs) = split_conflicts(result)?;
    let mut parsed_any = false;
    for side in [&ours, &theirs] {
        let Ok(entities) = yonk_core::parse::parse_entities(lang, &side.text) else {
            continue;
        };
        parsed_any = true;
        let named: Vec<_> = entities
            .iter()
            .filter(|e| !matches!(e.kind, EntityKind::Interstitial | EntityKind::Import))
            .collect();
        let hit = side
            .blocks
            .iter()
            .find_map(|b| named.iter().find(|e| in_span(b, &e.span)));
        if let Some(e) = hit {
            return Some(Some(e.name.clone()));
        }
    }
    if parsed_any {
        return Some(None);
    }
    // Neither side parses: the first entity named in a marker.
    let in_entity = label_entities(&ours)?;
    let first = in_entity.iter().position(|&e| e);
    Some(first.and_then(|i| ours.labels[i].clone().flatten()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_check_attr_values_and_repo_settings() {
        assert_eq!(
            parse_check_attr(b"CHANGES.rst\0merge\0union\0").as_deref(),
            Some("union")
        );
        assert_eq!(parse_check_attr(b"a\0merge\0"), Some(String::new()));
        assert_eq!(parse_check_attr(b"a\0merge"), None);
        assert_eq!(parse_check_attr(b""), None);
        for (value, setting) in [
            ("unspecified", None),
            ("yonk", None),
            ("", None),
            ("unset", Some("-merge")),
            ("set", Some("merge")),
            ("union", Some("merge=union")),
            ("binary", Some("merge=binary")),
            ("my-driver", Some("merge=my-driver")),
        ] {
            assert_eq!(repo_setting(value).as_deref(), setting, "{value}");
        }
    }

    #[test]
    fn splits_blocks_of_any_marker_size() {
        let text = "a\n<<<<<<< ours\nb\n=======\nc\n>>>>>>> theirs\nd\n";
        let (o, t) = split_conflicts(text).unwrap();
        assert_eq!(o.text, "a\nb\nd\n");
        assert_eq!(t.text, "a\nc\nd\n");
        assert_eq!(o.blocks, std::iter::once(2..4).collect::<Vec<_>>());
        assert_eq!(t.blocks, std::iter::once(2..4).collect::<Vec<_>>());

        let diff3 = "<<<<<<<<<< o\nx\n|||||||||| base\ny\n==========\n>>>>>>>>>> t\n";
        let (o, t) = split_conflicts(diff3).unwrap();
        assert_eq!(o.text, "x\n");
        assert_eq!(t.text, "");
        assert_eq!(t.blocks, std::iter::once(0..0).collect::<Vec<_>>());

        // A seven-`=` line inside a ten-marker block is content.
        let inner = "<<<<<<<<<<\n=======\n==========\nz\n>>>>>>>>>>\n";
        let (o, t) = split_conflicts(inner).unwrap();
        assert_eq!((o.text.as_str(), t.text.as_str()), ("=======\n", "z\n"));

        // Multi-byte text right after a block's lines, or a line that
        // starts with `<` and goes on in multi-byte text, never panics
        // (prometheus `f6beddd492fd`: `温` past the marker size).
        let cjk = "<<<<<<< a\n温度温度\n=======\n温\n>>>>>>> b\n<温度\n";
        let (o, t) = split_conflicts(cjk).unwrap();
        assert_eq!(
            (o.text.as_str(), t.text.as_str()),
            ("温度温度\n<温度\n", "温\n<温度\n")
        );
        for text in [
            "温\n",
            "<<<<<<<温\n",
            "<<<<<<< a\n=温\n>温度\n",
            "<<<<<<< a\nx\n|||温\n=======\n>>>>>>>温\n",
        ] {
            let _ = split_conflicts(text);
        }

        assert!(split_conflicts("no markers\n").is_none());
        assert!(split_conflicts("<<<<<<< open\nnever closed\n").is_none());
    }

    #[test]
    fn locates_blocks_in_and_outside_entities() {
        let py = Language::Python;
        let inside = "def f():\n<<<<<<< a\n    return 1\n=======\n    return 2\n>>>>>>> b\n";
        assert_eq!(conflict_placement(py, inside), Some(Placement::InEntity));
        let outside =
            "<<<<<<< a\nprint(1)\n=======\nprint(2)\n>>>>>>> b\n\n\ndef f():\n    return 1\n";
        assert_eq!(conflict_placement(py, outside), Some(Placement::TopLevel));
        assert_eq!(conflict_placement(py, "def f():\n    pass\n"), None);
        // One side deleted a statement the other edited.
        let deleted =
            "def f():\n    a = 1\n<<<<<<< a\n=======\n    b = 3\n>>>>>>> b\n    return a\n";
        assert_eq!(
            conflict_placement(py, deleted),
            Some(Placement::DeleteVsEdit)
        );
        // In diff3 style too, either side.
        let diff3 = "def f():\n    a = 1\n<<<<<<< a\n    b = 3\n||||||| base\n    b = 2\n=======\n>>>>>>> b\n    return a\n";
        assert_eq!(conflict_placement(py, diff3), Some(Placement::DeleteVsEdit));
        // The whole function deleted on one side, edited on the other.
        let whole = "X = 1\n<<<<<<< a\n=======\n\n\ndef f():\n    return 2\n>>>>>>> b\n";
        assert_eq!(conflict_placement(py, whole), Some(Placement::DeleteVsEdit));
        // A both-sides block next to a delete-vs-edit one: both changed it.
        let mixed = format!("{inside}\n\n{}", deleted.replace("def f", "def g"));
        assert_eq!(conflict_placement(py, &mixed), Some(Placement::InEntity));
        // A delete-vs-edit block outside every entity stays top level.
        let top = "<<<<<<< a\n=======\nprint(2)\n>>>>>>> b\n\n\ndef f():\n    return 1\n";
        assert_eq!(conflict_placement(py, top), Some(Placement::TopLevel));
    }

    #[test]
    fn reads_yonk_marker_labels() {
        let packet = ".git/yonk/conflicts/t.js.json";
        let cases: [(String, Option<Option<&str>>); 6] = [
            (
                format!("<<<<<<< ours (yonk: f, {packet})\n"),
                Some(Some("f")),
            ),
            // An entity name holding `, `: the packet is the last part.
            (
                format!("<<<<<<< ours (yonk: describe('accepts(type, str)'), {packet})\r\n"),
                Some(Some("describe('accepts(type, str)')")),
            ),
            (format!("<<<<<<< ours (yonk: {packet})\n"), Some(None)),
            ("<<<<<<< ours\n".to_owned(), None),
            ("<<<<<<< ours (yonk: f, not a packet)\n".to_owned(), None),
            ("<<<<<<< ours (yonk: f, x.json\n".to_owned(), None),
        ];
        for (line, want) in cases {
            let want = want.map(|n| n.map(str::to_owned));
            assert_eq!(marker_label(&line), want, "{line:?}");
        }
    }

    /// yonk-5cgi: one side deleted `describe('b')`, the other added a test
    /// in it, and Yonk (before yonk-89pk) wrote the member's block after the
    /// parent closed, so neither rendering parses (express db4448dda88f
    /// `test/utils.js`, nest 5d1b19bca65c `sse/e2e/*.spec.ts`). The markers'
    /// entity names place the blocks instead of `other`/`no_markers`. Kept
    /// for any result whose renderings still fail to parse.
    #[test]
    fn places_blocks_by_marker_labels_when_no_rendering_parses() {
        let js = Language::JavaScript;
        let p = ".git/yonk/conflicts/t.js.json";
        let orphan = format!(
            "describe('a', function(){{\n  it('x', function(){{\n  }})\n\
             <<<<<<< ours (yonk: describe('b').it('y'), {p})\n=======\n\
             \x20   it('y', function(){{\n    }})\n>>>>>>> theirs\n\
             <<<<<<< ours (yonk: describe('b'), {p})\n=======\n  }})\n>>>>>>> theirs\n\
             \x20 }})\n}})\n}})\n"
        );
        let (o, t) = split_conflicts(&orphan).unwrap();
        for side in [&o, &t] {
            assert!(yonk_core::parse::parse_entities(js, &side.text).is_err());
        }
        assert_eq!(
            conflict_placement(js, &orphan),
            Some(Placement::DeleteVsEdit)
        );
        assert_eq!(
            conflicted_entity(js, &orphan),
            Some(Some("describe('b').it('y')".to_owned()))
        );
        // Both sides wrote lines in a named block: both changed it.
        let both = orphan.replacen("=======\n", "    it('z', function(){\n=======\n", 1);
        assert_eq!(conflict_placement(js, &both), Some(Placement::InEntity));
        // Only an `import` block and an unnamed one: top level.
        let top = orphan
            .replace("describe('b').it('y'), ", "import, ")
            .replace(&format!(" (yonk: describe('b'), {p})"), "");
        assert_eq!(conflict_placement(js, &top), Some(Placement::TopLevel));
        assert_eq!(conflicted_entity(js, &top), Some(None));
        // The driver annotates only named blocks: an unannotated block next
        // to a named one is loose lines, top level, and the named one decides.
        let loose = orphan.replace(&format!(" (yonk: describe('b'), {p})"), "");
        assert_eq!(
            conflict_placement(js, &loose),
            Some(Placement::DeleteVsEdit)
        );
        // No block annotated (a line merge): not placed.
        let plain = orphan.replace(&format!(" (yonk: describe('b').it('y'), {p})"), "");
        let plain = plain.replace(&format!(" (yonk: describe('b'), {p})"), "");
        assert_eq!(conflict_placement(js, &plain), None);
        assert_eq!(conflicted_entity(js, &plain), None);
    }

    /// yonk-89pk: the same deleted-parent merge now renders the conflict
    /// inside its parent, as one block holding the whole suite on the keeping
    /// side and nothing on the deleting side. Both renderings parse, so the
    /// block is placed by parsing (not by marker labels) as `delete_vs_edit`
    /// against the suite, in either orientation.
    #[test]
    fn deleted_parent_conflict_parses_and_places_as_delete_vs_edit() {
        let js = Language::JavaScript;
        let base = "describe('a', function(){\n  it('x', function(){\n  })\n})\n\n\
                    describe('b', function(){\n  it('p', function(){\n    foo()\n  })\n})\n\n\
                    describe('c', function(){\n  it('q', function(){\n  })\n})\n";
        let deleter = base.replace(
            "describe('b', function(){\n  it('p', function(){\n    foo()\n  })\n})\n\n",
            "",
        );
        let keeper = base.replace(
            "    foo()\n  })\n",
            "    foo()\n  })\n\n  it('y', function(){\n    bar()\n  })\n",
        );
        let opts = MergeOptions::default();
        for (ours, theirs) in [(&deleter, &keeper), (&keeper, &deleter)] {
            let out = yonk_core::merge_files(Path::new("t.js"), base, ours, theirs, &opts).unwrap();
            let yonk_core::MergeOutcome::Conflict { merged, conflicts } = out else {
                panic!("a deleted-parent merge must conflict");
            };
            assert_eq!(conflicts, 1, "{merged}");
            let (o, t) = split_conflicts(&merged).unwrap();
            assert_eq!(o.blocks.len(), 1, "{merged}");
            for side in [&o, &t] {
                assert!(
                    yonk_core::parse::parse_entities(js, &side.text).is_ok(),
                    "{merged}"
                );
            }
            assert_eq!(o.text, *ours, "{merged}");
            assert_eq!(t.text, *theirs, "{merged}");
            assert_eq!(
                conflict_placement(js, &merged),
                Some(Placement::DeleteVsEdit),
                "{merged}"
            );
            assert_eq!(
                conflicted_entity(js, &merged),
                Some(Some("describe('b')".to_owned())),
                "{merged}"
            );
        }
    }

    /// Bead yonk-mkxc, the next.js #102113 `switchyard-route-table.ts` and
    /// #102278 `next.config.ts` shapes: both sides inserted the same lines
    /// at the same place and one side inserted more (a PR stacked on one
    /// already squash-merged). The merge style trims the shared lines, so a
    /// block looks like one side deleted what the other edited; it is
    /// `same_entity_both_sides` (`nested_insert`). A block with base lines
    /// on the empty side stays `delete_vs_edit`.
    #[test]
    fn nested_insertions_are_not_delete_vs_edit() {
        let func = |fields: &str| {
            format!("export function build(input: Input): Table {{\n  return {{\n    version: 1,\n{fields}  }}\n}}\n")
        };
        let config = |fields: &str| {
            format!("const nextConfig: NextConfig = {{\n  experimental: {{ goRoutes: true }},\n{fields}}}\n\nexport default nextConfig\n")
        };
        let max = "    maxHeaderBytes: input.maxHeaderBytes,\n";
        let compress = "    compress: input.compress,\n";
        let off =
            "  // Until Switchyard compresses responses, no direct routes.\n  compress: false,\n";
        // path, base (None: both added the file), ours, theirs, reason, detail
        type Case<'a> = (
            &'a str,
            Option<String>,
            String,
            String,
            Reason,
            Option<&'a str>,
        );
        let cases: [Case; 4] = [
            // Theirs holds ours' insertion and one more line.
            (
                "t.ts",
                Some(func("")),
                func(max),
                func(&format!("{max}{compress}")),
                Reason::SameEntityBothSides,
                Some(NESTED_INSERT),
            ),
            // Ours' insertion holds theirs' (here: none at all), both sides
            // added the file: no base.
            (
                "next.config.ts",
                None,
                config(off),
                config(""),
                Reason::SameEntityBothSides,
                Some(NESTED_INSERT),
            ),
            // Theirs inserted a line before ours' insertion.
            (
                "t.ts",
                Some(func("")),
                func(max),
                func(&format!("{compress}{max}")),
                Reason::SameEntityBothSides,
                Some(NESTED_INSERT),
            ),
            // A real deletion: ours drops the line theirs edits.
            (
                "t.ts",
                Some(func(compress)),
                func(""),
                func("    compress: input.compress ?? true,\n"),
                Reason::DeleteVsEdit,
                None,
            ),
        ];
        let mut opts = MergeOptions::default();
        opts.line.diff_algorithm = line::DiffAlgorithm::Histogram;
        opts.line.level = line::MergeLevel::Zealous;
        for (path, base, ours, theirs, reason, detail) in cases {
            let b = base.clone().unwrap_or_default();
            let out = yonk_core::merge_files(Path::new(path), &b, &ours, &theirs, &opts).unwrap();
            let yonk_core::MergeOutcome::Conflict { merged, .. } = out else {
                panic!("{path}: must conflict");
            };
            // What the classifier saw before: one side of every block empty.
            assert_eq!(
                conflict_placement(Language::TypeScript, &merged),
                Some(Placement::DeleteVsEdit),
                "{merged}"
            );
            let texts = [b, ours, theirs];
            let blob = |oid: &str| -> anyhow::Result<Vec<u8>> {
                let i: usize = oid.parse()?;
                Ok(texts[i].as_bytes().to_vec())
            };
            let read = || Some(merged.as_bytes().to_vec());
            let src = StageSource {
                routed: true,
                blob: &blob,
                result: &read,
            };
            let stages: Stages = [
                base.as_ref().map(|_| "0".into()),
                Some("1".into()),
                Some("2".into()),
            ];
            let f = classify_stages(path, &stages, &src);
            assert_eq!(
                (f.reason, f.detail.as_deref()),
                (reason, detail),
                "{merged}"
            );
        }
    }

    /// `insert_only` on its own: two different insertions at one place are
    /// `both_inserted`; base lines in a block, or a clean merge, are `None`.
    #[test]
    fn insert_only_tells_insertions_from_deletions() {
        let f = |body: &str| format!("function f() {{\n  a();\n{body}  z();\n}}\n");
        let t = |b: &str, o: &str, th: &str| [f(b), f(o), f(th)];
        assert_eq!(
            insert_only("f.js", &t("", "  b();\n", "  c();\n")),
            Some(BOTH_INSERTED)
        );
        assert_eq!(
            insert_only("f.js", &t("", "  b();\n", "  b();\n  c();\n")),
            Some(NESTED_INSERT)
        );
        assert_eq!(insert_only("f.js", &t("  b();\n", "", "  c();\n")), None);
        assert_eq!(insert_only("f.js", &t("", "  b();\n", "")), None);
        assert_eq!(insert_only("f.js", &[f(""), f("")]), None);
    }

    /// `other` tells a file with markers that can't be placed
    /// (`unparsable_rendering`) from one without markers (`no_markers`).
    #[test]
    fn unplaceable_markers_are_not_called_missing() {
        let base = "function a() {\n  return 1\n}\n";
        let blob = |oid: &str| -> anyhow::Result<Vec<u8>> {
            Ok(match oid {
                "1" => "function a() {\n  return 2\n}\n",
                "2" => "function a() {\n  return 3\n}\n",
                _ => base,
            }
            .as_bytes()
            .to_vec())
        };
        let stages: Stages = [Some("0".into()), Some("1".into()), Some("2".into())];
        let cases = [
            (base.to_owned(), "no_markers"),
            (
                "}\n<<<<<<< ours\n  return 2\n=======\n  return 3\n>>>>>>> theirs\n}\n".to_owned(),
                "unparsable_rendering",
            ),
        ];
        for (result, detail) in cases {
            let result = result.into_bytes();
            let read = || Some(result.clone());
            let src = StageSource {
                routed: true,
                blob: &blob,
                result: &read,
            };
            let f = classify_stages("a.js", &stages, &src);
            assert_eq!(f.reason, Reason::Other);
            assert_eq!(f.detail.as_deref(), Some(detail));
        }
    }

    /// Bead yonk-8u8f, the Chart.js e9c18f603d13 `Chart.js` shape: a build
    /// bundle whose code all sits in anonymous IIFEs has no named entity in
    /// any version, so Yonk's result is a line merge of the whole file and
    /// its markers name nothing. When neither rendering parses, that is
    /// `no_entities`, not `unparsable_rendering`; with one named entity in
    /// any version it stays `unparsable_rendering`.
    #[test]
    fn line_merged_bundle_without_entities_is_no_entities() {
        let iife = |body: &str| {
            format!("(function() {{\n\tvar helpers = Chart.helpers;\n{body}}}).call(this);\n\n(function() {{\n\tChart.Bar = 1;\n}}).call(this);\n")
        };
        let base = iife("\thelpers.a = function() {\n\t\treturn 1;\n\t};\n");
        let ours = iife("\thelpers.a = function() {\n\t\treturn 2;\n\t};\n");
        let theirs = iife("\thelpers.b = function() {\n\t\treturn 3;\n\t};\n");
        // No version has a named entity: the IIFEs are loose lines.
        for t in [&base, &ours, &theirs] {
            let entities = yonk_core::parse::parse_entities(Language::JavaScript, t).unwrap();
            assert!(!entities.iter().any(is_named), "{entities:?}");
        }
        // A rendering cut off mid-wrapper (as Yonk's line merge of the real
        // 8,000-line bundle left it): neither side parses, no annotation.
        let result = "(function() {\n<<<<<<< ours\n\thelpers.a = function() {\n\t\treturn 2;\n=======\n\thelpers.b = function() {\n\t\treturn 3;\n>>>>>>> theirs\n\t};\n";
        assert_eq!(conflict_placement(Language::JavaScript, result), None);
        let with_fn = |t: &str| format!("function named() {{}}\n{t}");
        let cases = [
            (
                [&base, &ours, &theirs].map(|t| t.to_string()),
                "no_entities",
            ),
            (
                [with_fn(&base), ours.clone(), theirs.clone()],
                "unparsable_rendering",
            ),
        ];
        for (texts, detail) in cases {
            let blob = |oid: &str| -> anyhow::Result<Vec<u8>> {
                let i: usize = oid.parse()?;
                Ok(texts[i].as_bytes().to_vec())
            };
            let read = || Some(result.as_bytes().to_vec());
            let src = StageSource {
                routed: true,
                blob: &blob,
                result: &read,
            };
            let stages: Stages = [Some("0".into()), Some("1".into()), Some("2".into())];
            let f = classify_stages("Chart.js", &stages, &src);
            assert_eq!(f.reason, Reason::Other);
            assert_eq!(f.detail.as_deref(), Some(detail));
        }
    }

    /// The detail is the key core's structured merge reports, not one
    /// re-derived here.
    #[test]
    fn clash_details_use_the_merge_s_key() {
        let pkg = |ts: &str, extra: &str| {
            format!("{{\n  \"name\": \"x\",\n  \"dependencies\": {{\n    \"a\": \"1\",\n    \"typescript\": \"{ts}\"{extra}\n  }}\n}}\n")
        };
        let toml = |v: &str| {
            format!("version = 1\n\n[[package]]\nname = \"a\"\nversion = \"1\"\n\n[[package]]\nname = \"cachetools\"\nversion = \"{v}\"\n\n[package.optional-dependencies]\nx = []\n")
        };
        let lock = |own: &str, dep: &str| {
            format!("{{\n  \"version\": \"{own}\",\n  \"packages\": {{\n    \"node_modules/a\": {{\n      \"version\": \"{dep}\"\n    }}\n  }}\n}}\n")
        };
        let yarn = |v: &str| {
            format!("\"@babel/core@^7.0.0\", \"@babel/core@^7.1.0\":\n  version \"{v}\"\n\nlodash@^4:\n  version \"4.0.0\"\n")
        };
        let md = |usage: &str| format!("# T\n\n## Usage\n\n{usage}\n");
        let pnpm = |integrity: &str| {
            format!("lockfileVersion: '9.0'\n\nimporters:\n\n  .:\n    dependencies:\n      c:\n        specifier: ^3.0.0\n        version: 3.0.0\n\npackages:\n\n  c@3.0.0:\n    resolution: {{integrity: {integrity}}}\n\nsnapshots:\n\n  c@3.0.0: {{}}\n")
        };
        let reqs = |extra: &str| format!("flask==3.0.0\n{extra}");
        let pom = |v: &str| {
            format!("<project>\n  <dependencies>\n    <dependency>\n      <groupId>org.slf4j</groupId>\n      <artifactId>slf4j-api</artifactId>\n      <version>{v}</version>\n    </dependency>\n  </dependencies>\n</project>\n")
        };
        let csproj = |v: &str| {
            format!("<Project Sdk=\"Microsoft.NET.Sdk\">\n  <ItemGroup>\n    <PackageReference Include=\"Newtonsoft.Json\" Version=\"{v}\" />\n  </ItemGroup>\n</Project>\n")
        };
        // (path, base, ours, theirs, detail)
        let cases: Vec<(&str, String, String, String, Option<&str>)> = vec![
            (
                "package.json",
                pkg("5.0", ""),
                pkg("5.1", ""),
                pkg("5.2", ""),
                Some("package_json:dependencies.typescript"),
            ),
            // Both added the same new key, differently.
            (
                "package.json",
                pkg("5.0", ""),
                pkg("5.0", ",\n    \"z\": \"1\""),
                pkg("5.0", ",\n    \"z\": \"2\""),
                Some("package_json:dependencies.z"),
            ),
            // Not JSON: the line merge.
            (
                "package.json",
                "{".into(),
                "{".into(),
                "{".into(),
                Some("package_json:line_merge"),
            ),
            // The lockfile's own version is resolved by the merge: the
            // other clash is named.
            (
                "package-lock.json",
                lock("1.0.0", "1"),
                lock("1.1.0", "2"),
                lock("1.2.0", "3"),
                Some("package_lock_json:packages.node_modules/a.version"),
            ),
            (
                "uv.lock",
                toml("1"),
                toml("2"),
                toml("3"),
                Some("uv_lock:package.cachetools"),
            ),
            (
                "yarn.lock",
                yarn("7.0.0"),
                yarn("7.1.0"),
                yarn("7.2.0"),
                Some("yarn_lock:@babel/core"),
            ),
            (
                "go.mod",
                "module x\n\nrequire (\n\tm v1\n)\n".into(),
                "module x\n\nrequire (\n\tm v2\n)\n".into(),
                "module x\n\nrequire m v3\n".into(),
                Some("go_mod:m"),
            ),
            (
                "docs/README.md",
                md("a"),
                md("b"),
                md("c"),
                Some("markdown:Usage"),
            ),
            (
                "pnpm-lock.yaml",
                pnpm("sha512-C"),
                pnpm("sha512-C2"),
                pnpm("sha512-C3"),
                Some("pnpm_lock:packages.c@3.0.0"),
            ),
            (
                "requirements-dev.txt",
                reqs(""),
                reqs("numpy==1.26.4\n"),
                reqs("NumPy>=2\n"),
                Some("requirements:numpy"),
            ),
            // Ignore files never clash: anything but an insertion is left
            // to the line merge.
            (
                ".gitignore",
                "a\n".into(),
                "b\n".into(),
                "c\n".into(),
                Some("ignore:line_merge"),
            ),
            (
                "svc/pom.xml",
                pom("2.0.9"),
                pom("2.0.12"),
                pom("2.0.11"),
                Some("pom_xml:org.slf4j:slf4j-api"),
            ),
            (
                "src/App/App.csproj",
                csproj("13.0.1"),
                csproj("13.0.2"),
                csproj("13.0.3"),
                Some("csproj:newtonsoft.json"),
            ),
            // A clean structured merge here: no key to name.
            (
                "package.json",
                pkg("5.0", ""),
                pkg("5.1", ""),
                pkg("5.0", ""),
                Some("package_json:?"),
            ),
        ];
        for (path, b, o, t, want) in &cases {
            let format = structured::format_for(Path::new(path)).unwrap();
            let outcome = structured::merge(format, b, o, t);
            assert_eq!(
                clash_detail(format, path, &outcome, false).as_deref(),
                *want,
                "{path} {o}"
            );
        }
        // A key the format does not name.
        let unnamed = Structured::Conflict(None);
        assert_eq!(
            clash_detail(Format::Json, "package.json", &unnamed, false).as_deref(),
            Some("package_json:?")
        );
        // Unsupported input with a language pack: the pack takes over.
        assert_eq!(
            clash_detail(Format::Json, "package.json", &Structured::Unsupported, true),
            None
        );
    }

    #[test]
    fn format_names() {
        let cases = [
            ("a/package.json", "package_json"),
            ("package-lock.json", "package_lock_json"),
            ("npm-shrinkwrap.json", "npm_shrinkwrap_json"),
            ("uv.lock", "uv_lock"),
            ("Cargo.lock", "cargo_lock"),
            ("CHANGELOG.md", "changelog"),
            ("README.md", "markdown"),
            ("x/App.csproj", "csproj"),
            ("src/Lib/Lib.fsproj", "fsproj"),
            ("Legacy.vbproj", "vbproj"),
            ("src/Directory.Packages.props", "directory_packages_props"),
            ("pom.xml", "pom_xml"),
            (".gitignore", "ignore"),
            ("requirements.txt", "requirements"),
            ("notes.txt", "headed_list"),
            ("db/schema.prisma", "prisma_fields"),
            ("conf/app.yml", "yaml_side_by_side"),
        ];
        for (path, want) in cases {
            let format = structured::format_for(Path::new(path)).unwrap();
            assert_eq!(format_name(format, path), want, "{path}");
        }
    }

    #[test]
    fn totals_rank_clash_formats_and_keys() {
        let mut why = Why::default();
        let files = [
            "package_json:a",
            "package_json:b",
            "package_json:a",
            "changelog:entry",
        ]
        .iter()
        .enumerate()
        .map(|(i, d)| FileWhy::new(&format!("{i}"), Reason::StructuredClash, Some(d)))
        .collect();
        why.by_merge.insert("c".into(), files);
        let rec = MergeRecord {
            commit: "c".into(),
            clean_diffs: Vec::new(),
            git_conflicted_files: Vec::new(),
            yonk_conflicted_files: Vec::new(),
            yonk_matches_human: None,
            validation_rejected: 0,
            removed_vs_human: Vec::new(),
            caught_break_files: Vec::new(),
            refused_clean_files: Vec::new(),
        };
        let t = why.totals(std::slice::from_ref(&rec));
        assert_eq!(
            t.top_clashes(),
            [
                ("package_json:a", 2),
                ("changelog:entry", 1),
                ("package_json:b", 1)
            ]
        );
        assert_eq!(
            t.top_clash_formats(),
            [("package_json".to_owned(), 3), ("changelog".to_owned(), 1)]
        );
        let text = why.render_text(std::slice::from_ref(&rec));
        assert!(
            text.contains("Top structured clash formats: package_json 3, changelog 1\n"),
            "{text}"
        );
        assert!(text.contains("Top structured clash keys: package_json:a 2, changelog:entry 1, package_json:b 1\n"), "{text}");
    }

    #[test]
    fn caught_breaks_are_reported_apart() {
        let mut why = Why::default();
        why.by_merge.insert(
            "c".into(),
            vec![
                FileWhy::new("lib/request.js", Reason::SameEntityBothSides, None),
                FileWhy::new("lib/other.js", Reason::SameEntityBothSides, None),
            ],
        );
        let rec = MergeRecord {
            commit: "c".into(),
            clean_diffs: Vec::new(),
            git_conflicted_files: vec!["lib/other.js".into()],
            yonk_conflicted_files: vec!["lib/other.js".into(), "lib/request.js".into()],
            yonk_matches_human: None,
            validation_rejected: 0,
            removed_vs_human: Vec::new(),
            caught_break_files: vec!["lib/request.js".into()],
            refused_clean_files: Vec::new(),
        };
        let t = why.totals(std::slice::from_ref(&rec));
        assert_eq!(t.counts.get(&Reason::CaughtBreak), Some(&1));
        assert_eq!(t.counts.get(&Reason::SameEntityBothSides), Some(&1));
        assert_eq!(
            t.examples[&Reason::CaughtBreak],
            vec![("c".to_owned(), "lib/request.js".to_owned())]
        );
        let mut doc = json!({"merges": [{"commit": "c"}]});
        why.add_to_json(&mut doc, std::slice::from_ref(&rec));
        assert_eq!(doc["why"]["counts"]["caught_break"], 1);
        assert_eq!(doc["why"]["counts"]["delete_vs_edit"], 0);
        assert_eq!(doc["merges"][0]["why"][0]["reason"], "caught_break");
        assert_eq!(
            doc["merges"][0]["why"][1]["reason"],
            "same_entity_both_sides"
        );
        let text = why.render_text(std::slice::from_ref(&rec));
        assert!(text.contains("  caught_break "), "{text}");
        assert!(text.contains("  delete_vs_edit "), "{text}");
    }

    /// Bead yonk-n6aw: a file the driver kept conflicted for a cross-file
    /// link is `crossfile_kept`, with the linked file and entity, not the
    /// reason its own conflict blocks would give.
    #[test]
    fn crossfile_kept_conflicts_are_reported_apart() {
        let stderr = "\
yonk merge: m_test.go: kept git's conflict: its new code uses `run`, which conflicts in m.go
yonk merge: m_test.go: kept git's conflict: its new code uses `Opts.f`, which conflicts in m.go
yonk merge: y_test.go: kept git's conflict: its new code uses `g`, which conflicts in m.go
yonk merge: z_test.go: merged cleanly, but its new code uses `h`, which conflicts in m.go; review it when you resolve m.go
";
        let s = |v: &[&str]| v.iter().map(|x| x.to_string()).collect::<Vec<_>>();
        // y_test.go: a kept link, but git merged it cleanly (the driver's
        // view differs from git's): not crossfile_kept.
        let yonk = s(&["m.go", "m_test.go", "y_test.go", "z_test.go"]);
        let git = s(&["m.go", "m_test.go", "z_test.go"]);
        let mut files: Vec<FileWhy> = yonk
            .iter()
            .map(|p| FileWhy::new(p, Reason::SameEntityBothSides, None))
            .collect();
        mark_crossfile_kept(&mut files, stderr, &yonk, &git);
        let got: Vec<(&str, &str, Option<&str>)> = files
            .iter()
            .map(|f| (f.path.as_str(), f.reason.key(), f.detail.as_deref()))
            .collect();
        assert_eq!(
            got,
            [
                ("m.go", "same_entity_both_sides", None),
                ("m_test.go", "crossfile_kept", Some("m.go::Opts.f")),
                ("y_test.go", "same_entity_both_sides", None),
                ("z_test.go", "same_entity_both_sides", None),
            ]
        );
        // No links: nothing changes.
        let before = files.clone();
        mark_crossfile_kept(&mut files, "Auto-merging m.go\n", &yonk, &git);
        assert_eq!(files, before);

        let mut why = Why::default();
        why.by_merge.insert("c".into(), files);
        let rec = MergeRecord {
            commit: "c".into(),
            clean_diffs: Vec::new(),
            git_conflicted_files: git,
            yonk_conflicted_files: yonk,
            yonk_matches_human: None,
            validation_rejected: 0,
            removed_vs_human: Vec::new(),
            caught_break_files: Vec::new(),
            refused_clean_files: Vec::new(),
        };
        let t = why.totals(std::slice::from_ref(&rec));
        assert_eq!(t.counts.get(&Reason::CrossfileKept), Some(&1));
        assert_eq!(t.counts.get(&Reason::SameEntityBothSides), Some(&3));
        assert_eq!(
            t.examples[&Reason::CrossfileKept],
            vec![("c".to_owned(), "m_test.go".to_owned())]
        );
        let mut doc = json!({"merges": [{"commit": "c"}]});
        why.add_to_json(&mut doc, std::slice::from_ref(&rec));
        assert_eq!(doc["why"]["counts"]["crossfile_kept"], 1);
        assert_eq!(
            doc["why"]["examples"]["crossfile_kept"][0]["path"],
            "m_test.go"
        );
        assert_eq!(doc["merges"][0]["why"][1]["reason"], "crossfile_kept");
        assert_eq!(doc["merges"][0]["why"][1]["detail"], "m.go::Opts.f");
        let text = why.render_text(std::slice::from_ref(&rec));
        let row = text
            .lines()
            .find(|l| l.trim_start().starts_with("crossfile_kept "))
            .unwrap_or_else(|| panic!("{text}"));
        assert!(row.trim_end().ends_with(" 1"), "{row}");
    }

    #[test]
    fn package_json_clashes_list_every_unsettled_key() {
        let pkg = |version: &str, ts: &str, main: &str| {
            format!("{{\n  \"version\": \"{version}\",\n  \"main\": \"{main}\",\n  \"devDependencies\": {{\n    \"typescript\": \"{ts}\"\n  }}\n}}\n")
        };
        // (base, ours, theirs, keys, class)
        let cases = [
            // Own version bumped on both sides: settled; the dependency
            // downgrade on one side is not.
            (
                pkg("1.0.0", "^5.0.0", "i.js"),
                pkg("1.1.0", "^4.0.0", "i.js"),
                pkg("1.2.0", "^5.1.0", "i.js"),
                vec!["devDependencies.typescript"],
                "dependencies",
            ),
            // A downgrade on one side is not a bump the rule takes.
            (
                pkg("1.0.0", "^5.0.0", "i.js"),
                pkg("0.9.0", "^5.0.0", "a.js"),
                pkg("1.0.1", "^5.0.0", "b.js"),
                vec!["version", "main"],
                "other",
            ),
            (
                pkg("1.0.0", "^5.0.0", "i.js"),
                pkg("0.9.0", "^5.0.0", "i.js"),
                pkg("1.0.1", "^5.0.0", "i.js"),
                vec!["version"],
                "version",
            ),
            (
                pkg("1.0.0", "^5.0.0", "i.js"),
                pkg("0.9.0", "5.0.0", "i.js"),
                pkg("1.0.1", "^5.0.0-rc.1", "i.js"),
                vec!["version", "devDependencies.typescript"],
                "version+dependencies",
            ),
        ];
        for (b, o, t, keys, class) in cases {
            let blobs = [b, o, t];
            let blob = |oid: &str| -> anyhow::Result<Vec<u8>> {
                Ok(blobs[oid.parse::<usize>()?].clone().into_bytes())
            };
            let src = StageSource {
                routed: true,
                blob: &blob,
                result: &|| None,
            };
            let stages: Stages = [Some("0".into()), Some("1".into()), Some("2".into())];
            let f = classify_stages("web/package.json", &stages, &src);
            assert_eq!(f.reason, Reason::StructuredClash, "{f:?}");
            assert_eq!(f.keys, keys, "{f:?}");
            assert_eq!(package_json_class(&f), class, "{f:?}");
        }
        // Other formats carry no keys.
        let blobs = ["a\n", "b\n", "c\n"];
        let blob = |oid: &str| -> anyhow::Result<Vec<u8>> {
            Ok(blobs[oid.parse::<usize>()?].as_bytes().to_vec())
        };
        let src = StageSource {
            routed: true,
            blob: &blob,
            result: &|| None,
        };
        let stages: Stages = [Some("0".into()), Some("1".into()), Some("2".into())];
        assert!(classify_stages("requirements.txt", &stages, &src)
            .keys
            .is_empty());
    }

    #[test]
    fn package_json_keys_and_classes() {
        let cases = [
            ("version", "version"),
            ("dependencies.a", "dependencies.*"),
            ("peerDependencies.@x/y", "peerDependencies.*"),
            ("dependencies", "dependencies"),
            ("scripts.test", "scripts"),
            ("(root)", "(root)"),
        ];
        for (key, want) in cases {
            assert_eq!(package_json_key(key), want, "{key}");
        }
        let f = |detail: &str, keys: &[&str]| FileWhy {
            path: "package.json".into(),
            reason: Reason::StructuredClash,
            detail: Some(detail.into()),
            keys: keys.iter().map(|k| k.to_string()).collect(),
        };
        let classes = [
            (f("package_json:line_merge", &[]), "line_merge"),
            (f("package_json:?", &[]), "unnamed"),
            (f("package_json:version", &["version"]), "version"),
            (
                f(
                    "package_json:dependencies.a",
                    &["dependencies.a", "devDependencies.b"],
                ),
                "dependencies",
            ),
            (
                f("package_json:version", &["version", "dependencies.a"]),
                "version+dependencies",
            ),
            (
                f("package_json:version", &["version", "scripts.test"]),
                "other",
            ),
            (f("package_json:dependencies", &["dependencies"]), "other"),
        ];
        for (file, want) in &classes {
            assert_eq!(package_json_class(file), *want, "{file:?}");
        }

        let mut why = Why::default();
        why.by_merge
            .insert("c".into(), classes.iter().map(|(f, _)| f.clone()).collect());
        let rec = MergeRecord {
            commit: "c".into(),
            clean_diffs: Vec::new(),
            git_conflicted_files: Vec::new(),
            yonk_conflicted_files: Vec::new(),
            yonk_matches_human: None,
            validation_rejected: 0,
            removed_vs_human: Vec::new(),
            caught_break_files: Vec::new(),
            refused_clean_files: Vec::new(),
        };
        let recs = std::slice::from_ref(&rec);
        let t = why.totals(recs);
        assert_eq!(t.package_json_classes.values().sum::<usize>(), 7);
        assert_eq!(t.package_json_keys.get("version"), Some(&3));
        assert_eq!(t.package_json_keys.get("dependencies.*"), Some(&2));
        let text = why.render_text(recs);
        assert!(
            text.contains("package.json clashes by kind: other 2, dependencies 1, line_merge 1, unnamed 1, version 1, version+dependencies 1\n"),
            "{text}"
        );
        assert!(
            text.contains("package.json clash keys: version 3, dependencies.* 2, dependencies 1, devDependencies.* 1, scripts 1\n"),
            "{text}"
        );
        let mut doc = json!({"merges": [{"commit": "c"}]});
        why.add_to_json(&mut doc, recs);
        assert_eq!(doc["why"]["package_json"]["classes"]["other"], 2);
        assert_eq!(doc["why"]["package_json"]["keys"]["version"], 3);
        assert_eq!(doc["merges"][0]["why"][2]["keys"], json!(["version"]));
        assert!(doc["merges"][0]["why"][0].get("keys").is_none());
    }

    #[test]
    fn file_kinds() {
        assert_eq!(file_kind("docs/README.MD"), ".md");
        assert_eq!(file_kind("Makefile"), "Makefile");
        assert_eq!(file_kind("a/b/.gitignore"), ".gitignore");
    }
}
